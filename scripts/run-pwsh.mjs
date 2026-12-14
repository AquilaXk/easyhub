#!/usr/bin/env node
// Cross-platform wrapper for PowerShell 7 (`pwsh`) repository scripts such as
// `scripts/deploy-remote.ps1`. Fails closed with a clear diagnostic when `pwsh`
// is not installed instead of letting the shell emit a cryptic command-not-found error.
import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const REPO_ROOT = dirname(dirname(fileURLToPath(import.meta.url)));

export function buildPwshInvocation({ scriptPath, scriptArgs = [], repoRoot = REPO_ROOT } = {}) {
  if (!scriptPath || typeof scriptPath !== 'string') {
    throw new Error('Usage: node scripts/run-pwsh.mjs <script.ps1> [args...]');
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

export function formatMissingPwshError({ scriptPath, scriptArgs = [], platform = process.platform } = {}) {
  const hasFastDirect = scriptArgs.includes('-FastDirect');
  const lines = [
    `[pwsh] PowerShell 7 (\`pwsh\`) is required to run ${scriptPath}, but \`pwsh\` was not found on PATH.`,
  ];
  if (platform === 'darwin') {
    lines.push('[pwsh] Install PowerShell 7 with: brew install --cask powershell');
    if (hasFastDirect) {
      lines.push(
        '[pwsh] Note: -FastDirect stages a Windows installed-app snapshot; on macOS use `npm run update:dev:mac --prefix apps/desktop`.'
      );
    }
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
  const [scriptPath, ...scriptArgs] = argv;
  const invocation = buildPwshInvocation({ scriptPath, scriptArgs, repoRoot: options.repoRoot });
  if (!existsSync(invocation.resolvedScript)) {
    throw new Error(`PowerShell script not found: ${invocation.resolvedScript}`);
  }
  const spawnFn = options.spawnSync ?? spawnSync;
  const result = spawnFn(invocation.command, invocation.args, {
    cwd: invocation.cwd,
    stdio: 'inherit',
    env: options.env ?? process.env,
  });
  if (result.error) {
    if (result.error.code === 'ENOENT') {
      const writeErr = options.writeErr ?? ((text) => process.stderr.write(text));
      writeErr(
        formatMissingPwshError({
          scriptPath,
          scriptArgs,
          platform: options.platform ?? process.platform,
        })
      );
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
