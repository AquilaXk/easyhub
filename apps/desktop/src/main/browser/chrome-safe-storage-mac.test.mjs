import assert from 'node:assert/strict';
import { createCipheriv, pbkdf2Sync, randomBytes } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import test from 'node:test';

import {
  ChromeKeychainError,
  createSecurityKeychainReader,
  decryptMacV10,
  deriveMacKey,
} from './chrome-safe-storage-mac.ts';
import { readChromeLogins } from './chrome-login-data.ts';

// The scheme, spelled out with literals so the implementation is checked against the documented
// constants and not against itself: PBKDF2-HMAC-SHA1, salt "saltysalt", 1003 rounds, 16 bytes;
// AES-128-CBC with an IV of 16 spaces; the value is "v10" + ciphertext.
const keyFor = (password) => pbkdf2Sync(password, 'saltysalt', 1003, 16, 'sha1');
function sealMac(password, plaintext) {
  const cipher = createCipheriv('aes-128-cbc', keyFor(password), Buffer.from(' '.repeat(16), 'ascii'));
  return Buffer.concat([Buffer.from('v10'), cipher.update(plaintext, 'utf8'), cipher.final()]);
}

test('the derived key follows the documented PBKDF2 parameters', () => {
  const password = Buffer.from('Zk3x9Qw7Lm2Vb8Nc');
  assert.equal(deriveMacKey(password).toString('hex'), keyFor(password).toString('hex'));
  assert.equal(deriveMacKey(password).length, 16);
  assert.notEqual(
    deriveMacKey(Buffer.from('another-password')).toString('hex'),
    deriveMacKey(password).toString('hex')
  );
});

test('a v10 value built from the documented scheme decrypts, including multi-byte text', () => {
  const key = deriveMacKey(Buffer.from('Zk3x9Qw7Lm2Vb8Nc'));
  for (const text of ['correct horse', '비밀번호-🔑', 'x'.repeat(15), 'x'.repeat(16), 'x'.repeat(17)]) {
    const plain = decryptMacV10(key, sealMac('Zk3x9Qw7Lm2Vb8Nc', text));
    assert.equal(plain?.toString('utf8'), text);
  }
});

test('truncated, misaligned, wrong-key and untagged values are refused', () => {
  const key = deriveMacKey(Buffer.from('Zk3x9Qw7Lm2Vb8Nc'));
  const sealed = sealMac('Zk3x9Qw7Lm2Vb8Nc', 'secret value');
  assert.equal(decryptMacV10(key, sealed.subarray(0, 3)), undefined);
  assert.equal(decryptMacV10(key, sealed.subarray(0, sealed.length - 1)), undefined);
  assert.equal(decryptMacV10(key, Buffer.concat([Buffer.from('v11'), sealed.subarray(3)])), undefined);
  assert.notEqual(
    decryptMacV10(deriveMacKey(Buffer.from('other-password!!')), sealed)?.toString('utf8'),
    'secret value'
  );
  assert.equal(decryptMacV10(key.subarray(0, 8), sealed), undefined);
  const damaged = Buffer.from(sealed);
  damaged[damaged.length - 1] ^= 0xff;
  assert.notEqual(decryptMacV10(key, damaged)?.toString('utf8'), 'secret value');
});

test('the Keychain is read with fixed arguments, no shell, and the password is trimmed of its newline', async () => {
  const calls = [];
  const execFileImpl = (file, args, options, callback) => {
    calls.push({ file, args, options });
    callback(null, Buffer.from('Zk3x9Qw7Lm2Vb8Nc\n'));
  };
  const password = await createSecurityKeychainReader({ execFileImpl })();
  assert.equal(password.toString('utf8'), 'Zk3x9Qw7Lm2Vb8Nc');
  assert.equal(calls[0].file, '/usr/bin/security');
  assert.deepEqual(calls[0].args, ['find-generic-password', '-w', '-s', 'Chrome Safe Storage', '-a', 'Chrome']);
  assert.equal(calls[0].options.shell, undefined);
  assert.equal(calls[0].options.encoding, 'buffer');
  assert.ok(calls[0].options.timeout > 0 && calls[0].options.maxBuffer > 0);
});

