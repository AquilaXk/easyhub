import assert from 'node:assert/strict';
import { join } from 'node:path';
import test from 'node:test';

import {
  createRedactor,
  displayCommand,
  formatDoneMarker,
  formatFailedMarker,
  formatList,
  fuseCarrierPath,
  inspectFuseProblem,
  parseDriverArgs,
  parseMarker,
  parseShard,
  planRun,
  playwrightTestArgs,
  resolveInvocation,
  runVerdict,
  summarizeReport,
  testStatus,
} from './core.mjs';
import { MATRIX } from './matrix.mjs';

const noEnv = {};

// ---------------------------------------------------------------------------
// Arguments
// ---------------------------------------------------------------------------

test('parseDriverArgs defaults to an unpackaged run of every row with resume on', () => {
  const options = parseDriverArgs([], noEnv);
  assert.equal(options.mode, 'unpackaged');
  assert.deepEqual(options.checks, []);
  assert.equal(options.shard, null);
  assert.equal(options.resume, true);
  assert.equal(options.list, false);
  assert.equal(options.dryRun, false);
});

test('parseDriverArgs reads the E2E_* variables and lets a flag win', () => {
  const env = {
    E2E_MODE: 'packaged',
    E2E_EXECUTABLE: '/apps/EasyHub',
    E2E_CORE_BIN: '/bin/easyhubd',
    E2E_NO_RESUME: '1',
  };
  const fromEnv = parseDriverArgs([], env);
  assert.deepEqual(
    [fromEnv.mode, fromEnv.executable, fromEnv.core, fromEnv.resume],
    ['packaged', '/apps/EasyHub', '/bin/easyhubd', false]
  );
  assert.equal(parseDriverArgs(['--mode', 'unpackaged'], env).mode, 'unpackaged');
});

test('parseDriverArgs normalises --check ids and rejects unknown ones', () => {
  assert.deepEqual(parseDriverArgs(['--check', 'e1', '--check', 'B1'], noEnv).checks, ['E1', 'B1']);
  assert.throws(() => parseDriverArgs(['--check', 'nope'], noEnv), /unknown row id: nope/);
});

test('parseDriverArgs rejects a bad mode, a stray argument, a bad --tool and --shard with --check', () => {
  assert.throws(() => parseDriverArgs(['--mode', 'cloud'], noEnv), /--mode must be one of unpackaged, packaged/);
  assert.throws(() => parseDriverArgs(['B1'], noEnv), /unexpected argument: B1/);
  assert.throws(() => parseDriverArgs(['--tool', 'npm'], noEnv), /--tool expects name=path/);
  assert.throws(() => parseDriverArgs(['--shard', '1/2', '--check', 'B1'], noEnv), /cannot be combined/);
  assert.deepEqual(parseDriverArgs(['--tool', 'npm=C:\\node\\npm.cmd'], noEnv).tools, { npm: 'C:\\node\\npm.cmd' });
});

test('parseShard accepts INDEX/TOTAL within range and nothing else', () => {
  assert.deepEqual(parseShard('2/3'), { index: 2, total: 3, text: '2/3' });
  for (const bad of ['0/3', '4/3', '1/0', 'x', '1-3', '1/']) assert.throws(() => parseShard(bad), /--shard/, bad);
});

// ---------------------------------------------------------------------------
// Listing and commands
// ---------------------------------------------------------------------------

test('formatList prints one tab-separated line per matrix row, in matrix order', () => {
  const lines = formatList().split('\n');
  assert.equal(lines.length, 27);
  assert.deepEqual(
    lines.map((line) => line.split('\t')[0]),
    MATRIX.map((row) => row.id)
  );
  assert.deepEqual(lines[0].split('\t'), ['B1', 'shell', 'migrated', '-', 'App launches into an isolated profile']);
});

test('resolveInvocation spawns an .exe directly and turns npm.cmd into node npm-cli.js when that file exists', () => {
  assert.deepEqual(resolveInvocation('C:\\tools\\cargo.exe', ['build'], {}), {
    file: 'C:\\tools\\cargo.exe',
    args: ['build'],
    shell: false,
    via: 'direct',
  });
  const npmCli = 'C:\\node\\node_modules\\npm\\bin\\npm-cli.js';
  const viaNode = resolveInvocation('C:\\node\\npm.cmd', ['run', 'build:fast'], {
    nodeExe: 'C:\\node\\node.exe',
    exists: (path) => path === npmCli,
  });
  assert.deepEqual(
    [viaNode.file, viaNode.args, viaNode.shell, viaNode.via],
    ['C:\\node\\node.exe', [npmCli, 'run', 'build:fast'], false, 'npm-cli.js']
  );
});

