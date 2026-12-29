import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import {
  buildLinuxAppImageDesktopEntry,
  escapeDesktopExecArg,
  isValidDeepLinkSessionId,
  MAX_SESSION_ID_LENGTH,
  parseDeepLinkUrl,
  parseLaunchArgs,
  registerDeepLinkProtocolClient,
  registerLinuxAppImageDesktopEntry,
} from './deep-link.ts';

test('parseDeepLinkUrl accepts valid easyhub://session/<id> links and normalizes them', () => {
  assert.deepEqual(parseDeepLinkUrl('easyhub://session/sess_01-abc.2:xyz'), {
    kind: 'session',
    sessionId: 'sess_01-abc.2:xyz',
    url: 'easyhub://session/sess_01-abc.2:xyz',
  });
  assert.deepEqual(parseDeepLinkUrl('EASYHUB://SESSION/abc123'), {
    kind: 'session',
    sessionId: 'abc123',
    url: 'easyhub://session/abc123',
  });
});

test('parseDeepLinkUrl rejects invalid schemes, traversal, control chars, credentials, ports, and oversized IDs', () => {
  const invalidUrls = [
    '',
    'https://session/abc',
    'easyhub://other/abc',
    'easyhub://session/',
    'easyhub://session',
    'easyhub://session/..',
    'easyhub://session/a..b',
    'easyhub://session/%2e%2e',
    'easyhub://session/a/b',
    'easyhub://session/a%2fb',
    'easyhub://session/a\\b',
    'easyhub://session/.hidden',
    'easyhub://session/-leading-dash',
    'easyhub://session/bad\nid',
    'easyhub://session/bad\rid',
    'easyhub://session/bad\tid',
    'easyhub://session/bad\x00id',
    'easyhub://user@session/abc',
    'easyhub://session:9222/abc',
    `easyhub://session/${'a'.repeat(MAX_SESSION_ID_LENGTH + 1)}`,
    'easyhub://session/has space',
  ];
  for (const candidate of invalidUrls) {
    assert.equal(parseDeepLinkUrl(candidate), null, `expected rejection for ${JSON.stringify(candidate)}`);
  }
  assert.equal(isValidDeepLinkSessionId('a'.repeat(MAX_SESSION_ID_LENGTH)), true);
  assert.equal(isValidDeepLinkSessionId('a'.repeat(MAX_SESSION_ID_LENGTH + 1)), false);
});

test('parseLaunchArgs strictly parses flags ONLY before -- and treats everything after -- as positional data', () => {
  const safeLaunch = parseLaunchArgs([
    '/usr/bin/easyhub',
    '--remote-debugging-port=9222',
    '--disable-gpu',
    '--',
    'easyhub://session/s1',
  ]);
  assert.equal(safeLaunch.hadSeparator, true);
  assert.equal(safeLaunch.remoteDebuggingPort, 9222);
  assert.equal(safeLaunch.flags['remote-debugging-port'], '9222');
  assert.equal(safeLaunch.flags['disable-gpu'], true);
  assert.equal(safeLaunch.deepLink?.sessionId, 's1');

  // Untrusted deep link launch with attacker flags placed AFTER `--`: MUST NEVER parse flags.
  const attackLaunch = parseLaunchArgs([
    '/usr/bin/easyhub',
    '--',
    '--remote-debugging-port=9222',
    '--remote-debugging-port',
    '9333',
    '--inspect=0.0.0.0:9229',
    '--inspect-brk',
    '--js-flags=--expose-gc',
    'easyhub://session/target-42',
  ]);
  assert.equal(attackLaunch.hadSeparator, true);
  assert.equal(attackLaunch.remoteDebuggingPort, null);
  assert.deepEqual(attackLaunch.flags, {});
  assert.equal(attackLaunch.deepLink?.sessionId, 'target-42');
  assert.deepEqual(attackLaunch.positionalArgs, [
    '/usr/bin/easyhub',
    '--remote-debugging-port=9222',
    '--remote-debugging-port',
    '9333',
    '--inspect=0.0.0.0:9229',
    '--inspect-brk',
    '--js-flags=--expose-gc',
    'easyhub://session/target-42',
  ]);
});

