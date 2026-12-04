// Saved passwords read straight from a Chrome profile, from the public storage format. Windows:
//   Local State        os_crypt.encrypted_key = base64("DPAPI" + DPAPI blob of the 32-byte AES key)
//   Login Data         SQLite, table `logins`, column `password_value`:
//     "v10" + 12-byte nonce + AES-256-GCM ciphertext + 16-byte tag   (Chrome 80 and later)
//     a bare DPAPI blob                                              (before Chrome 80)
//     "v20"                                                          (App-Bound, Chrome 127 and later)
// macOS (chrome-safe-storage-mac.ts) seals the same column with AES-128-CBC under a Keychain-derived key.
// A v20 value is counted and left alone: the CSV export is the way to bring those in.
import { createDecipheriv } from 'node:crypto';
import { copyFile, mkdir, readFile, rm, stat } from 'node:fs/promises';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import type { VaultImportEntry } from './credential-vault';
import type { DpapiUnprotect } from './dpapi-powershell';
import { chromeTimeToUnixMilliseconds } from './profile-import-history';

export const LOGIN_DATA_MAX_BYTES = 64 * 1024 * 1024;
export const LOCAL_STATE_MAX_BYTES = 16 * 1024 * 1024;
export const LOGIN_ROWS_MAX = 100_000;
export const LOGIN_VALUE_MAX_BYTES = 16 * 1024;
export const LOGIN_FIELD_MAX_CHARS = 16 * 1024;

const NONCE_BYTES = 12;
const TAG_BYTES = 16;
const KEY_BYTES = 32;
const V10 = Buffer.from('v10');
const V20 = Buffer.from('v20');
const DPAPI_BLOB_PREFIX = Buffer.from('DPAPI');
/** Every DPAPI blob starts with version 1 and the provider GUID of the system's data protection. */
const DPAPI_BLOB_MAGIC = Buffer.from([0x01, 0x00, 0x00, 0x00, 0xd0, 0x8c, 0x9d, 0xdf]);

export type PasswordValueKind = 'v10' | 'v20' | 'legacy-dpapi' | 'unknown';

export function classifyPasswordValue(value: Uint8Array): PasswordValueKind {
  const bytes = Buffer.from(value.buffer, value.byteOffset, value.byteLength);
  if (bytes.subarray(0, V10.length).equals(V10)) return 'v10';
  if (bytes.subarray(0, V20.length).equals(V20)) return 'v20';
  if (bytes.subarray(0, DPAPI_BLOB_MAGIC.length).equals(DPAPI_BLOB_MAGIC)) return 'legacy-dpapi';
  return 'unknown';
}

/** The plaintext of a v10 value, or undefined when it is truncated or fails authentication. */
export function decryptV10(key: Buffer, value: Uint8Array): Buffer | undefined {
  const bytes = Buffer.from(value.buffer, value.byteOffset, value.byteLength);
  if (key.length !== KEY_BYTES || bytes.length < V10.length + NONCE_BYTES + TAG_BYTES) return undefined;
  const nonce = bytes.subarray(V10.length, V10.length + NONCE_BYTES);
  const sealed = bytes.subarray(V10.length + NONCE_BYTES);
  const decipher = createDecipheriv('aes-256-gcm', key, nonce, { authTagLength: TAG_BYTES });
  decipher.setAuthTag(sealed.subarray(sealed.length - TAG_BYTES));
  // Both pieces hold plaintext: the chunk `update` returns and the rest `final` returns.
  const chunk = decipher.update(sealed.subarray(0, sealed.length - TAG_BYTES));
  try {
    return Buffer.concat([chunk, decipher.final()]);
  } catch {
    return undefined;
  } finally {
    chunk.fill(0);
  }
}

/** The DPAPI blob that wraps Chrome's AES key, from the text of Local State. */
export function wrappedKeyFromLocalState(localState: string): Buffer {
  let encoded: unknown;
  try {
    encoded = (JSON.parse(localState) as { os_crypt?: { encrypted_key?: unknown } }).os_crypt?.encrypted_key;
  } catch {
    throw new Error("Chrome's Local State could not be read.");
  }
  if (typeof encoded !== 'string' || !encoded) throw new Error('Chrome has no saved key for this profile.');
  const wrapped = Buffer.from(encoded, 'base64');
  const prefix = wrapped.subarray(0, DPAPI_BLOB_PREFIX.length);
  if (wrapped.length <= DPAPI_BLOB_PREFIX.length || !prefix.equals(DPAPI_BLOB_PREFIX)) {
    throw new Error("Chrome's saved key is not in a format this import reads.");
  }
  return wrapped.subarray(DPAPI_BLOB_PREFIX.length);
}

export interface ChromeLoginReport {
  entries: VaultImportEntry[];
  /** Passwords Chrome 127+ bound to its own process (v20): export them to CSV instead. */
  skippedV20: number;
  /** Passwords that could not be read: damaged, truncated, an unknown format or an oversized value. */
  failed: number;
}

/** How one platform's Chrome seals the values in Login Data. */
export interface ChromeValueScheme {
  /** Chrome's data key; asked for once, when the first v10 value needs it. The caller zeroes it. */
  key(): Promise<Buffer>;
  decrypt(key: Buffer, value: Uint8Array): Buffer | undefined;
  /** Windows before Chrome 80: values that are a bare DPAPI blob. Other platforms have none. */
  unprotectLegacy?: DpapiUnprotect;
}

export interface ReadChromeLoginsInput {
  profileDirectory: string;
  /** A private folder for the copy of Login Data; removed afterwards. */
  workDirectory: string;
  scheme: ChromeValueScheme;
}

