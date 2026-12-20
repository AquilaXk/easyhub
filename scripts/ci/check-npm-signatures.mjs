#!/usr/bin/env node
// Runs `npm ci --omit=dev --ignore-scripts --silent` and `npm audit signatures --omit=dev`
// for each target directory in dependency-audit.yml.
//
// Upstream registry key unavailability (EMISSINGSIGNATUREKEY — pacote cannot find a
// signing/attestation public key in TUF or the registry keys endpoint) emits a warning
// instead of failing unrelated pushes. Genuine signature or attestation tampering
// (EINTEGRITYSIGNATURE, EATTESTATIONVERIFY, EATTESTATIONSUBJECT, EEXPIREDSIGNATUREKEY,
// EMANIFESTMISMATCH, EINTEGRITY, missing signatures), signal termination, install
// failures, and any other non-zero errors fail closed.
//
// Usage: node scripts/ci/check-npm-signatures.mjs <dir> [<dir> ...]
import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { win32 } from 'node:path';
import { pathToFileURL } from 'node:url';
import { stripVTControlCharacters } from 'node:util';

export const NPM_CI_ARGS = Object.freeze(['ci', '--omit=dev', '--ignore-scripts', '--silent']);
export const NPM_AUDIT_SIGNATURES_ARGS = Object.freeze(['audit', 'signatures', '--omit=dev']);

const WINDOWS_ABSOLUTE_PATH = /^(?:[A-Za-z]:[\\/]|\\\\[^\\/]+[\\/][^\\/]+)/;

const HARD_FAILURE_PATTERNS = [
  /\bEINTEGRITYSIGNATURE\b/,
  /\bEATTESTATIONVERIFY\b/,
  /\bEATTESTATIONSUBJECT\b/,
  /\bEEXPIREDSIGNATUREKEY\b/,
  /\bEMANIFESTMISMATCH\b/,
  /\bEINTEGRITY\b/,
  /\binvalid registry signatures?\b/i,
  /\binvalid attestations?\b/i,
  /\bmissing registry signatures?\b/i,
  /\btampered with\b/i,
];

const MISSING_KEY_ERROR = /\bnpm\s+(?:error|ERR!)\s+code\s+EMISSINGSIGNATUREKEY\b/;
const MISSING_KEY_CODE = /\bEMISSINGSIGNATUREKEY\b/;
const MISSING_KEY_MESSAGE = /\bno corresponding public key(?:\(s\))? can be found\b/i;

export function classifySignatureAudit({ status, signal = null, stdout = '', stderr = '' }) {
  if (signal) {
    return { outcome: 'fail', reason: `npm audit signatures terminated by signal ${signal}` };
  }
  if (status === 0) return { outcome: 'pass', reason: 'verified' };
  const cleanStdout = stripVTControlCharacters(stdout);
  const cleanStderr = stripVTControlCharacters(stderr);
  const combined = `${cleanStdout}\n${cleanStderr}`;
  if (HARD_FAILURE_PATTERNS.some((pattern) => pattern.test(combined))) {
    return { outcome: 'fail', reason: 'signature or attestation verification failed' };
  }
  if (
    MISSING_KEY_ERROR.test(cleanStderr) ||
    (MISSING_KEY_CODE.test(cleanStderr) && MISSING_KEY_MESSAGE.test(cleanStderr))
  ) {
    const keyMatch = /keyid:\s*([A-Za-z0-9:+/_=-]+)/i.exec(cleanStderr);
    const detail = keyMatch ? ` (${keyMatch[1]})` : '';
    return {
      outcome: 'warn',
      reason: `upstream registry signing/attestation key unavailable (EMISSINGSIGNATUREKEY${detail})`,
    };
  }
  return { outcome: 'fail', reason: `npm audit signatures exited with status ${status ?? 'unknown'}` };
}

function isWindowsAbsolutePath(value) {
  return typeof value === 'string' && WINDOWS_ABSOLUTE_PATH.test(value);
}

function isWindowsNpmCli(candidate, exists) {
  return (
    isWindowsAbsolutePath(candidate) && win32.basename(candidate).toLowerCase() === 'npm-cli.js' && exists(candidate)
  );
}

function windowsPathEntries(env) {
  const raw = env?.PATH || env?.Path || '';
  if (typeof raw !== 'string' || raw.length === 0) return [];
  const entries = [];
  for (const segment of raw.split(';')) {
    const trimmed = segment.trim();
    const unquoted =
      trimmed.length >= 2 && trimmed.startsWith('"') && trimmed.endsWith('"') ? trimmed.slice(1, -1).trim() : trimmed;
    if (isWindowsAbsolutePath(unquoted)) entries.push(unquoted);
  }
  return entries;
}