test('a declined or missing Keychain item reads as "use the CSV step", never as an empty password', async () => {
  const failing =
    (error, out = Buffer.alloc(0)) =>
    (_file, _args, _options, callback) =>
      callback(error, out);
  for (const execFileImpl of [
    failing(Object.assign(new Error('User canceled the authorization'), { code: 128 })),
    failing(Object.assign(new Error('item not found'), { code: 44 })),
    failing(null, Buffer.from('\n')),
    failing(null, Buffer.alloc(0)),
  ]) {
    await assert.rejects(createSecurityKeychainReader({ execFileImpl })(), ChromeKeychainError);
  }
});

function macProfile(t, password, rows) {
  const root = mkdtempSync(join(tmpdir(), 'easyhub-mac-login-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const profile = join(root, 'Default');
  mkdirSync(profile, { recursive: true });
  const database = new DatabaseSync(join(profile, 'Login Data'));
  database.exec(`CREATE TABLE logins (
    origin_url VARCHAR NOT NULL, username_value VARCHAR, password_value BLOB,
    date_created INTEGER NOT NULL DEFAULT 0, date_last_used INTEGER NOT NULL DEFAULT 0,
    blacklisted_by_user INTEGER NOT NULL DEFAULT 0)`);
  const insert = database.prepare('INSERT INTO logins (origin_url, username_value, password_value) VALUES (?, ?, ?)');
  for (const [url, user, value] of rows(password)) insert.run(url, user, value);
  database.close();
  return { profile, work: join(root, 'work') };
}

test('a macOS profile imports v10 values, counts the rest, and never asks the Keychain when nothing needs it', async (t) => {
  const password = 'Zk3x9Qw7Lm2Vb8Nc';
  const p = macProfile(t, password, (pw) => [
    ['https://a.test/', 'alice', sealMac(pw, 'pw-a')],
    ['https://b.test/', 'bob', Buffer.concat([Buffer.from('v10'), randomBytes(7)])],
    ['https://c.test/', 'carol', Buffer.concat([Buffer.from('v20'), randomBytes(40)])],
    ['https://d.test/', 'dave', randomBytes(24)],
  ]);
  let asked = 0;
  let issued;
  const scheme = {
    async key() {
      asked += 1;
      issued = deriveMacKey(Buffer.from(password));
      return issued;
    },
    decrypt: decryptMacV10,
  };
  const report = await readChromeLogins({ profileDirectory: p.profile, workDirectory: p.work, scheme });
  assert.deepEqual(
    report.entries.map(({ url, username, password: value }) => [url, username, value]),
    [['https://a.test/', 'alice', 'pw-a']]
  );
  assert.equal(report.skippedV20, 1);
  assert.equal(report.failed, 2, 'truncated v10 and an unknown prefix; there is no legacy DPAPI form on macOS');
  assert.equal(asked, 1);
  assert.ok(
    issued.every((byte) => byte === 0),
    'the derived key was zeroed after the import'
  );

  const onlyV20 = macProfile(t, password, () => [
    ['https://c.test/', 'carol', Buffer.concat([Buffer.from('v20'), randomBytes(40)])],
  ]);
  const never = { key: async () => assert.fail('asked the Keychain'), decrypt: decryptMacV10 };
  assert.equal(
    (await readChromeLogins({ profileDirectory: onlyV20.profile, workDirectory: onlyV20.work, scheme: never }))
      .skippedV20,
    1
  );
});

test('a refused Keychain fails the import with the CSV hint and leaves no copy behind', async (t) => {
  const p = macProfile(t, 'x', (pw) => [['https://a.test/', 'alice', sealMac(pw, 'pw-a')]]);
  const scheme = {
    key: async () => {
      throw new ChromeKeychainError('Keychain access to the Chrome key was not granted.');
    },
    decrypt: decryptMacV10,
  };
  await assert.rejects(
    readChromeLogins({ profileDirectory: p.profile, workDirectory: p.work, scheme }),
    ChromeKeychainError
  );
  assert.equal(existsSync(p.work), false);
});
