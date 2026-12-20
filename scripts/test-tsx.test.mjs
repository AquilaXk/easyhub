// scripts/test-tsx.mjs: tsx keeps its transpile cache in a folder that outlives
// a test run, while every test still sees the run's own temp directory.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { accessSync, constants, lstatSync, statSync } from 'node:fs';
import { chmod, copyFile, cp, mkdir, mkdtemp, readdir, rm, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';

const loaderUrl = new URL('./test-tsx.mjs', import.meta.url).href;
// The cache is per installed tsx version, so an upgrade never reuses an older transpile.
const { version: tsxVersion } = createRequire(import.meta.url)('tsx/package.json');
const defaultCacheRoot = fileURLToPath(
  new URL(`../node_modules/.cache/easyhub-tests/tsx-${tsxVersion}`, import.meta.url)
);
const envCacheDir = process.env.EASYHUB_TEST_TSX_CACHE_DIR?.trim();
const resolvedEnvCacheDir = envCacheDir ? resolve(envCacheDir) : undefined;
const cacheRoot = resolvedEnvCacheDir ? join(resolvedEnvCacheDir, `tsx-${tsxVersion}`) : defaultCacheRoot;

function canWriteDir(dir) {
  let current = dir;
  while (true) {
    try {
      if (!statSync(current).isDirectory()) return false;
      accessSync(current, constants.W_OK);
      return true;
    } catch (error) {
      if (error && typeof error === 'object' && error.code === 'ENOENT') {
        try {
          lstatSync(current);
          return false;
        } catch {}
        const parent = dirname(current);
        if (parent === current) return false;
        current = parent;
        continue;
      }
      return false;
    }
  }
}

// Records the temp variables at the moment the loader asks for tsx.
const observer = `
  import { registerHooks } from 'node:module';
  registerHooks({
    resolve(specifier, context, nextResolve) {
      if (specifier === 'tsx' && context.parentURL === ${JSON.stringify(loaderUrl)}) {
        globalThis.whileTsxLoads = { TEMP: process.env.TEMP, TMP: process.env.TMP, TMPDIR: process.env.TMPDIR };
      }
      return nextResolve(specifier, context);
    },
  });
`;

// Imports a TypeScript module with never-seen source, then waits for tsx's
// cache entry of it to appear, so the cache location is observed, not assumed.
const probe = (token, selectedCache = cacheRoot) => `
  import { readdirSync, readFileSync } from 'node:fs';
  import { tmpdir } from 'node:os';
  import { join } from 'node:path';
  const cacheRoot = ${JSON.stringify(selectedCache)};
  const entries = () =>
    readdirSync(cacheRoot, { withFileTypes: true })
      .filter((entry) => entry.isDirectory() && entry.name.startsWith('tsx-'))
      .flatMap((entry) => readdirSync(join(cacheRoot, entry.name)).map((name) => join(cacheRoot, entry.name, name)));
  let before = new Set();
  try { before = new Set(entries()); } catch {}
  const { value } = await import('./typed.ts');
  let cached = false;
  for (const deadline = Date.now() + 10_000; !cached && Date.now() < deadline; ) {
    try {
      cached = entries().some((path) => !before.has(path) && readFileSync(path, 'utf8').includes(${JSON.stringify(token)}));
    } catch {}
    if (!cached) await new Promise((resolve) => setTimeout(resolve, 50));
  }
  console.log(JSON.stringify({
    whileTsxLoads: globalThis.whileTsxLoads,
    after: { TEMP: process.env.TEMP, TMP: process.env.TMP, hasTMPDIR: 'TMPDIR' in process.env, TMPDIR: process.env.TMPDIR },
    tmpdir: tmpdir(),
    value,
    cached,
  }));
`;

async function runProbe(t, { withTmpdir, cacheOverride }) {
  const scratch = await mkdtemp(join(tmpdir(), 'easyhub-root-test-tsx-'));
  t.after(() => rm(scratch, { recursive: true, force: true }));
  const token = `cache-probe-${randomUUID()}`;
  await writeFile(join(scratch, 'observer.mjs'), observer);
  const env = { ...process.env, TEMP: scratch, TMP: scratch, TMPDIR: scratch };
  let candidateCache;
  if (cacheOverride !== undefined) {
    env.EASYHUB_TEST_TSX_CACHE_DIR = cacheOverride;
    const trimmedOverride = cacheOverride.trim();
    candidateCache = trimmedOverride ? join(resolve(scratch, trimmedOverride), `tsx-${tsxVersion}`) : defaultCacheRoot;
  } else {
    if (resolvedEnvCacheDir) env.EASYHUB_TEST_TSX_CACHE_DIR = resolvedEnvCacheDir;
    candidateCache = cacheRoot;
  }
  const persistent = canWriteDir(candidateCache);
  const selectedCache = persistent ? candidateCache : scratch;
  await writeFile(join(scratch, 'probe.mjs'), probe(token, selectedCache));
  await writeFile(join(scratch, 'typed.ts'), `export const value: string = ${JSON.stringify(token)};\n`);
  if (!withTmpdir) delete env.TMPDIR;
  delete env.NODE_TEST_CONTEXT;
  delete env.TSX_DISABLE_CACHE;
  const result = spawnSync(
    process.execPath,
    ['--import', pathToFileURL(join(scratch, 'observer.mjs')).href, '--import', loaderUrl, join(scratch, 'probe.mjs')],
    { cwd: scratch, env, encoding: 'utf8', windowsHide: true, timeout: 60_000 }
  );
  assert.ifError(result.error);
  assert.equal(result.status, 0, result.stderr);
  return { scratch, persistent, selectedCache, token, report: JSON.parse(result.stdout.trim().split('\n').at(-1)) };
}

test('root tsx loads with its cache in the persistent folder, and tests see the run temp directory again', async (t) => {
  const { scratch, persistent, selectedCache, token, report } = await runProbe(t, { withTmpdir: true });
  assert.deepEqual(report.whileTsxLoads, { TEMP: selectedCache, TMP: selectedCache, TMPDIR: selectedCache });
  assert.deepEqual(report.after, { TEMP: scratch, TMP: scratch, hasTMPDIR: true, TMPDIR: scratch });
  assert.equal(report.tmpdir, scratch);
  assert.equal(report.value, token);
  assert.equal(report.cached, true);
  const scratchTsxEntries = (await readdir(scratch)).filter((name) => name.startsWith('tsx'));
  if (persistent) assert.deepEqual(scratchTsxEntries, []);
  else assert.ok(scratchTsxEntries.length > 0);
});

test('a temp variable that was unset before root tsx loaded stays unset', async (t) => {
  let cacheOverride;
  if (!canWriteDir(cacheRoot)) {
    cacheOverride = await mkdtemp(join(tmpdir(), 'easyhub-root-tsx-unset-tmpdir-'));
    t.after(() => rm(cacheOverride, { recursive: true, force: true }));
  }
  const { persistent, selectedCache, report } = await runProbe(t, { withTmpdir: false, cacheOverride });
  assert.equal(persistent, true);
  assert.equal(report.whileTsxLoads.TMPDIR, selectedCache);
  assert.equal(report.after.hasTMPDIR, false);
});

test('an explicit external cache keeps dependency junctions read-only while preserving the test temp directory', async (t) => {
  const external = await mkdtemp(join(tmpdir(), 'easyhub-root-tsx-external-cache-'));
  t.after(() => rm(external, { recursive: true, force: true }));
  const { scratch, report } = await runProbe(t, { withTmpdir: true, cacheOverride: external });
  const expected = join(external, `tsx-${tsxVersion}`);
  assert.deepEqual(report.whileTsxLoads, { TEMP: expected, TMP: expected, TMPDIR: expected });
  assert.equal(report.after.TEMP, scratch);
  assert.equal(report.cached, true);
  assert.ok((await readdir(external)).includes(`tsx-${tsxVersion}`));
});

test('a checkout without node_modules reports an actionable setup hint instead of a raw module-not-found error', async (t) => {
  const isolated = await mkdtemp(join(tmpdir(), 'easyhub-root-tsx-missing-'));
  t.after(() => rm(isolated, { recursive: true, force: true }));
  const copiedLoader = join(isolated, 'test-tsx.mjs');
  await copyFile(fileURLToPath(new URL('./test-tsx.mjs', import.meta.url)), copiedLoader);
  const result = spawnSync(process.execPath, ['--import', pathToFileURL(copiedLoader).href, '-e', '0'], {
    cwd: isolated,
    encoding: 'utf8',
    windowsHide: true,
    timeout: 15_000,
  });
  assert.ifError(result.error);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /\[test-tsx\].*npm run setup/);
});

