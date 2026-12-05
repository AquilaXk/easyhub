import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  renameSync,
  rmSync,
  symlinkSync,
  truncateSync,
  utimesSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import { CSV_MAX_BYTES } from './password-csv.ts';
import {
  deletePasswordCsvFile,
  FILE_TIME_SLACK_MS,
  inspectPasswordCsvFile,
  isUnsafeWindowsPath,
  PasswordCsvFileError,
  predatesFlow,
  readPasswordCsvFile,
} from './password-csv-file.ts';

const EXPORT = 'name,url,username,password,note\nsite,https://a.test/,user,secret-pw,\n';

function workspace(t) {
  const root = mkdtempSync(join(tmpdir(), 'easyhub-csv-file-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  return {
    root,
    file: (name, text = EXPORT) => {
      const path = join(root, name);
      writeFileSync(path, text);
      return path;
    },
  };
}

const refused = (pattern) => (error) => error instanceof PasswordCsvFileError && pattern.test(error.message);

test('a regular export is inspected without trusting its name', async (t) => {
  const w = workspace(t);
  const info = await inspectPasswordCsvFile(w.file('비밀번호 내보내기 (1).csv'));
  assert.equal(info.name, '비밀번호 내보내기 (1).csv');
  assert.equal(info.format, 'chrome');
  assert.equal(info.size, Buffer.byteLength(EXPORT));
  const odd = await inspectPasswordCsvFile(w.file('notes.txt'));
  assert.equal(odd.format, 'chrome', 'the header decides, not the extension');
});

test('a symlink to a real export is refused', { skip: process.platform === 'win32' }, async (t) => {
  const w = workspace(t);
  const target = w.file('real.csv');
  const link = join(w.root, 'link.csv');
  symlinkSync(target, link);
  await assert.rejects(inspectPasswordCsvFile(link), refused(/regular file/));
});

test('a folder and a named pipe are refused without being opened', {
  skip: process.platform === 'win32',
}, async (t) => {
  const w = workspace(t);
  mkdirSync(join(w.root, 'folder.csv'));
  await assert.rejects(inspectPasswordCsvFile(join(w.root, 'folder.csv')), refused(/regular file/));
  const fifo = join(w.root, 'pipe.csv');
  execFileSync('mkfifo', [fifo]);
  await assert.rejects(inspectPasswordCsvFile(fifo), refused(/regular file/));
});

test('a missing path is refused with no path in the message', async (t) => {
  const w = workspace(t);
  await assert.rejects(inspectPasswordCsvFile(join(w.root, 'nope.csv')), (error) => {
    assert.ok(error instanceof PasswordCsvFileError);
    assert.ok(!error.message.includes(w.root));
    return true;
  });
});

test('a file written before the flow started is not the new export', async (t) => {
  const w = workspace(t);
  const path = w.file('old.csv');
  const started = Date.now();
  const past = new Date(started - 60_000);
  utimesSync(path, past, past);
  await assert.rejects(inspectPasswordCsvFile(path, { notBefore: started }), refused(/older than this import/));
  assert.equal((await inspectPasswordCsvFile(path, { notBefore: started - 120_000 })).format, 'chrome');
  const fresh = w.file('fresh.csv');
  assert.equal((await inspectPasswordCsvFile(fresh, { notBefore: started - 1_000 })).name, 'fresh.csv');
});

test('a file time a coarse clock put a few ms before the start still counts, an older one does not', async (t) => {
  const w = workspace(t);
  const path = w.file('coarse.csv');
  const started = Date.now();
  const lagged = new Date(started - FILE_TIME_SLACK_MS / 5);
  utimesSync(path, lagged, lagged);
  assert.equal((await inspectPasswordCsvFile(path, { notBefore: started })).name, 'coarse.csv');
  const past = new Date(started - FILE_TIME_SLACK_MS * 4);
  utimesSync(path, past, past);
  await assert.rejects(inspectPasswordCsvFile(path, { notBefore: started }), refused(/older than this import/));
});

test('predatesFlow: no birth time falls back to the modification time, a reported birth time still counts', () => {
  const start = 1_000_000;
  const slack = FILE_TIME_SLACK_MS;
  // Birth time unavailable (0), as on Linux kernels or container filesystems without statx btime.
  assert.equal(predatesFlow(start + 5, 0, start), false);
  assert.equal(predatesFlow(start - 1, 0, start), false, 'a coarse mtime just before the start is tolerated');
  assert.equal(predatesFlow(start - slack, 0, start), false, 'the tolerance edge is inclusive');
  assert.equal(predatesFlow(start - slack - 1, 0, start), true);
  // A file that already existed (old birth time) stays refused even when its mtime is fresh.
  assert.equal(predatesFlow(start + 5, start - slack - 1, start), true);
  assert.equal(predatesFlow(start + 5, start - 1, start), false);
  // A birth time of exactly 0 means unknown, not ancient.
  assert.equal(predatesFlow(start, 0, start), false);
});

test('a file over the size cap is refused, one at the cap passes the size check', async (t) => {
  const w = workspace(t);
  const big = w.file('big.csv');
  truncateSync(big, CSV_MAX_BYTES + 1);
  await assert.rejects(inspectPasswordCsvFile(big), refused(/too large/));
  const atCap = w.file('cap.csv');
  truncateSync(atCap, CSV_MAX_BYTES);
  // The sparse tail is NULs after the header, so the head still names a format.
  assert.equal((await inspectPasswordCsvFile(atCap)).format, 'chrome');
});

test('a file that is not an export is refused by its header', async (t) => {
  const w = workspace(t);
  await assert.rejects(inspectPasswordCsvFile(w.file('a.csv', 'a,b,c\n1,2,3\n')), refused(/not a password export/));
  await assert.rejects(inspectPasswordCsvFile(w.file('b.csv', '')), refused(/not a password export/));
  await assert.rejects(
    inspectPasswordCsvFile(w.file('c.csv', Buffer.from([0xff, 0xfe, 0x00, 0x01]))),
    refused(/not a password export/)
  );
});

test('reading returns the bytes of the inspected file and refuses a swapped one', async (t) => {
  const w = workspace(t);
  const path = w.file('export.csv');
  const info = await inspectPasswordCsvFile(path);
  assert.equal((await readPasswordCsvFile(info)).toString('utf8'), EXPORT);
  const other = w.file('other.csv', EXPORT.replace('secret-pw', 'other-pw'));
  renameSync(other, path);
  await assert.rejects(readPasswordCsvFile(info), refused(/changed after it was checked/));
});

test('reading refuses a file that grew past the cap after it was inspected', async (t) => {
  const w = workspace(t);
  const path = w.file('grow.csv');
  const info = await inspectPasswordCsvFile(path);
  truncateSync(path, CSV_MAX_BYTES + 1);
  await assert.rejects(readPasswordCsvFile(info), refused(/too large/));
});

test('reading a link that replaced the file is refused', { skip: process.platform === 'win32' }, async (t) => {
  const w = workspace(t);
  const path = w.file('export.csv');
  const info = await inspectPasswordCsvFile(path);
  const target = w.file('target.csv');
  rmSync(path);
  symlinkSync(target, path);
  await assert.rejects(readPasswordCsvFile(info), refused(/regular file/));
});

test('delete removes the file that was read and leaves a swapped one', async (t) => {
  const w = workspace(t);
  const path = w.file('export.csv');
  const info = await inspectPasswordCsvFile(path);
  assert.equal(await deletePasswordCsvFile(info), true);
  assert.equal(existsSync(path), false);

  const second = w.file('second.csv');
  const secondInfo = await inspectPasswordCsvFile(second);
  const decoy = w.file('decoy.csv', 'precious,data\n');
  renameSync(decoy, second);
  assert.equal(await deletePasswordCsvFile(secondInfo), false, 'a different file now sits at the path');
  assert.equal(existsSync(second), true);
});

test('delete leaves a link that replaced the file and reports a missing file as not deleted', {
  skip: process.platform === 'win32',
}, async (t) => {
  const w = workspace(t);
  const path = w.file('export.csv');
  const info = await inspectPasswordCsvFile(path);
  const target = w.file('keep.csv', 'keep me\n');
  rmSync(path);
  symlinkSync(target, path);
  assert.equal(await deletePasswordCsvFile(info), false);
  assert.equal(existsSync(target), true);
  rmSync(path);
  assert.equal(await deletePasswordCsvFile(info), false);
});

test('delete leaves a file whose size or modification time changed since it was read', async (t) => {
  const w = workspace(t);
  const grown = w.file('grown.csv');
  const grownInfo = await inspectPasswordCsvFile(grown);
  appendFileSync(grown, 'name,url,username,password\n');
  assert.equal(await deletePasswordCsvFile(grownInfo), false);
  assert.equal(existsSync(grown), true);

  const touched = w.file('touched.csv');
  const touchedInfo = await inspectPasswordCsvFile(touched);
  const later = new Date(touchedInfo.mtimeMs + 60_000);
  utimesSync(touched, later, later);
  assert.equal(await deletePasswordCsvFile(touchedInfo), false);
  assert.equal(existsSync(touched), true);
});

test('delete refuses a file whose filesystem reports no inode', async (t) => {
  const w = workspace(t);
  const path = w.file('export.csv');
  const info = await inspectPasswordCsvFile(path);
  assert.equal(await deletePasswordCsvFile({ ...info, ino: 0n }), false);
  assert.equal(existsSync(path), true);
});

test('Windows paths that reach a share, a device or a stream are unsafe; plain drive paths are not', () => {
  for (const path of [
    '\\\\server\\share\\export.csv',
    '\\\\?\\C:\\Users\\me\\export.csv',
    '\\\\.\\COM1',
    '//server/share/export.csv',
    'export.csv',
    '\\Users\\me\\export.csv',
    'C:\\Users\\me\\CON.csv',
    'C:\\Users\\me\\nul',
    'C:\\Users\\me\\export.csv:stream',
  ]) {
    assert.equal(isUnsafeWindowsPath(path), true, path);
  }
  for (const path of ['C:\\Users\\me\\Downloads\\Chrome Passwords.csv', 'd:/exports/비밀번호.csv']) {
    assert.equal(isUnsafeWindowsPath(path), false, path);
  }
});
