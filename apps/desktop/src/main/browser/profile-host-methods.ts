import {
  DESKTOP_IPC,
  type DesktopBrowserImportProgress,
  type DesktopBrowserPasswordImportCommand,
  type DesktopBrowserPasswordImportResults,
} from '../../shared/contract';
import type { BrowserCredentialFillResult, createBrowserCredentialFill } from './credential-autofill';
import type { CredentialVault, VaultLoginSummary } from './credential-vault';
import type { LinkedSignIn } from './linked-sign-in';
import type { LinkedSignInStore } from './linked-sign-in-store';
import type {
  BrowserCredentialSuggestion,
  BrowserHistoryEntry,
  BrowserImportRequest,
  BrowserImportResult,
  BrowserImportSource,
  BrowserProfileImportService,
} from './profile-import';
import { type BrowserSessionRegistry, browserSessionId } from './session-registry';
import type { BrowserSignedInSite, createBrowserSignIns } from './signed-in-sites';

export function createBrowserProfileHostMethods(options: {
  profileImporter: BrowserProfileImportService;
  signIns: ReturnType<typeof createBrowserSignIns>;
  vault: Pick<CredentialVault, 'list' | 'saveManual' | 'remove'>;
  /** The remembered "Continue with Google/GitHub" sign-ins (linked-sign-in-store.ts). */
  linkedSignIns: Pick<LinkedSignInStore, 'list' | 'remove' | 'clear'>;
  liveGuest: BrowserSessionRegistry['liveGuest'];
  fillCredentialInGuest: ReturnType<typeof createBrowserCredentialFill>['fillCredentialInGuest'];
  /** A login takeover's saved-login fill into the page it was bound to
   *  (host-agent.ts fillBoundLogin). */
  fillBoundLogin: (sessionId: string, fillId: string, credentialId: string) => Promise<BrowserCredentialFillResult>;
  /** Reloads open login pages safely after a password import adds or updates logins. */
  reloadOpenLoginPages?: () => Promise<number>;
  sendToRenderer: (channel: string, ...args: unknown[]) => void;
  publishRemoteImportProgress?: (progress: DesktopBrowserImportProgress) => Promise<void>;
  onDiagnostic?: (event: string, data: Record<string, unknown>) => void;
}) {
  const { profileImporter, vault } = options;
  return {
    /** The saved logins, no passwords or authenticator keys (설정 › 인증 관리). */
    browserVaultLogins: (): Promise<VaultLoginSummary[]> => vault.list(),
    /** Add (no id) or edit (id) a saved login; secrets flow in only. */
    browserVaultSave: (input: {
      id?: string;
      origin: string;
      username: string;
      password?: string;
      totpSecret?: string;
      note?: string;
    }): Promise<void> => vault.saveManual(input),
    browserVaultDelete: (id: string): Promise<boolean> => vault.remove(id),
    /** Which identity provider (and account, when known) each site was last signed in with. */
    browserLinkedSignIns: (): Promise<LinkedSignIn[]> => options.linkedSignIns.list(),
    browserLinkedSignInDelete: (id: string): Promise<boolean> => options.linkedSignIns.remove(id),
    async browserImportSources(): Promise<BrowserImportSource[]> {
      return await profileImporter.sources();
    },
    async browserImport(request: BrowserImportRequest): Promise<BrowserImportResult> {
      let result: BrowserImportResult;
      try {
        result = await profileImporter.importProfile(request, (progress) => {
          options.sendToRenderer(DESKTOP_IPC.browserProfileImportProgress, progress);
          void options.publishRemoteImportProgress?.(progress)?.catch(() => undefined);
        });
      } catch (error) {
        options.onDiagnostic?.('browser-import-failed', {
          items: request.items,
          error: error instanceof Error ? error.message : String(error),
        });
        throw error;
      }
      for (const item of request.items) {
        const error = result.errors[item];
        if (error) options.onDiagnostic?.('browser-import-item-failed', { item, count: result.counts[item], error });
      }
      if (result.counts.passwords > 0) {
        void options.reloadOpenLoginPages?.().catch(() => undefined);
      }
      return result;
    },
    async browserPasswordImport<Kind extends DesktopBrowserPasswordImportCommand['kind']>(
      command: Extract<DesktopBrowserPasswordImportCommand, { kind: Kind }>,
      chooseFile: () => Promise<string | null>
    ): Promise<DesktopBrowserPasswordImportResults[Kind]> {
      try {
        const result = await profileImporter.passwordImport(command, chooseFile);
        const importedCount =
          command.kind === 'import-file'
            ? (result as DesktopBrowserPasswordImportResults['import-file']).added
            : command.kind === 'resolve-conflicts'
              ? (result as DesktopBrowserPasswordImportResults['resolve-conflicts']).overwritten
              : 0;
        if (importedCount > 0) {
          void options.reloadOpenLoginPages?.().catch(() => undefined);
        }
        return result;
      } catch (error) {
        options.onDiagnostic?.('browser-password-import-failed', {
          step: command.kind,
          error: error instanceof Error ? error.message : String(error),
        });
        throw error;
      }
    },
    browserSignedInSites: (): Promise<BrowserSignedInSite[]> => options.signIns.list(),
    browserSignOutSite: (site: string): Promise<number> => options.signIns.signOut(site),
    /** Every sign-in goes, the remembered linked ones with it. */
    async browserClearSignIns(): Promise<void> {
      await options.signIns.clearAll();
      await options.linkedSignIns.clear();
    },
    async browserHistorySearch(query: string): Promise<BrowserHistoryEntry[]> {
      return await profileImporter.searchHistory(query);
    },
    async browserCredentialSuggestions(sessionId: string): Promise<BrowserCredentialSuggestion[]> {
      const guest = options.liveGuest(browserSessionId(sessionId));
      if (!guest) return [];
      return await profileImporter.credentialSuggestions(guest.getURL());
    },
    /** Fill a stored login into the session's page; with `fillId` (a login
     *  takeover's card), into the page that takeover was bound to instead.
     *  Either way the fill is held to the address checked before the vault
     *  is read: a navigation meanwhile sends nothing to the new page. */
    async browserCredentialFill(
      sessionId: string,
      credentialId: string,
      fillId?: string
    ): Promise<BrowserCredentialFillResult> {
      if (fillId) return await options.fillBoundLogin(sessionId, fillId, credentialId);
      const guest = options.liveGuest(browserSessionId(sessionId));
      if (!guest) throw new Error('Open a Browser Use page before filling a stored credential.');
      const url = guest.getURL();
      return await profileImporter.useCredential(url, credentialId, (credential) =>
        options.fillCredentialInGuest(guest, credential, undefined, url)
      );
    },
  };
}
