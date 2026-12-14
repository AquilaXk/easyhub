#!/usr/bin/env node
// Collects and merges JS/TS LCOV line-coverage reports from Node's built-in test runner
// (`--experimental-test-coverage --test-reporter=lcov`) for SonarCloud upload.
import { spawnSync } from 'node:child_process';
import { mkdir, mkdtemp, readdir, readFile, realpath, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, isAbsolute, join, posix, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { testIsolationEnv } from '../lib/run-node-tests.mjs';
import { discoverTestFiles, selectTestFiles } from '../test.mjs';

// WHY: Bounds memory when parsing LCOV chunks/artifacts from untrusted or oversized runs (fail closed).
export const MAX_LCOV_BYTES = 64 * 1024 * 1024;
// WHY: Node's built-in V8 coverage collector merges child dumps inside the parent process; chunking keeps
// memory and runtime linear on large suites like apps/desktop's 1,500+ fast test files.
const DEFAULT_CHUNK_SIZE = 80;
// WHY: Matches the fast-lane per-file timeout in scripts/lib/run-node-tests.mjs.
const DEFAULT_FILE_TIMEOUT_MS = 120_000;

const JS_TS_EXT = /\.[cm]?[jt]sx?$/;
// COUPLING: Mirrors sonar.exclusions in sonar-project.properties so SonarCloud-analyzed helpers such as
// apps/desktop/src/renderer/test-support/** retain their LCOV records while tests, benchmarks, build
// outputs, locales/docs content, and generated scripts drop.
const EXCLUDED_DIRS = new Set([
  'node_modules',
  'dist',
  'out',
  'target',
  '.runtime',
  'third_party',
  'tests',
  'test',
  'fixtures',
  'test-fixtures',
  'test-vectors',
]);
const EXCLUDED_PREFIXES = [
  'benchmarks/',
  'native/core/vendor/',
  'packages/protocol/src/',
  'apps/desktop/src/renderer/locales/',
  'changelog/',
  'docs-site/src/content/',
];
const EXCLUDED_FILES = new Set([
  'apps/desktop/src/renderer/public/boot.js',
  'apps/desktop/src/renderer/public/ui-language.js',
]);

function isExcludedSource(repoRel) {
  if (EXCLUDED_FILES.has(repoRel)) return true;
  if (EXCLUDED_PREFIXES.some((prefix) => repoRel.startsWith(prefix))) return true;
  const segments = repoRel.split('/');
  const base = segments.at(-1) ?? '';
  for (let i = 0; i < segments.length - 1; i += 1) {
    if (EXCLUDED_DIRS.has(segments[i])) return true;
  }
  return base.endsWith('.min.js') || base.includes('.test.') || base.includes('.generated.');
}

/** Normalizes a raw LCOV `SF:` path into a repo-relative POSIX JS/TS source path, or null to drop it. */
export function normalizeSourcePath(rawPath, { repoRoot, baseDir = '' }) {
  const trimmed = String(rawPath ?? '').trim();
  if (!trimmed) return null;
  const slashPath = trimmed.replaceAll('\\', '/');
  let repoRel;
  if (isAbsolute(trimmed) || /^[A-Za-z]:\//.test(slashPath)) {
    const absRoot = resolve(repoRoot);
    repoRel = relative(absRoot, trimmed).replaceAll('\\', '/');
  } else {
    repoRel = baseDir ? posix.normalize(posix.join(baseDir.replaceAll('\\', '/'), slashPath)) : posix.normalize(slashPath);
  }
  repoRel = repoRel.replace(/^\.\//, '');
  if (!repoRel || repoRel === '.' || repoRel.startsWith('../') || isAbsolute(repoRel)) return null;
  if (!JS_TS_EXT.test(repoRel) || isExcludedSource(repoRel)) return null;
  return repoRel;
}

/** Reads an LCOV file after enforcing `MAX_LCOV_BYTES` on disk size before allocating memory. */
export async function readBoundedLcovFile(filePath, maxBytes = MAX_LCOV_BYTES) {
  const info = await stat(filePath);
  if (info.size > maxBytes) {
    throw new Error(`LCOV file "${filePath}" exceeds MAX_LCOV_BYTES (${maxBytes})`);
  }
  return readFile(filePath, 'utf8');
}

/** Merges `SF:` / `DA:` line hit counts from one LCOV payload into `records` (`Map<path, Map<line, hits>>`). */
export function mergeLcovText(records, text, options) {
  if (Buffer.byteLength(text, 'utf8') > MAX_LCOV_BYTES) {
    throw new Error(`LCOV payload exceeds MAX_LCOV_BYTES (${MAX_LCOV_BYTES})`);
  }
  let current = null;
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (line.startsWith('SF:')) {
      const normalized = normalizeSourcePath(line.slice(3), options);
      if (normalized) {
        current = records.get(normalized);
        if (!current) {
          current = new Map();
          records.set(normalized, current);
        }
      } else {
        current = null;
      }
      continue;
    }
    if (line === 'end_of_record') {
      current = null;
      continue;
    }
    if (!current || !line.startsWith('DA:')) continue;
    const parts = line.slice(3).split(',');
    if (parts.length < 2) continue;
    const lineNo = Number.parseInt(parts[0], 10);
    const hits = Number.parseInt(parts[1], 10);
    if (!Number.isInteger(lineNo) || lineNo <= 0 || !Number.isInteger(hits) || hits < 0) continue;
    const next = (current.get(lineNo) ?? 0) + hits;
    current.set(lineNo, Math.min(next, Number.MAX_SAFE_INTEGER));
  }
  return records;
}

/** Formats merged `records` into deterministic LCOV text with `DA:`, `LF:`, and `LH:`. */
export function formatLcov(records) {
  const chunks = [];
  let totalLines = 0;
  let coveredLines = 0;
  for (const file of [...records.keys()].sort((left, right) => left.localeCompare(right, 'en'))) {
    const lines = records.get(file);
    if (!lines || lines.size === 0) continue;
    chunks.push('TN:', `SF:${file}`);
    let lf = 0;
    let lh = 0;
    for (const lineNo of [...lines.keys()].sort((left, right) => left - right)) {
      const hits = lines.get(lineNo) ?? 0;
      chunks.push(`DA:${lineNo},${hits}`);
      lf += 1;
      if (hits > 0) lh += 1;
    }
    chunks.push(`LF:${lf}`, `LH:${lh}`, 'end_of_record');
    totalLines += lf;
    coveredLines += lh;
  }
  return {
    text: chunks.length ? `${chunks.join('\n')}\n` : '',
    files: [...records.values()].filter((lines) => lines.size > 0).length,
    totalLines,
    coveredLines,
  };
}

/** Deterministic round-robin sharding (`1/3`, `2/3`, `3/3`). */
export function selectShard(files, shardSpec) {
  if (!shardSpec) return files;
  const match = /^(\d+)\/(\d+)$/.exec(String(shardSpec).trim());
  if (!match) throw new Error(`invalid --shard "${shardSpec}" (expected "<index>/<total>")`);
  const index = Number.parseInt(match[1], 10);
  const total = Number.parseInt(match[2], 10);
  if (index < 1 || total < 1 || index > total) {
    throw new Error(`invalid --shard "${shardSpec}": index must be between 1 and total`);
  }
  return files.filter((_, position) => position % total === index - 1);
}

/** Splits `items` into sequential slices of at most `size` entries. */
export function chunkItems(items, size) {
  if (!Number.isInteger(size) || size < 1) throw new Error(`chunk size must be a positive integer (got ${size})`);
  const out = [];
  for (let i = 0; i < items.length; i += size) out.push(items.slice(i, i + size));
  return out;
}

/** Resolves the working directory, base path, Node flags, and fast-lane test files for one runner. */
export async function discoverRunnerConfig(runner, repoRoot) {
  switch (runner) {
    case 'root': {
      const discovered = await discoverTestFiles(repoRoot);
      const files = selectTestFiles(discovered, { lane: 'fast', filters: [] });
      return {
        cwd: repoRoot,
        baseDir: '',
        nodeArgs: ['--import', './scripts/test-tsx.mjs', '--experimental-test-module-mocks'],
        files,
      };
    }
    case 'desktop': {
      const cwd = join(repoRoot, 'apps/desktop');
      const discovered = await discoverTestFiles(cwd);
      // COUPLING: release-gate.yml runs event-loop-lag.test.mjs alone outside sharded runs because
      // sibling processes and V8 coverage overhead distort wall-clock event-loop lag measurements.
      const files = selectTestFiles(discovered, {
        lane: 'fast',
        filters: [],
        excludePaths: ['src/main/protocol/event-loop-lag.test.mjs'],
      });
      return {
        cwd,
        baseDir: 'apps/desktop',
        nodeArgs: ['--expose-gc', '--import', './scripts/test-env.mjs', '--import', './scripts/test-tsx.mjs', '--experimental-test-module-mocks'],
        files,
      };
    }
    case 'docs': {
      const cwd = join(repoRoot, 'docs-site');
      const entries = await readdir(join(cwd, 'tests'));
      const files = entries
        .filter((name) => name.endsWith('.test.mjs'))
        .sort((left, right) => left.localeCompare(right, 'en'))
        .map((name) => `tests/${name}`);
      return { cwd, baseDir: 'docs-site', nodeArgs: [], files };
    }
    case 'mobile': {
      const cwd = join(repoRoot, 'apps/mobile');
      const entries = await readdir(join(cwd, 'src'), { recursive: true });
      const files = entries
        .map((entry) => String(entry).replaceAll('\\', '/'))
        .filter((entry) => entry.endsWith('.test.ts') && !entry.endsWith('.slow.test.ts'))
        .sort((left, right) => left.localeCompare(right, 'en'))
        .map((entry) => `src/${entry}`);
      return { cwd, baseDir: 'apps/mobile', nodeArgs: ['--import', 'tsx'], files };
    }
    case 'relay': {
      const cwd = join(repoRoot, 'apps/relay');
      const discovered = await discoverTestFiles(cwd);
      const files = selectTestFiles(discovered, { lane: 'fast', filters: [] });
      return { cwd, baseDir: 'apps/relay', nodeArgs: ['--experimental-test-module-mocks'], files };
    }
    default:
      throw new Error(`unknown --runner "${runner}" (expected root|desktop|docs|mobile|relay)`);
  }
}

/** Runs one runner's fast-lane tests in bounded chunks and writes normalized LCOV to `outPath`. */
export async function runCollect({ runner, outPath, shard, chunkSize, allowTestFailures = false, repoRoot, configOverride = null }) {
  const config = configOverride ?? (await discoverRunnerConfig(runner, repoRoot));
  const selected = selectShard(config.files, shard);
  if (selected.length === 0) throw new Error(`no test files selected for runner "${runner}"`);
  const chunks = chunkItems(selected, chunkSize);
  const records = new Map();
  const workDir = await realpath(await mkdtemp(join(tmpdir(), 'easyhub-sonar-lcov-')));
  let failedChunks = 0;
  try {
    for (let index = 0; index < chunks.length; index += 1) {
      const chunk = chunks[index];
      const chunkLcov = join(workDir, `chunk-${index}.lcov`);
      const scratchDir = join(workDir, `scratch-${index}`);
      await mkdir(scratchDir, { recursive: true });
      const started = Date.now();
      const childEnv = {
        ...process.env,
        ...testIsolationEnv(scratchDir),
        EASYHUB_TEST_OOXML_CACHE_DIR: process.env.EASYHUB_TEST_OOXML_CACHE_DIR || join(scratchDir, 'ooxml-cache'),
      };
      delete childEnv.NODE_TEST_CONTEXT;
      const result = spawnSync(
        process.execPath,
        [
          ...config.nodeArgs,
          '--experimental-test-coverage',
          '--test',
          '--test-force-exit',
          `--test-timeout=${DEFAULT_FILE_TIMEOUT_MS}`,
          '--test-reporter=dot',
          '--test-reporter-destination=stderr',
          '--test-reporter=lcov',
          `--test-reporter-destination=${chunkLcov}`,
          ...chunk,
        ],
        {
          cwd: config.cwd,
          env: childEnv,
          stdio: ['ignore', 'inherit', 'inherit'],
        }
      );
      if (result.error) throw result.error;
      if (result.signal) {
        throw new Error(`sonar-lcov: ${runner} chunk ${index + 1}/${chunks.length} terminated by signal ${result.signal}`);
      }
      if (result.status !== 0) {
        failedChunks += 1;
        console.error(`[sonar-lcov] ${runner} chunk ${index + 1}/${chunks.length} exited ${result.status}`);
      }
      const chunkText = await readBoundedLcovFile(chunkLcov);
      if (!chunkText.trim()) {
        throw new Error(`sonar-lcov: ${runner} chunk ${index + 1}/${chunks.length} produced empty LCOV`);
      }
      mergeLcovText(records, chunkText, { repoRoot, baseDir: config.baseDir });
      await rm(scratchDir, { recursive: true, force: true });
      console.error(`[sonar-lcov] ${runner} chunk ${index + 1}/${chunks.length} (${chunk.length} files, ${Date.now() - started}ms)`);
    }
  } finally {
    await rm(workDir, { recursive: true, force: true });
  }
  const formatted = formatLcov(records);
  if (formatted.files === 0) throw new Error(`sonar-lcov collected 0 covered source files for runner "${runner}"`);
  await mkdir(dirname(resolve(outPath)), { recursive: true });
  await writeFile(resolve(outPath), formatted.text, 'utf8');
  const pct = formatted.totalLines ? ((formatted.coveredLines / formatted.totalLines) * 100).toFixed(1) : '0.0';
  console.error(
    `[sonar-lcov] ${runner}: wrote ${outPath} (${formatted.files} files, ${formatted.coveredLines}/${formatted.totalLines} lines = ${pct}%)`
  );
  if (failedChunks > 0) {
    if (!allowTestFailures || (chunks.length > 1 && failedChunks === chunks.length)) {
      throw new Error(`sonar-lcov: ${failedChunks} of ${chunks.length} chunk(s) failed for runner "${runner}"`);
    }
    console.error(
      `::warning::[sonar-lcov] ${runner}: ${failedChunks} of ${chunks.length} chunk(s) had test failures under coverage overhead; continuing with collected LCOV`
    );
  }
  return formatted;
}

/** Merges one or more LCOV files into a single normalized report at `outPath`. */
export async function runMerge({ outPath, inputs, repoRoot }) {
  if (inputs.length === 0) throw new Error('merge requires at least one input LCOV file');
  const records = new Map();
  for (const input of inputs) {
    const text = await readBoundedLcovFile(input);
    mergeLcovText(records, text, { repoRoot, baseDir: '' });
  }
  const formatted = formatLcov(records);
  if (formatted.files === 0) throw new Error('sonar-lcov merge produced 0 covered source files');
  await mkdir(dirname(resolve(outPath)), { recursive: true });
  await writeFile(resolve(outPath), formatted.text, 'utf8');
  const pct = formatted.totalLines ? ((formatted.coveredLines / formatted.totalLines) * 100).toFixed(1) : '0.0';
  console.error(
    `[sonar-lcov] merged ${inputs.length} file(s) -> ${outPath} (${formatted.files} files, ${formatted.coveredLines}/${formatted.totalLines} lines = ${pct}%)`
  );
  return formatted;
}

/** Parses CLI flags for `collect` and `merge`. */
export function parseCliArgs(argv) {
  const [command, ...rest] = argv;
  if (command !== 'collect' && command !== 'merge') {
    throw new Error('Usage: sonar-lcov.mjs <collect|merge> ...');
  }
  const parsed = {
    command,
    runner: '',
    outPath: '',
    shard: '',
    chunkSize: DEFAULT_CHUNK_SIZE,
    allowTestFailures: false,
    inputs: [],
  };
  for (let i = 0; i < rest.length; i += 1) {
    const arg = rest[i];
    if (arg === '--runner') parsed.runner = rest[++i] ?? '';
    else if (arg === '--out') parsed.outPath = rest[++i] ?? '';
    else if (arg === '--shard') parsed.shard = rest[++i] ?? '';
    else if (arg === '--chunk-size') parsed.chunkSize = Number.parseInt(rest[++i] ?? '', 10);
    else if (arg === '--allow-test-failures') parsed.allowTestFailures = true;
    else if (arg.startsWith('--')) throw new Error(`unknown option "${arg}"`);
    else parsed.inputs.push(arg);
  }
  if (!parsed.outPath) throw new Error('--out <path> is required');
  if (command === 'collect' && !parsed.runner) throw new Error('--runner <root|desktop|docs|mobile|relay> is required');
  return parsed;
}

async function main() {
  const repoRoot = await realpath(resolve(fileURLToPath(new URL('../..', import.meta.url))));
  const args = parseCliArgs(process.argv.slice(2));
  if (args.command === 'collect') {
    await runCollect({
      runner: args.runner,
      outPath: args.outPath,
      shard: args.shard,
      chunkSize: args.chunkSize,
      allowTestFailures: args.allowTestFailures,
      repoRoot,
    });
  } else {
    await runMerge({ outPath: args.outPath, inputs: args.inputs, repoRoot });
  }
}

const invoked = process.argv[1] ? resolve(process.argv[1]) : '';
if (invoked === fileURLToPath(import.meta.url)) {
  await main();
}
