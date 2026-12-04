import { Check, Copy, FileText } from 'lucide-react';
import { type DragEvent, useCallback, useEffect, useRef, useState } from 'react';
import type {
  DesktopApi,
  DesktopBrowserPasswordFile,
  DesktopBrowserPasswordFileImport,
  DesktopBrowserPasswordReport,
} from '../shared/contract';
import { ErrorNotice, type ScreenNotice, screenNoticeProps } from './ErrorNotice';
import { t, uiFormatLocale } from './i18n';
import { ProgressSpinner } from './ProgressSpinner';

/** How often the dialog asks whether the exported file has appeared. */
const GUIDE_POLL_MS = 1_500;

const FORMAT_NAMES: Record<DesktopBrowserPasswordFileImport['format'], string> = {
  chrome: 'Chrome',
  firefox: 'Firefox',
  bitwarden: 'Bitwarden',
  '1password': '1Password',
  lastpass: 'LastPass',
};

type PasswordImportApi = Required<Pick<DesktopApi, 'browserPasswordImport'>> & Pick<DesktopApi, 'folderPathForFile'>;

interface BrowserPasswordImportProps {
  api: PasswordImportApi;
  /** The direct read's outcome; undefined when the dialog went straight to the guided step. */
  report?: DesktopBrowserPasswordReport;
  /** How many passwords the direct read stored. */
  directCount: number;
  /** The direct read left passwords behind, or could not run: the guided step applies. */
  guided: boolean;
  onBusyChange(busy: boolean): void;
}

type Stage = 'guide' | 'confirm' | 'importing' | 'done';
type ChromeLaunch = 'idle' | 'opening' | 'failed';

const count = (value: number) => value.toLocaleString(uiFormatLocale());

function deletionNote(result: DesktopBrowserPasswordFileImport): string {
  if (result.deletion === 'deleted') return t('The CSV file was deleted.');
  if (result.deletion === 'kept') {
    return t('The CSV file could not be deleted. Delete it yourself: it holds your passwords as plain text.');
  }
  return t('Delete the CSV file now: it holds your passwords as plain text.');
}

