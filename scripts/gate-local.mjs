#!/usr/bin/env node
// Local pre-push check. Mirrors the test legs of .github/workflows/release-gate.yml
// (jobs: runtime, runtime-slow, desktop, desktop-tests fast/slow, packages) and runs
// unreviewed-skip parity (scripts/ci/check-skips.mjs against
// scripts/ci/coverage/exceptions.json) on each test lane's receipts on Linux/macOS.
// It MUST be updated together with that workflow whenever those commands change.
// Up front it verifies workspace dependencies, runs the released-section changelog
// check (changelog-locales.test.mjs), the tracked machine-paths check, and
// apps/desktop's pretest hook (build-test-native.mjs, since shards invoke
// scripts/test.mjs directly without npm's pretest lifecycle), stopping if any fails.
// Everything else runs from one shared pool of workers (scripts/lib/gate-scheduler.mjs):
// every test lane is cut into shards of its own files (each run with the lane's own
// npm script command), and the desktop build / package typecheck are units of the same pool.
// The whole run is at below-normal priority so the desktop stays responsive.
// Not covered locally: runtime-macos, computer-backend (cargo + Linux X11),
// desktop-tests `computer` lane (windows-latest, src/main/computer/ only),
// relay (`npm run test:relay`), mobile (`npm run test:mobile`), docs-site
// (`npm run docs:check`), graph, patch, spawn, window, secure-desktop,
// mobile-scripts (Python unittest), and Rust core-* jobs. The gate's path
// filtering is not applied: every check and leg always runs. Run `npm run setup`
// (or `npm ci` in root, apps/desktop, and packages/protocol-client) first.
// Usage: npm run gate:local [-- --test-concurrency=<workers>] [--with-rust]
// (EASYHUB_TEST_CONCURRENCY also sets the pool size; default: half the cores, at most 8;
// --with-rust also runs Rust rustfmt + CI-parity core-lint across the full workspace).
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  DEFAULT_ESTIMATE_MS,
  gateTestBudget,
  measuredFileTimes,
  planShards,
  readTimingHistory,
  runPool,
  saveTimingHistory,
} from './lib/gate-scheduler.mjs';
import { FULL_LOG_LABEL } from './lib/run-node-tests.mjs';
import { pruneStaleTempDirs, removeTempDirSync } from './lib/stale-temp.mjs';
import { SUMMARY_TAG } from './lib/test-failure-summary.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const started = Date.now();
const cliArgs = process.argv.slice(2);
const withRust = cliArgs.includes('--with-rust');
const budget = gateTestBudget(cliArgs);
// Inherited by every process the gate starts (Windows and POSIX alike).
os.setPriority(os.constants.priority.PRIORITY_BELOW_NORMAL);

function readPackageJson(dir) {
  return JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8'));
}

function hasDeclaredDeps(pkg) {
  return Object.keys(pkg.dependencies ?? {}).length > 0 || Object.keys(pkg.devDependencies ?? {}).length > 0;
}

const missingDeps = ['.', 'apps/desktop', 'packages/protocol-client'].filter((rel) => {
  const dir = path.join(root, rel);
  if (!fs.existsSync(path.join(dir, 'package.json'))) return false;
  return hasDeclaredDeps(readPackageJson(dir)) && !fs.existsSync(path.join(dir, 'node_modules'));
});
if (missingDeps.length > 0) {
  const labels = missingDeps.map((rel) => (rel === '.' ? 'node_modules' : `${rel}/node_modules`));
  console.error(
    `[gate:local] missing installed dependencies (${labels.join(', ')}). Run "npm run setup" (or "npm ci" in each package) first.`
  );
  process.exit(1);
}

if (
  spawnSync(process.execPath, ['scripts/check-changelog-locales.mjs'], {
    cwd: root,
    stdio: 'inherit',
    windowsHide: true,
  }).status !== 0
) {
  console.error('[gate:local] pre-check failed: node scripts/check-changelog-locales.mjs');
  process.exit(1);
}

const commonDir = spawnSync('git', ['rev-parse', '--path-format=absolute', '--git-common-dir'], {
  cwd: root,
  encoding: 'utf8',
  windowsHide: true,
});

