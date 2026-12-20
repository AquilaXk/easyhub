#!/usr/bin/env node
// Wrapper for `npm run audit:unused:advisory`.
// Runs `knip --config knip.json --no-exit-code` when `knip` is installed locally
// or on PATH; otherwise fails closed with a clear, actionable install/run hint
// instead of `npx --no-install` exiting with a cryptic missing-package error.
import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const REPO_ROOT = dirname(dirname(fileURLToPath(import.meta.url)));

export function resolveLocalKnipBinary(repoRoot = REPO_ROOT, platform = process.platform) {
  const binName = platform === 'win32' ? 'knip.cmd' : 'knip';
  return join(resolve(repoRoot), 'node_modules', '.bin', binName);
}

export function formatMissingKnipError() {
  return [
    '[audit:unused] `knip` is not installed (it is an optional advisory tool omitted from root devDependencies).',
    '[audit:unused] Run one-off without modifying package.json:',
    '  npx --yes knip --config knip.json --no-exit-code',
    '[audit:unused] Or install temporarily without touching package.json:',
    '  npm install --no-save knip && npm run audit:unused:advisory',
    '',
  ].join('\n');
}

export function runAuditUnusedAdvisory(argv = [], options = {}) {
  const repoRoot = resolve(options.repoRoot ?? REPO_ROOT);
  const platform = options.platform ?? process.platform;
  const spawnFn = options.spawnSync ?? spawnSync;
  const existsFn = options.existsSync ?? existsSync;
  const writeErr = options.writeErr ?? ((text) => process.stderr.write(text));

  const localBin = resolveLocalKnipBinary(repoRoot, platform);
  const command = existsFn(localBin) ? localBin : 'knip';
  const knipArgs = ['--config', 'knip.json', '--no-exit-code', ...argv];

  const res = spawnFn(command, knipArgs, {
    cwd: repoRoot,
    stdio: 'inherit',
    shell: platform === 'win32',
    windowsHide: true,
  });

  if (res.error) {
    if (res.error.code === 'ENOENT') {
      writeErr(formatMissingKnipError());
      return 1;
    }
    throw new Error(`Failed to launch knip: ${res.error.message}`);
  }
  if (res.signal) {
    throw new Error(`knip terminated by signal ${res.signal}`);
  }
  return res.status ?? 1;
}

const invokedPath = process.argv[1] ? pathToFileURL(resolve(process.argv[1])).href : '';
if (invokedPath === import.meta.url) {
  try {
    process.exitCode = runAuditUnusedAdvisory(process.argv.slice(2));
  } catch (error) {
    process.stderr.write(`[audit:unused] ${error?.message || error}\n`);
    process.exitCode = 1;
  }
}