test('parseLaunchArgs rejects invalid remote debugging ports before -- and supports two-token port syntax before --', () => {
  const twoToken = parseLaunchArgs(['easyhub', '--remote-debugging-port', '9444', '--', 'easyhub://session/s2']);
  assert.equal(twoToken.remoteDebuggingPort, 9444);
  assert.equal(twoToken.deepLink?.sessionId, 's2');

  const outOfRange = parseLaunchArgs(['easyhub', '--remote-debugging-port=70000']);
  assert.equal(outOfRange.remoteDebuggingPort, null);

  const nonNumeric = parseLaunchArgs(['easyhub', '--remote-debugging-port=abc']);
  assert.equal(nonNumeric.remoteDebuggingPort, null);
});

test('registerDeepLinkProtocolClient isolates deep links after -- on Windows and defaultApp launches', () => {
  const calls = [];
  const fakeApp = {
    setAsDefaultProtocolClient: (...args) => {
      calls.push(args);
      return true;
    },
  };

  assert.equal(
    registerDeepLinkProtocolClient(fakeApp, {
      defaultApp: true,
      execPath: '/bin/electron',
      argv: ['/bin/electron', 'out/main/index.js'],
      platform: 'darwin',
    }),
    true
  );
  assert.equal(calls[0][0], 'easyhub');
  assert.equal(calls[0][1], '/bin/electron');
  assert.equal(calls[0][2].at(-1), '--');

  assert.equal(
    registerDeepLinkProtocolClient(fakeApp, {
      defaultApp: false,
      execPath: 'C:\\Program Files\\EasyHub\\EasyHub.exe',
      argv: ['C:\\Program Files\\EasyHub\\EasyHub.exe'],
      platform: 'win32',
    }),
    true
  );
  assert.deepEqual(calls[1], ['easyhub', 'C:\\Program Files\\EasyHub\\EasyHub.exe', ['--']]);

  assert.equal(
    registerDeepLinkProtocolClient(fakeApp, {
      defaultApp: false,
      execPath: '/Applications/EasyHub.app/Contents/MacOS/EasyHub',
      argv: ['/Applications/EasyHub.app/Contents/MacOS/EasyHub'],
      platform: 'darwin',
    }),
    true
  );
  assert.deepEqual(calls[2], ['easyhub']);
});

test('registerLinuxAppImageDesktopEntry writes escaped Exec with -- %u idempotently and skips non-AppImage', async (t) => {
  const home = mkdtempSync(join(tmpdir(), 'easyhub-appimage-'));
  t.after(() => rmSync(home, { recursive: true, force: true }));

  const skippedMac = await registerLinuxAppImageDesktopEntry({
    platform: 'darwin',
    env: { APPIMAGE: '/opt/EasyHub.AppImage' },
    homeDir: home,
  });
  assert.equal(skippedMac.status, 'skipped');

  const skippedNoEnv = await registerLinuxAppImageDesktopEntry({
    platform: 'linux',
    env: {},
    homeDir: home,
  });
  assert.equal(skippedNoEnv.status, 'skipped');

  const appImagePath = '/opt/My "Apps"/EasyHub 100% $dev.AppImage';
  assert.equal(escapeDesktopExecArg(appImagePath), '/opt/My \\"Apps\\"/EasyHub 100%% \\$dev.AppImage');
  assert.match(
    buildLinuxAppImageDesktopEntry(appImagePath),
    /Exec="\/opt\/My \\"Apps\\"\/EasyHub 100%% \\\$dev\.AppImage" -- %u/
  );

  const xdgCalls = [];
  const first = await registerLinuxAppImageDesktopEntry({
    platform: 'linux',
    env: { APPIMAGE: appImagePath },
    homeDir: home,
    runXdgMime: async (desktopFile, mime) => {
      xdgCalls.push([desktopFile, mime]);
    },
  });
  assert.equal(first.status, 'written');
  assert.equal(first.path, join(home, '.local', 'share', 'applications', 'easyhub-url-handler.desktop'));
  assert.deepEqual(xdgCalls, [['easyhub-url-handler.desktop', 'x-scheme-handler/easyhub']]);

  const written = readFileSync(first.path, 'utf8');
  assert.match(written, /MimeType=x-scheme-handler\/easyhub;/);
  assert.match(written, /-- %u/);

  // Second call is idempotent and does not rewrite or re-run xdg-mime.
  const second = await registerLinuxAppImageDesktopEntry({
    platform: 'linux',
    env: { APPIMAGE: appImagePath },
    homeDir: home,
    runXdgMime: async () => {
      assert.fail('should not re-run xdg-mime when entry is unchanged');
    },
  });
  assert.equal(second.status, 'unchanged');
  assert.equal(second.path, first.path);
});
