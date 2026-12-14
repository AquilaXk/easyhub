import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import { buildPwshInvocation, formatMissingPwshError, runPwsh } from './run-pwsh.mjs';

test('buildPwshInvocation builds expected pwsh arguments and rejects missing script path', () => {
  const inv = buildPwshInvocation({
    scriptPath: 'scripts/deploy-remote.ps1',
    scriptArgs: ['-FastDirect', '-PlanOnly'],
    repoRoot: '/repo',
  });
  assert.equal(inv.command, 'pwsh');
  assert.deepEqual(inv.args, [
    '-NoLogo',
    '-NoProfile',
    '-ExecutionPolicy',
    'Bypass',
    '-File',
    inv.resolvedScript,
    '-FastDirect',
    '-PlanOnly',
  ]);
  assert.throws(() => buildPwshInvocation({ scriptPath: '' }), /Usage: node scripts\/run-pwsh\.mjs/);
});

test('formatMissingPwshError includes platform guidance and macOS FastDirect hint', () => {
  const macMsg = formatMissingPwshError({
    scriptPath: 'scripts/deploy-remote.ps1',
    scriptArgs: ['-FastDirect'],
    platform: 'darwin',
  });
  assert.match(macMsg, /brew install --cask powershell/);
  assert.match(macMsg, /update:dev:mac/);

  const linuxMsg = formatMissingPwshError({
    scriptPath: 'scripts/deploy-remote.ps1',
    scriptArgs: [],
    platform: 'linux',
  });
  assert.match(linuxMsg, /installing-powershell-on-linux/);
});

test('runPwsh fails closed on missing script, reports ENOENT cleanly, and forwards status', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-pwsh-test-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));

  assert.throws(() => runPwsh(['missing.ps1'], { repoRoot: dir }), /PowerShell script not found/);

  const script = join(dir, 'sample.ps1');
  writeFileSync(script, 'Write-Host ok\n', 'utf8');

  let stderr = '';
  const missingStatus = runPwsh(['sample.ps1', '-FastDirect'], {
    repoRoot: dir,
    platform: 'darwin',
    writeErr: (chunk) => {
      stderr += chunk;
    },
    spawnSync: () => ({ error: Object.assign(new Error('spawn pwsh ENOENT'), { code: 'ENOENT' }) }),
  });
  assert.equal(missingStatus, 1);
  assert.match(stderr, /PowerShell 7/);

  const okStatus = runPwsh(['sample.ps1'], {
    repoRoot: dir,
    spawnSync: () => ({ status: 0, signal: null }),
  });
  assert.equal(okStatus, 0);

  const nonZeroStatus = runPwsh(['sample.ps1'], {
    repoRoot: dir,
    spawnSync: () => ({ status: 7, signal: null }),
  });
  assert.equal(nonZeroStatus, 7);
});
