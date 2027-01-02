import { type BrowserCommand, type BrowserCommandResult, normalizeBrowserAction } from './host-types';
import { queueBarrier, trackQueueTail, waitForBarrier, type QueueLedger } from './command-queue-barrier';
import { commandQueueKey, type QueueKeyHost } from './command-queue-key';
import { createLocalInputQueue } from './command-queue-local-input';
import { throwIfBrowserCancelled } from './settle';
import { timeBrowserCommand } from './timing';
import { createUserWait, type UserWaitClock } from './user-wait';
import { BROWSER_INPUT_EXPIRED } from '../../shared/browser-input-policy';

interface BrowserCommandQueueHost extends QueueLedger, QueueKeyHost {
  /** `userWait`: the command's clock, opened around anything it waits on the
   *  person for (an approval card), so the ceiling does not count that time. */
  run(command: BrowserCommand, signal?: AbortSignal, userWait?: UserWaitClock): Promise<BrowserCommandResult>;
  /** The per-command ceiling, which also cancels the work it was waiting on.
   *  It stands still while `userWait` has a wait open. */
  bounded<T>(
    operation: Promise<T>,
    timeoutMs: number,
    label: string,
    signal?: AbortSignal,
    onTimeout?: () => void,
    userWait?: UserWaitClock
  ): Promise<T>;
  readOnlyActions: ReadonlySet<string>;
  commandTimeoutMs: number;
}

/** Actions that observe the page (reads/snapshots/listings) rather than
 *  mutating it: they wait for active user interaction instead of failing, and
 *  refresh the observation watermark once they complete. */
const OBSERVATION_ACTIONS = new Set([
  'snapshot',
  'read',
  'status',
  'console',
  'network',
  'extract',
  'locate',
  'list_tabs',
  'downloads',
]);

export function createBrowserCommandQueue(host: BrowserCommandQueueHost) {
  /** Agent command controllers per queue key; a local takeover aborts them. */
  const agents = new Map<string, Set<AbortController>>();
  /** Every queued/in-flight controller (agent or local) per queue key; page close aborts all of them. */
  const allControllers = new Map<string, Set<AbortController>>();
  const {
    chains: commandChains,
    pendingReads,
    run: runCommand,
    bounded,
    readOnlyActions: READ_ONLY_ACTIONS,
    commandTimeoutMs: COMMAND_TIMEOUT_MS,
  } = host;
  const keyFor = (command: BrowserCommand): string => commandQueueKey(host, command);
  const local = createLocalInputQueue({ agents, keyFor, executeSerialized });

  function trackController(map: Map<string, Set<AbortController>>, key: string, controller: AbortController): void {
    const group = map.get(key) ?? new Set<AbortController>();
    group.add(controller);
    map.set(key, group);
  }

  function untrackController(map: Map<string, Set<AbortController>>, key: string, controller: AbortController): void {
    const group = map.get(key);
    group?.delete(controller);
    if (!group?.size) map.delete(key);
  }

  function releaseAgent(key: string, controller: AbortController): void {
    untrackController(agents, key, controller);
    untrackController(allControllers, key, controller);
  }

  /** Abort all queued and in-flight commands for `key` (e.g. when its page closes). */
  function cancelKey(key: string, reason = 'browser page closed'): number {
    const group = allControllers.get(key);
    if (!group || group.size === 0) return 0;
    const error = new Error(reason);
    const controllers = [...group];
    allControllers.delete(key);
    agents.delete(key);
    for (const controller of controllers) {
      if (!controller.signal.aborted) controller.abort(error);
    }
    return controllers.length;
  }

  function cancelPage(command: BrowserCommand, reason = 'browser page closed'): number {
    return cancelKey(keyFor(command), reason);
  }

  function executeSerialized<T = BrowserCommandResult>(
    command: BrowserCommand,
    requestSignal?: AbortSignal,
    operation?: (signal: AbortSignal) => Promise<T>,
    maxWaitMs?: number
  ): Promise<T> {
    const enqueuedAt = performance.now();
    const key = keyFor(command);
    const action = normalizeBrowserAction(command);
    const isObservation = !operation && (READ_ONLY_ACTIONS.has(action) || OBSERVATION_ACTIONS.has(action));
    if (!operation && !isObservation) {
      const interrupted = local.takeoverError(key, enqueuedAt);
      if (interrupted) return Promise.reject(interrupted);
      const stale = local.staleMutationError(key);
      if (stale) return Promise.reject(stale);
    }
    const readOnly = !operation && READ_ONLY_ACTIONS.has(action);
    const reads = pendingReads.get(key);
    const barrier = queueBarrier(commandChains.get(key), reads, readOnly);
    const controller = new AbortController();
    trackController(allControllers, key, controller);
    const registerAgent = () => {
      if (operation) return;
      trackController(agents, key, controller);
    };
    // Mutations register immediately so a takeover aborts them in queue;
    // observations wait out any active local input first, then register once ready.
    if (!isObservation) registerAgent();
    const signal = requestSignal ? AbortSignal.any([requestSignal, controller.signal]) : controller.signal;
    const waitTimer =
      maxWaitMs === undefined
        ? undefined
        : setTimeout(() => controller.abort(new Error(BROWSER_INPUT_EXPIRED)), maxWaitMs);
    const ready = (
      isObservation
        ? local.waitForLocalIdle(key, signal).then(() => {
            registerAgent();
            return waitForBarrier(barrier, signal);
          })
        : waitForBarrier(barrier, signal)
    ).finally(() => {
      if (waitTimer !== undefined) clearTimeout(waitTimer);
    });
    let dispatched: Promise<unknown> | undefined;
    const run = ready.then(async () => {
      throwIfBrowserCancelled(signal);
      if (!operation && !isObservation) {
        const interrupted = local.takeoverError(key, performance.now());
        if (interrupted) throw interrupted;
        const stale = local.staleMutationError(key);
        if (stale) throw stale;
      }
      // Time the person takes to answer an approval is not the command's.
      const userWait = createUserWait();
      const execute = <Result>(work: () => Promise<Result>) => {
        const pending = work();
        dispatched = pending;
        return bounded(
          pending,
          COMMAND_TIMEOUT_MS,
          `browser ${String(command.action || 'command')}`,
          signal,
          () => controller.abort(new Error(`browser command exceeded ${COMMAND_TIMEOUT_MS}ms`)),
          userWait
        );
      };
      if (operation) return execute(() => operation(signal));
      const result = (await timeBrowserCommand(performance.now() - enqueuedAt, () =>
        execute(() => runCommand(command, signal, userWait))
      )) as T;
      if (isObservation) local.markObserved(key);
      return result;
    });
    // Cancellation releases the caller, not the actual operation. A local
    // takeover must outlast any dispatch that has not acknowledged abort.
    const tail = run
      .catch(() => undefined)
      .then(async () => {
        await dispatched?.catch(() => undefined);
        releaseAgent(key, controller);
      });
    trackQueueTail(host, key, readOnly, reads, barrier, tail);
    return run;
  }

  return {
    commandQueueKey: keyFor,
    executeSerialized,
    executeLocal: local.executeLocal,
    releaseLocal: local.releaseLocal,
    interruptForLocal: local.interruptForLocal,
    holdLocal: local.holdLocal,
    cancelKey,
    cancelPage,
  };
}
