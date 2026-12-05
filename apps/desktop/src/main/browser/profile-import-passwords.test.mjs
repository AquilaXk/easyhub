// The password half of the import service end to end, on synthetic Chrome files: a Login Data database built here,
// a key made here and a fake Windows data protection. The vault is sealed by a reversible stand-in for the keychain.
import assert from 'node:assert/strict';
import { createCipheriv, pbkdf2Sync, randomBytes } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import test from 'node:test';

registerHooks({
  resolve(specifier, context, next) {
    return specifier === 'electron'
      ? {
          url:
            'data:text/javascript,export const app={getPath:()=>"",isPackaged:false};' +
            'export const safeStorage={isEncryptionAvailable:()=>true,' +
            'encryptString:(s)=>Buffer.from(s,"utf8").reverse(),' +
            'decryptString:(b)=>Buffer.from(b).reverse().toString("utf8")};',
          shortCircuit: true,
        }
      : next(specifier, context);
  },
});
const { BrowserProfileImportService } = await import('./profile-import.ts');
const { CredentialVault } = await import('./credential-vault.ts');

const MAGIC = Buffer.from([0x01, 0x00, 0x00, 0x00, 0xd0, 0x8c, 0x9d, 0xdf]);
const fakeDpapi = async (blobs) =>
  blobs.map((blob) => (blob.subarray(0, 8).equals(MAGIC) ? Buffer.from(blob.subarray(8)) : undefined));

const sealV10 = (key, password) => {
  const nonce = randomBytes(12);
  const cipher = createCipheriv('aes-256-gcm', key, nonce, { authTagLength: 16 });
  const body = Buffer.concat([cipher.update(password, 'utf8'), cipher.final()]);
  return Buffer.concat([Buffer.from('v10'), nonce, body, cipher.getAuthTag()]);
};

