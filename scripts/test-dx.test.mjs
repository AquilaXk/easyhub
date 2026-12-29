import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  defaultJsdomCacheDir,
  isJsdomCacheEnabled,
  JSDOM_CACHE_DIR_ENV,
  JSDOM_CACHE_ENV,
  jsdomCacheImportArg,
  prepareJsdomCacheEnv,
} from './lib/jsdom-cache.mjs';
import { computeTimingRegressions, formatTimingSummary, TIMING_REGRESSION_TAG } from './lib/test-timing-reporter.mjs';
import { parseArgs, USAGE } from './test.mjs';

const runnerPath = fileURLToPath(new URL('./test.mjs', import.meta.url));

async function fixture(t, entries) {
  const cwd = await mkdtemp(join(tmpdir(), 'easyhub-test-dx-'));
  t.after(() => rm(cwd, { recursive: true, force: true }));
  for (const [relative, content] of Object.entries(entries)) {
    const path = join(cwd, relative);
    await mkdir(dirname(path), { recursive: true });
    await writeFile(path, content);
  }
  return cwd;
}

test('DX flags stay opt-in, preserve default parseArgs shape, and validate values', () => {
  assert.deepEqual(parseArgs([]), { lane: 'fast', list: false, nodeArgs: [], filters: [] });

  const parsed = parseArgs([
    '--cache-jsdom',
    '--slow-threshold=2500',
    '--timings-baseline',
    'baseline.json',
    '--save-timings=latest.json',
    'src/foo',
  ]);
  assert.equal(parsed.cacheJsdom, true);
  assert.equal(parsed.slowThresholdMs, 2500);
  assert.equal(parsed.timingsBaseline, 'baseline.json');
  assert.equal(parsed.saveTimings, 'latest.json');
  assert.deepEqual(parsed.filters, ['src/foo']);

  assert.throws(() => parseArgs(['--slow-threshold=0']), /positive integer/);
  assert.throws(() => parseArgs(['--slow-threshold', 'abc']), /positive integer/);
  assert.throws(() => parseArgs(['--timings-baseline']), /requires a file path/);
  assert.throws(() => parseArgs(['--save-timings=']), /requires a file path/);

  assert.match(USAGE, /--cache-jsdom/);
  assert.match(USAGE, /--timings-baseline/);
  assert.match(USAGE, /--save-timings/);
  assert.match(USAGE, /--slow-threshold/);
});

test('jsdom cache helper is opt-in and configures V8 compile cache safely', async (t) => {
  assert.equal(isJsdomCacheEnabled(false, {}), false);
  assert.equal(isJsdomCacheEnabled(true, {}), true);
  assert.equal(isJsdomCacheEnabled(false, { [JSDOM_CACHE_ENV]: '1' }), true);
  assert.equal(isJsdomCacheEnabled(false, { [JSDOM_CACHE_ENV]: 'true' }), true);
  assert.equal(isJsdomCacheEnabled(false, { [JSDOM_CACHE_ENV]: '0' }), false);

  const customDir = await mkdtemp(join(tmpdir(), 'easyhub-jsdom-cache-test-'));
  t.after(() => rm(customDir, { recursive: true, force: true }));
  const cacheTarget = join(customDir, 'compile-cache');
  assert.equal(defaultJsdomCacheDir({ [JSDOM_CACHE_DIR_ENV]: cacheTarget }), cacheTarget);
  assert.equal(prepareJsdomCacheEnv({ enabled: false, env: {} }), null);

  const configured = prepareJsdomCacheEnv({
    enabled: true,
    env: { [JSDOM_CACHE_DIR_ENV]: cacheTarget },
  });
  assert.ok(configured);
  assert.equal(configured.NODE_COMPILE_CACHE, cacheTarget);
  assert.equal(configured[JSDOM_CACHE_DIR_ENV], cacheTarget);
  assert.equal(existsSync(cacheTarget), true);
  assert.match(jsdomCacheImportArg(), /^--import=.*jsdom-cache-loader\.mjs$/);
});

test('timing summary computes regressions and includes wall-clock elapsed time', () => {
  const entries = [
    { file: 'src/a.test.mjs', ms: 1200, failed: false },
    { file: 'src/b.test.mjs', ms: 350, failed: false },
    { file: 'src/c.test.mjs', ms: 90, failed: true },
  ];
  const baseline = {
    'src/a.test.mjs': 400, // 3.0x, +800ms -> regression
    'src/b.test.mjs': 300, // 1.17x, +50ms -> within noise
    'src/c.test.mjs': 20, // 4.5x, +70ms -> below delta floor (200ms)
  };
  const regressions = computeTimingRegressions(entries, baseline);
  assert.equal(regressions.length, 1);
  assert.equal(regressions[0].file, 'src/a.test.mjs');
  assert.equal(regressions[0].deltaMs, 800);

  const text = formatTimingSummary(entries, {
    elapsedMs: 1500,
    slowThresholdMs: 1000,
    baseline,
  });
  assert.match(text, /slowest files \(3 files, 1\.6s file-time, 1\.5s elapsed\):/);
  assert.match(text, /1 file\(s\) over 1s in the default lane/);
  assert.match(text, new RegExp(`^${TIMING_REGRESSION_TAG.replace('[', '\\[').replace(']', '\\]')}`, 'm'));
  assert.match(text, /400ms -> 1200ms\s+src\/a\.test\.mjs/);
  assert.match(text, /src\/c\.test\.mjs\s+\(failed\)/);
});

test('CLI supports --cache-jsdom, --save-timings, and --timings-baseline end to end', async (t) => {
  const cwd = await fixture(t, {
    'src/sample.test.mjs': `
      import assert from 'node:assert/strict';
      import test from 'node:test';
      test('waits briefly', async () => {
        await new Promise((resolve) => setTimeout(resolve, 40));
        assert.equal(1 + 1, 2);
      });
    `,
    'baseline.json': JSON.stringify({ 'src/sample.test.mjs': 1 }),
  });
  const savedTimings = join(cwd, 'out/timings.json');
  const cacheDir = join(cwd, 'jsdom-cache');
  const env = {
    ...process.env,
    [JSDOM_CACHE_DIR_ENV]: cacheDir,
    EASYHUB_TEST_RERUN_FAILED: '0',
  };
  delete env.NODE_TEST_CONTEXT;

  const run = spawnSync(
    process.execPath,
    [
      runnerPath,
      '--cache-jsdom',
      '--save-timings',
      savedTimings,
      '--timings-baseline',
      join(cwd, 'baseline.json'),
      'src/sample',
    ],
    { cwd, env, encoding: 'utf8', timeout: 30_000 }
  );
  assert.ifError(run.error);
  assert.equal(run.status, 0, run.stderr);
  assert.equal(existsSync(cacheDir), true);
  assert.equal(existsSync(savedTimings), true);
  const snapshot = JSON.parse(readFileSync(savedTimings, 'utf8'));
  assert.equal(typeof snapshot['src/sample.test.mjs'], 'number');
  assert.ok(snapshot['src/sample.test.mjs'] >= 20);
  assert.match(run.stdout, /slowest files \(1 files, .* elapsed\):/);
  assert.match(run.stdout, /\[failure-summary\] 0 failed, 0 flaky/);
});