if (commonDir.status === 0 && fs.existsSync(path.join(root, 'scripts/check-machine-paths.mjs'))) {
  if (
    spawnSync(process.execPath, ['scripts/check-machine-paths.mjs'], {
      cwd: root,
      stdio: 'inherit',
      windowsHide: true,
    }).status !== 0
  ) {
    console.error('[gate:local] pre-check failed: node scripts/check-machine-paths.mjs');
    process.exit(1);
  }
}

// Desktop shards invoke scripts/test.mjs directly without npm, bypassing npm's
// pretest lifecycle hook (build-test-native.mjs). Run it once up front so the
// main-process native module is built and up to date before any desktop shard starts.
const desktopDir = path.join(root, 'apps/desktop');
const desktopPretest = readPackageJson(desktopDir).scripts?.pretest?.trim();
if (desktopPretest) {
  const [program, ...args] = desktopPretest.split(/\s+/);
  if (program !== 'node') {
    throw new Error(`apps/desktop/package.json "pretest" must be a node command: ${desktopPretest}`);
  }
  if (spawnSync(process.execPath, args, { cwd: desktopDir, stdio: 'inherit', windowsHide: true }).status !== 0) {
    console.error(`[gate:local] pre-check failed: (apps/desktop) ${desktopPretest}`);
    process.exit(1);
  }
}

const LOG_PREFIX = 'easyhub-gate-local-';
const RESOURCE_PREFIX = 'easyhub-gate-resources-';
const RECEIPT_PREFIX = 'easyhub-gate-receipts-';
pruneStaleTempDirs([LOG_PREFIX, RESOURCE_PREFIX, RECEIPT_PREFIX]);
const logDir = fs.mkdtempSync(path.join(os.tmpdir(), LOG_PREFIX));
const resourceDir = fs.mkdtempSync(path.join(os.tmpdir(), RESOURCE_PREFIX));
const checkSkipsScript = path.join(root, 'scripts/ci/check-skips.mjs');
const exceptionsPath = path.join(root, 'scripts/ci/coverage/exceptions.json');
// Release-gate full Node lanes run on Linux (all 4) and macOS (runtime); on win32,
// POSIX-only tests skip without windows entries in exceptions.json, so skip parity
// is enforced on linux and darwin only.
const skipCheckAvailable =
  commonDir.status === 0 &&
  process.platform !== 'win32' &&
  fs.existsSync(checkSkipsScript) &&
  fs.existsSync(exceptionsPath);
const receiptDir = skipCheckAvailable ? fs.mkdtempSync(path.join(os.tmpdir(), RECEIPT_PREFIX)) : null;

const historyPath = commonDir.status === 0 ? path.join(commonDir.stdout.trim(), 'easyhub-gate-timings.json') : null;
if (!historyPath) console.warn(`[gate:local] warning: no git common dir, timings not kept: ${commonDir.stderr}`);
const history = historyPath ? readTimingHistory(historyPath) : {};
const measured = {};