test('resolveInvocation sends other shims through cmd.exe only with whitelisted arguments', () => {
  const shim = resolveInvocation('C:\\tools\\tool.cmd', ['--flag=1', 'C:\\path\\file.txt'], { exists: () => false });
  assert.equal(shim.shell, true);
  assert.equal(shim.via, 'cmd-shell');
  assert.throws(
    () => resolveInvocation('C:\\tools\\tool.cmd', ['a&calc'], { exists: () => false }),
    /refusing to pass shell metacharacters/
  );
  assert.throws(() => resolveInvocation('C:\\tools\\tool.bat', ['$(x)'], { exists: () => false }), /refusing/);
});

test('displayCommand quotes only parts with spaces or quotes', () => {
  assert.equal(displayCommand('node', ['a b', 'c', 'd"e']), 'node "a b" c "d\\"e"');
});

test('playwrightTestArgs selects checks by their [ID] title prefix and keeps the shard', () => {
  assert.deepEqual(playwrightTestArgs(), ['test', '--reporter=list,json']);
  assert.deepEqual(playwrightTestArgs({ checks: ['B1', 'E1'], shard: parseShard('1/2') }), [
    'test',
    '--grep',
    '\\[B1\\]|\\[E1\\]',
    '--shard',
    '1/2',
    '--reporter=list,json',
  ]);
});

// ---------------------------------------------------------------------------
// The run plan
// ---------------------------------------------------------------------------

const desktopDir = join('/repo', 'apps', 'desktop');
const planEnv = { desktopDir, platform: 'linux', nodeExe: '/usr/bin/node', cargoTargetDir: undefined };

function optionsOf(argv, env = noEnv) {
  return parseDriverArgs(argv, env);
}

test('planRun of an unpackaged run with the built app and a core is ok and ends in one playwright step', async () => {
  const plan = await planRun(optionsOf(['--core', '/cores/easyhubd']), {
    ...planEnv,
    exists: () => true,
    readFuse: async () => null,
  });
  assert.equal(plan.ok, true, plan.problems.join('; '));
  assert.deepEqual(
    plan.steps.map((step) => step.id),
    ['playwright']
  );
  assert.equal(plan.rows.length, 27);
  assert.deepEqual(plan.env, { E2E_MODE: 'unpackaged', E2E_CORE_BIN: '/cores/easyhubd' });
});

test('planRun reports a missing built app, renderer, native module and core instead of starting anything', async () => {
  const plan = await planRun(optionsOf([]), { ...planEnv, exists: () => false, readFuse: async () => null });
  assert.equal(plan.ok, false);
  assert.equal(plan.problems.length, 4);
  assert.match(plan.problems.join('\n'), /built app missing/);
  assert.match(plan.problems.join('\n'), /built renderer missing/);
  assert.match(plan.problems.join('\n'), /native module missing/);
  assert.match(plan.problems.join('\n'), /core binary missing/);
});

test('planRun reports only the missing native module when everything else is built', async () => {
  const nativeModule = join('/repo', 'native', 'easyhub-main-native', 'target', 'release', 'libeasyhub_main_native.so');
  const plan = await planRun(optionsOf(['--core', '/cores/easyhubd']), {
    ...planEnv,
    exists: (path) => path !== nativeModule,
    readFuse: async () => null,
  });
  assert.equal(plan.ok, false);
  assert.equal(plan.problems.length, 1);
  assert.match(plan.problems[0], /native module missing: .*libeasyhub_main_native\.so/);
  assert.match(plan.problems[0], /build-test-native\.mjs/);
});