/** What the direct read left, the guided export step, the one question about changed passwords and the undo. */
export function BrowserPasswordImport({ api, report, directCount, guided, onBusyChange }: BrowserPasswordImportProps) {
  const [stage, setStage] = useState<Stage>('guide');
  const [candidate, setCandidate] = useState<DesktopBrowserPasswordFile | null>(null);
  const [waiting, setWaiting] = useState<'waiting' | 'expired'>('waiting');
  const [syncedFolder, setSyncedFolder] = useState(false);
  const [chrome, setChrome] = useState<ChromeLaunch>('idle');
  const [address, setAddress] = useState('');
  const [copied, setCopied] = useState(false);
  const [deleteAfter, setDeleteAfter] = useState(true);
  const [result, setResult] = useState<DesktopBrowserPasswordFileImport | undefined>();
  const [conflicts, setConflicts] = useState(report?.conflicts ?? 0);
  const [overwritten, setOverwritten] = useState<number | undefined>();
  const [canUndo, setCanUndo] = useState(report?.canUndo ?? false);
  const [undone, setUndone] = useState<{ removed: number; restored: number } | undefined>();
  const [busy, setBusy] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [error, setError] = useState<ScreenNotice>('');
  /** A found file the person turned down; the watcher keeps offering it, the dialog does not. */
  const turnedDown = useRef('');

  const run = useCallback(
    async (work: () => Promise<void>) => {
      setBusy(true);
      onBusyChange(true);
      setError('');
      try {
        await work();
      } catch (reason) {
        setError({ failed: t("Couldn't import the password file."), error: reason });
        setStage((current) => (current === 'importing' ? 'guide' : current));
      } finally {
        setBusy(false);
        onBusyChange(false);
      }
    },
    [onBusyChange]
  );

  const startGuide = useCallback(async () => {
    const started = await api.browserPasswordImport({ kind: 'guide-start' });
    setSyncedFolder(started.syncedFolder);
    setWaiting('waiting');
  }, [api]);

  useEffect(() => {
    if (!guided) return undefined;
    let live = true;
    void startGuide().catch((reason) => live && setError({ error: reason }));
    return () => {
      live = false;
    };
  }, [guided, startGuide]);

  useEffect(() => {
    if (!guided || stage !== 'guide' || waiting !== 'waiting') return undefined;
    let live = true;
    const timer = window.setInterval(() => {
      void api
        .browserPasswordImport({ kind: 'guide-status' })
        .then((status) => {
          if (!live) return;
          if (status.state === 'expired') setWaiting('expired');
          if (status.state === 'found' && status.candidate && status.candidate.token !== turnedDown.current) {
            setCandidate(status.candidate);
            setStage('confirm');
          }
        })
        .catch(() => undefined);
    }, GUIDE_POLL_MS);
    return () => {
      live = false;
      window.clearInterval(timer);
    };
  }, [api, guided, stage, waiting]);

  const openChrome = () =>
    void run(async () => {
      setChrome('opening');
      const opened = await api.browserPasswordImport({ kind: 'open-chrome' });
      setAddress(opened.address);
      setChrome(opened.opened ? 'idle' : 'failed');
    });

  const copyAddress = () => {
    void navigator.clipboard
      ?.writeText(address)
      .then(() => setCopied(true))
      .catch(() => undefined);
  };

  const offer = (file: DesktopBrowserPasswordFile | null) => {
    if (!file) return;
    turnedDown.current = '';
    setCandidate(file);
    setStage('confirm');
  };

  const chooseFile = () => void run(async () => offer((await api.browserPasswordImport({ kind: 'pick-file' })).file));

  const dropFile = (event: DragEvent<HTMLElement>) => {
    event.preventDefault();
    setDragging(false);
    const dropped = event.dataTransfer.files[0];
    const path = dropped ? api.folderPathForFile?.(dropped) : '';
    if (!path) return;
    void run(async () => offer((await api.browserPasswordImport({ kind: 'use-dropped-file', path })).file));
  };

  const importCandidate = () => {
    if (!candidate) return;
    setStage('importing');
    void run(async () => {
      const imported = await api.browserPasswordImport({ kind: 'import-file', token: candidate.token, deleteAfter });
      setResult(imported);
      setConflicts(imported.conflicts);
      setCanUndo(imported.canUndo);
      setCandidate(null);
      setStage('done');
    });
  };

  const declineCandidate = () => {
    turnedDown.current = candidate?.token ?? '';
    setCandidate(null);
    setStage('guide');
  };

  const settleConflicts = (overwrite: boolean) =>
    void run(async () => {
      const settled = await api.browserPasswordImport({ kind: 'resolve-conflicts', overwrite });
      setConflicts(0);
      setCanUndo(settled.canUndo);
      if (overwrite) setOverwritten(settled.overwritten);
    });

  const undo = () =>
    void run(async () => {
      setUndone(await api.browserPasswordImport({ kind: 'undo' }));
      setCanUndo(false);
      setConflicts(0);
    });

  const restart = () => void run(startGuide);

  const remaining = report?.skippedV20 ?? 0;
  const guiding = guided && (stage === 'guide' || stage === 'confirm' || stage === 'importing');
  return (
    <section className="browser-import-guide" aria-live="polite">
      {report && remaining > 0 && !result && (
        <p role="note">
          {t('{{imported}} imported, {{remaining}} need one more step', {
            imported: count(directCount),
            remaining: count(remaining),
          })}
        </p>
      )}
      {report && report.unchanged > 0 && (
        <p role="note">{t('{{total}} already saved', { total: count(report.unchanged) })}</p>
      )}
      {report && report.failed > 0 && (
        <p role="note">{t('Passwords that could not be read: {{total}}', { total: count(report.failed) })}</p>
      )}

      {guiding && stage === 'guide' && (
        // biome-ignore lint/a11y/noStaticElementInteractions: a drop target for the exported file; the buttons beside it do the same by keyboard
        <div
          className={`browser-import-drop${dragging ? ' is-dragging' : ''}`}
          onDragOver={(event) => {
            event.preventDefault();
            setDragging(true);
          }}
          onDragLeave={() => setDragging(false)}
          onDrop={dropFile}
        >
          <p>
            {t(
              'Chrome keeps these passwords locked. Open Chrome, choose Export passwords and confirm. EasyHub finds the file by itself.'
            )}
          </p>
          <div className="browser-import-guide-actions">
            <button type="button" className="browser-import-secondary" disabled={busy} onClick={openChrome}>
              {t('Open Chrome export')}
            </button>
            <button type="button" className="browser-import-secondary" disabled={busy} onClick={chooseFile}>
              {t('Choose file')}
            </button>
          </div>
          {chrome === 'failed' && (
            <p className="browser-import-address">
              {t('Chrome could not be opened. Open this address in Chrome:')} <code>{address}</code>
              <button type="button" className="browser-import-secondary" onClick={copyAddress}>
                {copied ? <Check size={14} /> : <Copy size={14} />}
                {copied ? t('Copied') : t('Copy')}
              </button>
            </p>
          )}
          {waiting === 'waiting' ? (
            <p className="browser-import-waiting">
              <ProgressSpinner size={14} /> {t('Waiting for the exported file…')}
            </p>
          ) : (
            <p className="browser-import-waiting">
              {t('No exported file appeared. Try again or choose the file yourself.')}{' '}
              <button type="button" className="browser-import-secondary" disabled={busy} onClick={restart}>
                {t('Try again')}
              </button>
            </p>
          )}
          <p>{t('Or drop the exported file here.')}</p>
          <label className="browser-import-check">
            <input type="checkbox" checked={deleteAfter} onChange={(event) => setDeleteAfter(event.target.checked)} />
            {t('Delete the CSV after import (recommended)')}
          </label>
          {syncedFolder && deleteAfter && (
            <p>{t('Your Downloads folder syncs to the cloud, so a copy of the CSV may remain there.')}</p>
          )}
        </div>
      )}

      {guiding && (stage === 'confirm' || stage === 'importing') && candidate && (
        <div className="browser-import-confirm">
          <span className="browser-import-item-icon">
            <FileText size={18} />
          </span>
          <strong>{t('Import {{name}}?', { name: candidate.name })}</strong>
          <div className="browser-import-guide-actions">
            <button type="button" className="browser-import-secondary" disabled={busy} onClick={declineCandidate}>
              {t('Not this file')}
            </button>
            <button type="button" className="browser-import-primary" disabled={busy} onClick={importCandidate}>
              {stage === 'importing' ? <ProgressSpinner size={16} /> : null}
              {t('Import')}
            </button>
          </div>
        </div>
      )}

      {result && (
        <div className="browser-import-result">
          <p role="note">
            {t('{{total}} imported from a {{format}} file', {
              total: count(result.added),
              format: FORMAT_NAMES[result.format],
            })}
            {result.unchanged > 0 ? ` · ${t('{{total}} already saved', { total: count(result.unchanged) })}` : ''}
            {result.malformed > 0 ? ` · ${t('Rows skipped: {{total}}', { total: count(result.malformed) })}` : ''}
          </p>
          <p role="note">{deletionNote(result)}</p>
        </div>
      )}

      {conflicts > 0 && (
        <div className="browser-import-conflicts">
          <strong>{t('Overwrite {{count}} changed passwords?', { count: conflicts })}</strong>
          <div className="browser-import-guide-actions">
            <button
              type="button"
              className="browser-import-secondary"
              disabled={busy}
              onClick={() => settleConflicts(false)}
            >
              {t('Skip')}
            </button>
            <button
              type="button"
              className="browser-import-primary"
              disabled={busy}
              onClick={() => settleConflicts(true)}
            >
              {t('Overwrite')}
            </button>
          </div>
        </div>
      )}
      {overwritten !== undefined && conflicts === 0 && !undone && (
        <p role="note">{t('{{total}} overwritten', { total: count(overwritten) })}</p>
      )}

      {canUndo && conflicts === 0 && !undone && (
        <button type="button" className="browser-import-secondary" disabled={busy} onClick={undo}>
          {t('Undo this import')}
        </button>
      )}
      {undone && (
        <p role="note">
          {t('Import undone: {{removed}} removed, {{restored}} restored', {
            removed: count(undone.removed),
            restored: count(undone.restored),
          })}
        </p>
      )}
      {error ? <ErrorNotice {...screenNoticeProps(error)} /> : null}
    </section>
  );
}
