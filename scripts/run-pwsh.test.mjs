import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import {
  buildPwshInvocation,
  formatMissingPwshError,
  formatWindowsOnlyError,
  parsePwshArgv,
  runPwsh,
} from './run-pwsh.mjs';

test('parsePwshArgv and buildPwshInvocation parse --windows-only and reject missing script path', () => {
  assert.deepEqual(parsePwshArgv(['--windows-only', 'scripts/deploy-remote.ps1', '-FastDirect']), {
    windowsOnly: true,
    scriptPath: 'scripts/deploy-remote.ps1',
    scriptArgs: ['-FastDirect'],
  });
  assert.deepEqual(parsePwshArgv(['scripts/sample.ps1', '-PlanOnly']), {
    windowsOnly: false,
    scriptPath: 'scripts/sample.ps1',
    scriptArgs: ['-PlanOnly'],
  });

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

test('formatWindowsOnlyError and formatMissingPwshError emit accurate platform diagnostics', () => {
  const winOnlyMac = formatWindowsOnlyError({
    scriptPath: 'scripts/deploy-remote.ps1',
    scriptArgs: ['-FastDirect'],
    platform: 'darwin',
  });
  assert.match(winOnlyMac, /Windows-only/);
  assert.match(winOnlyMac, /cannot run on darwin/);
  assert.match(winOnlyMac, /update:dev:mac/);

  for (const scriptPath of [
    'apps/desktop/scripts/dev-update-windows.ps1',
    'apps/desktop/scripts/dev-fast-snapshot.ps1',
  ]) {
    const desktopMac = formatWindowsOnlyError({ scriptPath, scriptArgs: [], platform: 'darwin' });
    assert.match(desktopMac, /Windows-only/);
    assert.match(desktopMac, /update:dev:mac/);
  }

  const e2eMac = formatWindowsOnlyError({
    scriptPath: 'apps/desktop/scripts/direct-e2e-windows.ps1',
    scriptArgs: [],
    platform: 'darwin',
  });
  assert.match(e2eMac, /Windows-only/);
  assert.doesNotMatch(e2eMac, /update:dev:mac/);

  const winOnlyLinux = formatWindowsOnlyError({
    scriptPath: 'scripts/deploy-remote.ps1',
    scriptArgs: [],
    platform: 'linux',
  });
  assert.match(winOnlyLinux, /cannot run on linux/);
  assert.doesNotMatch(winOnlyLinux, /update:dev:mac/);

  const macMsg = formatMissingPwshError({ scriptPath: 'scripts/cross.ps1', platform: 'darwin' });
  assert.match(macMsg, /brew install --cask powershell/);

  const linuxMsg = formatMissingPwshError({ scriptPath: 'scripts/cross.ps1', platform: 'linux' });
  assert.match(linuxMsg, /installing-powershell-on-linux/);

  const winMsg = formatMissingPwshError({ scriptPath: 'scripts/cross.ps1', platform: 'win32' });
  assert.match(winMsg, /installing-powershell-on-windows/);
});

test('runPwsh fails closed on missing/directory script, blocks --windows-only off Windows, reports ENOENT, and forwards status', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-pwsh-test-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));

  assert.throws(() => runPwsh(['missing.ps1'], { repoRoot: dir }), /PowerShell script not found/);

  mkdirSync(join(dir, 'subdir.ps1'));
  assert.throws(() => runPwsh(['subdir.ps1'], { repoRoot: dir }), /PowerShell script not found/);

  const script = join(dir, 'deploy-remote.ps1');
  writeFileSync(script, 'Write-Host ok\n', 'utf8');

  // --windows-only must fail closed on macOS/Linux without invoking spawnSync.
  let winOnlyStderr = '';
  let spawned = false;
  const blockedStatus = runPwsh(['--windows-only', 'deploy-remote.ps1', '-FastDirect'], {
    repoRoot: dir,
    platform: 'darwin',
    writeErr: (chunk) => {
      winOnlyStderr += chunk;
    },
    spawnSync: () => {
      spawned = true;
      return { status: 0, signal: null };
    },
  });
  assert.equal(blockedStatus, 1);
  assert.equal(spawned, false);
  assert.match(winOnlyStderr, /Windows-only/);
  assert.match(winOnlyStderr, /update:dev:mac/);

  // --windows-only proceeds on win32 and reports missing pwsh cleanly on ENOENT.
  let missingWinStderr = '';
  const missingStatus = runPwsh(['--windows-only', 'deploy-remote.ps1'], {
    repoRoot: dir,
    platform: 'win32',
    writeErr: (chunk) => {
      missingWinStderr += chunk;
    },
    spawnSync: () => ({ error: Object.assign(new Error('spawn pwsh ENOENT'), { code: 'ENOENT' }) }),
  });
  assert.equal(missingStatus, 1);
  assert.match(missingWinStderr, /installing-powershell-on-windows/);

  const okStatus = runPwsh(['--windows-only', 'deploy-remote.ps1'], {
    repoRoot: dir,
    platform: 'win32',
    spawnSync: () => ({ status: 0, signal: null }),
  });
  assert.equal(okStatus, 0);

  const nonZeroStatus = runPwsh(['deploy-remote.ps1'], {
    repoRoot: dir,
    platform: 'win32',
    spawnSync: () => ({ status: 7, signal: null }),
  });
  assert.equal(nonZeroStatus, 7);

  assert.throws(
    () =>
      runPwsh(['deploy-remote.ps1'], {
        repoRoot: dir,
        platform: 'win32',
        spawnSync: () => ({ error: new Error('spawn EACCES') }),
      }),
    /Failed to launch pwsh/
  );
  assert.throws(
    () =>
      runPwsh(['deploy-remote.ps1'], {
        repoRoot: dir,
        platform: 'win32',
        spawnSync: () => ({ status: null, signal: 'SIGKILL' }),
      }),
    /terminated by signal SIGKILL/
  );
});