test('planRun with --build adds the desktop, native and core build steps, and skips the core build when a core is named', async () => {
  const exists = () => false;
  const built = await planRun(optionsOf(['--build']), { ...planEnv, exists, readFuse: async () => null });
  assert.equal(built.ok, true);
  assert.deepEqual(
    built.steps.map((step) => step.id),
    ['desktop-build', 'native-build', 'core-build', 'playwright']
  );
  const nativeStep = built.steps.find((step) => step.id === 'native-build');
  assert.equal(nativeStep.file, 'node');
  assert.deepEqual(nativeStep.args, [join(desktopDir, 'scripts', 'build-test-native.mjs')]);
  const named = await planRun(optionsOf(['--build', '--core', '/cores/easyhubd']), {
    ...planEnv,
    exists,
    readFuse: async () => null,
  });
  assert.deepEqual(
    named.steps.map((step) => step.id),
    ['desktop-build', 'native-build', 'playwright']
  );
});

test('planRun of a packaged run needs an existing executable that ships the attach fuse', async () => {
  const none = await planRun(optionsOf(['--mode', 'packaged', '--core', '/c']), {
    ...planEnv,
    exists: () => true,
    readFuse: async () => true,
  });
  assert.match(none.problems.join('\n'), /packaged mode needs --executable/);

  const missing = await planRun(optionsOf(['--mode', 'packaged', '--executable', '/x/EasyHub', '--core', '/c']), {
    ...planEnv,
    exists: (path) => path === '/c',
    readFuse: async () => true,
  });
  assert.match(missing.problems.join('\n'), /packaged executable missing: \/x\/EasyHub/);

  const fuseOff = await planRun(optionsOf(['--mode', 'packaged', '--executable', '/x/EasyHub', '--core', '/c']), {
    ...planEnv,
    exists: () => true,
    readFuse: async () => false,
  });
  assert.equal(fuseOff.ok, false);
  assert.match(fuseOff.problems.join('\n'), /enableNodeCliInspectArguments off/);

  const good = await planRun(optionsOf(['--mode', 'packaged', '--executable', '/x/EasyHub', '--core', '/c']), {
    ...planEnv,
    exists: () => true,
    readFuse: async () => true,
  });
  assert.equal(good.ok, true, good.problems.join('; '));
  assert.deepEqual(good.env, { E2E_MODE: 'packaged', E2E_EXECUTABLE: '/x/EasyHub', E2E_CORE_BIN: '/c' });
});

test('planRun of --check selects only those rows and their groups', async () => {
  const plan = await planRun(optionsOf(['--check', 'B1', '--check', 'E1', '--core', '/c']), {
    ...planEnv,
    exists: () => true,
    readFuse: async () => null,
  });
  assert.deepEqual(plan.rows, ['B1', 'E1']);
  assert.deepEqual(plan.groups, ['shell', 'workspace']);
});

test('planRun names the Windows core binary easyhubd.exe', async () => {
  const plan = await planRun(optionsOf([]), {
    ...planEnv,
    platform: 'win32',
    exists: () => true,
    readFuse: async () => null,
  });
  assert.ok(plan.core.endsWith('easyhubd.exe'), plan.core);
});

test('inspectFuseProblem accepts only a readable, enabled fuse', () => {
  assert.equal(inspectFuseProblem(true, 'x'), null);
  assert.match(inspectFuseProblem(false, 'x'), /Playwright cannot attach/);
  assert.match(inspectFuseProblem(null, 'x'), /unverified/);
});

test('fuseCarrierPath points a macOS app at its framework binary and leaves other paths alone', () => {
  const app = '/Applications/EasyHub.app/Contents/MacOS/EasyHub';
  assert.equal(
    fuseCarrierPath(app, 'darwin'),
    '/Applications/EasyHub.app/Contents/Frameworks/Electron Framework.framework/Versions/A/Electron Framework'
  );
  assert.equal(fuseCarrierPath(app, 'linux'), app);
  assert.equal(fuseCarrierPath('/tmp/EasyHub', 'darwin'), '/tmp/EasyHub');
});

// ---------------------------------------------------------------------------
// Redaction and markers
// ---------------------------------------------------------------------------

test('the redactor hides the given secrets and GitHub-style tokens, and reads the secrets on every call', () => {
  let secret = '';
  const redact = createRedactor(() => [secret, undefined]);
  assert.equal(redact('key=dummy-value'), 'key=dummy-value');
  secret = 'dummy-value';
  assert.equal(redact('key=dummy-value;dummy-value'), 'key=[REDACTED];[REDACTED]');
  assert.equal(redact('token ghp_abcdefghij1234567890 end'), 'token [REDACTED] end');
});

