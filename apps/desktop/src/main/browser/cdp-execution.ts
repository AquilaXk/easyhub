/** A cancelled reply is not proof that Chromium stopped. Fence subsequent
 * commands until the original dispatch and any termination request settle. */
import type { Debugger, WebContents } from 'electron';
import { CDP_REQUEST_TIMEOUT_MS } from './host-types';

interface BrowserCdpExecutionHost {
  bounded<T>(
    promise: Promise<T>,
    timeoutMs: number,
    label: string,
    signal?: AbortSignal,
    onTimeout?: () => void
  ): Promise<T>;
  diagnostic(guest: WebContents, message: string): void;
  /** The page is parked on a dialog the host has yet to answer. */
  awaitingDialog?(guest: WebContents): boolean;
  /** The child session is not (or no longer) attached under the guest. */
  sessionEnded(guest: WebContents, sessionId: string): boolean;
}

const TARGET_DETACHED = 'Inspected target navigated or closed (frame target detached)';
const GUEST_CLOSED = 'browser page is unavailable';
/** Map key representing commands in flight on the guest's root CDP session. */
const ROOT_SESSION_KEY = '';

const EXECUTION_METHODS = new Set(['Runtime.evaluate', 'Runtime.callFunctionOn']);
// These release an already-blocked operation rather than start another input.
const CLEANUP_METHODS = new Set([
  'Runtime.terminateExecution',
  'Runtime.releaseObject',
  'Runtime.releaseObjectGroup',
  'Page.handleJavaScriptDialog',
  'Fetch.fulfillRequest',
  'Fetch.failRequest',
  'Fetch.continueRequest',
  'Fetch.continueResponse',
]);
const CLEANUP_TIMEOUT_MS = 2_000;

