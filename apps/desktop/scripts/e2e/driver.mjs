#!/usr/bin/env node
// Driver of the functional tests: one Node entry for every platform. The PowerShell launcher only finds the tools and
// calls this file; everything that can be wrong in a way worth testing lives here, so it runs on macOS too.
//
//   node scripts/e2e/driver.mjs --list                          the 27 rows
//   node scripts/e2e/driver.mjs --dry-run [options]             resolve and validate, print the commands, start nothing
//   node scripts/e2e/driver.mjs [--check B1 ...] [--shard 1/3]  run (all rows, some rows, or one shard of the groups)
//   options: --mode unpackaged|packaged  --build  --no-resume  --executable <exe>  --core <easyhubd>
//            --output-dir <dir>  --tool name=<path>
//
// Exit code 0 = every selected migrated row passed and no row failed; 1 otherwise (a dry run: 1 when anything it
// resolved is wrong). A run of zero passes is a failure.

import { spawn, execFile } from 'node:child_process';
import { existsSync, readFileSync, statSync } from 'node:fs';
import { mkdir, rm, writeFile, appendFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { delimiter, join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { promisify } from 'node:util';

import { CheckpointStore, hashFileList, runCheckpointed } from './checkpoint.mjs';
import {
  createRedactor,
  describeGroups,
  displayCommand,
  formatDoneMarker,
  formatFailedMarker,
  formatList,
  fuseCarrierPath,
  parseDriverArgs,
  planRun,
  resolveInvocation,
  runVerdict,
  summarizeReport,
} from './core.mjs';
import { desktopDir } from './profile.mjs';

const execFileAsync = promisify(execFile);
const require = createRequire(import.meta.url);

/** True when the file is there; a directory does not count. */
const isFile = (path) => {
  try {
    return statSync(path).isFile();
  } catch {
    return false;
  }
};

/** The attach fuse of an executable: true, false, or null when the wire cannot be read. */
export async function readInspectFuse(executable, platform = process.platform) {
  try {
    const { FuseV1Options, getCurrentFuseWire } = require('@electron/fuses');
    const { FuseState } = require('@electron/fuses/dist/constants');
    const wire = await getCurrentFuseWire(fuseCarrierPath(executable, platform));
    return wire[FuseV1Options.EnableNodeCliInspectArguments] === FuseState.ENABLE;
  } catch {
    return null;
  }
}

/** First executable named `name` on PATH (PATHEXT aware on Windows), or null. */
export function findOnPath(name, { env = process.env, platform = process.platform, exists = isFile } = {}) {
  const extensions = platform === 'win32' ? (env.PATHEXT || '.COM;.EXE;.BAT;.CMD').split(';').filter(Boolean) : [''];
  for (const directory of (env.PATH || env.Path || '').split(delimiter).filter(Boolean)) {
    for (const extension of extensions) {
      const candidate = join(directory, `${name}${extension}`);
      if (exists(candidate)) return candidate;
    }
  }
  return null;
}

function printPlan(plan, options, write) {
  write(`mode:    ${options.mode}`);
  write(`rows:    ${plan.rows.length} (${plan.rows.join(' ')})`);
  write(`groups:  ${describeGroups(plan.groups)}`);
  write(`core:    ${plan.core}`);
  if (options.shard) write(`shard:   ${options.shard.text}`);
  for (const step of plan.steps) {
    const envText = step.env
      ? `${Object.entries(step.env)
          .map(([key, value]) => `${key}=${value}`)
          .join(' ')} `
      : '';
    write(`step ${step.id}: (cd ${step.cwd}) ${envText}${displayCommand(step.file, step.args)}`);
  }
  for (const problem of plan.problems) write(`PROBLEM: ${problem}`);
}

/** What each checkpointed step reads. Tracked files only, so build output can never look like a changed input. */
const STEP_INPUTS = {
  'desktop-build': [
    'apps/desktop/src',
    'apps/desktop/package.json',
    'apps/desktop/package-lock.json',
    'apps/desktop/electron.vite.config.ts',
    'packages',
  ],
  'core-build': ['native/core'],
};

async function trackedDigest(repo, pathspecs) {
  const { stdout } = await execFileAsync('git', ['-C', repo, 'ls-files', '-z', '--', ...pathspecs], {
    maxBuffer: 64 * 1024 * 1024,
  });
  return hashFileList(repo, stdout.split('\0').filter(Boolean));
}

function pipeLogged(child, { redact, sink }) {
  return new Promise((resolveRun) => {
    const forward = (chunk) => {
      const text = redact(chunk.toString('utf8'));
      process.stdout.write(text);
      sink(text);
    };
    child.stdout.on('data', forward);
    child.stderr.on('data', forward);
    child.on('error', (error) => {
      sink(`${redact(error.message)}\n`);
      resolveRun({ ok: false, code: 1 });
    });
    child.on('close', (code) => resolveRun({ ok: code === 0, code: code ?? 1 }));
  });
}

function runLogged({ file, args, shell = false, cwd, env, redact, sink }) {
  const options = { cwd, env, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] };
  if (shell) {
    // Only the Windows .cmd/.bat fallback reaches here, and resolveInvocation has already rejected every argument
    // that is not whitelisted before it can return shell: true.
    // nosemgrep: javascript.lang.security.audit.spawn-shell-true.spawn-shell-true Windows .cmd/.bat requires cmd.exe, and resolveInvocation rejects shell metacharacters first
    return pipeLogged(spawn(file, args, { ...options, shell: true }), { redact, sink });
  }
  return pipeLogged(spawn(file, args, { ...options, shell: false }), { redact, sink });
}

export async function main(argv, env = process.env) {
  const options = parseDriverArgs(argv, env);
  const write = (line) => process.stdout.write(`${line}\n`);
  if (options.list) {
    write(formatList());
    return 0;
  }

  const plan = await planRun(options, { desktopDir, exists: existsSync, readFuse: readInspectFuse });
  if (options.dryRun) {
    printPlan(plan, options, write);
    write(plan.ok ? 'dry run: ok' : `dry run: ${plan.problems.length} problem(s)`);
    return plan.ok ? 0 : 1;
  }
  if (!plan.ok) {
    printPlan(plan, options, write);
    return 1;
  }

  const outputDir = options.outputDir || join(desktopDir, 'test-results', 'e2e');
  const logFile = join(outputDir, 'driver.log');
  const reportFile = join(outputDir, 'report.json');
  await rm(outputDir, { recursive: true, force: true });
  await mkdir(outputDir, { recursive: true });
  // Every credential-looking variable of the environment is hidden in the log, whatever the provider.
  const redact = createRedactor(() =>
    Object.entries(env)
      .filter(([name]) => /(KEY|TOKEN|SECRET|PASSWORD)$/i.test(name))
      .map(([, value]) => value)
  );
  const sink = (text) => appendFile(logFile, text).catch(() => {});
  const store = new CheckpointStore(join(outputDir, '..', 'e2e-cache'));
  const completed = () => new Date().toISOString();
  const fail = async (step, reason) => {
    await writeFile(
      join(outputDir, 'e2e-failed.txt'),
      formatFailedMarker({ reason, step, outputDir, completed: completed() })
    );
    write(`failed at ${step}: ${reason}`);
    return 1;
  };

  const tool = (name) => options.tools[name] || findOnPath(name, { env });
  for (const step of plan.steps) {
    write(`[step] ${step.id}`);
    const childEnv = { ...env, ...step.env, PLAYWRIGHT_JSON_OUTPUT_NAME: reportFile };
    delete childEnv.ELECTRON_RUN_AS_NODE;
    let file = step.file;
    let args = step.args;
    let shell = false;
    if (step.id !== 'playwright') {
      const exe = tool(step.file);
      if (!exe) return fail(step.id, `${step.file} was not found on PATH (pass --tool ${step.file}=<path>)`);
      ({ file, args, shell } = resolveInvocation(exe, step.args, { nodeExe: process.execPath, exists: existsSync }));
    }
    const execute = () => runLogged({ file, args, shell, cwd: step.cwd, env: childEnv, redact, sink });
    if (!step.checkpointed) {
      const result = await execute();
      if (step.id !== 'playwright' && !result.ok) return fail(step.id, `exit ${result.code}`);
      continue;
    }
    const output = step.id === 'core-build' ? plan.core : join(desktopDir, 'out', 'main', 'index.js');
    const outcome = await runCheckpointed({
      store,
      stepId: step.id,
      descriptor: {
        platform: process.platform,
        arch: process.arch,
        command: displayCommand(step.file, step.args),
        tree: await trackedDigest(plan.repo, STEP_INPUTS[step.id]),
      },
      outputs: [{ kind: 'file', path: output }],
      resume: options.resume,
      log: write,
      execute,
    });
    if (!outcome.skipped && !outcome.result.ok) return fail(step.id, `exit ${outcome.result.code}`);
  }

  if (!existsSync(reportFile)) return fail('playwright', 'the test run wrote no JSON report');
  const summary = summarizeReport(JSON.parse(readFileSync(reportFile, 'utf8')));
  for (const [id, status] of Object.entries(summary.rows)) write(`${id.padEnd(5)} ${status}`);
  const verdict = runVerdict(summary, plan.rows);
  write(
    `pass=${summary.counts.pass} fail=${summary.counts.fail} skipped=${summary.counts.skipped} total=${summary.counts.total}`
  );
  if (!verdict.ok) return fail('verdict', verdict.reasons.join('; '));
  await writeFile(
    join(outputDir, 'e2e-done.txt'),
    formatDoneMarker({ counts: summary.counts, outputDir, completed: completed() })
  );
  return 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main(process.argv.slice(2)).then(
    (code) => {
      process.exitCode = code;
    },
    (error) => {
      process.stderr.write(`${error.message}\n`);
      process.exitCode = 1;
    }
  );
}
