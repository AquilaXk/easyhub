// Pure helpers of the functional-test driver: argument parsing, the run plan, how a tool is started, redaction, the
// done/failed markers and the reading of a Playwright JSON report. Nothing here touches the machine unless the caller
// injects it (`exists`, `readFuse`), so the whole file runs and is tested on macOS, Linux and Windows alike.
//
// Clean-room implementation of the driver contract in docs/e2e.md; Node built-ins only.

import { basename, dirname, join, posix, resolve, win32 } from 'node:path';
import { parseArgs } from 'node:util';

import { GROUPS, MATRIX, rowById } from './matrix.mjs';

export const MODES = /** @type {const} */ (['unpackaged', 'packaged']);

const ROW_TITLE_PREFIX = /^\[([A-Z0-9]+)\]/;

// ---------------------------------------------------------------------------
// Arguments
// ---------------------------------------------------------------------------

export function parseDriverArgs(argv, env = process.env) {
  const { values, positionals } = parseArgs({
    args: argv,
    allowPositionals: true,
    options: {
      list: { type: 'boolean', default: false },
      'dry-run': { type: 'boolean', default: false },
      check: { type: 'string', multiple: true, default: [] },
      mode: { type: 'string', default: env.E2E_MODE || 'unpackaged' },
      shard: { type: 'string', default: '' },
      build: { type: 'boolean', default: false },
      'no-resume': { type: 'boolean', default: false },
      executable: { type: 'string', default: env.E2E_EXECUTABLE || '' },
      core: { type: 'string', default: env.E2E_CORE_BIN || '' },
      'output-dir': { type: 'string', default: '' },
      tool: { type: 'string', multiple: true, default: [] },
    },
  });
  if (positionals.length > 0) throw new Error(`unexpected argument: ${positionals.join(' ')}`);
  if (!MODES.includes(values.mode)) throw new Error(`--mode must be one of ${MODES.join(', ')}, got: ${values.mode}`);
  const shard = values.shard ? parseShard(values.shard) : null;
  const checks = values.check.map((id) => rowById(id).id);
  if (shard && checks.length > 0) throw new Error('--shard and --check cannot be combined');
  const tools = {};
  for (const entry of values.tool) {
    const eq = entry.indexOf('=');
    if (eq <= 0) throw new Error(`--tool expects name=path, got: ${entry}`);
    tools[entry.slice(0, eq)] = entry.slice(eq + 1);
  }
  return {
    list: values.list,
    dryRun: values['dry-run'],
    checks,
    mode: values.mode,
    shard,
    build: values.build,
    resume: !values['no-resume'] && env.E2E_NO_RESUME !== '1',
    executable: values.executable,
    core: values.core,
    outputDir: values['output-dir'],
    tools,
  };
}

export function parseShard(text) {
  const match = /^(\d+)\/(\d+)$/.exec(text);
  if (!match) throw new Error(`--shard expects INDEX/TOTAL, got: ${text}`);
  const index = Number.parseInt(match[1], 10);
  const total = Number.parseInt(match[2], 10);
  if (index < 1 || total < 1 || index > total)
    throw new Error(`--shard index must be within 1..${total}, got: ${text}`);
  return { index, total, text };
}

// ---------------------------------------------------------------------------
// Listing
// ---------------------------------------------------------------------------

/** One line per row: id, group, state, tags, title. The order of the matrix. */
export function formatList(matrix = MATRIX) {
  return matrix
    .map((row) => [row.id, row.group, row.state, row.tags.join(',') || '-', row.title].join('\t'))
    .join('\n');
}

// ---------------------------------------------------------------------------
// Starting tools
// ---------------------------------------------------------------------------

const CMD_SAFE_ARG = /^[A-Za-z0-9_\-.:/\\=@+,]+$/;

/** How to start `exe`. A `.exe` is spawned directly. Node refuses to spawn a `.cmd`/`.bat` without a shell, so npm.cmd
 *  becomes `node npm-cli.js` when that file sits beside it, and any other shim goes through cmd.exe behind an argument
 *  whitelist that fails closed. */
export function resolveInvocation(exe, args, { nodeExe, exists } = {}) {
  const lower = exe.toLowerCase();
  if (!lower.endsWith('.cmd') && !lower.endsWith('.bat')) return { file: exe, args, shell: false, via: 'direct' };
  const api = exe.includes('\\') ? win32 : posix;
  const npmCli = api.join(api.dirname(exe), 'node_modules', 'npm', 'bin', 'npm-cli.js');
  if (/(^|[\\/])npm\.cmd$/i.test(exe) && nodeExe && exists?.(npmCli)) {
    return { file: nodeExe, args: [npmCli, ...args], shell: false, via: 'npm-cli.js' };
  }
  const unsafe = args.filter((arg) => !CMD_SAFE_ARG.test(arg));
  if (unsafe.length > 0) {
    throw new Error(`refusing to pass shell metacharacters to ${basename(exe)} through cmd.exe: ${unsafe.join(' | ')}`);
  }
  return { file: `"${exe}"`, args, shell: true, via: 'cmd-shell' };
}

