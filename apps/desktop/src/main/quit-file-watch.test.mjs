import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import { QUIT_REQUEST_FILENAME, watchQuitRequestFile } from './quit-file-watch.ts';
import { createDesktopQuitSequence } from './quit-sequence.ts';

test('quit-file-watch.ts contains zero synchronous fs calls on the main thread', () => {
  const sourcePath = fileURLToPath(new URL('./quit-file-watch.ts', import.meta.url));
  const source = readFileSync(sourcePath, 'utf8');
  assert.equal(/\b(statSync|existsSync|lstatSync|readdirSync|accessSync)\s*\(/.test(source), false);
});

function awaitWithKeepAlive(promise, timeoutMs = 5_000) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`timed out after ${timeoutMs}ms`)), timeoutMs);
    promise.then(
      (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      (error) => {
        clearTimeout(timer);
        reject(error);
      }
    );
  });
}

test('watchQuitRequestFile triggers once via async fs.watch when sentinel file appears', async (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-quit-watch-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));

  let triggers = 0;
  let resolveTriggered;
  const triggered = new Promise((resolve) => {
    resolveTriggered = resolve;
  });

  const handle = watchQuitRequestFile({
    directory: dir,
    fallbackIntervalMs: 150,
    onQuitRequest: () => {
      triggers += 1;
      resolveTriggered();
    },
  });
  t.after(() => handle.stop());

  await new Promise((resolve) => setTimeout(resolve, 25));
  writeFileSync(join(dir, QUIT_REQUEST_FILENAME), 'quit\n');
  await awaitWithKeepAlive(triggered);

  assert.equal(triggers, 1);
  assert.equal(handle.stopped, true);
});

test('watchQuitRequestFile falls back cleanly to async stat polling when fs.watch throws', async (t) => {
  let exists = false;
  let statCalls = 0;
  let triggers = 0;
  let resolveTriggered;
  const triggered = new Promise((resolve) => {
    resolveTriggered = resolve;
  });

  const handle = watchQuitRequestFile({
    filePath: '/nonexistent-dir/quit-request',
    fallbackIntervalMs: 30,
    watchImpl: () => {
      throw new Error('ENOSPC: watch unavailable');
    },
    statImpl: async () => {
      statCalls += 1;
      if (!exists) {
        const err = new Error('ENOENT');
        err.code = 'ENOENT';
        throw err;
      }
      return { isFile: () => true };
    },
    onQuitRequest: () => {
      triggers += 1;
      resolveTriggered();
    },
  });
  t.after(() => handle.stop());

  setTimeout(() => {
    exists = true;
  }, 40);

  await awaitWithKeepAlive(triggered);
  assert.equal(triggers, 1);
  assert.ok(statCalls >= 2);
  assert.equal(handle.stopped, true);
});

test('watchQuitRequestFile.stop cancels pending probes and prevents triggering', async () => {
  let triggers = 0;
  const handle = watchQuitRequestFile({
    filePath: '/tmp/never-triggers-quit-request',
    fallbackIntervalMs: 25,
    watchImpl: () => {
      throw new Error('disabled');
    },
    statImpl: async () => {
      await new Promise((resolve) => setTimeout(resolve, 30));
      return {};
    },
    onQuitRequest: () => {
      triggers += 1;
    },
  });

  handle.stop();
  assert.equal(handle.stopped, true);
  await new Promise((resolve) => setTimeout(resolve, 60));
  assert.equal(triggers, 0);
});

test('createDesktopQuitSequence stops an attached quitFileWatch when quit begins', async () => {
  let stopped = 0;
  const sequence = createDesktopQuitSequence({
    windows: () => [],
    quitFileWatch: {
      stop: () => {
        stopped += 1;
      },
    },
    teardown: async () => {},
    exit: () => {},
    relaunch: () => {},
  });

  await sequence.begin();
  assert.equal(stopped, 1);
});