// Resolves npm without invoking a shell. On Windows, Node.js rejects direct
// shell-less spawning of `.cmd` batch scripts (CVE-2024-27980 / EINVAL), so
// prefer running npm's JS entrypoint via `node.exe` (or a native `npm.exe`
// shim) and fall back to `npm.cmd` still with `shell: false`.
export function resolveNpmCommand(
  npmArgs,
  { platform = process.platform, env = process.env, execPath = process.execPath, exists = existsSync } = {}
) {
  const args = [...npmArgs];
  if (platform !== 'win32') {
    return { command: 'npm', args };
  }

  const hasExecPath = typeof execPath === 'string' && execPath.length > 0;
  const envNpmCli = env?.npm_execpath;
  if (hasExecPath && isWindowsNpmCli(envNpmCli, exists)) {
    return { command: execPath, args: [envNpmCli, ...args] };
  }

  if (isWindowsAbsolutePath(execPath)) {
    const bundledCli = win32.join(win32.dirname(execPath), 'node_modules', 'npm', 'bin', 'npm-cli.js');
    if (isWindowsNpmCli(bundledCli, exists)) {
      return { command: execPath, args: [bundledCli, ...args] };
    }
  }

  for (const dir of windowsPathEntries(env)) {
    const pathCli = win32.join(dir, 'node_modules', 'npm', 'bin', 'npm-cli.js');
    if (hasExecPath && isWindowsNpmCli(pathCli, exists)) {
      return { command: execPath, args: [pathCli, ...args] };
    }
    const pathExe = win32.join(dir, 'npm.exe');
    if (exists(pathExe)) {
      return { command: pathExe, args };
    }
  }

  return { command: 'npm.cmd', args };
}

export function buildSpawnInvocation(command, args, cwd, options = {}) {
  const resolved = command === 'npm' ? resolveNpmCommand(args, options) : { command, args: [...args] };
  return {
    command: resolved.command,
    args: resolved.args,
    options: {
      cwd,
      encoding: 'utf8',
      env: { ...(options.env ?? process.env), NO_COLOR: '1', FORCE_COLOR: '0' },
      maxBuffer: 32 * 1024 * 1024,
      shell: false,
      windowsHide: true,
    },
  };
}

export function defaultExec(command, args, cwd, { spawn, ...resolveOptions } = {}) {
  const invocation = buildSpawnInvocation(command, args, cwd, resolveOptions);
  const result = spawn
    ? spawn(invocation.command, invocation.args, { ...invocation.options, shell: false })
    : spawnSync(invocation.command, invocation.args, { ...invocation.options, shell: false });
  return {
    status: result.status,
    signal: result.signal ?? null,
    stdout: result.stdout ?? '',
    stderr: result.stderr ?? '',
    error: result.error,
  };
}

export function auditDirectory(
  directory,
  { exec = defaultExec, log = console.log, warn = console.log, error = console.log } = {}
) {
  const install = exec('npm', [...NPM_CI_ARGS], directory);
  if (install.stdout) log(install.stdout.trimEnd());
  if (install.stderr) log(install.stderr.trimEnd());
  if (install.error || install.signal || install.status !== 0) {
    const detail = install.error
      ? install.error.message
      : install.signal
        ? `signal ${install.signal}`
        : `exit ${install.status}`;
    error(`::error::npm ci failed in ${directory} (${detail})`);
    return { outcome: 'fail', reason: `npm ci failed (${detail})` };
  }

  const audit = exec('npm', [...NPM_AUDIT_SIGNATURES_ARGS], directory);
  if (audit.stdout) log(audit.stdout.trimEnd());
  if (audit.stderr) log(audit.stderr.trimEnd());
  if (audit.error) {
    error(`::error::npm audit signatures failed to start in ${directory} (${audit.error.message})`);
    return { outcome: 'fail', reason: audit.error.message };
  }

  const verdict = classifySignatureAudit(audit);
  if (verdict.outcome === 'warn') {
    warn(`::warning::npm audit signatures skipped for ${directory}: ${verdict.reason}`);
  } else if (verdict.outcome === 'fail') {
    error(`::error::npm audit signatures failed in ${directory}: ${verdict.reason}`);
  }
  return verdict;
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const directories = process.argv.slice(2);
  if (directories.length === 0) {
    console.error('usage: check-npm-signatures.mjs <dir> [<dir> ...]');
    process.exit(2);
  }
  let exitCode = 0;
  for (const directory of directories) {
    console.log(`::group::npm audit signatures ${directory}`);
    const verdict = auditDirectory(directory);
    console.log('::endgroup::');
    if (verdict.outcome === 'fail') exitCode = 1;
  }
  process.exit(exitCode);
}