test('done and failed markers round-trip through parseMarker', () => {
  const done = parseMarker(
    formatDoneMarker({ counts: { pass: 3, fail: 0, skipped: 24, total: 27 }, outputDir: 'out', completed: 't' })
  );
  assert.deepEqual(done, {
    status: 'completed',
    pass: '3',
    fail: '0',
    skipped: '24',
    total: '27',
    output: 'out',
    completed: 't',
  });
  const failed = parseMarker(
    formatFailedMarker({ reason: 'a\nb', step: 'playwright', outputDir: 'out', completed: 't' })
  );
  assert.deepEqual([failed.status, failed.reason, failed.step], ['failed', 'a b', 'playwright']);
});

// ---------------------------------------------------------------------------
// The report and the verdict
// ---------------------------------------------------------------------------

/** A Playwright JSON report with one spec per `[id, outcome]`: pass, fail, skipped or flaky. */
function reportOf(entries) {
  const make = (outcome) => {
    if (outcome === 'pass') return { status: 'expected', results: [{ status: 'passed' }] };
    if (outcome === 'skipped') return { status: 'skipped', results: [{ status: 'skipped' }] };
    if (outcome === 'flaky') return { status: 'flaky', results: [{ status: 'failed' }, { status: 'passed' }] };
    return { status: 'unexpected', results: [{ status: 'failed' }] };
  };
  return {
    suites: [
      {
        specs: [],
        suites: [{ specs: entries.map(([id, outcome]) => ({ title: `[${id}] row`, tests: [make(outcome)] })) }],
      },
    ],
  };
}

test('testStatus maps Playwright records to pass, fail or skipped, and a flaky test is a failure', () => {
  assert.equal(testStatus({ status: 'expected', results: [{ status: 'passed' }] }), 'pass');
  assert.equal(testStatus({ status: 'skipped', results: [] }), 'skipped');
  assert.equal(testStatus({ status: 'unexpected', results: [{ status: 'failed' }] }), 'fail');
  assert.equal(testStatus({ status: 'flaky', results: [{ status: 'failed' }, { status: 'passed' }] }), 'fail');
});

test('summarizeReport counts rows by their [ID] title and ignores specs without one', () => {
  const report = reportOf([
    ['B1', 'pass'],
    ['W1', 'pass'],
    ['IMG1', 'skipped'],
    ['CT1', 'fail'],
  ]);
  report.suites[0].specs.push({
    title: 'no row id here',
    tests: [{ status: 'expected', results: [{ status: 'passed' }] }],
  });
  assert.deepEqual(summarizeReport(report), {
    counts: { pass: 2, fail: 1, skipped: 1, total: 4 },
    rows: { B1: 'pass', W1: 'pass', IMG1: 'skipped', CT1: 'fail' },
  });
});

test('runVerdict passes a run whose selected migrated rows passed', () => {
  const summary = summarizeReport(
    reportOf([
      ['B1', 'pass'],
      ['W1', 'pass'],
      ['E1', 'pass'],
    ])
  );
  assert.deepEqual(runVerdict(summary, ['B1', 'W1', 'E1']), { ok: true, reasons: [] });
});

test('runVerdict fails on zero passes, on a failed row, on a skipped migrated row and on a row missing from the report', () => {
  assert.match(runVerdict(summarizeReport(reportOf([['B1', 'skipped']])), ['B1']).reasons.join('; '), /no row passed/);
  assert.match(
    runVerdict(summarizeReport(reportOf([['W1', 'skipped']])), ['W1']).reasons.join('; '),
    /migrated row W1 was skipped/
  );
  assert.match(
    runVerdict(
      summarizeReport(
        reportOf([
          ['B1', 'pass'],
          ['W1', 'fail'],
        ])
      ),
      ['B1', 'W1']
    ).reasons.join('; '),
    /1 row\(s\) failed: W1/
  );
  assert.match(
    runVerdict(
      summarizeReport(
        reportOf([
          ['B1', 'pass'],
          ['E1', 'skipped'],
        ])
      ),
      ['B1', 'E1']
    ).reasons.join('; '),
    /migrated row E1 was skipped/
  );
  assert.match(
    runVerdict(summarizeReport(reportOf([['B1', 'pass']])), ['B1', 'W1']).reasons.join('; '),
    /row W1 is not in the report/
  );
});
