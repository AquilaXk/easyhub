import assert from 'node:assert/strict';
import test from 'node:test';

import { isSyncedFolder } from './synced-folder.ts';

test('cloud-synced Downloads folders are recognised', () => {
  for (const path of [
    'C:\\Users\\me\\OneDrive\\Downloads',
    'C:\\Users\\me\\OneDrive - Contoso\\Downloads',
    '/Users/me/Library/Mobile Documents/com~apple~CloudDocs/Downloads',
    '/Users/me/Library/CloudStorage/GoogleDrive-me@example.test/My Drive/Downloads',
    '/Users/me/Dropbox/Downloads',
    '/Users/me/Dropbox (Personal)/Downloads',
    'D:\\Google Drive\\Downloads',
    '/home/me/GoogleDrive/Downloads',
    '/Users/me/iCloud Drive/Downloads',
  ]) {
    assert.equal(isSyncedFolder(path, {}), true, path);
  }
});

test('the OneDrive environment roots count even when the folder has been renamed', () => {
  const env = { OneDriveCommercial: 'D:\\Sync\\Work', OneDrive: 'D:\\Sync\\Personal\\' };
  assert.equal(isSyncedFolder('d:\\sync\\work\\Downloads', env), true);
  assert.equal(isSyncedFolder('D:\\Sync\\Personal\\Downloads', env), true);
  assert.equal(isSyncedFolder('D:\\Sync\\Other\\Downloads', env), false);
});

test('ordinary folders and look-alike names are not flagged', () => {
  for (const path of [
    '/Users/me/Downloads',
    'C:\\Users\\me\\Downloads',
    '/home/me/onedrivefoo/Downloads',
    '/home/me/mydropbox/Downloads',
  ]) {
    assert.equal(isSyncedFolder(path, {}), false, path);
  }
});
