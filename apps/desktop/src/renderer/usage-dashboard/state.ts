import {
  dashboardResetWindows,
  dashboardRows,
  providerInScope,
  readCache,
  readingTime,
  setsEqual,
  writeCache,
} from './sanitize';
import {
  type DueResetWindow,
  type ElapsedResetState,
  EMPTY_RESET_VERIFICATION_STATE,
  EMPTY_SNAPSHOT,
  type ProviderPublication,
  type RefreshOutcome,
  type RetryScopeState,
  USAGE_TIMEOUT_CODE,
  type UsageApi,
  type UsageDashboardListener,
  type UsageDashboardSnapshot,
  type UsageDashboardStatus,
  type UsageRecord,
  type UsageResetVerificationState,
} from './types';

interface UsageDashboardStoreState {
  host: Window | null;
  hostGeneration: number;
  snapshot: UsageDashboardSnapshot;
  listeners: Set<UsageDashboardListener>;
  epoch: number;
  fullRetireGeneration: number;
  requestSequence: number;
  pending: Promise<void> | null;
  pendingWaiter: Promise<boolean> | null;
  releasePendingWaiter: ((retired: boolean) => void) | null;
  pendingId: number;
  pendingStartedAt: number;
  pendingProviders: ReadonlySet<string> | null;
  pendingRawProviders: readonly string[] | undefined;
  pendingIsRetry: boolean;
  pendingForAuth: boolean;
  pendingOutcome: RefreshOutcome | null;
  retryTimer: number | null;
  retryTimerGeneration: number;
  readonly retryStates: Map<string, RetryScopeState>;
  resetTimer: number | null;
  resetTimerGeneration: number;
  resetRefreshSequence: number;
  activeResetRefreshId: number;
  resetVerificationState: UsageResetVerificationState;
  resetVerificationListeners: Set<() => void>;
  readonly elapsedResetState: Map<string, ElapsedResetState>;
  readonly inFlightResetKeys: Set<string>;
  publishSeq: number;
  readonly providerPublished: Map<string, ProviderPublication>;
  cadenceHolders: number;
  releaseCadence: (() => void) | null;
  releaseReconnectRetry: (() => void) | null;
  releaseVisibilitySync: (() => void) | null;
  cadenceApi: UsageApi | undefined;
  accountChangesApi: UsageApi | undefined;
  releaseAccountChanges: (() => void) | null;
  readonly latestAccountChanges: Map<string, { accountId: string; at: number }>;
  accountSwitchListeners: Set<(provider: string) => void>;
  retirementQueued: boolean;
  readonly timers: Set<number>;
  /** Providers whose shown row is a timed reading this document accepted live. A credential change drops the provider:
   *  another account's reading is not ordered against the one shown. */
  readonly orderedReadings: Set<string>;
}

export const store: UsageDashboardStoreState = {
  host: null,
  hostGeneration: 0,
  snapshot: EMPTY_SNAPSHOT,
  listeners: new Set(),
  epoch: 0,
  fullRetireGeneration: 0,
  requestSequence: 0,
  pending: null,
  pendingWaiter: null,
  releasePendingWaiter: null,
  pendingId: 0,
  pendingStartedAt: 0,
  pendingProviders: null,
  pendingRawProviders: undefined,
  pendingIsRetry: false,
  pendingForAuth: false,
  pendingOutcome: null,
  retryTimer: null,
  retryTimerGeneration: 0,
  retryStates: new Map(),
  resetTimer: null,
  resetTimerGeneration: 0,
  resetRefreshSequence: 0,
  activeResetRefreshId: 0,
  resetVerificationState: EMPTY_RESET_VERIFICATION_STATE,
  resetVerificationListeners: new Set(),
  elapsedResetState: new Map(),
  inFlightResetKeys: new Set(),
  publishSeq: 0,
  providerPublished: new Map(),
  cadenceHolders: 0,
  releaseCadence: null,
  releaseReconnectRetry: null,
  releaseVisibilitySync: null,
  cadenceApi: undefined,
  accountChangesApi: undefined,
  releaseAccountChanges: null,
  latestAccountChanges: new Map(),
  accountSwitchListeners: new Set(),
  retirementQueued: false,
  timers: new Set(),
  orderedReadings: new Set(),
};

export function trackTimeout(win: Window, task: () => void, delayMs: number): number {
  let handle = 0;
  handle = win.setTimeout(() => {
    store.timers.delete(handle);
    task();
  }, delayMs);
  store.timers.add(handle);
  return handle;
}

