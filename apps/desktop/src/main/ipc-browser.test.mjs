import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import test from 'node:test';

import { DESKTOP_IPC } from '../shared/contract.ts';
import { registerBrowserIpc } from './ipc-browser.ts';

function setup(overrides = {}, options = {}) {
  const handlers = new Map();
  const calls = [];
  const browserHost = {
    releaseSession: (id) => calls.push(['release', id]),
    browserPageFrame: async (id) => {
      calls.push(['frame', id]);
      return { id };
    },
    browserPageControl: async (id) => {
      calls.push(['control', id]);
    },
    browserPageMetadata: async (id) => ({ id }),
    ...overrides,
  };
  registerBrowserIpc({ handle: (channel, fn) => handlers.set(channel, fn), browserHost, ...options });
  const sender = new EventEmitter();
  return { call: (channel, ...args) => handlers.get(channel)({ sender }, ...args), calls, sender };
}

test('a released main page is never recreated by a late frame, control or metadata request', async () => {
  const { call, calls } = setup();
  const id = 'main-browser-a';
  await call(DESKTOP_IPC.browserPageFrame, id);
  await call(DESKTOP_IPC.browserReleasePage, id);
  for (const channel of [DESKTOP_IPC.browserPageFrame, DESKTOP_IPC.browserPageMetadata]) {
    await assert.rejects(async () => call(channel, id), /closed/);
  }
  await assert.rejects(
    async () => call(DESKTOP_IPC.browserPageControl, id, { type: 'reload', documentId: 'd' }),
    /closed/
  );
  assert.deepEqual(calls, [
    ['frame', id],
    ['release', id],
  ]);
  // Other pages are unaffected.
  await call(DESKTOP_IPC.browserPageFrame, 'main-browser-b');
});

test('a request that was creating the page when it was released drops the page it made', async () => {
  let finish;
  const gate = new Promise((resolve) => (finish = resolve));
  const { call, calls } = setup({
    browserPageFrame: async (id) => {
      await gate;
      calls.push(['frame', id]);
    },
  });
  const id = 'main-browser-c';
  const pending = call(DESKTOP_IPC.browserPageFrame, id);
  await call(DESKTOP_IPC.browserReleasePage, id);
  finish();
  await assert.rejects(pending, /closed/);
  assert.deepEqual(calls, [
    ['release', id],
    ['frame', id],
    ['release', id],
  ]);
});

test('a released page id is forgotten once the renderer that released it is gone', async () => {
  const { call, sender } = setup();
  const id = 'main-browser-d';
  await call(DESKTOP_IPC.browserReleasePage, id);
  await assert.rejects(async () => call(DESKTOP_IPC.browserPageFrame, id), /closed/);
  sender.emit('destroyed');
  await call(DESKTOP_IPC.browserPageFrame, id);
});

test("a password import step reaches the host as a checked command with this PC's picker", async () => {
  const seen = [];
  const choose = async () => '/home/me/Chrome Passwords.csv';
  const { call } = setup(
    {
      browserPasswordImport: async (command, chooseFile) => {
        seen.push([command, chooseFile === choose]);
        return { file: null };
      },
    },
    { choosePasswordCsv: choose }
  );
  await call(DESKTOP_IPC.browserPasswordImport, { kind: 'pick-file', path: '/etc/passwd', extra: 1 });
  await call(DESKTOP_IPC.browserPasswordImport, {
    kind: 'import-file',
    token: 'a'.repeat(32),
    deleteAfter: true,
    path: '/etc/passwd',
  });
  assert.deepEqual(seen, [
    [{ kind: 'pick-file' }, true],
    [{ kind: 'import-file', token: 'a'.repeat(32), deleteAfter: true }, true],
  ]);
});

test('malformed password import commands never reach the host', async () => {
  const seen = [];
  const { call } = setup(
    { browserPasswordImport: async (command) => seen.push(command) },
    { choosePasswordCsv: async () => null }
  );
  for (const bad of [
    undefined,
    null,
    [],
    'close',
    { kind: 'delete-everything' },
    { kind: 'import-file', token: 'not-hex', deleteAfter: true },
    { kind: 'import-file', token: 'a'.repeat(32) },
    { kind: 'resolve-conflicts', overwrite: 'yes' },
    { kind: 'use-dropped-file', path: '' },
    { kind: 'use-dropped-file', path: 'a\0b' },
    { kind: 'use-dropped-file', path: 'x'.repeat(5000) },
    { kind: 'use-dropped-file', path: 7 },
  ]) {
    await assert.rejects(async () => call(DESKTOP_IPC.browserPasswordImport, bad), TypeError, JSON.stringify(bad));
  }
  assert.deepEqual(seen, []);
});

test('a surface without a picker refuses the password import', async () => {
  const seen = [];
  const without = setup({ browserPasswordImport: async (command) => seen.push(command) });
  await assert.rejects(async () => without.call(DESKTOP_IPC.browserPasswordImport, { kind: 'close' }), /unavailable/);
  assert.deepEqual(seen, []);
});
