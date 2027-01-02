import { isComposerFocused, isInsideSidePanel } from './surface-input-focus';
import { acquireTitleBarDim } from './titlebar-dim';

/** Resolves the best connected focus target inside a side-panel host after a reload or dialog close. */
export function resolveSidePanelReturnFocus(
  returnFocus: HTMLElement | null,
  sidePanelHost: HTMLElement | null
): HTMLElement | null {
  if (returnFocus?.isConnected && !returnFocus.closest('[inert]')) return returnFocus;
  if (sidePanelHost?.isConnected && !sidePanelHost.closest('[inert]')) {
    const candidate =
      sidePanelHost.querySelector<HTMLElement>(
        'webview, iframe, [data-browser-surface], [tabindex]:not([tabindex="-1"]), button:not(:disabled)'
      ) ?? sidePanelHost;
    return candidate;
  }
  return null;
}

/** Keep dialog keyboard focus local and restore the trigger (or its side-panel
 *  page if reloaded while the dialog was open) on cleanup, without stealing focus
 *  from an active composer. The browser dialogs draw their own fullscreen scrim,
 *  so they also hold the shared dim claim while open. */
export function watchBrowserDialogFocus(
  dialog: { current: HTMLElement | null },
  requestClose: () => void,
  selector: string,
  initialSelector = selector,
  options: { preserveComposer?: boolean; sidePanelHost?: HTMLElement | null } = {}
): () => void {
  const releaseDim = acquireTitleBarDim();
  const returnFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  const sidePanelHost =
    options.sidePanelHost ??
    (returnFocus && isInsideSidePanel(returnFocus)
      ? returnFocus.closest<HTMLElement>(
          '.pane-side-dock, .side-dock, .browser-pane, .visualize-pane, .terminal-pane, [data-side-panel]'
        )
      : null);
  const focusFrame = window.requestAnimationFrame(() => {
    if (options.preserveComposer && isComposerFocused(document.activeElement)) return;
    dialog.current?.querySelector<HTMLElement>(initialSelector)?.focus();
  });
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key === 'Escape') {
      event.preventDefault();
      requestClose();
      return;
    }
    if (event.key !== 'Tab' || !dialog.current) return;
    const focusable = [...dialog.current.querySelectorAll<HTMLElement>(selector)].filter(
      (element) => element.offsetParent !== null || element === document.activeElement
    );
    const first = focusable[0];
    const last = focusable.at(-1);
    if (!first || !last) return;
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  };
  document.addEventListener('keydown', onKeyDown);
  return () => {
    window.cancelAnimationFrame(focusFrame);
    document.removeEventListener('keydown', onKeyDown);
    releaseDim();
    if (isComposerFocused(document.activeElement)) return;
    resolveSidePanelReturnFocus(returnFocus, sidePanelHost)?.focus({ preventScroll: true });
  };
}