test('a whitespace-only EASYHUB_TEST_TSX_CACHE_DIR is ignored instead of creating a blank folder', async (t) => {
  const { scratch, selectedCache, token, report } = await runProbe(t, { withTmpdir: true, cacheOverride: '   ' });
  assert.deepEqual(report.whileTsxLoads, { TEMP: selectedCache, TMP: selectedCache, TMPDIR: selectedCache });
  assert.equal(report.value, token);
  assert.equal(report.cached, true);
  assert.equal((await readdir(scratch)).includes('   '), false);
});

test('an unwritable tsx cache directory falls back cleanly to the run temp directory', async (t) => {
  const fallbackScratch = await mkdtemp(join(tmpdir(), 'easyhub-root-tsx-fallback-'));
  t.after(() => rm(fallbackScratch, { recursive: true, force: true }));
  // A regular file as the cache root fails mkdirSync on every OS (including Windows and root POSIX).
  const blockedFile = join(fallbackScratch, 'blocked-cache-root');
  await writeFile(blockedFile, 'not a directory');
  const unwritableRoots = [blockedFile];
  if (process.platform !== 'win32' && process.getuid?.() !== 0) {
    const readonlyDir = join(fallbackScratch, 'readonly-cache-root');
    await mkdir(readonlyDir);
    await chmod(readonlyDir, 0o555);
    t.after(() => chmod(readonlyDir, 0o755).catch(() => {}));
    unwritableRoots.push(readonlyDir);

    // An existing read-only versioned leaf passes mkdirSync({ recursive: true })
    // and specifically exercises the accessSync(dir, constants.W_OK) check.
    const readonlyLeafParent = join(fallbackScratch, 'readonly-leaf-parent');
    const readonlyLeaf = join(readonlyLeafParent, `tsx-${tsxVersion}`);
    await mkdir(readonlyLeaf, { recursive: true });
    await chmod(readonlyLeaf, 0o555);
    t.after(() => chmod(readonlyLeaf, 0o755).catch(() => {}));
    unwritableRoots.push(readonlyLeafParent);
  }
  for (const badRoot of unwritableRoots) {
    const { scratch, persistent, selectedCache, token, report } = await runProbe(t, {
      withTmpdir: true,
      cacheOverride: badRoot,
    });
    assert.equal(persistent, false);
    assert.equal(selectedCache, scratch);
    assert.deepEqual(report.whileTsxLoads, { TEMP: scratch, TMP: scratch, TMPDIR: scratch });
    assert.deepEqual(report.after, { TEMP: scratch, TMP: scratch, hasTMPDIR: true, TMPDIR: scratch });
    assert.equal(report.value, token);
    assert.equal(report.cached, true);
  }
});

