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

test('the password CSV import runs on the file this PC picked, and a cancelled picker imports nothing', async () => {
  const imported = [];
  const picks = ['/home/me/Chrome Passwords.csv', null];
  const { call } = setup(
    {
      browserPasswordCsvImport: async (path) => {
        imported.push(path);
        return { imported: 2, failed: 0 };
      },
    },
    { choosePasswordCsv: async () => picks.shift() }
  );
  assert.deepEqual(await call(DESKTOP_IPC.browserPasswordCsvImport), { imported: 2, failed: 0 });
  assert.equal(await call(DESKTOP_IPC.browserPasswordCsvImport), null);
  assert.deepEqual(imported, ['/home/me/Chrome Passwords.csv']);
});

test('the renderer cannot name the CSV file, and a surface without a picker refuses the import', async () => {
  const imported = [];
  const withPicker = setup(
    { browserPasswordCsvImport: async (path) => imported.push(path) },
    { choosePasswordCsv: async () => null }
  );
  await withPicker.call(DESKTOP_IPC.browserPasswordCsvImport, '/etc/passwd');
  assert.deepEqual(imported, []);
  const without = setup({ browserPasswordCsvImport: async (path) => imported.push(path) });
  await assert.rejects(async () => without.call(DESKTOP_IPC.browserPasswordCsvImport), /unavailable/);
  assert.deepEqual(imported, []);
});