async function readCapped(path: string, limit: number, what: string): Promise<Buffer> {
  if ((await stat(path)).size > limit) throw new Error(`${what} is too large to import.`);
  return await readFile(path);
}

/** Windows: the AES key sits in Local State, wrapped by DPAPI for this account. */
export function windowsChromeScheme(userDataDirectory: string, unprotect: DpapiUnprotect): ChromeValueScheme {
  return {
    async key() {
      const localState = await readCapped(
        join(userDataDirectory, 'Local State'),
        LOCAL_STATE_MAX_BYTES,
        "Chrome's Local State"
      );
      const text = localState.toString('utf8');
      localState.fill(0);
      const [key] = await unprotect([wrappedKeyFromLocalState(text)]);
      if (!key) throw new Error("Windows could not unlock Chrome's saved key for this account.");
      if (key.length !== KEY_BYTES) {
        key.fill(0);
        throw new Error("Chrome's saved key has an unexpected size.");
      }
      return key;
    },
    decrypt: decryptV10,
    unprotectLegacy: unprotect,
  };
}

interface LoginRow {
  url: string;
  username: string;
  value: Uint8Array;
  lastUsedAt: number;
}

function readLoginRows(databasePath: string): { rows: LoginRow[]; failed: number } {
  const database = new DatabaseSync(databasePath, { readOnly: true });
  try {
    const statement = database.prepare(
      'SELECT origin_url, username_value, password_value, date_last_used, date_created ' +
        'FROM logins WHERE blacklisted_by_user = 0 LIMIT ?'
    );
    statement.setReadBigInts(true);
    const found = statement.all(BigInt(LOGIN_ROWS_MAX + 1)) as Array<Record<string, unknown>>;
    if (found.length > LOGIN_ROWS_MAX) throw new Error('Chrome has too many saved passwords to import.');
    const rows: LoginRow[] = [];
    let failed = 0;
    for (const row of found) {
      const { origin_url: url, username_value: username, password_value: value } = row;
      // No password at all (a federated sign-in, a "never save" site): nothing to import.
      if (value instanceof Uint8Array && value.byteLength === 0) continue;
      if (
        typeof url !== 'string' ||
        typeof username !== 'string' ||
        !(value instanceof Uint8Array) ||
        value.byteLength > LOGIN_VALUE_MAX_BYTES ||
        url.length > LOGIN_FIELD_MAX_CHARS ||
        username.length > LOGIN_FIELD_MAX_CHARS
      ) {
        failed += 1;
        continue;
      }
      const used = chromeTimeToUnixMilliseconds(row.date_last_used);
      rows.push({ url, username, value, lastUsedAt: used || chromeTimeToUnixMilliseconds(row.date_created) });
    }
    return { rows, failed };
  } finally {
    database.close();
  }
}

function plaintextToEntry(row: LoginRow, plaintext: Buffer): VaultImportEntry | undefined {
  try {
    const password = new TextDecoder('utf-8', { fatal: true }).decode(plaintext);
    return {
      url: row.url,
      username: row.username,
      password,
      ...(row.lastUsedAt > 0 ? { lastUsedAt: row.lastUsedAt } : {}),
    };
  } catch {
    return undefined;
  } finally {
    plaintext.fill(0);
  }
}

/** Reads and decrypts a profile's saved passwords. The browser must not hold Login Data open;
 *  the file is copied into `workDirectory` first so Chrome's own file is never written. */
export async function readChromeLogins(input: ReadChromeLoginsInput): Promise<ChromeLoginReport> {
  const source = join(input.profileDirectory, 'Login Data');
  const report: ChromeLoginReport = { entries: [], skippedV20: 0, failed: 0 };
  const snapshot = join(input.workDirectory, 'Login Data');
  let key: Buffer | undefined;
  try {
    const size = await stat(source).then(
      (info) => info.size,
      () => undefined
    );
    if (size === undefined) return report;
    if (size > LOGIN_DATA_MAX_BYTES) throw new Error("Chrome's saved password database is too large to import.");
    await rm(input.workDirectory, { recursive: true, force: true });
    await mkdir(input.workDirectory, { recursive: true });
    await copyFile(source, snapshot);
    const { rows, failed } = readLoginRows(snapshot);
    report.failed = failed;
    const legacy: LoginRow[] = [];
    for (const row of rows) {
      const kind = classifyPasswordValue(row.value);
      if (kind === 'v20') {
        report.skippedV20 += 1;
      } else if (kind === 'legacy-dpapi' && input.scheme.unprotectLegacy) {
        legacy.push(row);
      } else if (kind === 'v10') {
        key ??= await input.scheme.key();
        const plaintext = input.scheme.decrypt(key, row.value);
        const entry = plaintext && plaintextToEntry(row, plaintext);
        if (entry) report.entries.push(entry);
        else report.failed += 1;
      } else {
        report.failed += 1;
      }
    }
    const unprotectLegacy = input.scheme.unprotectLegacy;
    if (legacy.length && unprotectLegacy) {
      const plaintexts = await unprotectLegacy(legacy.map((row) => Buffer.from(row.value)));
      legacy.forEach((row, index) => {
        const plaintext = plaintexts[index];
        const entry = plaintext && plaintextToEntry(row, plaintext);
        if (entry) report.entries.push(entry);
        else report.failed += 1;
      });
    }
    return report;
  } finally {
    key?.fill(0);
    // The copy holds only what Chrome stored encrypted; a cleanup that fails must not replace the import's result.
    await rm(input.workDirectory, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }).catch(
      () => undefined
    );
  }
}
