import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  chunkItems,
  discoverRunnerConfig,
  formatLcov,
  MAX_LCOV_BYTES,
  mergeLcovText,
  normalizeSourcePath,
  parseCliArgs,
  readBoundedLcovFile,
  runCollect,
  runMerge,
  selectShard,
} from './sonar-lcov.mjs';

const REPO_ROOT = resolve(fileURLToPath(new URL('../..', import.meta.url)));
const SCRIPT_PATH = fileURLToPath(new URL('./sonar-lcov.mjs', import.meta.url));

test('normalizeSourcePath resolves relative, nested, and absolute repo paths and mirrors sonar.exclusions', () => {
  assert.equal(
    normalizeSourcePath('src/renderer/QuestionCard.tsx', { repoRoot: REPO_ROOT, baseDir: 'apps/desktop' }),
    'apps/desktop/src/renderer/QuestionCard.tsx'
  );
  assert.equal(
    normalizeSourcePath('../../packages/protocol-client/src/client.ts', {
      repoRoot: REPO_ROOT,
      baseDir: 'apps/desktop',
    }),
    'packages/protocol-client/src/client.ts'
  );
  assert.equal(
    normalizeSourcePath(join(REPO_ROOT, 'src/runtime/shared/atomic-file.mjs'), { repoRoot: REPO_ROOT, baseDir: '' }),
    'src/runtime/shared/atomic-file.mjs'
  );
  // SonarCloud analyzes test-support/** and non-excluded filenames/dirs, so LCOV keeps them.
  assert.equal(
    normalizeSourcePath('src/renderer/test-support/fake-indexeddb.mjs', { repoRoot: REPO_ROOT, baseDir: 'apps/desktop' }),
    'apps/desktop/src/renderer/test-support/fake-indexeddb.mjs'
  );
  assert.equal(normalizeSourcePath('src/fixture/helper.mjs', { repoRoot: REPO_ROOT, baseDir: '' }), 'src/fixture/helper.mjs');
  assert.equal(normalizeSourcePath('src/v1.test.compat/helper.mjs', { repoRoot: REPO_ROOT, baseDir: '' }), 'src/v1.test.compat/helper.mjs');
  assert.equal(normalizeSourcePath('src/test.mjs', { repoRoot: REPO_ROOT, baseDir: '' }), 'src/test.mjs');
  assert.equal(normalizeSourcePath('src/benchmarks/tool.mjs', { repoRoot: REPO_ROOT, baseDir: '' }), 'src/benchmarks/tool.mjs');
  assert.equal(normalizeSourcePath('node_modules/pkg/index.js', { repoRoot: REPO_ROOT, baseDir: '' }), null);
  assert.equal(normalizeSourcePath('../outside/file.ts', { repoRoot: REPO_ROOT, baseDir: '' }), null);
  assert.equal(normalizeSourcePath('src/renderer/QuestionCard.test.mjs', { repoRoot: REPO_ROOT, baseDir: 'apps/desktop' }), null);
  assert.equal(normalizeSourcePath('src/renderer/public/boot.js', { repoRoot: REPO_ROOT, baseDir: 'apps/desktop' }), null);
  assert.equal(normalizeSourcePath('src/renderer/public/ui-language.js', { repoRoot: REPO_ROOT, baseDir: 'apps/desktop' }), null);
  assert.equal(normalizeSourcePath('src/renderer/ui-plurals.json', { repoRoot: REPO_ROOT, baseDir: 'apps/desktop' }), null);
  assert.equal(normalizeSourcePath('src/renderer/types.generated.ts', { repoRoot: REPO_ROOT, baseDir: 'apps/desktop' }), null);
  assert.equal(normalizeSourcePath('benchmarks/terminal-bench-2.1/analysis/run-dir.mjs', { repoRoot: REPO_ROOT, baseDir: '' }), null);
  assert.equal(normalizeSourcePath('dist/main/index.js', { repoRoot: REPO_ROOT, baseDir: 'apps/desktop' }), null);
  assert.equal(normalizeSourcePath('out/preload/index.mjs', { repoRoot: REPO_ROOT, baseDir: 'apps/desktop' }), null);
  assert.equal(normalizeSourcePath('native/core/target/debug/helper.js', { repoRoot: REPO_ROOT, baseDir: '' }), null);
  assert.equal(normalizeSourcePath('.runtime/coverage/helper.mjs', { repoRoot: REPO_ROOT, baseDir: '' }), null);
  assert.equal(normalizeSourcePath('apps/desktop/.runtime/tmp.js', { repoRoot: REPO_ROOT, baseDir: '' }), null);
  assert.equal(normalizeSourcePath('src/vendor/lib.min.js', { repoRoot: REPO_ROOT, baseDir: '' }), null);
  assert.equal(normalizeSourcePath('third_party/pkg/index.js', { repoRoot: REPO_ROOT, baseDir: '' }), null);
  assert.equal(normalizeSourcePath('native/core/vendor/crate/helper.js', { repoRoot: REPO_ROOT, baseDir: '' }), null);
  assert.equal(normalizeSourcePath('apps/desktop/src/renderer/locales/helper.js', { repoRoot: REPO_ROOT, baseDir: '' }), null);
  assert.equal(normalizeSourcePath('changelog/helper.mjs', { repoRoot: REPO_ROOT, baseDir: '' }), null);
  assert.equal(normalizeSourcePath('docs-site/src/content/snippet.mjs', { repoRoot: REPO_ROOT, baseDir: '' }), null);
  assert.equal(normalizeSourcePath('', { repoRoot: REPO_ROOT, baseDir: '' }), null);
});