function clearTracked(win: Window | null, handle: number): void {
  if (!store.timers.delete(handle)) return;
  try {
    win?.clearTimeout(handle);
  } catch {
    // A retired window already dropped its timers.
  }
}

export function clearResetTimer(win: Window | null): void {
  store.resetTimerGeneration += 1;
  if (store.resetTimer === null) return;
  clearTracked(win, store.resetTimer);
  store.resetTimer = null;
}

export function clearRetryTimer(win: Window | null): void {
  store.retryTimerGeneration += 1;
  if (store.retryTimer === null) return;
  clearTracked(win, store.retryTimer);
  store.retryTimer = null;
}

function clearPendingTimers(win: Window | null): void {
  for (const handle of [...store.timers]) {
    if (handle !== store.resetTimer && handle !== store.retryTimer) clearTracked(win, handle);
  }
}

function clearTimers(): void {
  store.resetTimerGeneration += 1;
  store.retryTimerGeneration += 1;
  for (const handle of [...store.timers]) clearTracked(store.host, handle);
  store.timers.clear();
  store.retryTimer = null;
  store.resetTimer = null;
}

export function stopCadence(): void {
  const release = store.releaseCadence;
  store.releaseCadence = null;
  clearResetTimer(store.host);
  clearRetryTimer(store.host);
  store.releaseReconnectRetry?.();
  store.releaseReconnectRetry = null;
  store.releaseVisibilitySync?.();
  store.releaseVisibilitySync = null;
  store.releaseAccountChanges?.();
  store.releaseAccountChanges = null;
  store.accountChangesApi = undefined;
  try {
    release?.();
  } catch {
    // A retired window already dropped its timers.
  }
}

function settlePendingWaiter(retired: boolean): void {
  const settle = store.releasePendingWaiter;
  store.pendingWaiter = null;
  store.releasePendingWaiter = null;
  settle?.(retired);
}

export function resetPendingFields(): void {
  store.pending = null;
  store.pendingId = 0;
  store.pendingStartedAt = 0;
  store.pendingProviders = null;
  store.pendingRawProviders = undefined;
  store.pendingIsRetry = false;
  store.pendingForAuth = false;
  store.pendingOutcome = null;
}

/** Retires only the in-flight request and its timeout timer without wiping
 *  unrelated providers' armed retries or scheduled reset timers. */
export function retireInFlight(win: Window | null): void {
  store.epoch += 1;
  resetPendingFields();
  store.activeResetRefreshId = 0;
  store.inFlightResetKeys.clear();
  clearPendingTimers(win);
  settlePendingWaiter(true);
}

/** Retires the current generation: pending ownership, tracked timers and all
 *  bounded retries are dropped, and any late response is ignored. */
export function retire(): void {
  store.epoch += 1;
  store.fullRetireGeneration += 1;
  resetPendingFields();
  store.retryStates.clear();
  store.activeResetRefreshId = 0;
  store.inFlightResetKeys.clear();
  clearTimers();
  settlePendingWaiter(true);
}

export function publishResetVerificationState(now = Date.now()): void {
  const nextVerifying = new Set<string>();
  const nextFailed = new Set<string>();
  for (const window of dashboardResetWindows(store.snapshot.dashboard)) {
    if (window.resetAt > now) continue;
    const entry = store.elapsedResetState.get(window.key);
    if (store.inFlightResetKeys.has(window.key) || entry?.status === 'verifying') {
      nextVerifying.add(window.key);
    } else if (entry?.status === 'exhausted' || entry?.status === 'transport-failed') {
      nextFailed.add(window.key);
    }
  }
  if (
    setsEqual(store.resetVerificationState.failedWindowKeys, nextFailed) &&
    setsEqual(store.resetVerificationState.verifyingWindowKeys, nextVerifying)
  ) {
    return;
  }
  store.resetVerificationState = {
    failedWindowKeys: nextFailed,
    verifyingWindowKeys: nextVerifying,
  };
  for (const listener of [...store.resetVerificationListeners]) listener();
}

export function clearResetTracking(): void {
  store.elapsedResetState.clear();
  store.inFlightResetKeys.clear();
  publishResetVerificationState();
}

export function clearResetTrackingForProviders(providers: ReadonlySet<string>): void {
  for (const [key, entry] of [...store.elapsedResetState]) {
    if (providerInScope(entry.provider, providers)) store.elapsedResetState.delete(key);
  }
  publishResetVerificationState();
}

