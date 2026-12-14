import assert from 'node:assert/strict';
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import { resolveGradlewCommand, runGradlew } from '../apps/mobile/scripts/run-gradlew.mjs';

test('resolveGradlewCommand picks gradlew.bat via ComSpec on win32', () => {
  const spec = resolveGradlewCommand({
    platform: 'win32',
    androidDir: '/repo/apps/mobile/android',
    args: ['assembleDebug', '--no-daemon'],
    comspec: 'C:\\Windows\\System32\\cmd.exe',
  });
  assert.equal(spec.command, 'C:\\Windows\\System32\\cmd.exe');
  assert.deepEqual(spec.args, ['/d', '/c', '.\\gradlew.bat', 'assembleDebug', '--no-daemon']);
  assert.ok(spec.wrapperPath.endsWith('gradlew.bat'));
});

test('resolveGradlewCommand falls back to cmd.exe when ComSpec is blank on win32', () => {
  const spec = resolveGradlewCommand({
    platform: 'win32',
    androidDir: '/repo/apps/mobile/android',
    args: ['assembleRelease'],
    comspec: '   ',
  });
  assert.equal(spec.command, 'cmd.exe');
  assert.deepEqual(spec.args, ['/d', '/c', '.\\gradlew.bat', 'assembleRelease']);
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

  const viaSh = resolveGradlewCommand({
    platform: 'linux',
    androidDir: '/repo/apps/mobile/android',
    args: ['assembleRelease'],
    isExecutable: false,
  });
  assert.equal(viaSh.command, 'sh');
  assert.deepEqual(viaSh.args, ['./gradlew', 'assembleRelease']);
});

test('resolveGradlewCommand rejects empty gradle argument lists', () => {
  assert.throws(() => resolveGradlewCommand({ args: [] }), /Usage: node scripts\/run-gradlew\.mjs/);
});

test('runGradlew fails closed when wrapper is missing and executes a fake wrapper on POSIX', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-gradlew-test-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));

  assert.throws(() => runGradlew(['assembleDebug'], { androidDir: dir }), /Gradle wrapper not found/);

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