test('scripts/test.mjs root preflight keeps --list working and fails fast with a setup hint when tsx is missing', async (t) => {
  const isolated = await mkdtemp(join(tmpdir(), 'easyhub-root-test-preflight-'));
  t.after(() => rm(isolated, { recursive: true, force: true }));
  const scriptsDir = fileURLToPath(new URL('.', import.meta.url));
  await mkdir(join(isolated, 'scripts'), { recursive: true });
  await copyFile(join(scriptsDir, 'test.mjs'), join(isolated, 'scripts', 'test.mjs'));
  await cp(join(scriptsDir, 'ci'), join(isolated, 'scripts', 'ci'), { recursive: true });
  await cp(join(scriptsDir, 'lib'), join(isolated, 'scripts', 'lib'), { recursive: true });
  await writeFile(join(isolated, 'sample.test.mjs'), 'import test from "node:test"; test("ok", () => {});\n');

  const listResult = spawnSync(process.execPath, ['scripts/test.mjs', '--list', 'sample.test.mjs'], {
    cwd: isolated,
    encoding: 'utf8',
    windowsHide: true,
    timeout: 15_000,
  });
  assert.ifError(listResult.error);
  assert.equal(listResult.status, 0, listResult.stderr);
  assert.match(listResult.stdout, /fast\s+sample\.test\.mjs/);

  const runResult = spawnSync(process.execPath, ['scripts/test.mjs', 'sample.test.mjs'], {
    cwd: isolated,
    encoding: 'utf8',
    windowsHide: true,
    timeout: 15_000,
  });
  assert.ifError(runResult.error);
  assert.equal(runResult.status, 1);
  assert.match(runResult.stderr, /\[test\].*npm run setup/);
});
