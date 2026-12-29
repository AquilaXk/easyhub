import { existsSync } from 'node:fs';
import { homedir } from 'node:os';
import { readdir, readFile, rm } from 'node:fs/promises';
import { basename, join, resolve, sep } from 'node:path';
import { safeStorage } from 'electron';
import { errorMessage } from '../error-message';
import { clearPendingPauses, readVaultFile } from './credential-vault-file';
import { CredentialVault, maskedCredentialLabel, secureOrigin } from './credential-vault';
import { isExactSecureOrigin, originMatchesWithWww } from './secure-origin';
import { PasswordImportFlow } from './password-import-flow';
import { type ChromeValueScheme, readChromeLogins, windowsChromeScheme } from './chrome-login-data';
import {
  createSecurityKeychainReader,
  decryptMacV10,
  deriveMacKey,
  type ReadKeychainPassword,
} from './chrome-safe-storage-mac';
import { createPowerShellDpapi, type DpapiUnprotect } from './dpapi-powershell';
import { prepareChromeForImport } from './profile-import-chrome-close';
import { type BrowserHistoryEntry, importChromeHistory } from './profile-import-history';
import { requireSensitiveImportApproval } from './profile-import-approval';
import { RETIRED_COOKIE_IMPORT_FILES } from './retired-import-files';
import type {
  DesktopBrowserImportUnsupportedReason,
  DesktopBrowserPasswordImportCommand,
  DesktopBrowserPasswordImportResults,
} from '../../shared/contract-browser';
export type { BrowserHistoryEntry } from './profile-import-history';
export { prepareChromeForImport } from './profile-import-chrome-close';

const CHROME_SOURCE_ID = 'chrome';
const HISTORY_SEARCH_LIMIT = 12;
const unsealVault = (sealed: Buffer): string => safeStorage.decryptString(sealed);

type BrowserImportItem = 'passwords' | 'history';
type BrowserImportItemState = 'running' | 'completed' | 'failed';

interface BrowserImportProfile {
  id: string;
  name: string;
  accountEmail?: string;
}

export interface BrowserImportSource {
  id: string;
  name: string;
  profiles: BrowserImportProfile[];
  supports: Record<BrowserImportItem, boolean>;
  supportReasons?: Partial<Record<BrowserImportItem, DesktopBrowserImportUnsupportedReason>>;
}

export interface BrowserImportRequest {
  jobId: string;
  sourceId: string;
  profileId: string;
  items: BrowserImportItem[];
  administratorApproved: boolean;
}

export interface BrowserImportProgress {
  jobId: string;
  item: BrowserImportItem;
  state: BrowserImportItemState;
  count?: number;
  error?: string;
}

/** What a direct password import did: Chrome 127+ values it cannot read (v20), values it could not decode, logins the
 *  vault already held, logins that differ from the vault's and wait for a decision, and whether it can be undone. */
export interface BrowserPasswordImportReport {
  skippedV20: number;
  failed: number;
  unchanged: number;
  conflicts: number;
  canUndo: boolean;
}

export interface BrowserImportResult {
  jobId: string;
  counts: Record<BrowserImportItem, number>;
  errors: Partial<Record<BrowserImportItem, string>>;
  passwordReport?: BrowserPasswordImportReport;
}

export interface BrowserCredentialSuggestion {
  id: string;
  label: string;
}

export interface BrowserCredentialValue {
  username: string;
  password: string;
}

interface StoredBrowserCredential extends BrowserCredentialValue {
  id: string;
  url: string;
  note: string;
}

interface ChromeProfileCacheEntry {
  name?: unknown;
  user_name?: unknown;
}

interface ChromeLocalState {
  profile?: {
    info_cache?: Record<string, ChromeProfileCacheEntry>;
  };
}

