import assert from 'node:assert/strict';
import { createCipheriv, randomBytes } from 'node:crypto';
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  truncateSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import test from 'node:test';

import {
  classifyPasswordValue,
  decryptV10,
  LOGIN_DATA_MAX_BYTES,
  LOGIN_ROWS_MAX,
  LOGIN_VALUE_MAX_BYTES,
  readChromeLogins,
  windowsChromeScheme,
  wrappedKeyFromLocalState,
} from './chrome-login-data.ts';

// The shape every real DPAPI blob starts with. The fake unwrapper below only strips it.
const MAGIC = Buffer.from([0x01, 0x00, 0x00, 0x00, 0xd0, 0x8c, 0x9d, 0xdf]);
const CHROME_EPOCH_OFFSET_US = 11_644_473_600_000_000n;

const fakeWrap = (plain) => Buffer.concat([MAGIC, plain]);

/** A fake DPAPI: unwraps what `fakeWrap` wrapped, refuses anything else, and counts its calls. */
function fakeDpapi() {
  const calls = [];
  const issued = [];
  const unprotect = async (blobs) => {
    calls.push(blobs.length);
    return blobs.map((blob) => {
      if (!blob.subarray(0, MAGIC.length).equals(MAGIC)) return undefined;
      const plain = Buffer.from(blob.subarray(MAGIC.length));
      issued.push(plain);
      return plain;
    });
  };
  return { unprotect, calls, issued };
}

function sealV10(key, plaintext, nonce = randomBytes(12)) {
  const cipher = createCipheriv('aes-256-gcm', key, nonce, { authTagLength: 16 });
  const body = Buffer.concat([cipher.update(plaintext, 'utf8'), cipher.final()]);
  return Buffer.concat([Buffer.from('v10'), nonce, body, cipher.getAuthTag()]);
}

