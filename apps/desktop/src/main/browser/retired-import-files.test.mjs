import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import { removeRetiredCookieImportFiles, RETIRED_COOKIE_IMPORT_FILES } from './retired-import-files.ts';

function dataDir(t) {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-retired-import-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

test('the retired cookie import files go, once and again, and the vault, history and other files stay', async (t) => {
  const dir = dataDir(t);
  for (const name of ['browser-app-bound-key.bin', 'browser-cookie-auto-import.json', 'browser-cookie-sign-out-scopes.json']) {
    writeFileSync(join(dir, name), 'old');
  }
  mkdirSync(join(dir, 'browser-import-backups'));
  writeFileSync(join(dir, 'browser-import-backups', 'cookies-1.bin'), 'sealed');
  const kept = ['browser-password-vault.bin', 'browser-password-vault.bin.bak', 'browser-imported-history.json', 'config.json'];
  for (const name of kept) writeFileSync(join(dir, name), 'keep');

  await removeRetiredCookieImportFiles(dir);
  for (const name of RETIRED_COOKIE_IMPORT_FILES) assert.equal(existsSync(join(dir, name)), false, name);
  assert.deepEqual(readdirSync(dir).sort(), [...kept].sort());
  await removeRetiredCookieImportFiles(dir);
  assert.deepEqual(readdirSync(dir).sort(), [...kept].sort());
});

test('a missing data folder or a path that cannot be removed never rejects', async (t) => {
  const dir = dataDir(t);
  await removeRetiredCookieImportFiles(join(dir, 'missing'));
  // A file where the folder belongs: every removal fails with ENOTDIR.
  const notADirectory = join(dir, 'file');
  writeFileSync(notADirectory, 'x');
  await removeRetiredCookieImportFiles(notADirectory);
  assert.equal(existsSync(notADirectory), true);
});
