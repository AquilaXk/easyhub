/** Attaching Electron's debugger to a guest once per document, routing its
 *  messages, and forgetting every per-guest record when it detaches. */
import type { WebContents } from 'electron';

import { bounded } from './cdp-bounded';
import { OPEN_SURFACE_TIMEOUT_MS } from './host-types';
import type { BrowserGuestStateStore } from './host-state';

type CdpParams = Record<string, unknown>;

interface DebuggerAttachmentHost {
  state: BrowserGuestStateStore;
  onCdpEvent(
    guest: WebContents,
    cdp: Electron.Debugger,
    name: string,
    params: CdpParams,
    sessionId: string | undefined
  ): void;
  initializeTargetSession(guest: WebContents, cdp: Electron.Debugger, signal: AbortSignal): Promise<void>;
  /** Settle all in-flight root and child CDP commands when a guest closes or detaches. */
  onGuestDetached?(guest: WebContents, reason: string): void;
}

function safeRemoveListener<Args extends unknown[]>(
  emitter: { removeListener?(event: string, listener: (...args: Args) => void): unknown } | null | undefined,
  event: string,
  listener: (...args: Args) => void
): void {
  if (!emitter || typeof emitter.removeListener !== 'function') return;
  try {
    emitter.removeListener(event, listener);
  } catch {
    /* emitter already destroyed */
  }
}

function detachDebugger(guest: WebContents, knownCdp?: Electron.Debugger): void {
  try {
    if (typeof guest.isDestroyed === 'function' && guest.isDestroyed()) return;
    const cdp = knownCdp ?? guest.debugger;
    if (!cdp || (typeof cdp.isAttached === 'function' && !cdp.isAttached())) return;
    cdp.detach();
  } catch {
    /* already detached or destroyed */
  }
}