test('normalizeSourcePath stays aligned with every JS/TS-relevant sonar.exclusions entry in sonar-project.properties', async () => {
  const props = await readFile(join(REPO_ROOT, 'sonar-project.properties'), 'utf8');
  const match = /^sonar\.exclusions=\\\r?\n((?:[ \t]+.*\r?\n)+)/m.exec(props);
  assert.ok(match, 'sonar.exclusions block must exist in sonar-project.properties');
  const entries = match[1]
    .replaceAll('\\\n', '\n')
    .replaceAll('\\\r\n', '\n')
    .split(',')
    .map((entry) => entry.trim())
    .filter(Boolean);

  for (const pattern of entries) {
    if (/\.(?:rs|py|cs)$/.test(pattern) || pattern.includes('/schema/sql/')) continue;
    let sample;
    if (pattern.startsWith('**/') && pattern.endsWith('/**')) {
      const dir = pattern.slice(3, -3);
      sample = `apps/desktop/${dir}/sample.mjs`;
    } else if (pattern.endsWith('/**')) {
      sample = `${pattern.slice(0, -3)}/sample.mjs`;
    } else if (pattern === '**/*.min.js') {
      sample = 'apps/desktop/src/bundle.min.js';
    } else if (pattern === '**/*.test.*') {
      sample = 'apps/desktop/src/feature.test.ts';
    } else if (pattern === '**/*.generated.*') {
      sample = 'apps/desktop/src/schema.generated.ts';
    } else {
      sample = pattern;
    }
    assert.equal(
      normalizeSourcePath(sample, { repoRoot: REPO_ROOT, baseDir: '' }),
      null,
      `sonar.exclusions entry "${pattern}" (sample "${sample}") must be dropped by normalizeSourcePath`
    );
  }
});

test('mergeLcovText sums line hit counts across shards and ignores malformed records', () => {
  const records = new Map();
  mergeLcovText(
    records,
    [
      'TN:',
      'SF:src/a.ts',
      'DA:1,2',
      'DA:2,0',
      'DA:bad,1',
      'DA:0,5',
      'DA:3,-1',
      'end_of_record',
      'SF:node_modules/x/index.js',
      'DA:1,9',
      'end_of_record',
    ].join('\n'),
    { repoRoot: REPO_ROOT, baseDir: 'apps/desktop' }
  );
  mergeLcovText(
    records,
    ['SF:apps/desktop/src/a.ts', 'DA:1,3', 'DA:2,1', 'end_of_record', 'SF:src/b.mjs', 'DA:10,0', 'end_of_record'].join(
      '\n'
    ),
    { repoRoot: REPO_ROOT, baseDir: '' }
  );

  const formatted = formatLcov(records);
  assert.equal(formatted.files, 2);
  assert.equal(formatted.totalLines, 3);
  assert.equal(formatted.coveredLines, 2);
  assert.equal(
    formatted.text,
    [
      'TN:',
      'SF:apps/desktop/src/a.ts',
      'DA:1,5',
      'DA:2,1',
      'LF:2',
      'LH:2',
      'end_of_record',
      'TN:',
      'SF:src/b.mjs',
      'DA:10,0',
      'LF:1',
      'LH:0',
      'end_of_record',
      '',
    ].join('\n')
  );
});

