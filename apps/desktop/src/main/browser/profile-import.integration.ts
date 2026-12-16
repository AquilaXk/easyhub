import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import { createCipheriv, randomBytes } from 'node:crypto';
import { existsSync } from 'node:fs';
import { mkdir, readFile, rename, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { makeTempDirSync, removeTempDir } from '../../../../../scripts/lib/scoped-temp.mjs';
import { DatabaseSync } from 'node:sqlite';
import { promisify } from 'node:util';
import { app, safeStorage } from 'electron';

import { BrowserProfileImportService, prepareChromeForImport, type BrowserImportProgress } from './profile-import';

const execFileAsync = promisify(execFile);
process.stdout.write('browser profile import integration loaded\n');
const configuredRoot = String(process.env.EASYHUB_BROWSER_PROFILE_IMPORT_TEST_ROOT || '');
const root = configuredRoot || makeTempDirSync('browser-profile-import');
await mkdir(root, { recursive: true });
app.setPath('userData', join(root, 'electron-user-data'));
app.disableHardwareAcceleration();

/** Every directory this integration reads or writes: a stand-in Chrome profile
 *  on one side, the EasyHub data directory the import fills on the other. */
interface ImportFixture {
  sourceUserData: string;
  sourceProfile: string;
  destinationUserData: string;
  temporaryDirectory: string;
  chromeExecutable: string;
}

/** Windows: an import closes the running browser before reading its profile.
 *  A WinForms process stands in for Chrome so no real browser is killed. */
async function verifyRunningBrowserIsClosed(root: string): Promise<void> {
  const closeFixture = join(root, 'mxclosefixture.exe');
  const closeFixtureSource = join(root, 'mxclosefixture.cs');
  const compiler = join(
    String(process.env.SystemRoot || 'C:\\Windows'),
    'Microsoft.NET',
    'Framework64',
    'v4.0.30319',
    'csc.exe'
  );
  await writeFile(
    closeFixtureSource,
    `
using System;
using System.Windows.Forms;
public static class EasyHubBrowserCloseFixture {
  [STAThread]
  public static void Main() {
    Application.EnableVisualStyles();
    Application.Run(new Form { Text = "EasyHub browser close fixture", Width = 320, Height = 180 });
  }
}
`
  );
  await execFileAsync(
    compiler,
    ['/nologo', '/target:winexe', `/out:${closeFixture}`, '/reference:System.Windows.Forms.dll', closeFixtureSource],
    {
      windowsHide: true,
      timeout: 20_000,
    }
  );
  const fixtureProcess = spawn(closeFixture, [], {
    windowsHide: false,
    stdio: 'ignore',
  });
  try {
    await new Promise<void>((resolveSpawn, rejectSpawn) => {
      fixtureProcess.once('spawn', resolveSpawn);
      fixtureProcess.once('error', rejectSpawn);
    });
    await new Promise((resolveWait) => setTimeout(resolveWait, 800));
    await prepareChromeForImport({
      imageName: 'mxclosefixture.exe',
      timeoutMs: 8_000,
    });
    assert.notEqual(fixtureProcess.exitCode, null);
  } finally {
    if (fixtureProcess.exitCode === null) fixtureProcess.kill();
  }
}

/** The Chrome-side fixture an import reads: profile metadata (including an
 *  unsafe profile name), a History database with one visible page and a Login
 *  Data database with a v10 and a v20 login. */
async function seedChromeProfile(fixture: ImportFixture): Promise<void> {
  const key = randomBytes(32);
  await writeFile(
    join(fixture.sourceUserData, 'Local State'),
    JSON.stringify({
      os_crypt: { encrypted_key: Buffer.concat([Buffer.from('DPAPI'), FAKE_DPAPI_MAGIC, key]).toString('base64') },
      profile: {
        info_cache: {
          Default: {
            name: '길동',
            user_name: 'owner@example.test',
          },
          '../escape': {
            name: 'Unsafe',
          },
        },
      },
    })
  );

  const history = new DatabaseSync(join(fixture.sourceProfile, 'History'));
  history.exec(`
    CREATE TABLE urls (
      id INTEGER PRIMARY KEY,
      url TEXT NOT NULL,
      title TEXT NOT NULL,
      visit_count INTEGER NOT NULL,
      last_visit_time INTEGER NOT NULL,
      hidden INTEGER NOT NULL DEFAULT 0
    );
  `);
  history
    .prepare(`
    INSERT INTO urls (url, title, visit_count, last_visit_time, hidden)
    VALUES (?, ?, ?, ?, ?)
  `)
    .run('https://accounts.example.test/dashboard', 'Account dashboard', 7, 13_400_000_000_000_000n, 0);
  history
    .prepare(`
    INSERT INTO urls (url, title, visit_count, last_visit_time, hidden)
    VALUES (?, ?, ?, ?, ?)
  `)
    .run('chrome://settings/', 'Settings', 1, 13_400_000_000_000_001n, 0);
  history.close();

  // Login Data: one v10 login and one v20 login, sealed under a key of this run's own.
  const logins = new DatabaseSync(join(fixture.sourceProfile, 'Login Data'));
  logins.exec(`
    CREATE TABLE logins (
      origin_url VARCHAR NOT NULL, username_value VARCHAR, password_value BLOB,
      date_created INTEGER NOT NULL DEFAULT 0, date_last_used INTEGER NOT NULL DEFAULT 0,
      blacklisted_by_user INTEGER NOT NULL DEFAULT 0
    );
  `);
  const insertLogin = logins.prepare(
    'INSERT INTO logins (origin_url, username_value, password_value) VALUES (?, ?, ?)'
  );
  insertLogin.run('https://accounts.example.test/', 'fixture-user', sealV10(key, 'fixture-password'));
  insertLogin.run('https://locked.example.test/', 'locked-user', Buffer.concat([Buffer.from('v20'), randomBytes(48)]));
  logins.close();
}

/** Stand-in for Windows data protection: unwraps what the fixture wrapped, which has the same
 *  leading bytes a real blob has. Only Windows itself can do the real thing. */
const FAKE_DPAPI_MAGIC = Buffer.from([0x01, 0x00, 0x00, 0x00, 0xd0, 0x8c, 0x9d, 0xdf]);
const fakeDpapi = async (blobs: readonly Buffer[]): Promise<Array<Buffer | undefined>> =>
  blobs.map((blob) => (blob.subarray(0, 8).equals(FAKE_DPAPI_MAGIC) ? Buffer.from(blob.subarray(8)) : undefined));

function sealV10(key: Buffer, password: string): Buffer {
  const nonce = randomBytes(12);
  const cipher = createCipheriv('aes-256-gcm', key, nonce, { authTagLength: 16 });
  const sealed = Buffer.concat([cipher.update(password, 'utf8'), cipher.final()]);
  return Buffer.concat([Buffer.from('v10'), nonce, sealed, cipher.getAuthTag()]);
}

/** The service under test, plus the preparation counter the assertions read back. */
function createImportService(fixture: ImportFixture): {
  service: BrowserProfileImportService;
  preparationCalls: () => number;
} {
  let chromePreparationCalls = 0;
  const service = new BrowserProfileImportService({
    userDataDirectory: fixture.destinationUserData,
    temporaryDirectory: fixture.temporaryDirectory,
    chromeExecutablePath: fixture.chromeExecutable,
    chromeUserDataDirectory: fixture.sourceUserData,
    downloadsDirectory: join(fixture.temporaryDirectory, 'Downloads'),
    prepareChromeForImport: async () => {
      chromePreparationCalls += 1;
    },
    platform: 'win32',
    dpapiUnprotect: fakeDpapi,
  });
  return { service, preparationCalls: () => chromePreparationCalls };
}

/** Discovery: one Chrome source, only safe profile ids, and passwords offered
 *  while the OS can encrypt the vault. */
async function verifyDiscoveredSources(service: BrowserProfileImportService): Promise<void> {
  const sources = await service.sources();
  assert.equal(sources.length, 1);
  assert.deepEqual(
    sources[0].profiles.map((profile) => profile.id),
    ['Default']
  );
  assert.equal(sources[0].profiles[0].accountEmail, 'owner@example.test');
  assert.deepEqual(sources[0].supports, { passwords: true, history: true });
  assert.equal(sources[0].supportReasons, undefined);
}

/** Passwords never leave the source profile without the person's approval,
 *  and a denied import must not even close the browser. */
async function verifyApprovalIsRequired(
  service: BrowserProfileImportService,
  preparationCalls: () => number
): Promise<void> {
  await assert.rejects(
    service.importProfile(
      {
        jobId: 'fixturedenied1234',
        sourceId: 'chrome',
        profileId: 'Default',
        items: ['passwords'],
        administratorApproved: false,
      },
      () => undefined
    ),
    /explicit approval/i
  );
  assert.equal(preparationCalls(), 0);
}

/** The approved import: per-item counts, ordered progress, the v20 login counted
 *  and left out, a vault the user can decrypt, and no secret anywhere in the
 *  progress or result payloads. */
async function verifyFullImport(
  service: BrowserProfileImportService,
  fixture: ImportFixture,
  preparationCalls: () => number
): Promise<void> {
  const progress: BrowserImportProgress[] = [];
  const result = await service.importProfile(
    {
      jobId: 'fixturejob1234',
      sourceId: 'chrome',
      profileId: 'Default',
      items: ['passwords', 'history'],
      administratorApproved: true,
    },
    (update) => progress.push(update)
  );

  assert.equal(result.counts.passwords, 1, JSON.stringify(result));
  assert.equal(result.counts.history, 1, JSON.stringify(result));
  assert.deepEqual(result.errors, {});
  assert.deepEqual(result.passwordReport, { skippedV20: 1, failed: 0, unchanged: 0, conflicts: 0, canUndo: true });
  assert.deepEqual(
    progress.slice(0, 2).map((entry) => [entry.item, entry.state, entry.count]),
    [
      ['passwords', 'running', undefined],
      ['history', 'running', undefined],
    ]
  );
  assert.deepEqual(
    progress.slice(2).map((entry) => [entry.item, entry.state, entry.count]),
    [
      ['passwords', 'completed', 1],
      ['history', 'completed', 1],
    ]
  );
  const everything = JSON.stringify([progress, result]);
  for (const secret of ['accounts.example.test', 'fixture-password', 'fixture-user']) {
    assert.equal(everything.includes(secret), false, `${secret} must not appear in progress or result`);
  }
  assert.equal(preparationCalls(), 1);
  await verifyVault(fixture, [['https://accounts.example.test/', 'fixture-user', 'fixture-password']]);
}

async function verifyVault(fixture: ImportFixture, expected: Array<[string, string, string]>): Promise<void> {
  const encryptedVault = await readFile(join(fixture.destinationUserData, 'browser-password-vault.bin'));
  const vault = JSON.parse(safeStorage.decryptString(encryptedVault)) as {
    credentials?: Array<Record<string, unknown>>;
  };
  assert.deepEqual(
    vault.credentials?.map((credential) => [credential.url, credential.username, credential.password]),
    expected
  );
}

/** Chrome's exported file: a quoted row is read, a damaged row is counted, and a
 *  login already in the vault keeps its password until the person agrees to replace it. */
async function verifyCsvImport(service: BrowserProfileImportService, fixture: ImportFixture): Promise<void> {
  const file = join(fixture.temporaryDirectory, 'Chrome Passwords.csv');
  await writeFile(
    file,
    [
      'name,url,username,password,note',
      'accounts,https://accounts.example.test/,fixture-user,"fixture,password-2",',
      'other,https://other.example.test/login,csv-user,csv-password,work account',
      'broken,https://broken.example.test/,only-three',
      '',
    ].join('\r\n')
  );
  const none = async () => null;
  const picked = await service.passwordImport({ kind: 'pick-file' }, async () => file);
  assert.ok(picked.file);
  const imported = await service.passwordImport(
    { kind: 'import-file', token: picked.file.token, deleteAfter: true },
    none
  );
  assert.deepEqual(
    [imported.format, imported.added, imported.unchanged, imported.conflicts, imported.malformed, imported.deletion],
    ['chrome', 1, 0, 1, 1, 'deleted']
  );
  assert.deepEqual(await service.passwordImport({ kind: 'resolve-conflicts', overwrite: true }, none), {
    overwritten: 1,
    canUndo: true,
  });
  await verifyVault(fixture, [
    ['https://accounts.example.test/', 'fixture-user', 'fixture,password-2'],
    ['https://other.example.test/login', 'csv-user', 'csv-password'],
  ]);
  await writeFile(file, 'name,url,username,password\n"never closed,https://a.example.test/,u,p\n');
  const damaged = await service.passwordImport({ kind: 'pick-file' }, async () => file);
  assert.ok(damaged.file);
  await assert.rejects(
    service.passwordImport({ kind: 'import-file', token: damaged.file.token, deleteAfter: false }, none),
    /inside a quoted field/
  );
}

/** Chrome's download lands as a partial file and is renamed into place. The guide watches the real
 *  Downloads folder of this fixture, offers the finished file by token, imports it and deletes it. */
async function verifyGuidedImport(service: BrowserProfileImportService, fixture: ImportFixture): Promise<void> {
  const downloads = join(fixture.temporaryDirectory, 'Downloads');
  await mkdir(downloads, { recursive: true });
  const started = await service.passwordImport({ kind: 'guide-start' }, async () => null);
  assert.equal(started.syncedFolder, false);
  try {
    await new Promise((resolve) => setTimeout(resolve, 100));
    const partial = join(downloads, 'Guided Passwords.csv.crdownload');
    const file = join(downloads, 'Guided Passwords.csv');
    await writeFile(
      partial,
      [
        'name,url,username,password,note',
        'guided,https://guided.example.test/login,guided-user,"guided,password",',
        '',
      ].join('\r\n')
    );
    await rename(partial, file);
    const deadline = Date.now() + 5_000;
    let found: { token: string; name: string } | undefined;
    while (Date.now() < deadline) {
      const status = await service.passwordImport({ kind: 'guide-status' }, async () => null);
      if (status.state === 'found' && status.candidate) {
        found = status.candidate;
        break;
      }
      await new Promise((resolve) => setTimeout(resolve, 25));
    }
    assert.ok(found, 'the guide found the finished download');
    assert.equal(found.name, 'Guided Passwords.csv');
    assert.equal(JSON.stringify(found).includes(downloads), false, 'the path never leaves main');
    const imported = await service.passwordImport(
      { kind: 'import-file', token: found.token, deleteAfter: true },
      async () => null
    );
    assert.deepEqual(
      [imported.format, imported.added, imported.unchanged, imported.conflicts, imported.malformed, imported.deletion],
      ['chrome', 1, 0, 0, 0, 'deleted']
    );
    assert.equal(existsSync(file), false, 'the CSV was deleted after import');
    await verifyVault(fixture, [
      ['https://accounts.example.test/', 'fixture-user', 'fixture,password-2'],
      ['https://other.example.test/login', 'csv-user', 'csv-password'],
      ['https://guided.example.test/login', 'guided-user', 'guided,password'],
    ]);
  } finally {
    await service.passwordImport({ kind: 'close' }, async () => null);
  }
}

/** A stored credential is offered only to the matching origin, and the plain
 *  values reach the fill callback without appearing in the suggestion. */
async function verifyStoredCredentialAccess(service: BrowserProfileImportService): Promise<void> {
  const credentialSuggestions = await service.credentialSuggestions('https://accounts.example.test/login');
  assert.equal(credentialSuggestions.length, 1);
  assert.match(credentialSuggestions[0].label, /^f.*r$/);
  assert.doesNotMatch(JSON.stringify(credentialSuggestions), /fixture-user|fixture-password/);
  assert.deepEqual(await service.credentialSuggestions('http://accounts.example.test/login'), []);
  const fillResult = await service.useCredential(
    'https://accounts.example.test/login',
    credentialSuggestions[0].id,
    async (credential) => {
      assert.equal(credential.username, 'fixture-user');
      assert.equal(credential.password, 'fixture,password-2');
      return { usernameFilled: true, passwordFilled: true };
    }
  );
  assert.deepEqual(fillResult, { usernameFilled: true, passwordFilled: true });
  await assert.rejects(
    service.useCredential('https://other.example.test/login', credentialSuggestions[0].id, async () => undefined),
    /does not match the current page origin/
  );
}

/** What the import landed: searchable history. */
async function verifyHistoryResult(service: BrowserProfileImportService): Promise<void> {
  const suggestions = await service.searchHistory('dashboard');
  assert.equal(suggestions.length, 1);
  assert.equal(suggestions[0].url, 'https://accounts.example.test/dashboard');
  assert.equal(suggestions[0].title, 'Account dashboard');
}

/** One import at a time: a second request while the first is still closing the
 *  browser is rejected instead of racing it. */
async function verifyConcurrentImportRejected(fixture: ImportFixture): Promise<void> {
  let releasePreparation = () => {};
  let announcePreparation = () => {};
  const preparationEntered = new Promise<void>((resolve) => {
    announcePreparation = resolve;
  });
  const preparationRelease = new Promise<void>((resolve) => {
    releasePreparation = resolve;
  });
  const raceService = new BrowserProfileImportService({
    userDataDirectory: join(fixture.destinationUserData, 'race'),
    temporaryDirectory: fixture.temporaryDirectory,
    chromeExecutablePath: fixture.chromeExecutable,
    chromeUserDataDirectory: fixture.sourceUserData,
    downloadsDirectory: join(fixture.temporaryDirectory, 'Downloads'),
    prepareChromeForImport: async () => {
      announcePreparation();
      await preparationRelease;
    },
    platform: 'win32',
  });
  const request = (jobId: string) => ({
    jobId,
    sourceId: 'chrome',
    profileId: 'Default',
    items: ['history' as const],
    administratorApproved: true,
  });
  const firstImport = raceService.importProfile(request('racejob1234'), () => undefined);
  await preparationEntered;
  await assert.rejects(
    raceService.importProfile(request('racejob5678'), () => undefined),
    /Another browser import is already running/
  );
  releasePreparation();
  await firstImport;
}

async function run(): Promise<void> {
  const sourceUserData = join(root, 'Chrome', 'User Data');
  const fixture: ImportFixture = {
    sourceUserData,
    sourceProfile: join(sourceUserData, 'Default'),
    destinationUserData: join(root, 'EasyHub'),
    temporaryDirectory: join(root, 'Temp'),
    chromeExecutable: join(root, 'chrome.exe'),
  };
  await mkdir(fixture.sourceProfile, { recursive: true });
  await mkdir(fixture.destinationUserData, { recursive: true });
  await mkdir(fixture.temporaryDirectory, { recursive: true });
  await writeFile(fixture.chromeExecutable, '');
  if (process.platform === 'win32') await verifyRunningBrowserIsClosed(root);
  await seedChromeProfile(fixture);

  const { service, preparationCalls } = createImportService(fixture);
  await verifyDiscoveredSources(service);
  await verifyApprovalIsRequired(service, preparationCalls);
  await verifyFullImport(service, fixture, preparationCalls);
  await verifyCsvImport(service, fixture);
  await verifyGuidedImport(service, fixture);
  await verifyStoredCredentialAccess(service);
  await verifyHistoryResult(service);
  await verifyConcurrentImportRejected(fixture);
  process.stdout.write('browser profile import integration passed\n');
}

process.stdout.write('browser profile import integration waiting for app\n');
void app
  .whenReady()
  .then(async () => {
    process.stdout.write('browser profile import integration app ready\n');
    await run();
    await finish(0);
  })
  .catch(async (error) => {
    process.stderr.write(`${error instanceof Error ? error.stack || error.message : String(error)}\n`);
    await finish(1);
  });

/** app.exit skips every quit hook, so a root this run created goes first. */
async function finish(code: number): Promise<void> {
  if (!configuredRoot) await removeTempDir(root);
  app.exit(code);
}
