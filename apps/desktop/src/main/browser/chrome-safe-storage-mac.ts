// Chrome's saved passwords on macOS, from the browser's public storage scheme (re-implemented from
// the constants below; no Chromium code is copied). Checked against Chromium's BSD-3-Clause sources:
//   components/os_crypt/common/keychain_password_mac.mm   Keychain item: service "Chrome Safe Storage", account "Chrome"
//   components/os_crypt/async/browser/keychain_key_provider.mm   PBKDF2-HMAC-SHA1(password, "saltysalt", 1003 iterations) -> 16-byte key; value tag "v10"
//   components/os_crypt/async/common/encryptor.cc   AES-128-CBC, PKCS#7 padding, fixed IV of 16 spaces
// The Keychain prompt is the operating system asking the person; a refusal means "use the CSV step".
// The password and the derived key stay in memory only and are zeroed once the import is done.
import { execFile } from 'node:child_process';
import { createDecipheriv, pbkdf2Sync } from 'node:crypto';

export const SAFE_STORAGE_SERVICE = 'Chrome Safe Storage';
export const SAFE_STORAGE_ACCOUNT = 'Chrome';
/** The person may have to type their login password into the Keychain prompt. */
export const KEYCHAIN_TIMEOUT_MS = 60_000;
/** A Safe Storage password is a 16-character random string; anything near this cap is not one. */
const KEYCHAIN_MAX_BYTES = 1024;

const SALT = Buffer.from('saltysalt');
const ITERATIONS = 1003;
const KEY_BYTES = 16;
const IV = Buffer.alloc(16, 0x20);
const V10 = Buffer.from('v10');
const BLOCK_BYTES = 16;

/** The Keychain read failed or was declined: the passwords can still come in through a CSV export. */
export class ChromeKeychainError extends Error {}

/** Chrome's Safe Storage password as bytes, or a ChromeKeychainError. */
export type ReadKeychainPassword = () => Promise<Buffer>;

type ExecFile = typeof execFile;

export function createSecurityKeychainReader(
  options: { execFileImpl?: ExecFile; timeoutMs?: number } = {}
): ReadKeychainPassword {
  const run = options.execFileImpl ?? execFile;
  const timeout = options.timeoutMs ?? KEYCHAIN_TIMEOUT_MS;
  return () =>
    new Promise<Buffer>((resolve, reject) => {
      // Fixed arguments and no shell: nothing the person or a file supplies reaches the command line.
      run(
        '/usr/bin/security',
        ['find-generic-password', '-w', '-s', SAFE_STORAGE_SERVICE, '-a', SAFE_STORAGE_ACCOUNT],
        { encoding: 'buffer', timeout, maxBuffer: KEYCHAIN_MAX_BYTES, windowsHide: true },
        (error, stdout) => {
          const output = Buffer.isBuffer(stdout) ? stdout : Buffer.alloc(0);
          const end = output.length > 0 && output[output.length - 1] === 0x0a ? output.length - 1 : output.length;
          if (error || end === 0) {
            output.fill(0);
            reject(new ChromeKeychainError('Keychain access to the Chrome key was not granted.'));
            return;
          }
          const password = Buffer.from(output.subarray(0, end));
          output.fill(0);
          resolve(password);
        }
      );
    });
}

/** PBKDF2-HMAC-SHA1 of the Keychain password with Chrome's fixed salt and iteration count. */
export function deriveMacKey(password: Uint8Array): Buffer {
  return pbkdf2Sync(password, SALT, ITERATIONS, KEY_BYTES, 'sha1');
}

/** The plaintext of a macOS v10 value (AES-128-CBC), or undefined when it is truncated, misaligned or its padding is wrong. */
export function decryptMacV10(key: Buffer, value: Uint8Array): Buffer | undefined {
  const bytes = Buffer.from(value.buffer, value.byteOffset, value.byteLength);
  if (key.length !== KEY_BYTES || !bytes.subarray(0, V10.length).equals(V10)) return undefined;
  const sealed = bytes.subarray(V10.length);
  if (sealed.length < BLOCK_BYTES || sealed.length % BLOCK_BYTES !== 0) return undefined;
  const decipher = createDecipheriv('aes-128-cbc', key, IV);
  const chunk = decipher.update(sealed);
  try {
    return Buffer.concat([chunk, decipher.final()]);
  } catch {
    return undefined;
  } finally {
    chunk.fill(0);
  }
}
