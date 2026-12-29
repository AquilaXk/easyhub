/** Local user input on a page outranks the agent: a takeover aborts the agent
 *  commands queued on that page, keeps state-changing commands out until the
 *  user is idle and the agent re-observes the page, and lets read-only commands
 *  wait for the active user interaction to finish before reading. */
import type { BrowserCommand } from './host-types';

const LOCAL_INPUT_QUIET_MS = 1_000;
const LOCAL_INPUT_TAKEOVER =
  'Browser command interrupted by local user input. An earlier action may have completed; do not replay it. Wait until the user is idle, then observe the page again.';
const STALE_AFTER_USER_INPUT =
  'Browser command aborted because the user interacted with the page since the last observation. Observe the page again before acting.';

interface LocalInput {
  pending: number;
  held: boolean;
  until: number;
  waiters: Set<() => void>;
}

interface LocalInputQueueHost {
  /** Agent command controllers per queue key, aborted by a takeover. */
  agents: Map<string, Set<AbortController>>;
  keyFor(command: BrowserCommand): string;
  executeSerialized<T>(
    command: BrowserCommand,
    requestSignal: AbortSignal | undefined,
    operation: (signal: AbortSignal) => Promise<T>,
    maxWaitMs?: number
  ): Promise<T>;
}

export function createLocalInputQueue(host: LocalInputQueueHost) {
  const localInput = new Map<string, LocalInput>();
  /** Monotonic counter of local user interactions per queue key. */
  const interactionSeq = new Map<string, number>();
  /** Last interaction sequence observed by an agent read/snapshot per queue key. */
  const observedSeq = new Map<string, number>();
  const { agents, keyFor, executeSerialized } = host;

  function notifyWaiters(local: LocalInput): void {
    for (const wake of [...local.waiters]) wake();
  }

  /** The error an agent command on this key is refused with right now; a
   *  quiet, released entry is forgotten instead. */
  function takeoverError(key: string, now: number): Error | undefined {
    const local = localInput.get(key);
    if (!local) return undefined;
    if (local.pending || local.held || now < local.until) return new Error(LOCAL_INPUT_TAKEOVER);
    if (!local.waiters.size) localInput.delete(key);
    return undefined;
  }

  /** True when the user interacted with this key since the agent's last observation. */
  function staleMutationError(key: string): Error | undefined {
    const observed = observedSeq.get(key);
    if (observed === undefined) return undefined;
    const seen = interactionSeq.get(key) ?? 0;
    return seen > observed ? new Error(STALE_AFTER_USER_INPUT) : undefined;
  }

  /** Records that the agent observed the page after the latest user interaction. */
  function markObserved(key: string): void {
    observedSeq.set(key, interactionSeq.get(key) ?? 0);
  }

  /** Waits until any active local user interaction (and its quiet window) finishes
   *  before running a read-only browser command. */
  async function waitForLocalIdle(key: string, signal?: AbortSignal): Promise<void> {
    for (;;) {
      signal?.throwIfAborted();
      const local = localInput.get(key);
      if (!local) return;
      const now = performance.now();
      const remaining = local.until - now;
      if (!local.pending && !local.held && remaining <= 0) {
        if (!local.waiters.size) localInput.delete(key);
        return;
      }
      await new Promise<void>((resolve, reject) => {
        let timer: ReturnType<typeof setTimeout> | undefined;
        const cleanup = () => {
          local.waiters.delete(wake);
          if (timer !== undefined) clearTimeout(timer);
          signal?.removeEventListener('abort', onAbort);
        };
        const wake = () => {
          cleanup();
          resolve();
        };
        const onAbort = () => {
          cleanup();
          reject(signal?.reason ?? new Error('aborted'));
        };
        local.waiters.add(wake);
        signal?.addEventListener('abort', onAbort, { once: true });
        if (!local.pending && !local.held && remaining > 0) {
          timer = setTimeout(wake, Math.max(1, Math.ceil(remaining)));
        }
      });
    }
  }

  function abortAgents(key: string): void {
    for (const agent of agents.get(key) ?? []) agent.abort(new Error(LOCAL_INPUT_TAKEOVER));
  }

  /** The key's local-input record, with its quiet period restarted and
   *  interaction sequence bumped. */
  function touch(key: string): LocalInput {
    const local = localInput.get(key) ?? { pending: 0, held: false, until: 0, waiters: new Set() };
    local.until = performance.now() + LOCAL_INPUT_QUIET_MS;
    localInput.set(key, local);
    interactionSeq.set(key, (interactionSeq.get(key) ?? 0) + 1);
    return local;
  }

  function interrupt(key: string): LocalInput {
    const local = touch(key);
    local.held = false;
    abortAgents(key);
    notifyWaiters(local);
    return local;
  }

  function executeLocal<T>(
    command: BrowserCommand,
    operation: (signal: AbortSignal) => Promise<T>,
    options: { takeover: boolean; dropIfBusy?: boolean; held?: boolean; maxWaitMs?: number }
  ): Promise<T | undefined> {
    const key = keyFor(command);
    const group = agents.get(key);
    // Hover is expendable and must not cancel automation or build a backlog.
    if (options.dropIfBusy && group?.size) return Promise.resolve(undefined);
    if (!options.takeover) return executeSerialized(command, undefined, operation, options.maxWaitMs);
    const local = touch(key);
    local.pending += 1;
    abortAgents(key);
    return executeSerialized(command, undefined, operation, options.maxWaitMs)
      .then((result) => {
        if (options.held !== undefined) local.held = options.held;
        return result;
      })
      .finally(() => {
        if (options.held === false) local.held = false;
        local.pending -= 1;
        local.until = performance.now() + LOCAL_INPUT_QUIET_MS;
        notifyWaiters(local);
      });
  }

  function releaseLocal(command: BrowserCommand): void {
    const key = keyFor(command);
    const local = localInput.get(key);
    localInput.delete(key);
    interactionSeq.delete(key);
    observedSeq.delete(key);
    if (local) notifyWaiters(local);
  }

  function interruptForLocal(command: BrowserCommand): void {
    interrupt(keyFor(command));
  }

  function holdLocal(command: BrowserCommand): () => void {
    const local = interrupt(keyFor(command));
    local.pending += 1;
    let released = false;
    return () => {
      if (released) return;
      released = true;
      local.pending -= 1;
      local.until = performance.now() + LOCAL_INPUT_QUIET_MS;
      notifyWaiters(local);
    };
  }

  return {
    takeoverError,
    staleMutationError,
    markObserved,
    waitForLocalIdle,
    executeLocal,
    releaseLocal,
    interruptForLocal,
    holdLocal,
  };
}