export function markInFlightResetWindows(due: readonly DueResetWindow[], now: number): void {
  store.inFlightResetKeys.clear();
  for (const { window } of due) store.inFlightResetKeys.add(window.key);
  publishResetVerificationState(now);
}

/** Rebinds the store when a different document owns the renderer (reload, or a
 *  fresh test DOM): the retired window's storage, timers and subscribers can
 *  never be adopted by the new one. */
export function ensureHost(): Window | null {
  const active = typeof window === 'undefined' ? null : window;
  if (active === store.host) return active;
  retire();
  stopCadence();
  store.cadenceHolders = 0;
  store.cadenceApi = undefined;
  store.resetRefreshSequence = 0;
  store.activeResetRefreshId = 0;
  store.elapsedResetState.clear();
  store.inFlightResetKeys.clear();
  store.resetVerificationState = EMPTY_RESET_VERIFICATION_STATE;
  store.resetVerificationListeners = new Set();
  store.latestAccountChanges.clear();
  store.orderedReadings.clear();
  store.publishSeq = 0;
  store.providerPublished.clear();
  store.listeners = new Set();
  store.accountSwitchListeners = new Set();
  store.host = active;
  store.hostGeneration += 1;
  store.snapshot = active
    ? { dashboard: readCache(active), refreshedAt: 0, loading: false, status: 'idle' }
    : EMPTY_SNAPSHOT;
  return active;
}

export function publish(next: UsageDashboardSnapshot): void {
  // Identity is the subscription contract (useSyncExternalStore): only a real
  // change may produce a new object.
  if (
    next.dashboard === store.snapshot.dashboard &&
    next.refreshedAt === store.snapshot.refreshedAt &&
    next.loading === store.snapshot.loading &&
    next.status === store.snapshot.status
  )
    return;
  store.snapshot = next;
  for (const listener of [...store.listeners]) listener(store.snapshot);
}

export function publishStatus(status: UsageDashboardStatus): void {
  publish({ ...store.snapshot, status, loading: status === 'loading' });
}

/** Settled status when no request is outstanding: a live result keeps the
 *  surface ready, otherwise the first paint reaches a FINAL unavailable state
 *  instead of announcing loading forever. */
export function settledStatus(): UsageDashboardStatus {
  return store.snapshot.refreshedAt > 0 ? 'ready' : 'unavailable';
}

export function owns(win: Window, id: number, generation: number): boolean {
  return store.host === win && store.epoch === generation && store.pendingId === id;
}

export function noteReadings(dashboard: UsageRecord): void {
  store.orderedReadings.clear();
  for (const row of dashboardRows(dashboard)) {
    if (row.id && readingTime(row) !== null) store.orderedReadings.add(String(row.id));
  }
}

export function hasInFlightResetOutsideScope(providerScope: ReadonlySet<string>): boolean {
  for (const window of dashboardResetWindows(store.snapshot.dashboard)) {
    if (store.inFlightResetKeys.has(window.key) && !providerInScope(window.provider, providerScope)) return true;
  }
  return false;
}

/** An unsuccessful check must settle without restoring another account's
 *  quotas or leaving its replacement on an indefinite loading message. */
export function finishUsageChecks(win: Window): void {
  const rows = store.snapshot.dashboard.rows as UsageRecord[] | undefined;
  if (!rows?.some((row) => row.status === 'checking')) return;
  const dashboard: UsageRecord = {
    ...store.snapshot.dashboard,
    rows: rows.map((row) => {
      if (row.status !== 'checking') return row;
      const status = Array.isArray(row.windows) && row.windows.length > 0 ? 'partial' : 'unavailable';
      return { ...row, status };
    }),
  };
  writeCache(win, dashboard);
  publish({ ...store.snapshot, dashboard });
}

export function withUsageTimeout<T>(promise: Promise<T>, delayMs: number, win: Window): Promise<T> {
  return new Promise((resolve, reject) => {
    const timer = trackTimeout(
      win,
      () => {
        const error = new Error('Subscription usage refresh timed out.') as Error & { code?: string };
        error.code = USAGE_TIMEOUT_CODE;
        reject(error);
      },
      delayMs
    );
    promise.then(
      (value) => {
        clearTracked(win, timer);
        resolve(value);
      },
      (reason) => {
        clearTracked(win, timer);
        reject(reason);
      }
    );
  });
}
