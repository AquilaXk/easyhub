import { useEffect, useRef } from 'react';
import { X } from 'lucide-react';
import { createPortal } from 'react-dom';
import { t } from './i18n';
import { updaterBusyNotice } from './use-desktop-updater';
import { scrimDismiss } from './scrim-dismiss';
import { trappedTabIndex } from './list-navigation';
import { acquireModalLayer } from './modal-layer';
import { acquireTitleBarDim } from './titlebar-dim';

export * from './desktop-toasts';
export { InlineErrors } from './ErrorNotice';

export function DesktopUpdateDialog({
  version,
  busyTasks,
  manualDownloadUrl,
  onCancel,
  onConfirm,
}: {
  version: string;
  /** Set once an install was held back: running agent tasks (null = unknown). */
  busyTasks?: number | null;
  /** Set on unsigned macOS builds that redirect to the releases page instead of updating in place. */
  manualDownloadUrl?: string;
  onCancel(): void;
  onConfirm(confirmed: boolean): void;
}) {
  const held = busyTasks !== undefined;
  const manualDownload = Boolean(manualDownloadUrl);
  const surfaceRef = useRef<HTMLDivElement>(null);
  const dialogRef = useRef<HTMLElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    const prior = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const shell = document.querySelector<HTMLElement>('.app-shell');
    const layer = acquireModalLayer(shell ? [shell] : []);
    layer.attachSurface(surfaceRef.current);
    cancelRef.current?.focus({ preventScroll: true });
    // The scrim cannot reach the NATIVE caption band; this claim dims it.
    const captionDim = acquireTitleBarDim();
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (!layer.isTop()) return;
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        onCancel();
        return;
      }
      if (event.key !== 'Tab') return;
      const controls = Array.from(
        dialogRef.current?.querySelectorAll<HTMLElement>(
          'button:not([disabled]), input:not([disabled]), [tabindex]:not([tabindex="-1"])'
        ) || []
      );
      if (!controls.length) {
        event.preventDefault();
        dialogRef.current?.focus();
        return;
      }
      const current = controls.indexOf(document.activeElement as HTMLElement);
      const next = trappedTabIndex(current, controls.length, event.shiftKey);
      event.preventDefault();
      controls[next]?.focus();
    };
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('keydown', onKeyDown, true);
      layer.release();
      captionDim();
      prior?.focus({ preventScroll: true });
    };
  }, [onCancel]);

  return createPortal(
    // Backdrop click-to-dismiss; keyboard dismissal is handled by the Escape listener above.
    <div ref={surfaceRef} className="settings-confirm-layer" {...scrimDismiss(onCancel)}>
      <section
        ref={dialogRef}
        className="settings-confirm-dialog desktop-update-dialog"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="desktop-update-title"
        aria-describedby="desktop-update-description"
        tabIndex={-1}
        data-desktop-update-dialog
      >
        <header>
          <h3 id="desktop-update-title">
            {manualDownload
              ? t('Download EasyHub {{version}}?', { version })
              : t('Install EasyHub {{version}}?', { version })}
          </h3>
          <button type="button" aria-label={t('Close update confirmation')} onClick={onCancel}>
            <X aria-hidden="true" size={16} />
          </button>
        </header>
        <p id="desktop-update-description">
          {manualDownload
            ? t(
                'This macOS build is unsigned and cannot update in place. Open the releases page to download the new version manually.'
              )
            : held
              ? updaterBusyNotice(busyTasks)
              : t('EasyHub will close while the update is installed, then reopen automatically.')}
        </p>
        <footer>
          <button ref={cancelRef} type="button" onClick={onCancel}>
            {t('Cancel')}
          </button>
          <button type="button" className="primary" onClick={() => onConfirm(held)}>
            {manualDownload ? t('Open releases page') : held ? t('Install anyway') : t('Install and restart')}
          </button>
        </footer>
      </section>
    </div>,
    document.body
  );
}