function setup(t) {
  const root = mkdtempSync(join(tmpdir(), 'easyhub-import-passwords-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const chromeUserData = join(root, 'Chrome', 'User Data');
  const profile = join(chromeUserData, 'Default');
  const data = join(root, 'EasyHub');
  const temp = join(root, 'Temp');
  for (const dir of [profile, data, temp]) mkdirSync(dir, { recursive: true });
  const chromeExecutable = join(root, 'chrome.exe');
  writeFileSync(chromeExecutable, '');
  const key = randomBytes(32);
  writeFileSync(
    join(chromeUserData, 'Local State'),
    JSON.stringify({
      os_crypt: { encrypted_key: Buffer.concat([Buffer.from('DPAPI'), MAGIC, key]).toString('base64') },
      profile: { info_cache: { Default: { name: 'Person 1' } } },
    })
  );
  const logins = new DatabaseSync(join(profile, 'Login Data'));
  logins.exec(`CREATE TABLE logins (origin_url VARCHAR NOT NULL, username_value VARCHAR, password_value BLOB,
    date_created INTEGER NOT NULL DEFAULT 0, date_last_used INTEGER NOT NULL DEFAULT 0, blacklisted_by_user INTEGER NOT NULL DEFAULT 0)`);
  const add = logins.prepare('INSERT INTO logins (origin_url, username_value, password_value) VALUES (?, ?, ?)');
  add.run('https://v10.example.test/', 'alice', sealV10(key, 'pw-v10'));
  add.run('https://old.example.test/', 'bob', Buffer.concat([MAGIC, Buffer.from('pw-legacy')]));
  add.run('https://locked.example.test/', 'carol', Buffer.concat([Buffer.from('v20'), randomBytes(40)]));
  add.run('https://locked2.example.test/', 'dave', Buffer.concat([Buffer.from('v20'), randomBytes(40)]));
  add.run('https://damaged.example.test/', 'erin', Buffer.concat([Buffer.from('v10'), randomBytes(8)]));
  add.run('android://abc@com.example.app/', 'frank', sealV10(key, 'pw-android'));
  logins.close();
  let closed = 0;
  const service = new BrowserProfileImportService({
    userDataDirectory: data,
    temporaryDirectory: temp,
    chromeExecutablePath: chromeExecutable,
    chromeUserDataDirectory: chromeUserData,
    prepareChromeForImport: async () => {
      closed += 1;
    },
    dpapiUnprotect: fakeDpapi,
    platform: 'win32',
  });
  const request = (items = ['passwords'], administratorApproved = true) => ({
    jobId: 'passwordjob1234',
    sourceId: 'chrome',
    profileId: 'Default',
    items,
    administratorApproved,
  });
  const vaultRows = async () =>
    (await new CredentialVault({ userDataDirectory: data }).list()).map((row) => [
      row.origin,
      row.username,
      row.source,
    ]);
  return { root, data, temp, service, request, vaultRows, closed: () => closed };
}

test('direct import reads v10 and legacy values, counts v20 and damaged ones, and never exposes a password', async (t) => {
  const { service, request, vaultRows, data, temp } = setup(t);
  const progress = [];
  const result = await service.importProfile(request(), (update) => progress.push(update));
  assert.deepEqual(result.counts, { passwords: 2, history: 0 });
  assert.deepEqual(result.errors, {});
  assert.deepEqual(result.passwordReport, { skippedV20: 2, failed: 1, unchanged: 0, conflicts: 0, canUndo: true });
  assert.deepEqual((await vaultRows()).sort(), [
    ['https://old.example.test', 'bob', 'chrome'],
    ['https://v10.example.test', 'alice', 'chrome'],
  ]);
  assert.deepEqual(
    progress.map((entry) => [entry.item, entry.state, entry.count]),
    [
      ['passwords', 'running', undefined],
      ['passwords', 'completed', 2],
    ]
  );
  const everything = JSON.stringify([result, progress]);
  for (const secret of ['pw-v10', 'pw-legacy', 'pw-android', 'alice', 'v10.example.test']) {
    assert.ok(!everything.includes(secret), `${secret} is not in the result or progress`);
  }
  assert.equal(
    existsSync(join(temp, 'easyhub-profile-import', 'job-passwordjob1234-passwords')),
    false,
    'the copy of Login Data is gone'
  );
  assert.ok(existsSync(join(data, 'browser-password-vault.bin')));
});

test('without approval nothing is closed, copied or stored', async (t) => {
  const { service, request, vaultRows, closed, data } = setup(t);
  await assert.rejects(
    service.importProfile(request(['passwords'], false), () => {}),
    /explicit approval/
  );
  assert.equal(closed(), 0);
  assert.equal(existsSync(join(data, 'browser-password-vault.bin')), false);
  assert.deepEqual(await vaultRows(), []);
});

test('a failure to unlock the key fails the password item and leaves the vault alone', async (t) => {
  const { root, request, vaultRows, data } = setup(t);
  const service = new BrowserProfileImportService({
    userDataDirectory: data,
    temporaryDirectory: join(root, 'Temp'),
    chromeUserDataDirectory: join(root, 'Chrome', 'User Data'),
    chromeExecutablePath: join(root, 'chrome.exe'),
    prepareChromeForImport: async () => {},
    dpapiUnprotect: async () => [undefined],
    platform: 'win32',
  });
  const progress = [];
  const result = await service.importProfile(request(), (update) => progress.push(update));
  assert.equal(result.counts.passwords, 0);
  assert.match(result.errors.passwords, /could not unlock Chrome's saved key/);
  assert.equal(result.passwordReport, undefined);
  assert.equal(progress.at(-1).state, 'failed');
  assert.deepEqual(await vaultRows(), []);
});

const none = async () => null;
const importCsv = async (service, path, deleteAfter = false) => {
  const { file } = await service.passwordImport({ kind: 'pick-file' }, async () => path);
  return await service.passwordImport({ kind: 'import-file', token: file.token, deleteAfter }, none);
};

test('a Chrome CSV export is imported on any platform, with damaged rows counted', async (t) => {
  const { service, temp, vaultRows } = setup(t);
  const file = join(temp, 'Chrome Passwords.csv');
  writeFileSync(
    file,
    [
      'name,url,username,password,note',
      'a,https://csv.example.test/,alice,"p,w",work',
      'b,https://csv2.example.test/,bob,"multi',
      'line",',
      'c,https://csv3.example.test/,short',
      'd,android://hash@com.example.app/,eve,pw,',
      '',
    ].join('\r\n')
  );
  const result = await importCsv(service, file);
  assert.deepEqual(
    [result.format, result.added, result.unchanged, result.conflicts, result.malformed, result.deletion],
    ['chrome', 2, 0, 0, 1, 'not-requested']
  );
  assert.deepEqual((await vaultRows()).sort(), [
    ['https://csv.example.test', 'alice', 'csv'],
    ['https://csv2.example.test', 'bob', 'csv'],
  ]);
  assert.ok(existsSync(file), 'the file stays unless the person asked to delete it');
});

test('a hostile or wrong file is refused before anything is stored', async (t) => {
  const { service, temp, vaultRows } = setup(t);
  const bad = (name, content) => {
    const path = join(temp, name);
    writeFileSync(path, content);
    return path;
  };
  await assert.rejects(
    importCsv(service, bad('a.csv', 'name,url,username,password\n"open,https://a.test/,u,p')),
    /quoted field/
  );
  await assert.rejects(
    service.passwordImport({ kind: 'pick-file' }, async () => bad('b.csv', 'x,y\n1,2\n')),
    /not a password export/
  );
  await assert.rejects(
    service.passwordImport({ kind: 'pick-file' }, async () => bad('c.csv', Buffer.from([0x75, 0xff, 0xfe]))),
    /not a password export/
  );
  await assert.rejects(
    service.passwordImport({ kind: 'pick-file' }, async () => join(temp, 'missing.csv')),
    /could not be found/
  );
  await assert.rejects(
    service.passwordImport({ kind: 'import-file', token: 'f'.repeat(32), deleteAfter: false }, none),
    /no longer available/
  );
  assert.deepEqual(await vaultRows(), []);
});

test('only one import runs at a time, the file steps included', async (t) => {
  const { root, temp, request, data } = setup(t);
  let release;
  const gate = new Promise((resolve) => {
    release = resolve;
  });
  let entered;
  const inside = new Promise((resolve) => {
    entered = resolve;
  });
  const slow = new BrowserProfileImportService({
    userDataDirectory: join(data, 'slow'),
    temporaryDirectory: temp,
    chromeUserDataDirectory: join(root, 'Chrome', 'User Data'),
    chromeExecutablePath: join(root, 'chrome.exe'),
    prepareChromeForImport: async () => {
      entered();
      await gate;
    },
    dpapiUnprotect: fakeDpapi,
    platform: 'win32',
  });
  const first = slow.importProfile(request(), () => {});
  await inside;
  const file = join(temp, 'one.csv');
  writeFileSync(file, 'name,url,username,password\n');
  const picked = await slow.passwordImport({ kind: 'pick-file' }, async () => file).catch((error) => error);
  assert.match(String(picked.message), /already running/);
  await assert.rejects(
    slow.importProfile(request(), () => {}),
    /already running/
  );
  release();
  await first;
  const result = await importCsv(slow, file);
  assert.deepEqual([result.added, result.malformed], [0, 0]);
});

test('the direct import and the CSV step share one session: same passwords are unchanged, different ones wait, undo takes both back', async (t) => {
  const { service, temp, vaultRows, request } = setup(t);
  const direct = await service.importProfile(request(), () => {});
  assert.equal(direct.counts.passwords, 2);
  const file = join(temp, 'rest.csv');
  writeFileSync(
    file,
    [
      'name,url,username,password,note',
      'a,https://v10.example.test/,alice,pw-v10,',
      'b,https://old.example.test/,bob,changed-pw,',
      'c,https://locked.example.test/,carol,pw-locked,',
      '',
    ].join('\n')
  );
  const result = await importCsv(service, file, true);
  assert.deepEqual(
    [result.added, result.unchanged, result.conflicts, result.deletion, result.canUndo],
    [1, 1, 1, 'deleted', true]
  );
  assert.equal(existsSync(file), false);
  assert.deepEqual(await service.passwordImport({ kind: 'resolve-conflicts', overwrite: false }, none), {
    overwritten: 0,
    canUndo: true,
  });
  assert.equal((await vaultRows()).length, 3);
  assert.deepEqual(await service.passwordImport({ kind: 'undo' }, none), { removed: 3, restored: 0 });
  assert.deepEqual(await vaultRows(), []);
});

test('clearing the imported data also removes what the retired cookie import left behind', async (t) => {
  const { service, data } = setup(t);
  for (const name of [
    'browser-app-bound-key.bin',
    'browser-cookie-auto-import.json',
    'browser-cookie-sign-out-scopes.json',
  ]) {
    writeFileSync(join(data, name), 'old');
  }
  mkdirSync(join(data, 'browser-import-backups'));
  writeFileSync(join(data, 'browser-import-backups', 'cookies-1.bin'), 'sealed');
  writeFileSync(join(data, 'keep.json'), '{}');
  await service.clearImportedData();
  for (const name of [
    'browser-app-bound-key.bin',
    'browser-cookie-auto-import.json',
    'browser-cookie-sign-out-scopes.json',
    'browser-import-backups',
  ]) {
    assert.equal(existsSync(join(data, name)), false, name);
  }
  assert.ok(existsSync(join(data, 'keep.json')));
});

test('macOS imports v10 values through the Keychain password, from the standard Chrome folder', async (t) => {
  const root = mkdtempSync(join(tmpdir(), 'easyhub-import-mac-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const home = join(root, 'home');
  const chromeUserData = join(home, 'Library', 'Application Support', 'Google', 'Chrome');
  const profile = join(chromeUserData, 'Default');
  const data = join(root, 'EasyHub');
  const temp = join(root, 'Temp');
  for (const dir of [profile, data, temp, join(home, 'Applications', 'Google Chrome.app')])
    mkdirSync(dir, { recursive: true });
  writeFileSync(
    join(chromeUserData, 'Local State'),
    JSON.stringify({ profile: { info_cache: { Default: { name: 'Person 1' } } } })
  );
  const keychainPassword = 'Zk3x9Qw7Lm2Vb8Nc';
  const sealMac = (plaintext) => {
    const cipher = createCipheriv(
      'aes-128-cbc',
      pbkdf2Sync(keychainPassword, 'saltysalt', 1003, 16, 'sha1'),
      Buffer.alloc(16, 0x20)
    );
    return Buffer.concat([Buffer.from('v10'), cipher.update(plaintext, 'utf8'), cipher.final()]);
  };
  const logins = new DatabaseSync(join(profile, 'Login Data'));
  logins.exec(`CREATE TABLE logins (origin_url VARCHAR NOT NULL, username_value VARCHAR, password_value BLOB,
    date_created INTEGER NOT NULL DEFAULT 0, date_last_used INTEGER NOT NULL DEFAULT 0, blacklisted_by_user INTEGER NOT NULL DEFAULT 0)`);
  const add = logins.prepare('INSERT INTO logins (origin_url, username_value, password_value) VALUES (?, ?, ?)');
  add.run('https://mac.example.test/', 'alice', sealMac('pw-mac'));
  add.run('https://bad.example.test/', 'bob', Buffer.concat([Buffer.from('v10'), randomBytes(5)]));
  logins.close();
  let keychainReads = 0;
  const service = new BrowserProfileImportService({
    userDataDirectory: data,
    temporaryDirectory: temp,
    homeDirectory: home,
    platform: 'darwin',
    macKeychainPassword: async () => {
      keychainReads += 1;
      return Buffer.from(keychainPassword);
    },
  });
  const [source] = await service.sources();
  assert.deepEqual(
    source.profiles.map((profile) => profile.id),
    ['Default']
  );
  assert.equal(source.supports.passwords, true);
  const result = await service.importProfile(
    {
      jobId: 'macjob12345',
      sourceId: 'chrome',
      profileId: 'Default',
      items: ['passwords'],
      administratorApproved: true,
    },
    () => {}
  );
  assert.equal(result.counts.passwords, 1);
  assert.deepEqual(result.passwordReport, { skippedV20: 0, failed: 1, unchanged: 0, conflicts: 0, canUndo: true });
  assert.equal(keychainReads, 1, 'the Keychain is asked once per import');
  const rows = (await new CredentialVault({ userDataDirectory: data }).list()).map((row) => [row.origin, row.username]);
  assert.deepEqual(rows, [['https://mac.example.test', 'alice']]);
});

test('a declined Keychain prompt fails only the password item', async (t) => {
  const root = mkdtempSync(join(tmpdir(), 'easyhub-import-mac-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const home = join(root, 'home');
  const chromeUserData = join(home, 'Library', 'Application Support', 'Google', 'Chrome');
  const profile = join(chromeUserData, 'Default');
  for (const dir of [
    profile,
    join(root, 'EasyHub'),
    join(root, 'Temp'),
    join(home, 'Applications', 'Google Chrome.app'),
  ])
    mkdirSync(dir, { recursive: true });
  writeFileSync(
    join(chromeUserData, 'Local State'),
    JSON.stringify({ profile: { info_cache: { Default: { name: 'Person 1' } } } })
  );
  const logins = new DatabaseSync(join(profile, 'Login Data'));
  logins.exec(
    'CREATE TABLE logins (origin_url VARCHAR NOT NULL, username_value VARCHAR, password_value BLOB, date_created INTEGER NOT NULL DEFAULT 0, date_last_used INTEGER NOT NULL DEFAULT 0, blacklisted_by_user INTEGER NOT NULL DEFAULT 0)'
  );
  logins
    .prepare('INSERT INTO logins (origin_url, username_value, password_value) VALUES (?, ?, ?)')
    .run('https://mac.example.test/', 'alice', Buffer.concat([Buffer.from('v10'), randomBytes(16)]));
  logins.close();
  const { ChromeKeychainError } = await import('./chrome-safe-storage-mac.ts');
  const service = new BrowserProfileImportService({
    userDataDirectory: join(root, 'EasyHub'),
    temporaryDirectory: join(root, 'Temp'),
    homeDirectory: home,
    platform: 'darwin',
    macKeychainPassword: async () => {
      throw new ChromeKeychainError('Keychain access to the Chrome key was not granted.');
    },
  });
  const result = await service.importProfile(
    {
      jobId: 'macjob12346',
      sourceId: 'chrome',
      profileId: 'Default',
      items: ['passwords'],
      administratorApproved: true,
    },
    () => {}
  );
  assert.equal(result.counts.passwords, 0);
  assert.match(result.errors.passwords, /Keychain access/);
});

test('a system without a known Downloads folder still creates the service, and the guided step falls back to the home one', async (t) => {
  const root = mkdtempSync(join(tmpdir(), 'easyhub-import-downloads-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  let reads = 0;
  const service = new BrowserProfileImportService({
    userDataDirectory: join(root, 'user-data'),
    temporaryDirectory: join(root, 'temp'),
    homeDirectory: root,
    platform: 'linux',
    downloadsDirectory: () => {
      reads += 1;
      throw new Error("Failed to get 'downloads' path");
    },
  });
  assert.equal(reads, 0, 'nothing reads the Downloads folder until a password import asks for it');
  await service.clearImportedData();
  assert.equal(reads, 0, 'clearing imported data does not start the password flow');
  assert.equal(service.downloadsDirectory(), join(root, 'Downloads'));
  assert.equal(reads, 1);
});
