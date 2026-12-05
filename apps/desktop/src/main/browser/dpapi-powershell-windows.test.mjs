// The real Windows data protection, through the Windows PowerShell of the machine this runs on. Every case skips
// elsewhere: the release gate's Windows leg is where it runs (scripts/ci/coverage/plan.json, windows-only).
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createCipheriv, randomBytes } from 'node:crypto';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import test from 'node:test';

import { readChromeLogins, windowsChromeScheme } from './chrome-login-data.ts';
import { createPowerShellDpapi } from './dpapi-powershell.ts';

const windowsOnly = { skip: process.platform !== 'win32' && 'Windows only' };

/** DPAPI-protects `bytes` for the current account, the way Chrome wraps its key. */
function protect(bytes) {
  const script = [
    "$ErrorActionPreference = 'Stop'",
    'Add-Type -AssemblyName System.Security',
    '$plain = [Convert]::FromBase64String([Console]::In.ReadLine())',
    '[Convert]::ToBase64String([System.Security.Cryptography.ProtectedData]::Protect($plain, $null, [System.Security.Cryptography.DataProtectionScope]::CurrentUser))',
  ].join('; ');
  const out = execFileSync(
    join(process.env.SystemRoot, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe'),
    ['-NoProfile', '-NonInteractive', '-EncodedCommand', Buffer.from(script, 'utf16le').toString('base64')],
    { input: `${bytes.toString('base64')}\n`, encoding: 'ascii' }
  );
  return Buffer.from(out.trim(), 'base64');
}

test('Windows data protection unwraps what this account protected, in order, and refuses anything else', windowsOnly, async () => {
  const unprotect = createPowerShellDpapi();
  const first = randomBytes(32);
  const second = Buffer.from('second secret', 'utf8');
  const result = await unprotect([protect(first), Buffer.from('not a data protection blob'), protect(second)]);
  assert.ok(result[0]?.equals(first));
  assert.equal(result[1], undefined);
  assert.ok(result[2]?.equals(second));
});

test('a Chrome profile whose key and old passwords Windows protects is read end to end', windowsOnly, async (t) => {
  const root = mkdtempSync(join(tmpdir(), 'easyhub-real-dpapi-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const userData = join(root, 'User Data');
  const profile = join(userData, 'Default');
  mkdirSync(profile, { recursive: true });
  const key = randomBytes(32);
  writeFileSync(
    join(userData, 'Local State'),
    JSON.stringify({ os_crypt: { encrypted_key: Buffer.concat([Buffer.from('DPAPI'), protect(key)]).toString('base64') } })
  );
  const nonce = randomBytes(12);
  const cipher = createCipheriv('aes-256-gcm', key, nonce, { authTagLength: 16 });
  const sealed = Buffer.concat([cipher.update('pw-v10', 'utf8'), cipher.final()]);
  const database = new DatabaseSync(join(profile, 'Login Data'));
  database.exec(`CREATE TABLE logins (origin_url VARCHAR NOT NULL, username_value VARCHAR, password_value BLOB,
    date_created INTEGER NOT NULL DEFAULT 0, date_last_used INTEGER NOT NULL DEFAULT 0, blacklisted_by_user INTEGER NOT NULL DEFAULT 0)`);
  const add = database.prepare('INSERT INTO logins (origin_url, username_value, password_value) VALUES (?, ?, ?)');
  add.run('https://v10.example.test/', 'alice', Buffer.concat([Buffer.from('v10'), nonce, sealed, cipher.getAuthTag()]));
  add.run('https://old.example.test/', 'bob', protect(Buffer.from('pw-legacy', 'utf8')));
  add.run('https://locked.example.test/', 'carol', Buffer.concat([Buffer.from('v20'), randomBytes(40)]));
  database.close();

  const report = await readChromeLogins({
    profileDirectory: profile,
    workDirectory: join(root, 'work'),
    scheme: windowsChromeScheme(userData, createPowerShellDpapi()),
  });
  assert.deepEqual(
    report.entries.map(({ username, password }) => [username, password]).sort(),
    [
      ['alice', 'pw-v10'],
      ['bob', 'pw-legacy'],
    ]
  );
  assert.equal(report.skippedV20, 1);
  assert.equal(report.failed, 0);
});
