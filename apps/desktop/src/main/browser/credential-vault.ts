/** The saved-login vault: one sealed file (`browser-password-vault.bin`) in the `{ version: 1, credentials }`
 *  format the Chrome import wrote, so older vaults keep opening; fields added since are optional. One login per
 *  HTTPS origin and exact username. Passwords and authenticator keys never leave this process: listings
 *  carry only the site, the username and masked labels. */
import { createHash } from 'node:crypto';
import { existsSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { app, safeStorage } from 'electron';

import {
  addPendingPause,
  clearPendingPauses,
  readPendingPauses,
  readVaultFile,
  writeVaultFile,
} from './credential-vault-file';
import { parseTotpSecret, totpCode } from './totp';
import { noticeSecretStorageFailure, noticingSafeStorage } from './secret-storage-notice';
import { isExactSecureOrigin, originMatchesWithWww, secureOrigin } from './secure-origin';
import { nativeT } from '../native-i18n';
import { translateNativeUi } from '../../shared/native-ui';

export { secureOrigin };

export const VAULT_FILE_NAME = 'browser-password-vault.bin';

export type VaultLoginSource = 'chat' | 'manual' | 'chrome' | 'csv' | 'browser';
const SOURCES: readonly VaultLoginSource[] = ['chat', 'manual', 'chrome', 'csv', 'browser'];
const APP_SAVED_SOURCES: ReadonlySet<VaultLoginSource> = new Set(['chat', 'manual', 'browser']);

/** True when a login was saved directly in EasyHub (not imported from Chrome/CSV). */
export function isAppSavedSource(source: VaultLoginSource): boolean {
  return APP_SAVED_SOURCES.has(source);
}

export interface VaultLoginEntry {
  origin: string;
  username: string;
  password: string;
  source: VaultLoginSource;
  totpSecret?: string;
}

/** An account auto sign-in may use, with a masked label. `ambiguous`: the
 *  page's identifier fits this and other logins that differ only by username
 *  case, none exactly, so no one of them may be picked by guessing. */
export interface VaultSignInAccount {
  id: string;
  label: string;
  ambiguous?: true;
}

/** An import row (Chrome or a CSV file): the saved page address, the login,
 *  and optionally an authenticator key the export carried. */
export interface VaultImportEntry {
  url: string;
  username: string;
  password: string;
  note?: string;
  totpSecret?: string;
  /** When Chrome last used the login (ms since the Unix epoch; its last change
   *  or creation when it never used it); a re-import raises the stored date, never lowers it. */
  lastUsedAt?: number;
}

/** What `mergeImportTracked` did with an import. `previous` is a login sealed as the vault is: the old values
 *  of an overwritten login, never plaintext. */
export interface VaultImportOutcome {
  /** Ids of the logins the import created. */
  added: string[];
  /** Entries the vault already held with the same password. */
  unchanged: number;
  overwritten: Array<{ id: string; previous: Buffer }>;
  /** Same origin and username, a different password, and not applied. */
  conflicts: VaultImportEntry[];
}

export interface VaultImportRevert {
  removed: number;
  restored: number;
}

/** A saved login as listings show it: no password, no authenticator key. */
export interface VaultLoginSummary {
  id: string;
  origin: string;
  username: string;
  hasPassword: boolean;
  hasTotp: boolean;
  source: VaultLoginSource;
  note: string;
  /** False after the site was signed out here: the agent no longer signs in by itself. */
  autoSignIn: boolean;
}

/** An edit from 설정 › 인증 관리. A blank password keeps the saved one; a blank
 *  authenticator key removes it, an absent one keeps it. */
export interface VaultLoginUpdate {
  origin?: string;
  username?: string;
  password?: string;
  totpSecret?: string;
  note?: string;
}

interface StoredVaultLogin {
  id: string;
  /** The HTTPS address it was saved for (an origin, or a Chrome sign-in URL). */
  url: string;
  username: string;
  password: string;
  note: string;
  source: VaultLoginSource;
  totpSecret?: string;
  /** False once the site was signed out here; auto sign-in skips it until a save. */
  autoSignIn: boolean;
  /** When it was last saved or re-saved (ms); metadata, never the secret. */
  savedAt?: number;
  /** When auto sign-in or an explicit `savedAccount` fill last signed in with
   *  it (ms); metadata, never the secret. */
  lastUsedAt?: number;
  /** When Chrome last used it, from the import (ms); metadata, never the secret. */
  chromeUsedAt?: number;
}

/** When the login was last used or saved (ms): the latest of its own use, its
 *  save and Chrome's last use of it. 0 when none is known. */
function recency(login: StoredVaultLogin): number {
  return Math.max(login.lastUsedAt ?? 0, login.savedAt ?? 0, login.chromeUsedAt ?? 0);
}

/** A login's masked display label: the first and last visible character with
 *  the rest hidden, the host kept on an email. The agent never sees more. */
export function maskedCredentialLabel(username: string, locale?: string): string {
  const savedAccount = (): string =>
    typeof locale === 'string' && locale ? translateNativeUi(locale, 'Saved account') : nativeT('Saved account');
  const value = username.trim();
  if (!value) return savedAccount();
  const at = value.lastIndexOf('@');
  if (at > 0 && at < value.length - 1) {
    const local = value.slice(0, at);
    const masked = local.length < 3 ? `${local[0] || ''}•••` : `${local[0]}•••${local.at(-1)}`;
    return `${masked}@${value.slice(at + 1)}`;
  }
  if (value.length < 3) return savedAccount();
  return `${value[0]}•••${value.at(-1)}`;
}

function loginId(url: string, username: string): string {
  return createHash('sha256').update(`${url}\0${username}`).digest('hex').slice(0, 24);
}

/** A stored or entered text, verbatim: no length is imposed on a credential,
 *  so what was saved is exactly what is read back and written again. */
function field(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

function parseSource(value: unknown): VaultLoginSource {
  return SOURCES.includes(value as VaultLoginSource) ? (value as VaultLoginSource) : 'chrome';
}

/** One stored entry as the vault reads it; undefined when it is not a usable login. */
function parseStoredLogin(entry: unknown): StoredVaultLogin | undefined {
  if (!entry || typeof entry !== 'object') return undefined;
  const value = entry as Record<string, unknown>;
  const url = field(value.url);
  const username = field(value.username);
  const password = field(value.password);
  if (!/^[a-f0-9]{24}$/.test(String(value.id || '')) || !secureOrigin(url) || !username || !password) return undefined;
  return {
    id: String(value.id),
    url,
    username,
    password,
    note: field(value.note),
    source: parseSource(value.source),
    ...(field(value.totpSecret) ? { totpSecret: field(value.totpSecret) } : {}),
    autoSignIn: value.autoSignIn !== false,
    ...(Number(value.savedAt) > 0 ? { savedAt: Number(value.savedAt) } : {}),
    ...(Number(value.lastUsedAt) > 0 ? { lastUsedAt: Number(value.lastUsedAt) } : {}),
    ...(Number(value.chromeUsedAt) > 0 ? { chromeUsedAt: Number(value.chromeUsedAt) } : {}),
  };
}

const unsealVault = noticingSafeStorage((sealed: Buffer): string => safeStorage.decryptString(sealed));

const vaultLocks = new Map<string, Promise<unknown>>();

function withVaultLock<T>(key: string, work: () => Promise<T>): Promise<T> {
  const previous = vaultLocks.get(key) ?? Promise.resolve();
  const result = previous.then(work, work);
  const tail = result.then(
    () => undefined,
    () => undefined
  );
  vaultLocks.set(key, tail);
  void tail.then(() => {
    if (vaultLocks.get(key) === tail) vaultLocks.delete(key);
  });
  return result;
}

type Seal = (plaintext: string) => Buffer;
type Unseal = (sealed: Buffer) => string;

export interface CredentialVaultOptions {
  userDataDirectory: string;
  /** Test seam: the keychain that seals and opens the file; safeStorage by default. */
  seal?: Seal;
  unseal?: Unseal;
}

export class CredentialVault {
  private readonly file: string;
  /** The per-path transaction queue key: the resolved absolute file path. */
  private readonly lockKey: string;
  private readonly seal: Seal;
  private readonly unseal: Unseal;
  /** The default keychain enforces OS encryption availability; a test seam does not. */
  private readonly usesSafeStorage: boolean;

  constructor(options: CredentialVaultOptions) {
    this.file = join(options.userDataDirectory, VAULT_FILE_NAME);
    this.lockKey = resolve(this.file);
    this.usesSafeStorage = !options.seal;
    this.seal = options.seal ?? noticingSafeStorage((plaintext: string) => safeStorage.encryptString(plaintext));
    this.unseal = options.unseal ?? unsealVault;
  }

  /** Run a transaction in this file's queue (shared across instances). */
  private transaction<T>(work: () => Promise<T>): Promise<T> {
    return withVaultLock(this.lockKey, work);
  }

  /** The stored logins, keeping every entry an older vault held. */
  private async load(): Promise<StoredVaultLogin[]> {
    if (!existsSync(this.file)) return [];
    if (this.usesSafeStorage && !safeStorage.isEncryptionAvailable()) {
      noticeSecretStorageFailure();
      throw new Error('Credential encryption is unavailable.');
    }
    let parsed: unknown;
    try {
      parsed = await readVaultFile(this.file, this.unseal);
    } catch {
      throw new Error('The stored browser credential vault could not be opened.');
    }
    // A document that is not the vault's shape must not read as an empty
    // vault: the next save would replace it.
    if (
      parsed !== null &&
      !(typeof parsed === 'object' && Array.isArray((parsed as { credentials?: unknown }).credentials))
    ) {
      throw new Error('The stored browser credential vault could not be opened.');
    }
    const entries = parsed ? (parsed as { credentials: unknown[] }).credentials : [];
    const logins = entries.flatMap((entry) => {
      const login = parseStoredLogin(entry);
      return login ? [login] : [];
    });
    return this.foldPendingPauses(logins);
  }

  /** Applies the pauses recorded while the vault could not be opened to the
   *  logins just read, seals them into the vault and drops the record. */
  private async foldPendingPauses(logins: StoredVaultLogin[]): Promise<StoredVaultLogin[]> {
    const recorded = await readPendingPauses(this.file);
    // Which sites were signed out cannot be told: refuse, as for a damaged vault.
    // Clearing the imported data (the vault and this record) is the way out.
    if (!recorded) throw new Error('The stored browser credential vault could not be opened.');
    const pending = new Set(recorded);
    if (!pending.size) return logins;
    let changed = false;
    for (const login of logins) {
      if (login.autoSignIn && pending.has(secureOrigin(login.url))) {
        login.autoSignIn = false;
        changed = true;
      }
    }
    if (changed) await this.save(logins);
    await clearPendingPauses(this.file);
    return logins;
  }

  private async save(logins: StoredVaultLogin[]): Promise<void> {
    const credentials = logins.map((login) => ({
      id: login.id,
      url: login.url,
      username: login.username,
      password: login.password,
      note: login.note,
      source: login.source,
      ...(login.totpSecret ? { totpSecret: login.totpSecret } : {}),
      ...(login.autoSignIn === false ? { autoSignIn: false } : {}),
      ...(login.savedAt ? { savedAt: login.savedAt } : {}),
      ...(login.lastUsedAt ? { lastUsedAt: login.lastUsedAt } : {}),
      ...(login.chromeUsedAt ? { chromeUsedAt: login.chromeUsedAt } : {}),
    }));
    await writeVaultFile(this.file, this.seal(JSON.stringify({ version: 1, credentials })), this.unseal);
  }

  private static summary(login: StoredVaultLogin): VaultLoginSummary {
    return {
      id: login.id,
      origin: secureOrigin(login.url),
      username: login.username,
      hasPassword: Boolean(login.password),
      hasTotp: Boolean(login.totpSecret),
      source: login.source,
      note: login.note,
      autoSignIn: login.autoSignIn,
    };
  }

  /** Every saved login, newest origins first, with no secrets. */
  list(): Promise<VaultLoginSummary[]> {
    return this.transaction(() => this.listCore());
  }

  private async listCore(): Promise<VaultLoginSummary[]> {
    return (await this.load())
      .map((login) => CredentialVault.summary(login))
      .sort((a, b) => a.origin.localeCompare(b.origin) || a.username.localeCompare(b.username));
  }

  /** The accounts auto sign-in may use for `origin`: masked labels, and only
   *  logins with a password that were not signed out here. */
  accountsFor(origin: string): Promise<Array<{ id: string; label: string }>> {
    return this.transaction(() => this.accountsForCore(origin));
  }

  private async accountsForCore(origin: string): Promise<Array<{ id: string; label: string }>> {
    const wanted = secureOrigin(origin);
    if (!wanted) return [];
    return (await this.load())
      .filter((login) => originMatchesWithWww(login.url, wanted) && login.password && login.autoSignIn)
      .sort((a, b) => {
        const exactDiff = Number(isExactSecureOrigin(b.url, wanted)) - Number(isExactSecureOrigin(a.url, wanted));
        if (exactDiff !== 0) return exactDiff;
        return maskedCredentialLabel(a.username).localeCompare(maskedCredentialLabel(b.username));
      })
      .map((login) => ({ id: login.id, label: maskedCredentialLabel(login.username) }));
  }

  /** The accounts auto sign-in may use for `origin`, the one to use first:
   *  the account whose username is the identifier `prefilled` on the page
   *  (exact first; case-insensitive for an email), then exact-origin matches
   *  ahead of `www.`-variant matches, then the one used or saved most recently
   *  — the latest of its auto sign-in or `savedAccount` use, its save and
   *  Chrome's own last use of an imported login (a later entry of the file
   *  ties). When no username is exactly the identifier and two or more distinct
   *  usernames equal it ignoring case (any identifier, email or not), those
   *  accounts come first, marked `ambiguous`: the page does not say which one,
   *  and the caller must not pick. Masked labels only. */
  preferredAccountsFor(origin: string, prefilled = ''): Promise<VaultSignInAccount[]> {
    return this.transaction(async () => {
      const wanted = secureOrigin(origin);
      if (!wanted) return [];
      const typed = prefilled.trim();
      const folded = (username: string) =>
        Boolean(typed) && username !== typed && username.toLowerCase() === typed.toLowerCase();
      const accounts = (await this.load())
        .map((login, index) => ({ login, index }))
        .filter(({ login }) => originMatchesWithWww(login.url, wanted) && login.password && login.autoSignIn);
      const variants = new Set(
        accounts.filter(({ login }) => folded(login.username)).map(({ login }) => login.username)
      );
      const ambiguous = variants.size > 1 && !accounts.some(({ login }) => login.username === typed);
      // The exact username first; an email also matches ignoring case, after it.
      const sameness = (username: string) => {
        if (!typed) return 0;
        if (username === typed) return 2;
        return folded(username) && (ambiguous || typed.includes('@')) ? 1 : 0;
      };
      return accounts
        .map((account) => ({
          ...account,
          match: sameness(account.login.username),
          exactOrigin: isExactSecureOrigin(account.login.url, wanted) ? 1 : 0,
        }))
        .sort(
          (a, b) =>
            b.match - a.match ||
            b.exactOrigin - a.exactOrigin ||
            recency(b.login) - recency(a.login) ||
            b.index - a.index
        )
        .map(({ login, match }) => ({
          id: login.id,
          label: maskedCredentialLabel(login.username),
          ...(ambiguous && match === 1 ? { ambiguous: true as const } : {}),
        }));
    });
  }

  /** The current one-time code of login `id` on `origin` from its stored
   *  authenticator key; '' without a key, for another origin, or a bad key.
   *  Made here and handed to the host's fill only. */
  totpCodeFor(id: string, origin: string, nowMs: number = Date.now()): Promise<string> {
    return this.transaction(async () => {
      const wanted = secureOrigin(origin);
      const login = (await this.load()).find((candidate) => candidate.id === id);
      if (!wanted || !login?.totpSecret || !originMatchesWithWww(login.url, wanted)) return '';
      try {
        return totpCode(parseTotpSecret(login.totpSecret), nowMs);
      } catch {
        return '';
      }
    });
  }

  /** Record that login `id` just signed in: auto sign-in, or an explicit
   *  `savedAccount` fill the form took. */
  markUsed(id: string): Promise<void> {
    return this.transaction(async () => {
      const logins = await this.load();
      const login = logins.find((candidate) => candidate.id === id);
      if (!login) return;
      login.lastUsedAt = Date.now();
      await this.save(logins);
    });
  }

  /** Whether this vault can seal logins right now (OS keychain available, or a test seam). */
  isWritable(): boolean {
    return !this.usesSafeStorage || safeStorage.isEncryptionAvailable();
  }

  /** Compare a candidate login against what the vault already holds for
   *  `(origin, username)` without exposing any stored password outside the vault. */
  matchLogin(origin: string, username: string, password: string): Promise<'same' | 'different' | 'missing'> {
    return this.transaction(async () => {
      const wanted = secureOrigin(origin);
      const user = field(username).trim();
      const secret = field(password);
      if (!wanted || !user || !secret) return 'missing';
      const loaded = await this.load();
      const existing =
        loaded.find((login) => isExactSecureOrigin(login.url, wanted) && login.username === user) ??
        loaded.find((login) => originMatchesWithWww(login.url, wanted) && login.username === user);
      if (!existing) return 'missing';
      return existing.password === secret ? 'same' : 'different';
    });
  }

  /** Save one login (origin+username, exactly, is one entry): its password,
   *  source and authenticator key are replaced, note kept unless the entry is
   *  new, and the auto sign-in pause is cleared. */
  upsert(entry: VaultLoginEntry): Promise<void> {
    return this.transaction(() => this.upsertCore(entry));
  }

  private async upsertCore(entry: VaultLoginEntry): Promise<void> {
    const logins = await this.load();
    upsertInto(logins, entry);
    await this.save(logins);
  }

  /** Merge an import (Chrome or a CSV file) into the vault and report what it did. The same origin+username
   *  (exactly) with the same password is unchanged and left alone (only Chrome's last-use date is raised, and a
   *  missing authenticator key filled in). With a different password it is a conflict: replaced, with the
   *  previous login sealed so `revertImport` can bring it back, when `overwrite` is set, otherwise returned
   *  untouched. New logins are added. The vault is never wiped first. */
  mergeImportTracked(
    source: VaultLoginSource,
    entries: readonly VaultImportEntry[],
    overwrite: boolean,
    options?: { protectAppSaved?: boolean }
  ): Promise<VaultImportOutcome> {
    return this.transaction(() => this.mergeImportTrackedCore(source, entries, overwrite, options));
  }

  private async mergeImportTrackedCore(
    source: VaultLoginSource,
    entries: readonly VaultImportEntry[],
    overwrite: boolean,
    options?: { protectAppSaved?: boolean }
  ): Promise<VaultImportOutcome> {
    const logins = await this.load();
    const index = new Map<string, StoredVaultLogin>();
    for (const login of logins) index.set(`${secureOrigin(login.url)}\0${login.username}`, login);
    const isExternalImport = source === 'chrome' || source === 'csv';
    const protectAppSaved = options?.protectAppSaved === true;
    const outcome: VaultImportOutcome = { added: [], unchanged: 0, overwritten: [], conflicts: [] };
    // Chrome keeps one row per sign-in URL, so one login may arrive twice: the later row wins and the later date wins.
    const batch = new Map<
      string,
      { entry: VaultImportEntry; origin: string; username: string; password: string; totpSecret?: string }
    >();
    const usedAt = new Map<string, number>();
    for (const entry of entries) {
      const origin = secureOrigin(entry.url);
      const username = field(entry.username).trim();
      const password = field(entry.password);
      if (!origin || !username || !password) continue;
      const key = `${origin}\0${username}`;
      batch.set(key, { entry, origin, username, password, totpSecret: usableTotpSecret(entry.totpSecret) });
      if (Number(entry.lastUsedAt) > 0) usedAt.set(key, Math.max(usedAt.get(key) ?? 0, Number(entry.lastUsedAt)));
    }
    let changed = false;
    for (const [key, { entry, origin, username, password, totpSecret }] of batch) {
      // Exact origin first; for Chrome/CSV imports, also avoid shadowing an app-saved login across www. variants.
      const existing =
        index.get(key) ??
        (isExternalImport
          ? logins.find(
              (login) =>
                isAppSavedSource(login.source) && login.username === username && originMatchesWithWww(login.url, origin)
            )
          : undefined);
      if (!existing) {
        const login: StoredVaultLogin = {
          id: loginId(entry.url, username),
          url: entry.url,
          username,
          password,
          note: field(entry.note),
          source,
          ...(totpSecret ? { totpSecret } : {}),
          autoSignIn: true,
        };
        logins.push(login);
        index.set(key, login);
        outcome.added.push(login.id);
      } else if (existing.password === password) {
        outcome.unchanged += 1;
        if (totpSecret && !existing.totpSecret) {
          existing.totpSecret = totpSecret;
          changed = true;
        }
        continue;
      } else if (
        isExternalImport &&
        isAppSavedSource(existing.source) &&
        (protectAppSaved || !isExactSecureOrigin(existing.url, origin))
      ) {
        // Keep app-saved logins intact when protected or matched across a www. variant.
        outcome.unchanged += 1;
        usedAt.delete(key);
        continue;
      } else if (overwrite) {
        outcome.overwritten.push({ id: existing.id, previous: this.seal(JSON.stringify(existing)) });
        existing.password = password;
        existing.note = field(entry.note) || existing.note;
        existing.source = source;
        if (totpSecret) existing.totpSecret = totpSecret;
      } else {
        outcome.conflicts.push(entry);
        usedAt.delete(key);
        continue;
      }
      changed = true;
    }
    for (const [key, chromeUsedAt] of usedAt) {
      const login = index.get(key);
      if (login && chromeUsedAt > (login.chromeUsedAt ?? 0)) {
        login.chromeUsedAt = chromeUsedAt;
        changed = true;
      }
    }
    if (changed) await this.save(logins);
    return outcome;
  }

  /** Undo an import: remove the logins it added and put back the logins it overwrote, as `mergeImportTracked`
   *  reported them, one previous value per login. A login deleted since then is not brought back. */
  revertImport(added: readonly string[], overwritten: VaultImportOutcome['overwritten']): Promise<VaultImportRevert> {
    return this.transaction(async () => {
      const logins = await this.load();
      const gone = new Set(added);
      const next = logins.filter((login) => !gone.has(login.id));
      const removed = logins.length - next.length;
      const slots = new Map(next.map((login, slot) => [login.id, slot]));
      let restored = 0;
      for (const { id, previous } of overwritten) {
        const slot = slots.get(id);
        const login = slot === undefined ? undefined : parseStoredLogin(JSON.parse(this.unseal(previous)));
        if (slot !== undefined && login) {
          next[slot] = login;
          restored += 1;
        }
      }
      if (removed || restored) await this.save(next);
      return { removed, restored };
    });
  }

  /** Edit a saved login. A blank password keeps the stored one; a blank
   *  authenticator key removes it, an absent one keeps it. */
  update(id: string, patch: VaultLoginUpdate): Promise<void> {
    return this.transaction(() => this.updateCore(id, patch));
  }

  private async updateCore(id: string, patch: VaultLoginUpdate): Promise<void> {
    const logins = await this.load();
    const login = logins.find((candidate) => candidate.id === id);
    if (!login) throw new Error('The saved login no longer exists.');
    const origin = patch.origin !== undefined ? secureOrigin(patch.origin) : secureOrigin(login.url);
    if (!origin) throw new Error('A saved login needs an HTTPS site.');
    const username = patch.username !== undefined ? field(patch.username).trim() : login.username;
    if (!username) throw new Error('A saved login needs a username.');
    const credentialResaved = patch.password !== undefined && patch.password.trim() !== '';
    if (credentialResaved) login.password = field(patch.password);
    if (!login.password) throw new Error('A saved login needs a password.');
    if (patch.note !== undefined) login.note = field(patch.note);
    if (patch.totpSecret !== undefined) {
      const totpSecret = patch.totpSecret ? normalizeTotpSecret(patch.totpSecret) : '';
      if (totpSecret) login.totpSecret = totpSecret;
      else delete login.totpSecret;
    }
    login.url = origin;
    login.username = username;
    const nextId = loginId(origin, username);
    if (nextId !== login.id && logins.some((candidate) => candidate !== login && candidate.id === nextId)) {
      throw new Error('A login for that site and username already exists.');
    }
    login.id = nextId;
    // Re-saving the credential (a new password) is an explicit intent to use
    // it, so it re-enables auto sign-in; a note-only edit leaves the sign-out
    // pause as it is.
    if (credentialResaved) {
      login.autoSignIn = true;
      login.savedAt = Date.now();
    }
    await this.save(logins);
  }

  /** 설정 › 인증 관리's add/edit: an id edits in place (a blank password keeps
   *  the saved one), no id creates a 직접 추가 login with its optional note. */
  saveManual(input: {
    id?: string;
    origin: string;
    username: string;
    password?: string;
    totpSecret?: string;
    note?: string;
  }): Promise<void> {
    return this.transaction(() => this.saveManualCore(input));
  }

  private async saveManualCore(input: {
    id?: string;
    origin: string;
    username: string;
    password?: string;
    totpSecret?: string;
    note?: string;
  }): Promise<void> {
    if (input.id) {
      await this.updateCore(input.id, {
        origin: input.origin,
        username: input.username,
        password: input.password,
        totpSecret: input.totpSecret,
        note: input.note,
      });
      return;
    }
    if (!input.password) throw new Error('A saved login needs a password.');
    // The password and the note go into the login the upsert produced (an
    // imported one keeps its URL-derived id) and are written together.
    const logins = await this.load();
    const login = upsertInto(logins, {
      origin: input.origin,
      username: input.username,
      password: input.password,
      source: 'manual',
      ...(input.totpSecret ? { totpSecret: input.totpSecret } : {}),
    });
    if (input.note) login.note = field(input.note);
    await this.save(logins);
  }

  /** Delete a saved login by id; true when one was removed. */
  remove(id: string): Promise<boolean> {
    return this.transaction(() => this.removeCore(id));
  }

  private async removeCore(id: string): Promise<boolean> {
    const logins = await this.load();
    const next = logins.filter((login) => login.id !== id);
    if (next.length === logins.length) return false;
    await this.save(next);
    return true;
  }

  /** Stop auto sign-in for every login of `origin` (a sign-out here): the
   *  password stays, but the agent no longer signs straight back in. */
  pauseOrigin(origin: string): Promise<void> {
    return this.transaction(() => this.pauseOriginCore(origin));
  }

  private async pauseOriginCore(origin: string): Promise<void> {
    const wanted = secureOrigin(origin) || secureOrigin(`https://${String(origin).trim()}`);
    if (!wanted) return;
    // Without OS encryption the vault cannot be opened (so auto sign-in cannot
    // use it now), but it may be later: record the pause, origin only, and fold
    // it in when the vault next opens. A missing vault has nothing to pause.
    if (this.usesSafeStorage && !safeStorage.isEncryptionAvailable()) {
      noticeSecretStorageFailure();
      if (existsSync(this.file)) await addPendingPause(this.file, wanted);
      return;
    }
    const logins = await this.load();
    let changed = false;
    for (const login of logins) {
      if (originMatchesWithWww(login.url, wanted) && login.autoSignIn) {
        login.autoSignIn = false;
        changed = true;
      }
    }
    if (changed) await this.save(logins);
  }
}

function upsertInto(logins: StoredVaultLogin[], entry: VaultLoginEntry): StoredVaultLogin {
  const origin = secureOrigin(entry.origin);
  if (!origin) throw new Error('A saved login needs an HTTPS site.');
  const username = field(entry.username).trim();
  const password = field(entry.password);
  if (!username || !password) throw new Error('A saved login needs a username and a password.');
  if (!SOURCES.includes(entry.source)) throw new Error('A saved login needs a known source.');
  const totpSecret = entry.totpSecret ? normalizeTotpSecret(entry.totpSecret) : undefined;
  const existing = logins.find((login) => secureOrigin(login.url) === origin && login.username === username);
  if (existing) {
    existing.password = password;
    existing.source = entry.source;
    existing.autoSignIn = true;
    existing.savedAt = Date.now();
    if (entry.totpSecret !== undefined) {
      if (totpSecret) existing.totpSecret = totpSecret;
      else delete existing.totpSecret;
    }
    return existing;
  }
  const login: StoredVaultLogin = {
    id: loginId(origin, username),
    url: origin,
    username,
    password,
    note: '',
    source: entry.source,
    ...(totpSecret ? { totpSecret } : {}),
    autoSignIn: true,
    savedAt: Date.now(),
  };
  logins.push(login);
  return login;
}

/** Reject a saved authenticator key that is neither valid base32 nor a usable
 *  otpauth:// address, so a bad key never lands in the vault. */
function normalizeTotpSecret(value: string): string {
  const text = String(value).trim();
  if (!text) return '';
  parseTotpSecret(text);
  return text;
}

/** An import's authenticator key when it is usable; a bad one is dropped, never allowed to fail the import. */
function usableTotpSecret(value: string | undefined): string | undefined {
  try {
    return value ? normalizeTotpSecret(value) || undefined : undefined;
  } catch {
    return undefined;
  }
}

let defaultVault: CredentialVault | null = null;
function vault(): CredentialVault {
  if (!defaultVault) defaultVault = new CredentialVault({ userDataDirectory: app.getPath('userData') });
  return defaultVault;
}

// The contract other agents call. Passwords and authenticator keys go in here
// and never come back out: only masked labels and the no-secret summary do.

export function upsertVaultLogin(entry: VaultLoginEntry): Promise<void> {
  return vault().upsert(entry);
}

export function vaultAutoSignInAccounts(origin: string, prefilled = ''): Promise<VaultSignInAccount[]> {
  return vault().preferredAccountsFor(origin, prefilled);
}

export function vaultTotpCode(id: string, origin: string): Promise<string> {
  return vault().totpCodeFor(id, origin);
}

export function markVaultLoginUsed(id: string): Promise<void> {
  return vault().markUsed(id);
}
