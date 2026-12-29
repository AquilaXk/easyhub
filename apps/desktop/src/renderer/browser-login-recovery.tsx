import { useState } from 'react';
import { routineLoginRequiredSite } from '../shared/desktop-runtime/runtime/agent/orchestrator/session/routine-result.mjs';
import { requestBrowserImport, requestBrowserPage, revealBrowserPane } from './browser-page-request';
import { t } from './i18n';

export { routineLoginRequiredSite };

const HOST = /^(?:[a-z0-9-]+\.)+[a-z]{2,}$/i;

export interface BrowserSignInAccountOption {
  id: string;
  label: string;
}

/** Explicit in-app sign-in card surfaced when an agent hits an auth wall:
 *  lets the user sign in on the embedded browser page and click "Done", pick a
 *  saved credential, or finish from a paired remote client. */
export function BrowserSignInWallCard({
  site,
  accounts = [],
  remoteAvailable = false,
  onPickAccount,
  onDone,
  onRemoteFinish,
  onCancel,
}: {
  site: string;
  accounts?: readonly BrowserSignInAccountOption[];
  remoteAvailable?: boolean;
  onPickAccount?(credentialId: string): Promise<void> | void;
  onDone(): Promise<void> | void;
  onRemoteFinish?(): Promise<void> | void;
  onCancel?(): void;
}) {
  const [busy, setBusy] = useState(false);
  const run = async (work: () => Promise<void> | void) => {
    if (busy) return;
    setBusy(true);
    try {
      await work();
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="browser-page-prompt mx-dialog" role="dialog" aria-label={t('Sign in')}>
      <header>
        <h3>{site ? `${t('Sign in')} — ${site}` : t('Sign in')}</h3>
      </header>
      <div className="mx-dialog-body">
        <p>{t('The agent is paused. Once you finish signing in, it continues with this account.')}</p>
        {accounts.length > 0 && onPickAccount ? (
          <section className="browser-sign-in-accounts" aria-label={t('Saved account')}>
            {accounts.map((account) => (
              <button
                key={account.id}
                type="button"
                disabled={busy}
                onClick={() => void run(() => onPickAccount(account.id))}
              >
                {account.label}
              </button>
            ))}
          </section>
        ) : null}
      </div>
      <footer>
        {onCancel ? (
          <button type="button" disabled={busy} onClick={onCancel}>
            {t('Close')}
          </button>
        ) : null}
        {remoteAvailable && onRemoteFinish ? (
          <button type="button" disabled={busy} onClick={() => void run(onRemoteFinish)}>
            {t('Continue on paired device')}
          </button>
        ) : null}
        <button type="button" className="primary" disabled={busy} onClick={() => void run(onDone)}>
          {t('Done')}
        </button>
      </footer>
    </section>
  );
}

/** "크롬에서 다시 가져오기": opens the session's pane with the Chrome import dialog. */
export function ChromeReimportButton({ sessionId, className }: { sessionId: string; className?: string }) {
  if (!sessionId || !window.easyhubDesktop?.browserProfileImportSources) return null;
  return (
    <button type="button" className={className} onClick={() => requestBrowserImport(sessionId)}>
      {t('Import again from Chrome')}
    </button>
  );
}

/** Sign in again on `site`'s page in the session's Browser pane. */
export function signInAgainOn(site: string, sessionId: string) {
  if (HOST.test(site)) requestBrowserPage(sessionId, `https://${site}/`);
  else revealBrowserPane(sessionId);
}