interface BrowserProfileImportOptions {
  userDataDirectory: string;
  temporaryDirectory: string;
  chromeExecutablePath?: string;
  chromeUserDataDirectory?: string;
  prepareChromeForImport?: () => Promise<void>;
  /** Test seam: Windows data protection, which only Windows can provide. */
  dpapiUnprotect?: DpapiUnprotect;
  /** Test seam: the platform whose Chrome profile is read; Windows and macOS can import directly. */
  platform?: NodeJS.Platform;
  /** Where Chrome saves its password export; watched while the guided step waits for it. Read on the first password
   *  import, not at start: a profile without a known Downloads folder must still start the app. */
  downloadsDirectory?: string | (() => string);
  /** Test seam: opens Chrome on its password export page. */
  openChromeExport?: () => Promise<boolean>;
  /** Test seam: macOS Keychain access, which only macOS can provide. */
  macKeychainPassword?: ReadKeychainPassword;
  /** Test seam: the home folder a macOS Chrome profile is found under. */
  homeDirectory?: string;
}

function cleanError(error: unknown): string {
  return errorMessage(error)
    .replace(/[A-Za-z]:\\[^\r\n"]+/g, '[local path]')
    .slice(0, 600);
}

function uniqueItems(items: BrowserImportItem[]): BrowserImportItem[] {
  const allowed = new Set<BrowserImportItem>(['passwords', 'history']);
  return [...new Set(items)].filter((item) => allowed.has(item));
}

function chromeExecutableCandidates(platform: NodeJS.Platform, home: string, explicit?: string): string[] {
  if (platform === 'darwin') {
    return [
      explicit || '',
      '/Applications/Google Chrome.app',
      home && join(home, 'Applications', 'Google Chrome.app'),
    ].filter(Boolean);
  }
  const local = String(process.env.LOCALAPPDATA || '');
  const programFiles = String(process.env.ProgramFiles || '');
  const programFilesX86 = String(process.env['ProgramFiles(x86)'] || '');
  return [
    explicit || '',
    local && join(local, 'Google', 'Chrome', 'Application', 'chrome.exe'),
    programFiles && join(programFiles, 'Google', 'Chrome', 'Application', 'chrome.exe'),
    programFilesX86 && join(programFilesX86, 'Google', 'Chrome', 'Application', 'chrome.exe'),
  ].filter(Boolean);
}

function chromeUserDataDirectory(platform: NodeJS.Platform, home: string): string {
  if (platform === 'darwin') return join(home, 'Library', 'Application Support', 'Google', 'Chrome');
  const local = String(process.env.LOCALAPPDATA || '');
  if (!local) throw new Error('Chrome profile location is unavailable on this Windows account.');
  return join(local, 'Google', 'Chrome', 'User Data');
}

function exactProfileDirectory(userDataDirectory: string, profileId: string): string {
  if (!profileId || basename(profileId) !== profileId || /[\\/]/.test(profileId)) {
    throw new Error('Chrome profile id is invalid.');
  }
  const root = resolve(userDataDirectory);
  const target = resolve(root, profileId);
  if (target === root || !target.startsWith(`${root}${sep}`)) {
    throw new Error('Chrome profile escaped its user-data directory.');
  }
  return target;
}

function exactTemporaryJob(root: string, jobId: string): string {
  if (!/^[a-zA-Z0-9_-]{8,120}$/.test(jobId)) throw new Error('Import job id is invalid.');
  const base = resolve(root, 'easyhub-profile-import');
  const target = resolve(base, `job-${jobId}`);
  if (!target.startsWith(`${base}${sep}`)) throw new Error('Import job escaped its temporary root.');
  return target;
}

function chromeProfiles(userData: string, localState: ChromeLocalState): BrowserImportProfile[] {
  return Object.entries(localState.profile?.info_cache || {})
    .filter(([profileId]) => {
      try {
        return existsSync(exactProfileDirectory(userData, profileId));
      } catch {
        return false;
      }
    })
    .map(([profileId, value]) => ({
      id: profileId,
      name: String(value?.name || profileId).trim() || profileId,
      ...(String(value?.user_name || '').trim() ? { accountEmail: String(value?.user_name || '').trim() } : {}),
    }))
    .sort((left, right) => left.name.localeCompare(right.name));
}

export class BrowserProfileImportService {
  private readonly historyFile: string;
  private passwordFlowInstance: PasswordImportFlow | undefined;
  private activeJobId = '';

  constructor(private readonly options: BrowserProfileImportOptions) {
    this.historyFile = join(options.userDataDirectory, 'browser-imported-history.json');
  }

  /** The password import flow, made on first use. */
  private get passwordFlow(): PasswordImportFlow {
    this.passwordFlowInstance ??= new PasswordImportFlow({
      downloadsDirectory: this.downloadsDirectory(),
      vault: this.vault(),
      seal: (plaintext) => safeStorage.encryptString(plaintext),
      unseal: unsealVault,
      encryptionAvailable: () => safeStorage.isEncryptionAvailable(),
      openChrome: this.options.openChromeExport,
    });
    return this.passwordFlowInstance;
  }

  /** The configured Downloads folder, or the home folder's when the system knows none. */
  private downloadsDirectory(): string {
    const configured = this.options.downloadsDirectory;
    const fallback = join(this.home(), 'Downloads');
    if (typeof configured !== 'function') return configured ?? fallback;
    try {
      return configured() || fallback;
    } catch {
      return fallback;
    }
  }

  /** Delete everything an import copied out of Chrome: the password vault,
   *  the history list and what earlier versions kept for the cookie import. */
  async clearImportedData(): Promise<void> {
    if (this.activeJobId) throw new Error('A browser import is running; clear its data after it finishes.');
    this.passwordFlowInstance?.close();
    const root = this.options.userDataDirectory;
    // The vault's last-good copy and any damaged copy kept aside hold the same passwords.
    // Only a missing directory is empty; any other failure must not report the copies as gone.
    const entries = await readdir(root).catch((error: NodeJS.ErrnoException) => {
      if (error.code === 'ENOENT') return [];
      throw error;
    });
    const vaultCopies = entries.filter(
      (name) => name === 'browser-password-vault.bin.bak' || name.startsWith('browser-password-vault.bin.corrupt-')
    );
    await Promise.all([
      rm(join(root, 'browser-password-vault.bin'), { force: true }),
      clearPendingPauses(join(root, 'browser-password-vault.bin')),
      ...vaultCopies.map((name) => rm(join(root, name), { force: true })),
      rm(this.historyFile, { force: true }),
      ...RETIRED_COOKIE_IMPORT_FILES.map((name) => rm(join(root, name), { recursive: true, force: true })),
    ]);
  }

  private platform(): NodeJS.Platform {
    return this.options.platform ?? process.platform;
  }

  private home(): string {
    return this.options.homeDirectory ?? homedir();
  }

  private chromeUserData(): string {
    return this.options.chromeUserDataDirectory || chromeUserDataDirectory(this.platform(), this.home());
  }

  /** How this platform's Chrome seals saved passwords; the key is only asked for when a value needs it. */
  private valueScheme(): ChromeValueScheme {
    if (this.platform() === 'darwin') {
      const readPassword = this.options.macKeychainPassword ?? createSecurityKeychainReader();
      return {
        key: async () => {
          const password = await readPassword();
          try {
            return deriveMacKey(password);
          } finally {
            password.fill(0);
          }
        },
        decrypt: decryptMacV10,
      };
    }
    return windowsChromeScheme(this.chromeUserData(), this.options.dpapiUnprotect ?? createPowerShellDpapi());
  }

  async sources(): Promise<BrowserImportSource[]> {
    const platform = this.platform();
    if (platform !== 'win32' && platform !== 'darwin') return [];
    const chromeExecutable = chromeExecutableCandidates(platform, this.home(), this.options.chromeExecutablePath).find(
      (candidate) => existsSync(candidate)
    );
    const userData = this.chromeUserData();
    const localStatePath = join(userData, 'Local State');
    if (!chromeExecutable || !existsSync(localStatePath)) return [];
    let localState: ChromeLocalState;
    try {
      localState = JSON.parse(await readFile(localStatePath, 'utf8')) as ChromeLocalState;
    } catch {
      // The file system's text names the user's profile path; JSON's quotes the file.
      throw new Error("Chrome's profile list (Local State) could not be read.");
    }
    const profiles = chromeProfiles(userData, localState);
    if (!profiles.length) return [];
    const passwordSupport = safeStorage.isEncryptionAvailable();
    return [
      {
        id: CHROME_SOURCE_ID,
        name: 'Google Chrome',
        profiles,
        supports: { passwords: passwordSupport, history: true },
        ...(passwordSupport ? {} : { supportReasons: { passwords: 'credential-encryption-unavailable' as const } }),
      },
    ];
  }

  async searchHistory(query: string, limit = HISTORY_SEARCH_LIMIT): Promise<BrowserHistoryEntry[]> {
    const normalized = query.trim().toLowerCase();
    if (!normalized || !existsSync(this.historyFile)) return [];
    try {
      const entries = JSON.parse(await readFile(this.historyFile, 'utf8')) as BrowserHistoryEntry[];
      return entries
        .filter(
          (entry) => entry.url.toLowerCase().includes(normalized) || entry.title.toLowerCase().includes(normalized)
        )
        .slice(0, Math.max(1, Math.min(30, Math.trunc(limit))));
    } catch {
      return [];
    }
  }

  async credentialSuggestions(url: string): Promise<BrowserCredentialSuggestion[]> {
    const origin = secureOrigin(url);
    if (!origin) return [];
    const credentials = await this.readCredentialVault();
    return credentials
      .filter((credential) => originMatchesWithWww(credential.url, origin))
      .sort((left, right) => {
        const exactDiff =
          Number(isExactSecureOrigin(right.url, origin)) - Number(isExactSecureOrigin(left.url, origin));
        if (exactDiff !== 0) return exactDiff;
        return maskedCredentialLabel(left.username).localeCompare(maskedCredentialLabel(right.username));
      })
      .map((credential) => ({
        id: credential.id,
        label: maskedCredentialLabel(credential.username),
      }));
  }

  /** Resolve an agent-supplied account (exact username or its masked label)
   *  to the stored login for the page origin (matching `www.` prefix variants,
   *  with exact origin ranked first). Errors list only masked labels, so a
   *  wrong guess never reveals which usernames the vault holds. */
  async useCredentialByAccount<T>(
    url: string,
    account: string,
    use: (credential: Readonly<BrowserCredentialValue>, id: string) => Promise<T>,
    signal?: AbortSignal
  ): Promise<T> {
    signal?.throwIfAborted();
    const origin = secureOrigin(url);
    if (!origin) throw new Error('Stored credentials are available only on secure HTTPS pages.');
    const wanted = account.trim();
    if (!wanted) throw new Error('savedAccount requires the account name or its masked label.');
    const candidates = (await this.readCredentialVault(signal))
      .filter((credential) => originMatchesWithWww(credential.url, origin))
      .sort(
        (left, right) => Number(isExactSecureOrigin(right.url, origin)) - Number(isExactSecureOrigin(left.url, origin))
      );
    if (!candidates.length) throw new Error(`No stored login for ${origin}.`);
    const matches = candidates.filter(
      (credential) =>
        credential.username.trim().toLowerCase() === wanted.toLowerCase() ||
        maskedCredentialLabel(credential.username) === wanted
    );
    // Usernames that differ only by case are different logins (the vault keeps
    // them apart), so the exact username wins over a case variant of it.
    const exact = matches.filter((credential) => credential.username.trim() === wanted);
    const named = exact.length ? exact : matches;
    // Prefer exact-origin matches over www.-variant matches when both exist.
    const exactOrigin = named.filter((credential) => isExactSecureOrigin(credential.url, origin));
    const preferred = exactOrigin.length ? exactOrigin : named;
    // Chrome keeps one row per sign-in URL, so the same account can appear
    // more than once for one origin; identical usernames are one login.
    const usernames = new Set(preferred.map((credential) => credential.username.trim()));
    if (usernames.size === 1) return await this.useCredential(url, preferred[0].id, use, signal);
    const labels = [...new Set(candidates.map((credential) => maskedCredentialLabel(credential.username)))]
      .sort()
      .join(', ');
    throw new Error(
      matches.length
        ? `savedAccount "${wanted}" matches several stored logins for ${origin}; stored: ${labels}`
        : `savedAccount "${wanted}" is not a stored login for ${origin}; stored: ${labels}`
    );
  }

  async useCredential<T>(
    url: string,
    credentialId: string,
    use: (credential: Readonly<BrowserCredentialValue>, id: string) => Promise<T>,
    signal?: AbortSignal
  ): Promise<T> {
    signal?.throwIfAborted();
    const origin = secureOrigin(url);
    if (!origin) throw new Error('Stored credentials are available only on secure HTTPS pages.');
    if (!/^[a-f0-9]{24}$/.test(credentialId)) throw new Error('Stored credential id is invalid.');
    const credential = (await this.readCredentialVault(signal)).find((candidate) => candidate.id === credentialId);
    if (!credential || !originMatchesWithWww(credential.url, origin)) {
      throw new Error('The stored credential does not match the current page origin.');
    }
    signal?.throwIfAborted();
    return await use(
      {
        username: credential.username,
        password: credential.password,
      },
      credential.id
    );
  }

  private async readCredentialVault(signal?: AbortSignal): Promise<StoredBrowserCredential[]> {
    signal?.throwIfAborted();
    const vaultPath = join(this.options.userDataDirectory, 'browser-password-vault.bin');
    if (!existsSync(vaultPath)) return [];
    if (!safeStorage.isEncryptionAvailable()) {
      throw new Error('Credential encryption is unavailable.');
    }
    let parsed: unknown;
    try {
      parsed = await readVaultFile(vaultPath, unsealVault);
      signal?.throwIfAborted();
    } catch {
      signal?.throwIfAborted();
      throw new Error('The stored browser credential vault could not be opened.');
    }
    const entries =
      parsed && typeof parsed === 'object' && Array.isArray((parsed as { credentials?: unknown }).credentials)
        ? (parsed as { credentials: unknown[] }).credentials
        : [];
    if (entries.length > 100_000) throw new Error('Stored browser credential vault is too large.');
    return entries.flatMap((entry) => {
      if (!entry || typeof entry !== 'object') return [];
      const value = entry as Record<string, unknown>;
      const id = String(value.id || '');
      const url = String(value.url || '');
      const username = String(value.username || '');
      const password = String(value.password || '');
      if (!/^[a-f0-9]{24}$/.test(id) || !secureOrigin(url) || !username || !password) return [];
      return [
        {
          id,
          url,
          username,
          password,
          note: typeof value.note === 'string' ? value.note : '',
        },
      ];
    });
  }

  async importProfile(
    request: BrowserImportRequest,
    onProgress: (progress: BrowserImportProgress) => void
  ): Promise<BrowserImportResult> {
    if (this.activeJobId) throw new Error('Another browser import is already running.');
    this.activeJobId = request.jobId || 'pending';
    try {
      const items = uniqueItems(request.items);
      if (!items.length) throw new Error('Select at least one browser data type to import.');
      const sources = await this.sources();
      const source = sources.find((candidate) => candidate.id === request.sourceId);
      const profile = source?.profiles.find((candidate) => candidate.id === request.profileId);
      if (!source || !profile) throw new Error('The selected Chrome profile is no longer available.');
      for (const item of items) {
        if (!source.supports[item]) throw new Error(`${item} import is unavailable in this build.`);
      }
      requireSensitiveImportApproval({
        hasSensitiveItem: items.includes('passwords'),
        administratorApproved: request.administratorApproved,
      });
      await (this.options.prepareChromeForImport || prepareChromeForImport)();
      const counts: Record<BrowserImportItem, number> = { passwords: 0, history: 0 };
      const errors: Partial<Record<BrowserImportItem, string>> = {};
      let passwordReport: BrowserPasswordImportReport | undefined;
      for (const item of items) onProgress({ jobId: request.jobId, item, state: 'running' });
      for (const item of items) {
        try {
          if (item === 'history') {
            counts.history = await this.importHistory(profile.id, request.jobId);
          } else {
            const imported = await this.importPasswords(profile.id, request.jobId);
            counts.passwords = imported.count;
            passwordReport = imported.report;
          }
          onProgress({ jobId: request.jobId, item, state: 'completed', count: counts[item] });
        } catch (error) {
          const message = cleanError(error);
          errors[item] = message;
          onProgress({ jobId: request.jobId, item, state: 'failed', count: counts[item], error: message });
        }
      }
      return { jobId: request.jobId, counts, errors, ...(passwordReport ? { passwordReport } : {}) };
    } finally {
      this.activeJobId = '';
    }
  }

  private async importHistory(profileId: string, jobId: string): Promise<number> {
    const sourceProfile = exactProfileDirectory(this.chromeUserData(), profileId);
    const sourceHistory = join(sourceProfile, 'History');
    if (!existsSync(sourceHistory)) return 0;
    const jobRoot = exactTemporaryJob(this.options.temporaryDirectory, `${jobId}-history`);
    return await importChromeHistory(sourceHistory, jobRoot, this.historyFile);
  }

  /** Saved passwords read from the profile (v10 and older Windows-protected values), merged into the vault. */
  private async importPasswords(
    profileId: string,
    jobId: string
  ): Promise<{ count: number; report: BrowserPasswordImportReport }> {
    if (!safeStorage.isEncryptionAvailable()) throw new Error('Credential encryption is unavailable.');
    const found = await readChromeLogins({
      profileDirectory: exactProfileDirectory(this.chromeUserData(), profileId),
      workDirectory: exactTemporaryJob(this.options.temporaryDirectory, `${jobId}-passwords`),
      scheme: this.valueScheme(),
    });
    // Merge, never replace: a login Chrome no longer has stays, and a login saved from a chat or in Settings keeps
    // everything but its password. Rows the vault leaves out (Android app logins, plain-HTTP sites) are not
    // read failures and are not counted. A password that differs from the stored one waits for the person.
    const step = await this.passwordFlow.session.apply('chrome', found.entries);
    return {
      count: step.added,
      report: {
        skippedV20: found.skippedV20,
        failed: found.failed,
        unchanged: step.unchanged,
        conflicts: this.passwordFlow.session.conflictCount,
        canUndo: this.passwordFlow.session.canUndo,
      },
    };
  }

  /** One step of the guided password import; the file steps run alone, never beside a browser import. */
  async passwordImport<Kind extends DesktopBrowserPasswordImportCommand['kind']>(
    command: Extract<DesktopBrowserPasswordImportCommand, { kind: Kind }>,
    chooseFile: () => Promise<string | null>
  ): Promise<DesktopBrowserPasswordImportResults[Kind]> {
    if (command.kind === 'guide-start' || command.kind === 'guide-status' || command.kind === 'close') {
      return await this.passwordFlow.run(command, chooseFile);
    }
    if (this.activeJobId) throw new Error('Another browser import is already running.');
    this.activeJobId = 'password-file';
    try {
      return await this.passwordFlow.run(command, chooseFile);
    } finally {
      this.activeJobId = '';
    }
  }

  private vault(): CredentialVault {
    return new CredentialVault({ userDataDirectory: this.options.userDataDirectory });
  }
}
