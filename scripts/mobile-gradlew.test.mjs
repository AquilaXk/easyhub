import assert from 'node:assert/strict';
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import { quoteWindowsBatArg, resolveGradlewCommand, runGradlew } from '../apps/mobile/scripts/run-gradlew.mjs';

test('resolveGradlewCommand picks gradlew.bat via ComSpec / COMSPEC with verbatim quoting on win32', () => {
  const spec = resolveGradlewCommand({
    platform: 'win32',
    androidDir: '/repo/apps/mobile/android',
    args: ['assembleDebug', '--no-daemon', '-PversionName=1.0 beta', '-Dfoo=a&b'],
    comspec: 'C:\\Windows\\System32\\cmd.exe',
  });
  assert.equal(spec.command, 'C:\\Windows\\System32\\cmd.exe');
  assert.deepEqual(spec.args, [
    '/d',
    '/s',
    '/c',
    '".\\gradlew.bat assembleDebug --no-daemon "-PversionName=1.0 beta" "-Dfoo=a&b""',
  ]);
  assert.deepEqual(spec.spawnOptions, { windowsVerbatimArguments: true });
  assert.ok(spec.wrapperPath.endsWith('gradlew.bat'));

  const fromEnv = resolveGradlewCommand({
    platform: 'win32',
    androidDir: '/repo/apps/mobile/android',
    args: ['assembleRelease'],
    env: { COMSPEC: 'D:\\Win\\cmd.exe' },
  });
  assert.equal(fromEnv.command, 'D:\\Win\\cmd.exe');
});

test('resolveGradlewCommand falls back to cmd.exe when ComSpec is blank on win32', () => {
  const spec = resolveGradlewCommand({
    platform: 'win32',
    androidDir: '/repo/apps/mobile/android',
    args: ['assembleRelease'],
    comspec: '   ',
  });
  assert.equal(spec.command, 'cmd.exe');
  assert.deepEqual(spec.args, ['/d', '/s', '/c', '".\\gradlew.bat assembleRelease"']);
});

test('quoteWindowsBatArg rejects unsafe cmd.exe control and expansion characters fail-closed', () => {
  assert.equal(quoteWindowsBatArg('assembleDebug'), 'assembleDebug');
  assert.equal(quoteWindowsBatArg(''), '""');
  assert.equal(quoteWindowsBatArg('-Pkey=a&b|c'), '"-Pkey=a&b|c"');
  for (const bad of ['a\nb', 'a\rb', 'a\0b', 'a"b', '%PATH%', '!VAR!']) {
    assert.throws(() => quoteWindowsBatArg(bad), /Unsafe character for Windows cmd\.exe/);
  }
});

test('resolveGradlewCommand runs ./gradlew directly on POSIX when executable and via sh otherwise', () => {
  const direct = resolveGradlewCommand({
    platform: 'darwin',
    androidDir: '/repo/apps/mobile/android',
    args: ['assembleDebug'],
    isExecutable: true,
  });
  assert.equal(direct.command, './gradlew');
  assert.deepEqual(direct.args, ['assembleDebug']);
  assert.deepEqual(direct.spawnOptions, {});

  const viaSh = resolveGradlewCommand({
    platform: 'linux',
    androidDir: '/repo/apps/mobile/android',
    args: ['assembleRelease'],
    isExecutable: false,
  });
  assert.equal(viaSh.command, 'sh');
  assert.deepEqual(viaSh.args, ['./gradlew', 'assembleRelease']);
  assert.deepEqual(viaSh.spawnOptions, {});
});

test('resolveGradlewCommand rejects empty gradle argument lists', () => {
  assert.throws(() => resolveGradlewCommand({ args: [] }), /Usage: node scripts\/run-gradlew\.mjs/);
});

test('runGradlew fails closed on missing/directory wrapper, forwards win32 spawn options, and handles errors/signals', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-gradlew-test-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));

  assert.throws(() => runGradlew(['assembleDebug'], { androidDir: dir }), /Gradle wrapper not found/);

  const badDir = mkdtempSync(join(tmpdir(), 'easyhub-gradlew-dir-'));
  t.after(() => rmSync(badDir, { recursive: true, force: true }));
  mkdirSync(join(badDir, 'gradlew.bat'));
  assert.throws(
    () => runGradlew(['assembleDebug'], { platform: 'win32', androidDir: badDir }),
    /Gradle wrapper not found/
  );

  const bat = join(dir, 'gradlew.bat');
  writeFileSync(bat, '@echo off\r\n', 'utf8');
  let captured = null;
  const winStatus = runGradlew(['assembleDebug', '-Ptag=a&b'], {
    platform: 'win32',
    androidDir: dir,
    comspec: 'C:\\Windows\\System32\\cmd.exe',
    spawnSync: (cmd, args, opts) => {
      captured = { cmd, args, opts };
      return { status: 0, signal: null };
    },
  });
  assert.equal(winStatus, 0);
  assert.equal(captured.cmd, 'C:\\Windows\\System32\\cmd.exe');
  assert.deepEqual(captured.args, ['/d', '/s', '/c', '".\\gradlew.bat assembleDebug "-Ptag=a&b""']);
  assert.equal(captured.opts.windowsVerbatimArguments, true);

  assert.throws(
    () =>
      runGradlew(['assembleDebug'], {
        platform: 'win32',
        androidDir: dir,
        spawnSync: () => ({ error: new Error('spawn EACCES') }),
      }),
    /Failed to launch/
  );
  assert.throws(
    () =>
      runGradlew(['assembleDebug'], {
        platform: 'win32',
        androidDir: dir,
        spawnSync: () => ({ status: null, signal: 'SIGTERM' }),
      }),
    /terminated by signal SIGTERM/
  );

  if (process.platform !== 'win32') {
    const wrapper = join(dir, 'gradlew');
    writeFileSync(wrapper, '#!/bin/sh\ntest "$1" = "assembleDebug" && exit 0 || exit 42\n', 'utf8');
    // Non-executable mode (0o644) must still work via sh fallback.
    chmodSync(wrapper, 0o644);
    assert.equal(runGradlew(['assembleDebug'], { androidDir: dir }), 0);
    assert.equal(runGradlew(['unexpected'], { androidDir: dir }), 42);
    // Executable mode (0o755) must also work directly.
    chmodSync(wrapper, 0o755);
    assert.equal(runGradlew(['assembleDebug'], { androidDir: dir }), 0);
  }
});