export function createGuestDebuggerAttachment(host: DebuggerAttachmentHost) {
  const { state } = host;
  const debuggerReady = new WeakMap<WebContents, Promise<Electron.Debugger>>();
  const debuggerAttached = new WeakMap<WebContents, Promise<Electron.Debugger>>();
  const debuggerListeners = new WeakMap<WebContents, (...args: unknown[]) => void>();
  const debuggerInstances = new WeakMap<WebContents, Electron.Debugger>();
  const debuggerLifetime = new WeakMap<WebContents, AbortController>();
  /** Pages window.open created: their first navigation is the opener's. */
  const openedPages = new WeakSet<WebContents>();

  async function waitForInitialDocument(guest: WebContents): Promise<void> {
    if (guest.isDestroyed()) throw new Error('browser page is unavailable');
    // Loading about:blank into an opened page would replace the document its
    // opener is navigating it to.
    if (guest.getURL() || openedPages.has(guest)) return;
    // A newly constructed hidden BrowserWindow has no committed document and
    // will not emit dom-ready until its first explicit load.
    try {
      await bounded(guest.loadURL('about:blank'), OPEN_SURFACE_TIMEOUT_MS, 'browser page initialization');
    } catch (error) {
      // An address loaded into the blank page supersedes this load (ERR_ABORTED,
      // -3): the page is already navigating, which is not an initialization failure.
      if (!/\bERR_ABORTED\b|\(-3\)/.test(String((error as Error)?.message))) throw error;
    }
  }

  /** The debugger detached (page gone or Chromium dropped it): forget every
   *  per-guest record, settle the prompts it held, and leave the reason on
   *  the guest as its fault. */
  function onDetached(
    guest: WebContents,
    cdp: Electron.Debugger | undefined,
    lifetime: AbortController,
    reason: string
  ): void {
    if (debuggerLifetime.get(guest) !== lifetime) return;
    debuggerLifetime.delete(guest);
    const resolvedCdp = cdp ?? debuggerInstances.get(guest);
    debuggerInstances.delete(guest);
    const listener = debuggerListeners.get(guest);
    if (listener) safeRemoveListener(resolvedCdp, 'message', listener);
    debuggerListeners.delete(guest);
    debuggerReady.delete(guest);
    debuggerAttached.delete(guest);
    state.endTargetSession(guest);
    host.onGuestDetached?.(guest, reason);
    const record = state.for(guest);
    try {
      record.performanceTrace?.resolveComplete();
    } catch {
      /* trace already settled */
    }
    record.performanceTrace = undefined;
    record.fault = reason;
  }

  /** Attach, wire the message and detach listeners, and bring the root session up. */
  async function attach(
    guest: WebContents,
    lifetime: AbortController,
    onDestroyed: () => void,
    onRendererGone: (_event: unknown, details?: { reason?: string }) => void,
    attached: (debugger_: Electron.Debugger) => void
  ): Promise<Electron.Debugger> {
    await waitForInitialDocument(guest);
    lifetime.signal.throwIfAborted();
    if (guest.isDestroyed()) throw new Error('browser page is unavailable');
    const cdp = guest.debugger;
    debuggerInstances.set(guest, cdp);
    if (!cdp.isAttached()) cdp.attach('1.3');
    const onMessage = (_event: unknown, method: unknown, rawParams: unknown, rawSessionId?: unknown): void => {
      if (guest.isDestroyed() || lifetime.signal.aborted) return;
      const params = (rawParams && typeof rawParams === 'object' ? rawParams : {}) as CdpParams;
      host.onCdpEvent(guest, cdp, String(method || ''), params, String(rawSessionId || '') || undefined);
    };
    debuggerListeners.set(guest, onMessage);
    cdp.on('message', onMessage);
    cdp.once('detach', (_event, reason) => {
      const detachedReason = `CDP detached: ${String(reason || 'unknown reason')}`;
      lifetime.abort(new Error(detachedReason));
      safeRemoveListener(guest, 'destroyed', onDestroyed);
      safeRemoveListener(guest, 'render-process-gone', onRendererGone);
      onDetached(guest, cdp, lifetime, detachedReason);
    });
    // Answering an existing dialog must not wait for the scripts that the
    // dialog itself has suspended. Normal commands still await full setup.
    attached(cdp);
    await host.initializeTargetSession(guest, cdp, lifetime.signal);
    return cdp;
  }

  /** Initialization failed: release the half-attached debugger. */
  function abandonAttachment(
    guest: WebContents,
    lifetime: AbortController,
    ready: Promise<Electron.Debugger>,
    onDestroyed: () => void,
    onRendererGone: (_event: unknown, details?: { reason?: string }) => void
  ): void {
    if (debuggerReady.get(guest) === ready) {
      debuggerReady.delete(guest);
      debuggerAttached.delete(guest);
    }
    safeRemoveListener(guest, 'destroyed', onDestroyed);
    safeRemoveListener(guest, 'render-process-gone', onRendererGone);
    if (debuggerLifetime.get(guest) !== lifetime) return;
    lifetime.abort(new Error('CDP initialization failed'));
    const cdp = debuggerInstances.get(guest);
    onDetached(guest, cdp, lifetime, 'CDP initialization failed');
    detachDebugger(guest, cdp);
  }

  /** The attached debugger for a guest, initialised once per document; an
   *  answer to its open dialog waits for the attachment alone (see attach). */
  async function guestDebugger(guest: WebContents, answeringDialog = false): Promise<Electron.Debugger> {
    if (guest.isDestroyed()) throw new Error('browser page is unavailable');
    if (!debuggerReady.has(guest)) startAttachment(guest);
    return answeringDialog ? debuggerAttached.get(guest)! : debuggerReady.get(guest)!;
  }

  /** Attach a page window.open just created, before its first document
   *  commits: that document's scripts must already find the dialog bridge,
   *  or a dialog they open while parsing never reaches the pane. */
  function attachOpenedPage(guest: WebContents): Promise<Electron.Debugger> {
    openedPages.add(guest);
    return guestDebugger(guest);
  }

  function startAttachment(guest: WebContents): void {
    const lifetime = new AbortController();
    debuggerLifetime.set(guest, lifetime);
    const onDestroyed = () => {
      const reason = 'browser page is unavailable';
      state.markTearingDown(guest, true);
      lifetime.abort(new Error(reason));
      safeRemoveListener(guest, 'render-process-gone', onRendererGone);
      onDetached(guest, debuggerInstances.get(guest), lifetime, reason);
    };
    // Detach the debugger cleanly on renderer crash so Chromium does not leave
    // a stale attached session or hang in-flight CDP commands.
    const onRendererGone = (_event: unknown, details?: { reason?: string }) => {
      const reason = `CDP detached: renderer ${String(details?.reason || 'crashed')}`;
      state.markTearingDown(guest, true);
      lifetime.abort(new Error(reason));
      safeRemoveListener(guest, 'destroyed', onDestroyed);
      safeRemoveListener(guest, 'render-process-gone', onRendererGone);
      let cdp = debuggerInstances.get(guest);
      if (!cdp && !guest.isDestroyed()) {
        try {
          cdp = guest.debugger;
        } catch {
          /* already gone */
        }
      }
      onDetached(guest, cdp, lifetime, reason);
      detachDebugger(guest, cdp);
    };
    guest.once('destroyed', onDestroyed);
    guest.once('render-process-gone', onRendererGone);
    let resolveAttached!: (debugger_: Electron.Debugger) => void;
    let rejectAttached!: (error: unknown) => void;
    const attached = new Promise<Electron.Debugger>((resolve, reject) => {
      resolveAttached = resolve;
      rejectAttached = reject;
    });
    void attached.catch(() => undefined);
    const ready = attach(guest, lifetime, onDestroyed, onRendererGone, resolveAttached);
    debuggerReady.set(guest, ready);
    debuggerAttached.set(guest, attached);
    ready.catch((error) => {
      rejectAttached(error);
      abandonAttachment(guest, lifetime, ready, onDestroyed, onRendererGone);
    });
  }

  /** Drop the debugger for a guest whose bridge is going away. */
  async function detach(guest: WebContents): Promise<void> {
    state.markTearingDown(guest, true);
    const lifetime = debuggerLifetime.get(guest);
    const cdp = debuggerInstances.get(guest);
    lifetime?.abort(new Error('CDP detaching'));
    if (lifetime) onDetached(guest, cdp, lifetime, 'CDP detaching');
    else {
      debuggerReady.delete(guest);
      debuggerAttached.delete(guest);
      host.onGuestDetached?.(guest, 'CDP detaching');
    }
    detachDebugger(guest, cdp);
  }

  return {
    guestDebugger,
    attachOpenedPage,
    detach,
    waitForInitialDocument,
    /** The debugger lifetime of a guest, or undefined once it is gone. */
    lifetimeSignal: (guest: WebContents): AbortSignal | undefined => debuggerLifetime.get(guest)?.signal,
  };
}