// Each test lane runs its package's own npm script command, given shard files
// as filters (scripts/test.mjs), without npm or a shell between: a shell's
// command line could not hold a shard's paths.
const testLanes = [
  { name: 'runtime', pkg: '.', script: 'test', speed: 'fast', ciOses: ['linux', 'macos'] },
  { name: 'runtime-slow', pkg: '.', script: 'test:slow', speed: 'slow', ciOses: ['linux'] },
  { name: 'desktop-tests-fast', pkg: 'apps/desktop', script: 'test', speed: 'fast', ciOses: ['linux'] },
  { name: 'desktop-tests-slow', pkg: 'apps/desktop', script: 'test:slow', speed: 'slow', ciOses: ['linux'] },
].map((lane) => {
  const dir = path.join(root, lane.pkg);
  const command = JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8')).scripts[lane.script];
  const [program, ...args] = command.split(/\s+/);
  if (program !== 'node')
    throw new Error(`${lane.pkg}/package.json "${lane.script}" must be a node command: ${command}`);
  const list = spawnSync(process.execPath, [...args, '--list'], { cwd: dir, encoding: 'utf8' });
  if (list.status !== 0) throw new Error(`${command} --list failed: ${list.stderr}`);
  const files = list.stdout
    .split(/\r?\n/)
    .filter(Boolean)
    .map((line) => line.replace(/^\S+\s+/, ''));
  const key = (file) => path.posix.join(lane.pkg, file);
  return {
    ...lane,
    dir,
    args,
    files,
    key,
    estimateOf: (file) => history[key(file)] ?? DEFAULT_ESTIMATE_MS[lane.speed],
  };
});
const lanesByName = new Map(testLanes.map((lane) => [lane.name, lane]));
const commandUnits = [
  // No test lane reads the build (apps/desktop/out), so it shares the pool with them.
  { lane: 'desktop', cmds: ['npm run build --prefix apps/desktop'] },
  { lane: 'packages', cmds: ['npm run typecheck:packages'] },
  ...(withRust ? [{ lane: 'rust-lint', cmds: ['npm run check:rustfmt', 'npm run lint:rust'] }] : []),
].map((unit) => {
  const key = `cmd:${unit.cmds.join(' && ')}`;
  return { ...unit, key, estimate: history[key] ?? DEFAULT_ESTIMATE_MS.command };
});
const units = [...planShards(testLanes, budget), ...commandUnits];
const laneCounts = new Map();
for (const unit of units) {
  laneCounts.set(unit.lane, (laneCounts.get(unit.lane) ?? 0) + 1);
  unit.id = `${unit.lane}.${laneCounts.get(unit.lane)}`;
}
const laneNames = [...laneCounts.keys()];
const laneLog = (name) => path.join(logDir, `${name}.log`);

// Every unit is one worker: a shard runs its files one at a time.
const env = { ...process.env, EASYHUB_TEST_CONCURRENCY: '1', EASYHUB_TEST_OOXML_CACHE_DIR: resourceDir };
if (receiptDir) {
  // Release evidence runs must not hide failures behind re-runs (scripts/test.mjs).
  delete env.EASYHUB_TEST_RERUN_FAILED;
}
function run(command, args, options, fd, extraEnv = null) {
  const childEnv = extraEnv ? { ...env, ...extraEnv } : env;
  return new Promise((resolve) => {
    const child = spawn(command, args, { ...options, env: childEnv, windowsHide: true, stdio: ['ignore', fd, fd] });
    child.on('error', (error) => {
      fs.writeSync(fd, `${error.stack}\n`);
      resolve({ code: 1, signal: null });
    });
    child.on('close', (code, signal) => resolve({ code, signal }));
  });
}
const passed = (exit) => exit.code === 0;
const ending = (exit) => (exit.signal ? `signal ${exit.signal}` : `exit code ${exit.code}`);

const DEAD_TAIL_LINES = 12;
function deadShardReport(unit, exit, output) {
  if (passed(exit) || output.includes(SUMMARY_TAG)) return '';
  const fullLog = output
    .split(/\r?\n/)
    .find((line) => line.startsWith(FULL_LOG_LABEL))
    ?.slice(FULL_LOG_LABEL.length);
  const tail =
    fullLog && fs.existsSync(fullLog)
      ? fs.readFileSync(fullLog, 'utf8').trimEnd().split(/\r?\n/).slice(-DEAD_TAIL_LINES)
      : [];
  return [
    `${SUMMARY_TAG} RUN FAILED: ${unit.id} runner ended by ${ending(exit)} before its failure summary (killed from outside or crashed)`,
    `${SUMMARY_TAG} last ${tail.length} line(s) of ${fullLog ?? 'its full test log (never named)'}:`,
    ...tail.map((line) => `    ${line}`),
    '',
  ].join('\n');
}