/** The command line shown to the user, never executed from this text. */
export function displayCommand(file, args) {
  return [file, ...args].map((part) => (/[\s"]/.test(part) ? JSON.stringify(part) : part)).join(' ');
}

// ---------------------------------------------------------------------------
// Playwright command
// ---------------------------------------------------------------------------

/** Arguments after `playwright test`. A check selects its row by the `[ID]` the title starts with. */
export function playwrightTestArgs({ checks = [], shard = null, extra = [] } = {}) {
  const args = ['test'];
  if (checks.length > 0) args.push('--grep', checks.map((id) => `\\[${id}\\]`).join('|'));
  if (shard) args.push('--shard', shard.text);
  args.push('--reporter=list,json', ...extra);
  return args;
}

// ---------------------------------------------------------------------------
// The run plan
// ---------------------------------------------------------------------------

/** The Electron fuse that lets a test runner attach to the main process. A packaged build that ships it off hangs the
 *  launch until the timeout, so the plan refuses it up front. `readFuse` resolves true, false or null (not readable). */
export function inspectFuseProblem(inspectEnabled, executable) {
  if (inspectEnabled === true) return null;
  if (inspectEnabled === false) {
    return `${executable} ships with enableNodeCliInspectArguments off, so Playwright cannot attach to its main process. Build the test flavour: electron-builder -c.electronFuses.enableNodeCliInspectArguments=true`;
  }
  return `${executable}: the Electron fuse wire could not be read, so the attach fuse is unverified`;
}

/**
 * Resolve everything a run needs and list what is wrong with it, without starting anything.
 * `desktopDir` is apps/desktop. `exists(path)` and `readFuse(executable)` are injected.
 */
export async function planRun(
  options,
  {
    desktopDir,
    platform = process.platform,
    exists,
    readFuse,
    nodeExe = process.execPath,
    cargoTargetDir = process.env.CARGO_TARGET_DIR,
  }
) {
  const problems = [];
  const steps = [];
  const repo = resolve(desktopDir, '..', '..');
  const exeName = platform === 'win32' ? 'easyhubd.exe' : 'easyhubd';
  const core = options.core || join(repo, 'native', 'core', 'target', 'debug', exeName);
  const entry = join(desktopDir, 'out', 'main', 'index.js');
  const rendererEntry = join(desktopDir, 'out', 'renderer', 'index.html');
  const nativeLibrary =
    platform === 'win32'
      ? 'easyhub_main_native.dll'
      : platform === 'darwin'
        ? 'libeasyhub_main_native.dylib'
        : 'libeasyhub_main_native.so';
  const nativeModule = join(
    cargoTargetDir ?? join(repo, 'native', 'easyhub-main-native', 'target'),
    'release',
    nativeLibrary
  );

  if (options.build) {
    steps.push({ id: 'desktop-build', cwd: desktopDir, file: 'npm', args: ['run', 'build:fast'], checkpointed: true });
    if (options.mode === 'unpackaged') {
      steps.push({
        id: 'native-build',
        cwd: desktopDir,
        file: 'node',
        args: [join(desktopDir, 'scripts', 'build-test-native.mjs')],
        checkpointed: false,
      });
    }
    if (!options.core) {
      steps.push({
        id: 'core-build',
        cwd: repo,
        file: 'cargo',
        args: [
          'build',
          '--locked',
          '--manifest-path',
          'native/core/Cargo.toml',
          '-p',
          'easyhub-cli',
          '--bin',
          'easyhubd',
          '--features',
          'dev-controls',
        ],
        checkpointed: true,
      });
    }
  }

  if (options.mode === 'unpackaged') {
    if (!options.build && !exists(entry))
      problems.push(`built app missing: ${entry} (run with --build or: npm run build:fast)`);
    if (!options.build && !exists(rendererEntry)) problems.push(`built renderer missing: ${rendererEntry}`);
    if (!options.build && !exists(nativeModule))
      problems.push(
        `native module missing: ${nativeModule} (build it with --build, or: node apps/desktop/scripts/build-test-native.mjs)`
      );
  } else {
    if (!options.executable)
      problems.push('packaged mode needs --executable (or E2E_EXECUTABLE) naming the packaged EasyHub executable');
    else if (!exists(options.executable)) problems.push(`packaged executable missing: ${options.executable}`);
    else {
      const verdict = inspectFuseProblem(await readFuse(options.executable), options.executable);
      if (verdict) problems.push(verdict);
    }
  }
  if (!options.build && !exists(core))
    problems.push(`core binary missing: ${core} (build it with --build, or name one with --core / E2E_CORE_BIN)`);

  const rows = options.checks.length > 0 ? options.checks.map((id) => rowById(id)) : [...MATRIX];
  const groups = [...new Set(rows.map((row) => row.group))];
  const env = {
    E2E_MODE: options.mode,
    ...(options.mode === 'packaged' ? { E2E_EXECUTABLE: options.executable } : {}),
    E2E_CORE_BIN: core,
  };
  const playwrightArgs = playwrightTestArgs({ checks: options.checks, shard: options.shard });
  steps.push({
    id: 'playwright',
    cwd: desktopDir,
    file: nodeExe,
    args: [join('node_modules', '@playwright', 'test', 'cli.js'), ...playwrightArgs],
    env,
  });
  return { ok: problems.length === 0, problems, steps, env, rows: rows.map((row) => row.id), groups, repo, core };
}

export function describeGroups(groups) {
  return groups.map((group) => `${group} (${GROUPS[group].spec})`).join(', ');
}

// ---------------------------------------------------------------------------
// Redaction and markers
// ---------------------------------------------------------------------------

/** `getSecrets()` is read on every call so a value learned late is still hidden. */
export function createRedactor(getSecrets) {
  return (text) => {
    let value = String(text ?? '');
    for (const secret of getSecrets()) if (secret) value = value.split(secret).join('[REDACTED]');
    return value.replace(/gh[pousr]_[A-Za-z0-9]{10,}/g, '[REDACTED]');
  };
}

const markerText = (pairs) => `${pairs.map(([key, value]) => `${key}=${value}`).join('\r\n')}\r\n`;

export function formatDoneMarker({ counts, outputDir, completed }) {
  return markerText([
    ['status', 'completed'],
    ['pass', counts.pass],
    ['fail', counts.fail],
    ['skipped', counts.skipped],
    ['total', counts.total],
    ['output', outputDir],
    ['completed', completed],
  ]);
}

export function formatFailedMarker({ reason, step, outputDir, completed }) {
  return markerText([
    ['status', 'failed'],
    ['reason', String(reason).replace(/[\r\n]+/g, ' ')],
    ['step', step],
    ['output', outputDir],
    ['completed', completed],
  ]);
}

export function parseMarker(text) {
  const out = {};
  for (const line of String(text).split(/\r?\n/)) {
    const eq = line.indexOf('=');
    if (eq > 0) out[line.slice(0, eq)] = line.slice(eq + 1);
  }
  return out;
}

// ---------------------------------------------------------------------------
// Reading the Playwright JSON report
// ---------------------------------------------------------------------------

function collectSpecs(suite, found) {
  for (const spec of suite.specs ?? []) found.push(spec);
  for (const child of suite.suites ?? []) collectSpecs(child, found);
}

/** `pass`, `fail` or `skipped` for one Playwright test record. A test the runner skipped or marked fixme is `skipped`;
 *  a flaky test is a failure, since retries are off for this suite. */
export function testStatus(test) {
  const lastResult = test.results?.at(-1)?.status;
  if (test.status === 'skipped' || lastResult === 'skipped') return 'skipped';
  if (test.status === 'expected') return 'pass';
  return 'fail';
}

export function summarizeReport(report) {
  const specs = [];
  for (const suite of report.suites ?? []) collectSpecs(suite, specs);
  const rows = {};
  const counts = { pass: 0, fail: 0, skipped: 0, total: 0 };
  for (const spec of specs) {
    const id = ROW_TITLE_PREFIX.exec(spec.title)?.[1];
    if (!id) continue;
    const statuses = (spec.tests ?? []).map(testStatus);
    const status = statuses.includes('fail')
      ? 'fail'
      : statuses.every((value) => value === 'pass') && statuses.length > 0
        ? 'pass'
        : 'skipped';
    rows[id] = status;
    counts[status] += 1;
    counts.total += 1;
  }
  return { counts, rows };
}

/** The exit verdict. Zero passes is a failure, a selected migrated row that did not pass is a failure, and so is any
 *  row the report never mentions. */
export function runVerdict(summary, selectedIds) {
  const reasons = [];
  if (summary.counts.fail > 0)
    reasons.push(
      `${summary.counts.fail} row(s) failed: ${Object.entries(summary.rows)
        .filter(([, s]) => s === 'fail')
        .map(([id]) => id)
        .join(', ')}`
    );
  if (summary.counts.pass === 0) reasons.push('no row passed');
  for (const id of selectedIds) {
    if (!(id in summary.rows)) reasons.push(`row ${id} is not in the report`);
    else if (summary.rows[id] === 'skipped' && rowById(id).state === 'migrated')
      reasons.push(`migrated row ${id} was skipped`);
  }
  return { ok: reasons.length === 0, reasons };
}

export function fuseCarrierPath(executable, platform = process.platform) {
  if (platform !== 'darwin') return executable;
  const macOsDir = dirname(executable);
  if (basename(macOsDir) !== 'MacOS') return executable;
  return resolve(macOsDir, '..', 'Frameworks', 'Electron Framework.framework', 'Versions', 'A', 'Electron Framework');
}