export function createBrowserCdpExecution(host: BrowserCdpExecutionHost) {
  const settling = new WeakMap<WebContents, Promise<void>>();
  /** Commands in flight per session ('' for root, sessionId for child targets),
   *  settled immediately when that session or the guest closes. */
  const inFlight = new WeakMap<WebContents, Map<string, Set<(error: Error) => void>>>();

  function guestUnavailable(guest: WebContents, cdp: Debugger): boolean {
    try {
      if (typeof guest.isDestroyed === 'function' && guest.isDestroyed()) return true;
      if (typeof cdp.isAttached === 'function' && !cdp.isAttached()) return true;
    } catch {
      return true;
    }
    return false;
  }

  /** Chromium never answers a command in flight on a detached child target;
   *  settle those here or the page fence never lifts. */
  function endSession(guest: WebContents, sessionId: string): void {
    const sessions = inFlight.get(guest);
    const pending = sessions?.get(sessionId);
    if (!sessions || !pending) return;
    sessions.delete(sessionId);
    // Chromium emits the detach from inside Session::Detach, after freeing the
    // session but before unlinking it, and Electron drains microtasks within
    // that emit. Settle on a macrotask so no continuation runs until it returned.
    setImmediate(() => {
      for (const end of pending) end(new Error(TARGET_DETACHED));
    });
  }

  /** The guest closed or its root debugger detached: cleanly reject every
   *  in-flight root and child CDP command so nothing hangs or throws unhandled. */
  function endGuest(guest: WebContents, reason = GUEST_CLOSED): void {
    const sessions = inFlight.get(guest);
    if (!sessions || sessions.size === 0) return;
    const allPending: Array<(error: Error) => void> = [];
    for (const pending of sessions.values()) {
      for (const end of pending) allPending.push(end);
    }
    sessions.clear();
    inFlight.delete(guest);
    if (allPending.length === 0) return;
    setImmediate(() => {
      for (const end of allPending) end(new Error(reason));
    });
  }

  /** The only dispatch into Chromium. A command addressed to a destroyed guest,
   *  detached debugger, or ended child session never reaches it: Chromium may
   *  crash if invoked against a freed session or torn-down WebContents.
   *  Untracked: no deadline, no fence, not settled when its session ends. */
  function dispatch<T>(
    guest: WebContents,
    cdp: Debugger,
    method: string,
    params: Record<string, unknown>,
    sessionId?: string
  ): Promise<T> {
    if (guestUnavailable(guest, cdp)) return Promise.reject(new Error(GUEST_CLOSED));
    if (sessionId && host.sessionEnded(guest, sessionId)) return Promise.reject(new Error(TARGET_DETACHED));
    try {
      return Promise.resolve(cdp.sendCommand(method, params, sessionId) as Promise<T>);
    } catch (error) {
      return Promise.reject(error instanceof Error ? error : new Error(String(error)));
    }
  }

  function send<T>(
    guest: WebContents,
    cdp: Debugger,
    method: string,
    params: Record<string, unknown>,
    sessionId?: string
  ): Promise<T> {
    const sent = dispatch<T>(guest, cdp, method, params, sessionId);
    // Swallow late rejections if `ended` wins the race (guest closed mid-command).
    void sent.catch(() => undefined);
    const key = sessionId ?? ROOT_SESSION_KEY;
    let sessions = inFlight.get(guest);
    if (!sessions) {
      sessions = new Map();
      inFlight.set(guest, sessions);
    }
    let pending = sessions.get(key);
    if (!pending) {
      pending = new Set();
      sessions.set(key, pending);
    }
    const owners = sessions;
    const group = pending;
    let end!: (error: Error) => void;
    const ended = new Promise<never>((_resolve, reject) => {
      end = reject;
    });
    group.add(end);
    return Promise.race([sent, ended]).finally(() => {
      group.delete(end);
      if (!group.size && owners.get(key) === group) owners.delete(key);
    });
  }

  async function waitForIdle(guest: WebContents, signal?: AbortSignal): Promise<void> {
    signal?.throwIfAborted();
    for (;;) {
      const barrier = settling.get(guest);
      if (!barrier) return;
      await host.bounded(
        barrier,
        CLEANUP_TIMEOUT_MS,
        'browser execution cleanup is pending; wait or reload the page before retrying',
        signal
      );
      signal?.throwIfAborted();
    }
  }

  async function sendCdp<T>(
    guest: WebContents,
    cdp: Debugger,
    method: string,
    params: Record<string, unknown> = {},
    timeoutMs = CDP_REQUEST_TIMEOUT_MS,
    signal?: AbortSignal,
    sessionId?: string,
    beforeDispatch?: () => void
  ): Promise<T> {
    signal?.throwIfAborted();
    if (!CLEANUP_METHODS.has(method)) {
      // Recheck after each wait: another concurrent observation may have been
      // interrupted while this one was waiting for the previous generation.
      while (settling.has(guest)) await waitForIdle(guest, signal);
    }
    signal?.throwIfAborted();
    beforeDispatch?.();
    const sentCommand = send<T>(guest, cdp, method, params, sessionId);
    void sentCommand.catch(() => undefined);
    let interrupted = false;
    const interrupt = () => {
      if (interrupted) return;
      interrupted = true;
      const previous = settling.get(guest);
      // A script stuck behind an open dialog is waiting for handle_dialog, not
      // running away. Termination cannot land while the dialog holds it, so V8
      // keeps the request and kills the script the moment the answer arrives —
      // the page never sees the value handle_dialog reported as delivered.
      const terminate =
        EXECUTION_METHODS.has(method) && !host.awaitingDialog?.(guest) && !guestUnavailable(guest, cdp)
          ? Promise.resolve()
              .then(() =>
                host.bounded(
                  send(guest, cdp, 'Runtime.terminateExecution', {}, sessionId),
                  CLEANUP_TIMEOUT_MS,
                  'browser execution termination'
                )
              )
              .catch((error) => {
                host.diagnostic(guest, `CDP execution cleanup: ${String(error)}`);
              })
          : Promise.resolve();
      const barrier = Promise.allSettled([previous, sentCommand, terminate]).then(() => undefined);
      settling.set(guest, barrier);
      // A cleanup timeout does not remove the fence. The actual old dispatch
      // must finish, be rejected by navigation/destruction, or lose its child
      // target (endSession) before reuse.
      void barrier.then(() => {
        if (settling.get(guest) === barrier) settling.delete(guest);
      });
    };
    signal?.addEventListener('abort', interrupt, { once: true });
    // A synchronous bridge implementation can cancel during sendCommand.
    if (signal?.aborted) interrupt();
    try {
      return await host.bounded(sentCommand, timeoutMs, `CDP ${method}`, signal, () => {
        interrupt();
        host.diagnostic(guest, `CDP ${method} timed out`);
      });
    } finally {
      signal?.removeEventListener('abort', interrupt);
    }
  }

  return { sendCdp, waitForIdle, endSession, endGuest, dispatch };
}