const TIMING_REPORTER = new URL('./lib/gate-timing-reporter.mjs', import.meta.url).href;
async function runShard(unit, fd) {
  const lane = lanesByName.get(unit.lane);
  const timings = path.join(logDir, `${unit.id}.timings.jsonl`);
  const args = [...lane.args, `--test-reporter=${TIMING_REPORTER}`, `--test-reporter-destination=${timings}`];
  let shardEnv = null;
  if (receiptDir) {
    unit.receipt = path.join(receiptDir, `${unit.id}.json`);
    shardEnv = {
      EASYHUB_RECEIPT: unit.receipt,
      EASYHUB_SLOT: 'root',
      EASYHUB_LEG: process.env.EASYHUB_LEG ?? `local/${lane.name}`,
      GITHUB_REPOSITORY: process.env.GITHUB_REPOSITORY ?? 'local/easyhub',
      GITHUB_WORKFLOW_REF: process.env.GITHUB_WORKFLOW_REF ?? 'local/gate-local',
      GITHUB_RUN_ID: process.env.GITHUB_RUN_ID ?? String(started),
      GITHUB_RUN_ATTEMPT: process.env.GITHUB_RUN_ATTEMPT ?? '1',
    };
  }
  fs.writeSync(fd, `\n$ (${lane.pkg}) node ${[...args, ...unit.files].join(' ')}\n`);
  const exit = await run(process.execPath, [...args, ...unit.files], { cwd: lane.dir }, fd, shardEnv);
  const reported = Object.fromEntries(
    (fs.existsSync(timings) ? fs.readFileSync(timings, 'utf8') : '')
      .split('\n')
      .filter(Boolean)
      .map((line) => {
        const { file, ms } = JSON.parse(line);
        return [file, ms];
      })
  );
  fs.rmSync(timings, { force: true });
  for (const [file, ms] of Object.entries(measuredFileTimes(unit.files, reported, Date.now() - unit.start))) {
    measured[lane.key(file)] = Math.round(ms);
  }
  return exit;
}

// The exit of the first command that failed, else of the last one.
async function runCommands(unit, fd) {
  let exit = { code: 0, signal: null };
  for (const cmd of unit.cmds) {
    fs.writeSync(fd, `\n$ ${cmd}\n`);
    exit = await run(cmd, [], { cwd: root, shell: true }, fd);
    if (!passed(exit)) break;
  }
  measured[unit.key] = Date.now() - unit.start;
  return exit;
}

let finished = 0;
async function runUnit(unit) {
  const part = path.join(logDir, `${unit.id}.part.log`);
  const fd = fs.openSync(part, 'w');
  unit.start = Date.now();
  let exit = { code: 1, signal: null };
  let dead = '';
  try {
    exit = await (unit.files ? runShard(unit, fd) : runCommands(unit, fd));
    if (unit.files) {
      dead = deadShardReport(unit, exit, fs.readFileSync(part, 'utf8'));
      if (dead) fs.writeSync(fd, `\n${dead}`);
    }
  } finally {
    fs.closeSync(fd);
    unit.end = Date.now();
    fs.appendFileSync(laneLog(unit.lane), fs.readFileSync(part));
    fs.rmSync(part);
  }
  const ok = passed(exit);
  console.log(
    `[gate:local] ${ok ? 'ok  ' : 'FAIL'} ${unit.id} ${((unit.end - unit.start) / 1000).toFixed(1)}s (${++finished}/${units.length})${ok ? '' : ` ${ending(exit)}`}`
  );
  if (dead) process.stdout.write(dead);
  return ok;
}

