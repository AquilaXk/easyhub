import assert from 'node:assert/strict';
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  renameSync,
  rmSync,
  symlinkSync,
  truncateSync,
  writeFileSync,
} from 'node:fs';
import { registerHooks } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

registerHooks({
  resolve(specifier, context, next) {
    return specifier === 'electron'
      ? {
          url: 'data:text/javascript,export const app={getPath:()=>"",isPackaged:false};export const safeStorage={isEncryptionAvailable:()=>true,encryptString:(s)=>Buffer.from(s),decryptString:(b)=>String(b)};',
          shortCircuit: true,
        }
      : next(specifier, context);
  },
});
const { CredentialVault } = await import('./credential-vault.ts');
const { PasswordImportFlow } = await import('./password-import-flow.ts');
const { CSV_MAX_BYTES } = await import('./password-csv.ts');

const seal = (text) => Buffer.from(text, 'utf8').reverse();
const unseal = (buffer) => Buffer.from(buffer).reverse().toString('utf8');
const EXPORT =
  'name,url,username,password,note\nsite,https://a.test/,alice,csv-pw,\nsite,https://b.test/,bob,csv-pw-b,\n';
const none = async () => null;

function setup(t, { downloads = 'Downloads', vaultOverride, guide } = {}) {
  const root = mkdtempSync(join(tmpdir(), 'easyhub-flow-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const downloadsDirectory = join(root, downloads);
  mkdirSync(downloadsDirectory, { recursive: true });
  const real = new CredentialVault({ userDataDirectory: join(root, 'data'), seal, unseal });
  mkdirSync(join(root, 'data'));
  const vault = vaultOverride ? vaultOverride(real) : real;
  const flow = new PasswordImportFlow({
    downloadsDirectory,
    vault,
    seal,
    unseal,
    encryptionAvailable: () => true,
    openChrome: async () => true,
    env: {},
    ...(guide ? { guide } : {}),
  });
  t.after(() => flow.close());
  const file = (name, text = EXPORT) => {
    const path = join(downloadsDirectory, name);
    writeFileSync(path, text);
    return path;
  };
  const pick = async (path) => (await flow.run({ kind: 'pick-file' }, async () => path)).file;
  return { root, flow, vault: real, file, pick, downloadsDirectory };
}

test('the guide reports a synced Downloads folder and the Chrome address', async (t) => {
  const { flow } = setup(t, { downloads: 'OneDrive' });
  assert.deepEqual(await flow.run({ kind: 'guide-start' }, none), { syncedFolder: true });
  assert.deepEqual(await flow.run({ kind: 'guide-status' }, none), { state: 'waiting' });
  assert.deepEqual(await flow.run({ kind: 'open-chrome' }, none), {
    opened: true,
    address: 'chrome://password-manager/settings',
  });
  assert.deepEqual(await flow.run({ kind: 'close' }, none), {});
  assert.deepEqual(await flow.run({ kind: 'guide-status' }, none), { state: 'idle' });
  const plain = setup(t);
  assert.deepEqual(await plain.flow.run({ kind: 'guide-start' }, none), { syncedFolder: false });
});

test('a failed Chrome launch is reported with the address to copy', async (t) => {
  const { root } = setup(t);
  const failing = new PasswordImportFlow({
    downloadsDirectory: root,
    vault: new CredentialVault({ userDataDirectory: root, seal, unseal }),
    seal,
    unseal,
    encryptionAvailable: () => true,
    openChrome: async () => false,
  });
  assert.deepEqual(await failing.run({ kind: 'open-chrome' }, none), {
    opened: false,
    address: 'chrome://password-manager/settings',
  });
});

test('a synthetic Chrome export appears in Downloads, is found by the real watcher, imported and deleted', async (t) => {
  const { flow, downloadsDirectory, vault } = setup(t, { guide: { debounceMs: 10, settleMs: 10 } });
  assert.deepEqual(await flow.run({ kind: 'guide-start' }, none), { syncedFolder: false });
  await new Promise((resolve) => setTimeout(resolve, 50));
  const partial = join(downloadsDirectory, 'Chrome Passwords.csv.crdownload');
  const file = join(downloadsDirectory, 'Chrome Passwords.csv');
  writeFileSync(
    partial,
    [
      'name,url,username,password,note',
      'site,https://a.test/login,alice,"p,w",note',
      'site,https://b.test/,bob,csv-pw-b,',
      '',
    ].join('\r\n')
  );
  renameSync(partial, file);
  let candidate;
  const deadline = Date.now() + 5_000;
  while (Date.now() < deadline) {
    const status = await flow.run({ kind: 'guide-status' }, none);
    if (status.state === 'found' && status.candidate) {
      candidate = status.candidate;
      break;
    }
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  assert.ok(candidate, 'the guide found the renamed export');
  assert.equal(candidate.name, 'Chrome Passwords.csv');
  assert.ok(!JSON.stringify(candidate).includes(downloadsDirectory), 'the path never leaves main');
  const result = await flow.run({ kind: 'import-file', token: candidate.token, deleteAfter: true }, none);
  assert.deepEqual(result, {
    format: 'chrome',
    added: 2,
    unchanged: 0,
    conflicts: 0,
    malformed: 0,
    deletion: 'deleted',
    canUndo: true,
  });
  assert.equal(existsSync(file), false);
  assert.deepEqual((await vault.list()).map((row) => [row.origin, row.username, row.source]).sort(), [
    ['https://a.test', 'alice', 'csv'],
    ['https://b.test', 'bob', 'csv'],
  ]);
});

test('a picked file is checked, then imported once by its token, and deleted when asked', async (t) => {
  const { flow, file, pick, vault } = setup(t);
  const path = file('Chrome Passwords.csv');
  assert.equal(await pick(null), null, 'a cancelled picker gives no file');
  const picked = await pick(path);
  assert.equal(picked.name, 'Chrome Passwords.csv');
  assert.ok(!JSON.stringify(picked).includes(path));
  const result = await flow.run({ kind: 'import-file', token: picked.token, deleteAfter: true }, none);
  assert.deepEqual(result, {
    format: 'chrome',
    added: 2,
    unchanged: 0,
    conflicts: 0,
    malformed: 0,
    deletion: 'deleted',
    canUndo: true,
  });
  assert.equal(existsSync(path), false);
  assert.equal((await vault.list()).length, 2);
  await assert.rejects(
    flow.run({ kind: 'import-file', token: picked.token, deleteAfter: false }, none),
    /no longer available/
  );
});

test('the file stays when the person did not ask to delete it', async (t) => {
  const { flow, file, pick } = setup(t);
  const path = file('keep.csv');
  const picked = await pick(path);
  assert.equal(
    (await flow.run({ kind: 'import-file', token: picked.token, deleteAfter: false }, none)).deletion,
    'not-requested'
  );
  assert.equal(existsSync(path), true);
});

test('a file swapped for another one after it was read is not deleted', async (t) => {
  let swap = () => {};
  const { flow, file, pick, downloadsDirectory } = setup(t, {
    vaultOverride: (real) => ({
      mergeImportTracked: async (...args) => {
        swap();
        return real.mergeImportTracked(...args);
      },
      revertImport: (...args) => real.revertImport(...args),
    }),
  });
  const path = file('export.csv');
  const decoy = join(downloadsDirectory, 'decoy.csv');
  writeFileSync(decoy, "the person's other file\n");
  swap = () => renameSync(decoy, path);
  const picked = await pick(path);
  const result = await flow.run({ kind: 'import-file', token: picked.token, deleteAfter: true }, none);
  assert.equal(result.added, 2);
  assert.equal(result.deletion, 'kept');
  assert.equal(readFileSync(path, 'utf8'), "the person's other file\n");
});

test('a dropped file goes through the same checks as a picked one and every refusal reads the same', {
  skip: process.platform === 'win32',
}, async (t) => {
  const { flow, file, root } = setup(t);
  const drop = (path) => flow.run({ kind: 'use-dropped-file', path }, none);
  assert.equal((await drop(file('dropped.csv'))).file.name, 'dropped.csv');
  const real = join(root, 'real.csv');
  writeFileSync(real, EXPORT);
  symlinkSync(real, join(root, 'link.csv'));
  const big = file('big.csv');
  truncateSync(big, CSV_MAX_BYTES + 1);
  const messages = new Set();
  for (const path of [
    join(root, 'link.csv'),
    root,
    file('wrong.csv', 'a,b\n1,2\n'),
    big,
    join(root, 'missing.csv'),
    '',
    'x'.repeat(5000),
    'a\0b',
    42,
    null,
  ]) {
    await assert.rejects(drop(path), (error) => {
      messages.add(error.message);
      assert.ok(!String(error.message).includes(root));
      return true;
    });
  }
  assert.equal(messages.size, 1, 'one message for a missing file and a file that is not an export');
});

test('on Windows a dropped UNC, device or extended path is refused before it is touched', async (t) => {
  const { root } = setup(t);
  const touched = [];
  const flow = new PasswordImportFlow({
    downloadsDirectory: root,
    vault: new CredentialVault({ userDataDirectory: root, seal, unseal }),
    seal,
    unseal,
    encryptionAvailable: () => true,
    platform: 'win32',
    guide: {
      inspect: async (path) => {
        touched.push(path);
        throw new Error('inspected');
      },
    },
  });
  for (const path of [
    '\\\\server\\share\\export.csv',
    '\\\\?\\C:\\export.csv',
    '\\\\.\\PhysicalDrive0',
    'C:\\Users\\me\\COM1.csv',
    'relative.csv',
  ]) {
    await assert.rejects(flow.run({ kind: 'use-dropped-file', path }, none), /cannot be imported/, path);
  }
  assert.deepEqual(touched, []);
});

test('a file edited in place after it was read is not deleted', async (t) => {
  let edit = () => {};
  const { flow, file, pick } = setup(t, {
    vaultOverride: (real) => ({
      mergeImportTracked: async (...args) => {
        edit();
        return real.mergeImportTracked(...args);
      },
      revertImport: (...args) => real.revertImport(...args),
    }),
  });
  const path = file('export.csv');
  edit = () => appendFileSync(path, 'extra,https://c.test/,carol,pw,\n');
  const picked = await pick(path);
  const result = await flow.run({ kind: 'import-file', token: picked.token, deleteAfter: true }, none);
  assert.equal(result.deletion, 'kept');
  assert.equal(existsSync(path), true);
});

test('logins that differ wait, are overwritten only on request, and the import can be undone', async (t) => {
  const { flow, file, pick, vault } = setup(t);
  await vault.upsert({ origin: 'https://a.test', username: 'alice', password: 'old-pw', source: 'manual' });
  const picked = await pick(file('export.csv'));
  const result = await flow.run({ kind: 'import-file', token: picked.token, deleteAfter: false }, none);
  assert.deepEqual([result.added, result.unchanged, result.conflicts], [1, 0, 1]);
  assert.deepEqual(await flow.run({ kind: 'resolve-conflicts', overwrite: true }, none), {
    overwritten: 1,
    canUndo: true,
  });
  assert.deepEqual(await flow.run({ kind: 'undo' }, none), { removed: 1, restored: 1 });
  assert.deepEqual(
    (await vault.list()).map((row) => [row.username, row.source]),
    [['alice', 'manual']]
  );
});

test('closing the dialog drops the tokens and what could be undone', async (t) => {
  const { flow, file, pick } = setup(t);
  const picked = await pick(file('export.csv'));
  await flow.run({ kind: 'close' }, none);
  await assert.rejects(
    flow.run({ kind: 'import-file', token: picked.token, deleteAfter: false }, none),
    /no longer available/
  );
  assert.deepEqual(await flow.run({ kind: 'undo' }, none), { removed: 0, restored: 0 });
});

test('an import refuses to run without credential encryption', async (t) => {
  const { root, file } = setup(t);
  const flow = new PasswordImportFlow({
    downloadsDirectory: root,
    vault: new CredentialVault({ userDataDirectory: root, seal, unseal }),
    seal,
    unseal,
    encryptionAvailable: () => false,
  });
  const path = file('export.csv');
  const { file: picked } = await flow.run({ kind: 'pick-file' }, async () => path);
  await assert.rejects(
    flow.run({ kind: 'import-file', token: picked.token, deleteAfter: false }, none),
    /encryption is unavailable/
  );
});
