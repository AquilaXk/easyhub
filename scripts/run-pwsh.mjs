#!/usr/bin/env node
// Wrapper for PowerShell 7 (`pwsh`) repository scripts such as
// `scripts/deploy-remote.ps1`. Fails closed with a clear diagnostic when a
// script is Windows-only on a non-Windows host or when `pwsh` is not installed.
import { spawnSync } from 'node:child_process';
import { statSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const REPO_ROOT = dirname(dirname(fileURLToPath(import.meta.url)));

function isRegularFile(filePath) {
  return statSync(filePath, { throwIfNoEntry: false })?.isFile() === true;
}

export function parsePwshArgv(argv) {
  const args = Array.isArray(argv) ? [...argv] : [];
  let windowsOnly = false;
  while (args[0] === '--windows-only') {
    windowsOnly = true;
    args.shift();
  }
  const [scriptPath, ...scriptArgs] = args;
  return { windowsOnly, scriptPath, scriptArgs };
}

export function buildPwshInvocation({ scriptPath, scriptArgs = [], repoRoot = REPO_ROOT } = {}) {
  if (!scriptPath || typeof scriptPath !== 'string') {
    throw new Error('Usage: node scripts/run-pwsh.mjs [--windows-only] <script.ps1> [args...]');
  }
  const cwd = resolve(repoRoot);
  const resolvedScript = resolve(cwd, scriptPath);
  return {
    command: 'pwsh',
    args: ['-NoLogo', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolvedScript, ...scriptArgs],
    cwd,
    resolvedScript,
  };
}

const MAC_DESKTOP_UPDATE_SCRIPTS = new Set(['deploy-remote.ps1', 'dev-update-windows.ps1', 'dev-fast-snapshot.ps1']);

export function formatWindowsOnlyError({ scriptPath, scriptArgs = [], platform = process.platform } = {}) {
  const normalized = String(scriptPath ?? '').replaceAll('\\', '/');
  const scriptBase = normalized.slice(normalized.lastIndexOf('/') + 1);
  const hasFastDirect = scriptArgs.includes('-FastDirect');
  const lines = [
    `[pwsh] ${scriptPath} is Windows-only (it uses Windows paths and tooling) and cannot run on ${platform}.`,
  ];
  if (platform === 'darwin' && (hasFastDirect || MAC_DESKTOP_UPDATE_SCRIPTS.has(scriptBase))) {
    lines.push(
      '[pwsh] For a local macOS desktop update, run `npm run update:dev:mac --prefix apps/desktop` (`update:dev:mac:plan` for a dry run).'
    );
  }
  return `${lines.join('\n')}\n`;
}

export function formatMissingPwshError({ scriptPath, platform = process.platform } = {}) {
  const lines = [
    `[pwsh] PowerShell 7 (\`pwsh\`) is required to run ${scriptPath}, but \`pwsh\` was not found on PATH.`,
  ];
  if (platform === 'darwin') {
    lines.push('[pwsh] Install PowerShell 7 with: brew install --cask powershell');
  } else if (platform === 'linux') {
    lines.push(
      '[pwsh] Install PowerShell 7: https://learn.microsoft.com/powershell/scripting/install/installing-powershell-on-linux'
    );
  } else {
    lines.push(
      '[pwsh] Install PowerShell 7: https://learn.microsoft.com/powershell/scripting/install/installing-powershell-on-windows'
    );
  }
  return `${lines.join('\n')}\n`;
}

export function runPwsh(argv, options = {}) {
  const { windowsOnly, scriptPath, scriptArgs } = parsePwshArgv(argv);
  const invocation = buildPwshInvocation({ scriptPath, scriptArgs, repoRoot: options.repoRoot });
  if (!isRegularFile(invocation.resolvedScript)) {
    throw new Error(`PowerShell script not found: ${invocation.resolvedScript}`);
  }
  const platform = options.platform ?? process.platform;
  const writeErr = options.writeErr ?? ((text) => process.stderr.write(text));
  if (windowsOnly && platform !== 'win32') {
    writeErr(formatWindowsOnlyError({ scriptPath, scriptArgs, platform }));
    return 1;
  }
  const spawnFn = options.spawnSync ?? spawnSync;
  const result = spawnFn(invocation.command, invocation.args, {
    cwd: invocation.cwd,
    stdio: 'inherit',
    env: options.env ?? process.env,
  });
  if (result.error) {
    if (result.error.code === 'ENOENT') {
      writeErr(formatMissingPwshError({ scriptPath, platform }));
      return 1;
    }
    throw new Error(`Failed to launch ${invocation.command}: ${result.error.message}`);
  }
  if (result.signal) {
    throw new Error(`pwsh terminated by signal ${result.signal}`);
  }
  return result.status ?? 1;
}

const invokedPath = process.argv[1] ? pathToFileURL(resolve(process.argv[1])).href : '';
if (invokedPath === import.meta.url) {
  try {
    process.exitCode = runPwsh(process.argv.slice(2));
  } catch (error) {
    process.stderr.write(`[pwsh] ${error?.message || error}\n`);
    process.exitCode = 1;
  }
}
