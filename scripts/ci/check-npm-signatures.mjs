#!/usr/bin/env node
// Runs `npm ci --omit=dev --ignore-scripts --silent` and `npm audit signatures --omit=dev`
// for each target directory in dependency-audit.yml.
//
// Upstream registry key unavailability (EMISSINGSIGNATUREKEY — pacote cannot find a
// signing/attestation public key in TUF or the registry keys endpoint) emits a warning
// instead of failing unrelated pushes. Genuine signature or attestation tampering
// (EINTEGRITYSIGNATURE, EATTESTATIONVERIFY, missing signatures), install failures, and
// any other non-zero errors fail closed.
//
// Usage: node scripts/ci/check-npm-signatures.mjs <dir> [<dir> ...]
import { spawnSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';

const HARD_FAILURE_PATTERNS = [
  /\bEINTEGRITYSIGNATURE\b/,
  /\bEATTESTATIONVERIFY\b/,
  /\binvalid registry signatures?\b/i,
  /\binvalid attestations?\b/i,
  /\bmissing registry signatures?\b/i,
  /\btampered with\b/i,
];

const MISSING_KEY_PATTERN = /\bEMISSINGSIGNATUREKEY\b/;

export function classifySignatureAudit({ status, stdout = '', stderr = '' }) {
  if (status === 0) return { outcome: 'pass', reason: 'verified' };
  const combined = `${stdout}\n${stderr}`;
  if (HARD_FAILURE_PATTERNS.some((pattern) => pattern.test(combined))) {
    return { outcome: 'fail', reason: 'signature or attestation verification failed' };
  }
  if (MISSING_KEY_PATTERN.test(combined)) {
    const keyMatch = /keyid:\s*(\S+)/i.exec(combined);
    const detail = keyMatch ? ` (${keyMatch[1]})` : '';
    return {
      outcome: 'warn',
      reason: `upstream registry signing/attestation key unavailable (EMISSINGSIGNATUREKEY${detail})`,
    };
  }
  return { outcome: 'fail', reason: `npm audit signatures exited with status ${status ?? 'unknown'}` };
}

function defaultExec(command, args, cwd) {
  const result = spawnSync(command, args, {
    cwd,
    encoding: 'utf8',
    maxBuffer: 32 * 1024 * 1024,
    shell: process.platform === 'win32',
  });
  return {
    status: result.status ?? 1,
    stdout: result.stdout ?? '',
    stderr: result.stderr ?? '',
    error: result.error,
  };
}

export function auditDirectory(
  directory,
  { exec = defaultExec, log = console.log, warn = console.log, error = console.log } = {}
) {
  const install = exec('npm', ['ci', '--omit=dev', '--ignore-scripts', '--silent'], directory);
  if (install.stdout) log(install.stdout.trimEnd());
  if (install.stderr) log(install.stderr.trimEnd());
  if (install.error || install.status !== 0) {
    const detail = install.error ? install.error.message : `exit ${install.status}`;
    error(`::error::npm ci failed in ${directory} (${detail})`);
    return { outcome: 'fail', reason: `npm ci failed (${detail})` };
  }

  const audit = exec('npm', ['audit', 'signatures', '--omit=dev'], directory);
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