test('mergeLcovText and readBoundedLcovFile fail closed when input exceeds MAX_LCOV_BYTES', async () => {
  const oversized = 'a'.repeat(MAX_LCOV_BYTES + 1);
  assert.throws(() => mergeLcovText(new Map(), oversized, { repoRoot: REPO_ROOT }), /MAX_LCOV_BYTES/);

  const dir = await mkdtemp(join(tmpdir(), 'easyhub-sonar-lcov-bound-'));
  try {
    const small = join(dir, 'small.lcov');
    await writeFile(small, 'SF:src/a.mjs\nDA:1,1\nend_of_record\n', 'utf8');
    await assert.rejects(() => readBoundedLcovFile(small, 10), /MAX_LCOV_BYTES/);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('selectShard and chunkItems partition deterministically and reject invalid bounds', () => {
  const items = ['a', 'b', 'c', 'd', 'e'];
  assert.deepEqual(selectShard(items, ''), items);
  assert.deepEqual(selectShard(items, '1/3'), ['a', 'd']);
  assert.deepEqual(selectShard(items, '2/3'), ['b', 'e']);
  assert.deepEqual(selectShard(items, '3/3'), ['c']);
  assert.throws(() => selectShard(items, '0/3'), /invalid --shard/);
  assert.throws(() => selectShard(items, '4/3'), /invalid --shard/);
  assert.throws(() => selectShard(items, 'bad'), /invalid --shard/);

  assert.deepEqual(chunkItems(items, 2), [['a', 'b'], ['c', 'd'], ['e']]);
  assert.throws(() => chunkItems(items, 0), /positive integer/);
});

test('discoverRunnerConfig resolves all five runners and rejects unknown runner names', async () => {
  for (const runner of ['root', 'desktop', 'docs', 'mobile', 'relay']) {
    const config = await discoverRunnerConfig(runner, REPO_ROOT);
    assert.ok(config.files.length > 0, `${runner} should discover fast-lane tests`);
  }
  const desktop = await discoverRunnerConfig('desktop', REPO_ROOT);
  assert.equal(desktop.files.includes('src/main/protocol/event-loop-lag.test.mjs'), false);
  await assert.rejects(() => discoverRunnerConfig('unknown', REPO_ROOT), /unknown --runner/);
});

test('parseCliArgs validates collect and merge invocations', () => {
  assert.deepEqual(
    parseCliArgs(['collect', '--runner', 'docs', '--out', 'cov.lcov', '--shard', '1/2', '--chunk-size', '10', '--allow-test-failures']),
    {
      command: 'collect',
      runner: 'docs',
      outPath: 'cov.lcov',
      shard: '1/2',
      chunkSize: 10,
      allowTestFailures: true,
      inputs: [],
    }
  );
  assert.deepEqual(parseCliArgs(['merge', '--out', 'merged.lcov', 'a.lcov', 'b.lcov']), {
    command: 'merge',
    runner: '',
    outPath: 'merged.lcov',
    shard: '',
    chunkSize: 80,
    allowTestFailures: false,
    inputs: ['a.lcov', 'b.lcov'],
  });
  assert.throws(() => parseCliArgs(['bogus']), /Usage:/);
  assert.throws(() => parseCliArgs(['collect', '--runner', 'docs']), /--out/);
  assert.throws(() => parseCliArgs(['collect', '--out', 'a.lcov']), /--runner/);
  assert.throws(() => parseCliArgs(['merge', '--out', 'a.lcov', '--unknown']), /unknown option/);
});

test('runCollect enforces failure policy strictly by default and allows partial chunk failures only with allowTestFailures', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'easyhub-sonar-lcov-fail-'));
  try {
    await writeFile(join(dir, 'src.mjs'), 'export const val = () => 1;\n', 'utf8');
    await writeFile(
      join(dir, 'pass.test.mjs'),
      "import test from 'node:test'; import assert from 'node:assert/strict'; import { val } from './src.mjs'; test('ok', () => assert.equal(val(), 1));\n",
      'utf8'
    );
    await writeFile(
      join(dir, 'fail.test.mjs'),
      "import test from 'node:test'; import assert from 'node:assert/strict'; import { val } from './src.mjs'; test('bad', () => assert.equal(val(), 2));\n",
      'utf8'
    );
    const outStrict = join(dir, 'strict.lcov');
    const configOverride = { cwd: dir, baseDir: 'scripts/ci', nodeArgs: [], files: ['pass.test.mjs', 'fail.test.mjs'] };
    await assert.rejects(
      () => runCollect({ runner: 'custom', outPath: outStrict, shard: '', chunkSize: 1, allowTestFailures: false, repoRoot: REPO_ROOT, configOverride }),
      /1 of 2 chunk\(s\) failed/
    );
    const outTolerant = join(dir, 'tolerant.lcov');
    const summary = await runCollect({
      runner: 'custom',
      outPath: outTolerant,
      shard: '',
      chunkSize: 1,
      allowTestFailures: true,
      repoRoot: REPO_ROOT,
      configOverride,
    });
    assert.equal(summary.files, 1);
    assert.ok(summary.coveredLines > 0);
    // All chunks failing still fails closed even with allowTestFailures.
    const allFailConfig = { cwd: dir, baseDir: 'scripts/ci', nodeArgs: [], files: ['fail.test.mjs', 'fail.test.mjs'] };
    await assert.rejects(
      () => runCollect({ runner: 'custom', outPath: join(dir, 'all-fail.lcov'), shard: '', chunkSize: 1, allowTestFailures: true, repoRoot: REPO_ROOT, configOverride: allFailConfig }),
      /2 of 2 chunk\(s\) failed/
    );
    await assert.rejects(() => runMerge({ outPath: join(dir, 'empty.lcov'), inputs: [], repoRoot: REPO_ROOT }), /at least one input/);
    const emptyIn = join(dir, 'empty-in.lcov');
    await writeFile(emptyIn, 'SF:node_modules/a/index.js\nDA:1,1\nend_of_record\n', 'utf8');
    await assert.rejects(() => runMerge({ outPath: join(dir, 'empty-out.lcov'), inputs: [emptyIn], repoRoot: REPO_ROOT }), /0 covered source files/);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('CLI collects docs-site LCOV and merges LCOV files end to end', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'easyhub-sonar-lcov-test-'));
  try {
    const docsOut = join(dir, 'docs.lcov');
    const extraIn = join(dir, 'extra.lcov');
    const mergedOut = join(dir, 'merged.lcov');

    execFileSync(process.execPath, [SCRIPT_PATH, 'collect', '--runner', 'docs', '--out', docsOut], {
      cwd: REPO_ROOT,
      stdio: 'pipe',
    });
    const docsText = await readFile(docsOut, 'utf8');
    assert.match(docsText, /^SF:docs-site\/src\/integrations\/internal-links\.mjs$/m);

    await writeFile(extraIn, 'TN:\nSF:src/demo.mjs\nDA:1,2\nLF:1\nLH:1\nend_of_record\n', 'utf8');
    execFileSync(process.execPath, [SCRIPT_PATH, 'merge', '--out', mergedOut, docsOut, extraIn], {
      cwd: REPO_ROOT,
      stdio: 'pipe',
    });
    const mergedText = await readFile(mergedOut, 'utf8');
    assert.match(mergedText, /^SF:docs-site\/src\/integrations\/internal-links\.mjs$/m);
    assert.match(mergedText, /^SF:src\/demo\.mjs$/m);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