const skipFailures = new Map();
console.log(
  `[gate:local] ${units.length} units on ${budget} workers at below-normal priority; timings: ${historyPath}; logs: ${logDir}`
);
let notStarted = [];
try {
  notStarted = await runPool(units, budget, runUnit);
  if (receiptDir) {
    const hostOs = process.platform === 'darwin' ? 'macos' : process.platform;
    for (const lane of testLanes) {
      const laneUnits = units.filter((unit) => unit.lane === lane.name);
      if (!laneUnits.length || !laneUnits.every((unit) => unit.ok && unit.receipt)) continue;
      const allowArgs = lane.ciOses.includes(hostOs)
        ? []
        : [...new Set([hostOs, ...lane.ciOses])].flatMap((candidate) => ['--allow-platform', candidate]);
      const res = spawnSync(
        process.execPath,
        [checkSkipsScript, 'receipts', ...allowArgs, ...laneUnits.map((unit) => unit.receipt)],
        { cwd: root, encoding: 'utf8', windowsHide: true }
      );
      if (res.status !== 0) {
        const lines = `${res.stderr ?? ''}\n${res.stdout ?? ''}`
          .split(/\r?\n/)
          .map((line) => line.trim())
          .filter(Boolean);
        skipFailures.set(lane.name, lines.length > 0 ? lines : [`check-skips.mjs exited with status ${res.status}`]);
        fs.appendFileSync(laneLog(lane.name), `\n[gate:local] check-skips failed:\n${lines.join('\n')}\n`);
      }
    }
  }
} finally {
  removeTempDirSync(resourceDir);
  if (receiptDir) removeTempDirSync(receiptDir);
  // The next run plans from these; work this run did not reach keeps its old time.
  const keys = [...testLanes.flatMap((lane) => lane.files.map(lane.key)), ...commandUnits.map((unit) => unit.key)];
  const next = Object.fromEntries(
    keys
      .filter((key) => (measured[key] ?? history[key]) !== undefined)
      .map((key) => [key, measured[key] ?? history[key]])
  );
  const saveError = historyPath && saveTimingHistory(historyPath, next);
  if (saveError) console.warn(`[gate:local] warning: timings not saved (${saveError.message})`);
}

const COMMAND_TAIL_LINES = 20;
console.log('\n=== gate:local summary ===');
for (const name of laneNames) {
  const laneUnits = units.filter((unit) => unit.lane === name);
  const ran = laneUnits.filter((unit) => unit.end);
  const skipLines = skipFailures.get(name) ?? [];
  const status =
    ran.some((unit) => !unit.ok) || skipLines.length > 0 ? 'FAIL' : ran.length < laneUnits.length ? 'NOT RUN' : 'PASS';
  const span = ran.length ? Math.max(...ran.map((u) => u.end)) - Math.min(...ran.map((u) => u.start)) : 0;
  const work = ran.reduce((sum, unit) => sum + unit.end - unit.start, 0);
  console.log(
    `${status}  ${name}  ${(span / 1000).toFixed(1)}s (${(work / 1000).toFixed(1)}s worker time, ${ran.length}/${laneUnits.length} units)  ${laneLog(name)}`
  );
  if (status !== 'FAIL') continue;
  const rawLines = fs.readFileSync(laneLog(name), 'utf8').split(/\r?\n/);
  const summaryLines = rawLines.filter((l) => /\[failure-summary\] (?:RUN FAILED|HUNG|FAILED|FLAKY)/.test(l));
  const detailLines =
    summaryLines.length > 0
      ? [...summaryLines, ...skipLines]
      : skipLines.length > 0
        ? skipLines
        : rawLines.filter((l) => l.trim().length > 0).slice(-COMMAND_TAIL_LINES);
  for (const l of detailLines) console.log(`    ${l}`);
}
if (notStarted.length)
  console.log(
    `Stopped after a failed ${units.find((u) => u.stopOnFail && u.ok === false).lane} check: ${notStarted.length} unit(s) not run`
  );
if (process.platform === 'win32') {
  console.log(
    'Skip-check omitted on win32: scripts/ci/coverage/exceptions.json tracks full Node lanes on Linux/macOS only'
  );
}
console.log(
  withRust
    ? 'Not covered locally: runtime-macos, computer-backend, desktop-tests computer lane (Windows-only), relay, mobile, docs-site, graph, patch, spawn, window, secure-desktop, mobile-scripts, Rust core-tests/core-real'
    : 'Not covered locally: runtime-macos, computer-backend, desktop-tests computer lane (Windows-only), relay, mobile, docs-site, graph, patch, spawn, window, secure-desktop, mobile-scripts, Rust core-* (pass --with-rust or run npm run check:rustfmt && npm run lint:rust)'
);
console.log(`Total: ${((Date.now() - started) / 1000).toFixed(1)}s`);
process.exit(units.every((unit) => unit.ok) && skipFailures.size === 0 ? 0 : 1);