function makeProfile(t, { key = randomBytes(32), localState } = {}) {
  const root = mkdtempSync(join(tmpdir(), 'easyhub-login-data-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const userData = join(root, 'User Data');
  const profile = join(userData, 'Default');
  mkdirSync(profile, { recursive: true });
  const wrapped = Buffer.concat([Buffer.from('DPAPI'), fakeWrap(key)]).toString('base64');
  writeFileSync(join(userData, 'Local State'), localState ?? JSON.stringify({ os_crypt: { encrypted_key: wrapped } }));
  const databasePath = join(profile, 'Login Data');
  const database = new DatabaseSync(databasePath);
  database.exec(`CREATE TABLE logins (
    origin_url VARCHAR NOT NULL, username_value VARCHAR, password_value BLOB,
    date_created INTEGER NOT NULL DEFAULT 0, date_last_used INTEGER NOT NULL DEFAULT 0,
    blacklisted_by_user INTEGER NOT NULL DEFAULT 0)`);
  const insert = database.prepare(
    'INSERT INTO logins (origin_url, username_value, password_value, date_created, date_last_used, blacklisted_by_user) VALUES (?, ?, ?, ?, ?, ?)'
  );
  const chromeMicros = (unixMs) => BigInt(unixMs) * 1000n + CHROME_EPOCH_OFFSET_US;
  return {
    root,
    key,
    userData,
    profile,
    databasePath,
    database,
    work: join(root, 'work'),
    add: (url, user, value, { created = 0, used = 0, blocked = 0 } = {}) =>
      insert.run(url, user, value, created ? chromeMicros(created) : 0n, used ? chromeMicros(used) : 0n, blocked),
    chromeMicros,
  };
}

const read = (p, unprotect) =>
  readChromeLogins({
    profileDirectory: p.profile,
    workDirectory: p.work,
    scheme: windowsChromeScheme(p.userData, unprotect),
  });

test('v10, pre-v80 DPAPI, v20 and damaged values are told apart and counted', async (t) => {
  const p = makeProfile(t);
  const dpapi = fakeDpapi();
  const tampered = sealV10(p.key, 'tampered-pw');
  tampered[tampered.length - 1] ^= 0xff;
  p.add('https://a.test/login', 'alice', sealV10(p.key, 'pw-한글-v10'), {
    created: 1_700_000_000_000,
    used: 1_750_000_000_000,
  });
  p.add('https://b.test/', 'bob', Buffer.concat([MAGIC, Buffer.from('legacy-pw')]), { created: 1_600_000_000_000 });
  p.add('https://c.test/', 'carol', Buffer.concat([Buffer.from('v20'), randomBytes(40)]));
  p.add('https://d.test/', 'dave', Buffer.concat([Buffer.from('v20'), randomBytes(40)]));
  p.add('https://e.test/', 'erin', tampered);
  p.add('https://f.test/', 'frank', Buffer.concat([Buffer.from('v10'), randomBytes(10)]));
  p.add('https://g.test/', 'gina', randomBytes(30));
  p.add('https://h.test/', 'hank', Buffer.alloc(0));
  p.add('https://i.test/', '', Buffer.alloc(0), { blocked: 1 });
  p.add('https://j.test/', 'jill', Buffer.alloc(LOGIN_VALUE_MAX_BYTES + 1, 1));
  p.database.close();

  const report = await read(p, dpapi.unprotect);
  assert.equal(report.skippedV20, 2);
  assert.equal(report.failed, 4, 'tampered, truncated, unknown prefix, oversized');
  assert.deepEqual(report.entries.map(({ url, username, password }) => [url, username, password]).sort(), [
    ['https://a.test/login', 'alice', 'pw-한글-v10'],
    ['https://b.test/', 'bob', 'legacy-pw'],
  ]);
  const alice = report.entries.find((entry) => entry.username === 'alice');
  const bob = report.entries.find((entry) => entry.username === 'bob');
  assert.equal(alice.lastUsedAt, 1_750_000_000_000, 'the last use wins');
  assert.equal(bob.lastUsedAt, 1_600_000_000_000, 'creation stands in for a login never used');
  assert.deepEqual(dpapi.calls, [1, 1], 'one call for Chrome key, one batch for the legacy values');
});

test('Chrome key is wiped after the import and the working copy is removed', async (t) => {
  const p = makeProfile(t);
  p.add('https://a.test/', 'alice', sealV10(p.key, 'secret'));
  p.database.close();
  const before = readFileSync(p.databasePath);
  const dpapi = fakeDpapi();
  await read(p, dpapi.unprotect);
  assert.ok(
    dpapi.issued[0].every((byte) => byte === 0),
    'the unwrapped key was zeroed'
  );
  assert.equal(existsSync(p.work), false, 'the copy of Login Data is gone');
  assert.ok(readFileSync(p.databasePath).equals(before), "Chrome's own file is untouched");
});

test('the key is never unwrapped when no value needs it', async (t) => {
  const p = makeProfile(t);
  p.add('https://c.test/', 'carol', Buffer.concat([Buffer.from('v20'), randomBytes(40)]));
  p.database.close();
  const dpapi = fakeDpapi();
  const report = await read(p, dpapi.unprotect);
  assert.equal(report.skippedV20, 1);
  assert.deepEqual(dpapi.calls, []);
});

test('a profile with no Login Data imports nothing', async (t) => {
  const p = makeProfile(t);
  p.database.close();
  rmSync(p.databasePath);
  const dpapi = fakeDpapi();
  assert.deepEqual(await read(p, dpapi.unprotect), { entries: [], skippedV20: 0, failed: 0 });
  assert.deepEqual(dpapi.calls, []);
});

test('a database over the size cap is refused before it is copied', async (t) => {
  const p = makeProfile(t);
  p.database.close();
  truncateSync(p.databasePath, LOGIN_DATA_MAX_BYTES + 1);
  await assert.rejects(read(p, fakeDpapi().unprotect), /too large/);
  assert.equal(existsSync(p.work), false);
});

test('more rows than the cap fail the import', async (t) => {
  const p = makeProfile(t);
  p.database.exec(`WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c WHERE n < ${LOGIN_ROWS_MAX + 1})
    INSERT INTO logins (origin_url, username_value, password_value) SELECT 'https://many.test/', 'u' || n, x'' FROM c`);
  p.database.close();
  await assert.rejects(read(p, fakeDpapi().unprotect), /too many saved passwords/);
});

test('a file that is not a database fails', async (t) => {
  const p = makeProfile(t);
  p.database.close();
  writeFileSync(p.databasePath, Buffer.from('this is not sqlite'.repeat(40)));
  await assert.rejects(read(p, fakeDpapi().unprotect));
});

test('an unusable Local State or key fails the import with a plain message', async (t) => {
  const cases = [
    [JSON.stringify({ os_crypt: {} }), /no saved key/],
    [JSON.stringify({ os_crypt: { encrypted_key: Buffer.from('v10notdpapi').toString('base64') } }), /not in a format/],
    ['{not json', /Local State could not be read/],
  ];
  for (const [localState, pattern] of cases) {
    const p = makeProfile(t, { localState });
    p.add('https://a.test/', 'alice', sealV10(p.key, 'x'));
    p.database.close();
    await assert.rejects(read(p, fakeDpapi().unprotect), pattern);
  }
  const refused = makeProfile(t);
  refused.add('https://a.test/', 'alice', sealV10(refused.key, 'x'));
  refused.database.close();
  await assert.rejects(
    read(refused, async () => [undefined]),
    /could not unlock/
  );
  const shortKey = makeProfile(t, { key: randomBytes(16) });
  shortKey.add('https://a.test/', 'alice', sealV10(randomBytes(32), 'x'));
  shortKey.database.close();
  await assert.rejects(read(shortKey, fakeDpapi().unprotect), /unexpected size/);
});

test('a DPAPI failure while unwrapping propagates', async (t) => {
  const p = makeProfile(t);
  p.add('https://a.test/', 'alice', sealV10(p.key, 'x'));
  p.database.close();
  await assert.rejects(
    read(p, async () => {
      throw new Error('Windows data protection timed out.');
    }),
    /timed out/
  );
});

test('decryptV10 refuses a wrong key, a short value and a flipped bit', () => {
  const key = randomBytes(32);
  const sealed = sealV10(key, 'pw');
  assert.equal(decryptV10(key, sealed).toString('utf8'), 'pw');
  assert.equal(decryptV10(randomBytes(32), sealed), undefined);
  assert.equal(decryptV10(key, sealed.subarray(0, 30)), undefined);
  assert.equal(decryptV10(randomBytes(31), sealed), undefined, 'a key of the wrong size');
  const flipped = Buffer.from(sealed);
  flipped[5] ^= 1;
  assert.equal(decryptV10(key, flipped), undefined);
  assert.equal(decryptV10(key, Buffer.concat([Buffer.from('v10'), Buffer.alloc(12), Buffer.alloc(16)])), undefined);
});

test('values are classified by their prefix', () => {
  assert.equal(classifyPasswordValue(Buffer.from('v10abc')), 'v10');
  assert.equal(classifyPasswordValue(Buffer.from('v20abc')), 'v20');
  assert.equal(classifyPasswordValue(Buffer.from('v11abc')), 'unknown');
  assert.equal(classifyPasswordValue(Buffer.concat([MAGIC, Buffer.from('x')])), 'legacy-dpapi');
  assert.equal(classifyPasswordValue(Buffer.alloc(0)), 'unknown');
  assert.equal(
    wrappedKeyFromLocalState(
      JSON.stringify({ os_crypt: { encrypted_key: Buffer.from('DPAPIblob').toString('base64') } })
    ).toString(),
    'blob'
  );
});

test('a cleanup that fails does not replace the import result', {
  skip: process.platform === 'win32' || process.getuid?.() === 0,
}, async (t) => {
  const p = makeProfile(t);
  p.add('https://a.test/', 'alice', sealV10(p.key, 'secret'));
  p.database.close();
  const dpapi = fakeDpapi();
  const unprotect = async (blobs) => {
    // Once the copy exists, a read-only parent makes removing it fail.
    chmodSync(p.root, 0o500);
    return await dpapi.unprotect(blobs);
  };
  let report;
  try {
    report = await read(p, unprotect);
  } finally {
    chmodSync(p.root, 0o700);
  }
  assert.deepEqual(
    report.entries.map((entry) => entry.password),
    ['secret']
  );
  assert.equal(existsSync(p.work), true, 'the copy stayed because it could not be removed');
});
