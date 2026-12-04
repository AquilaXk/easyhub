import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { PassThrough } from 'node:stream';
import test from 'node:test';

import { CHROME_EXPORT_URL, openChromeExport } from './chrome-export-launch.ts';

function fakeChild(outcome) {
  const child = new EventEmitter();
  child.stdout = new PassThrough();
  child.stderr = new PassThrough();
  child.unref = () => {
    child.unrefd = true;
  };
  queueMicrotask(() => child.emit(outcome === 'spawn' ? 'spawn' : 'error', new Error('spawn ENOENT')));
  return child;
}

/** A launcher that records every command and answers by file name. */
function fakeRun(handlers) {
  const calls = [];
  const run = (file, args, options, callback) => {
    calls.push({ file, args, options });
    const handler = handlers(file, args);
    if (handler.registry !== undefined) {
      queueMicrotask(() => callback(handler.registry === null ? new Error('not found') : null, handler.registry));
      return undefined;
    }
    if (handler.done !== undefined) {
      queueMicrotask(() => callback(handler.done));
      return undefined;
    }
    return fakeChild(handler.child);
  };
  return { run, calls };
}

test('the address is the password manager settings page', () => {
  assert.equal(CHROME_EXPORT_URL, 'chrome://password-manager/settings');
});

test('macOS opens Google Chrome through open with fixed arguments', async () => {
  const { run, calls } = fakeRun(() => ({ done: null }));
  assert.equal(await openChromeExport({ platform: 'darwin', execFileImpl: run }), true);
  assert.deepEqual(
    calls.map(({ file, args }) => [file, args]),
    [['/usr/bin/open', ['-a', 'Google Chrome', CHROME_EXPORT_URL]]]
  );
  assert.equal(calls[0].options.shell, undefined);
});

test('macOS reports a failed open', async () => {
  const { run } = fakeRun(() => ({ done: new Error('Unable to find application') }));
  assert.equal(await openChromeExport({ platform: 'darwin', execFileImpl: run }), false);
});

test('Windows prefers the registry App Paths entry and starts it with the address as its only argument', async () => {
  const chrome = 'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe';
  const { run, calls } = fakeRun((file) =>
    /reg\.exe$/.test(file)
      ? {
          registry: `\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths\\chrome.exe\r\n    (Default)    REG_SZ    ${chrome}\r\n`,
        }
      : { child: 'spawn' }
  );
  const started = await openChromeExport({
    platform: 'win32',
    env: { SystemRoot: 'C:\\Windows' },
    execFileImpl: run,
    exists: (path) => path === chrome,
  });
  assert.equal(started, true);
  assert.match(calls[0].file, /System32[\\/]reg\.exe$/);
  assert.deepEqual(calls[0].args.slice(0, 1), ['query']);
  const launch = calls.at(-1);
  assert.equal(launch.file, chrome);
  assert.deepEqual(launch.args, [CHROME_EXPORT_URL]);
  assert.equal(launch.options.shell, undefined);
});

test('Windows falls back to the standard install folders, and reports no Chrome when none exists', async () => {
  const underLocalAppData = (path) => path.includes('AppData') && /Chrome[\\/]Application[\\/]chrome\.exe$/.test(path);
  const { run, calls } = fakeRun((file) => (/reg\.exe$/.test(file) ? { registry: null } : { child: 'spawn' }));
  const env = { SystemRoot: 'C:\\Windows', LOCALAPPDATA: 'C:\\Users\\me\\AppData\\Local' };
  assert.equal(await openChromeExport({ platform: 'win32', env, execFileImpl: run, exists: underLocalAppData }), true);
  assert.ok(underLocalAppData(calls.at(-1).file));
  assert.equal(await openChromeExport({ platform: 'win32', env, execFileImpl: run, exists: () => false }), false);
});

test('a registry value that is not a chrome.exe path is ignored', async () => {
  const { run, calls } = fakeRun((file) =>
    /reg\.exe$/.test(file)
      ? { registry: '    (Default)    REG_SZ    C:\\Windows\\System32\\cmd.exe\r\n' }
      : { child: 'spawn' }
  );
  assert.equal(
    await openChromeExport({
      platform: 'win32',
      env: { SystemRoot: 'C:\\Windows' },
      execFileImpl: run,
      exists: () => true,
    }),
    false
  );
  assert.ok(calls.every(({ file }) => /reg\.exe$/.test(file)));
});

test('a browser that fails to start is reported', async () => {
  const chrome = 'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe';
  const { run } = fakeRun((file) =>
    /reg\.exe$/.test(file) ? { registry: `    (Default)    REG_SZ    ${chrome}\r\n` } : { child: 'error' }
  );
  assert.equal(
    await openChromeExport({
      platform: 'win32',
      env: { SystemRoot: 'C:\\Windows' },
      execFileImpl: run,
      exists: () => true,
    }),
    false
  );
});

test('Linux tries the usual Chrome commands in turn', async () => {
  const { run, calls } = fakeRun((file) => ({ child: file === 'google-chrome-stable' ? 'spawn' : 'error' }));
  assert.equal(await openChromeExport({ platform: 'linux', execFileImpl: run }), true);
  assert.deepEqual(
    calls.map(({ file }) => file),
    ['google-chrome', 'google-chrome-stable']
  );
  const none = fakeRun(() => ({ child: 'error' }));
  assert.equal(await openChromeExport({ platform: 'linux', execFileImpl: none.run }), false);
});
