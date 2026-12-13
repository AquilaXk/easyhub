import type { SessionSnapshot } from '../shared/contract';
import type { DesktopSectionEntry } from '../shared/contract-sections';
import { readGlobalCapabilities } from './global-capability-reads';
import { currentRemoteConnectionState, subscribeRemoteConnectionState } from './remote-connection-state';
import { sectionStoreFor } from './section-store';
import { keepNewerReadingsInDashboard, rowWindowEntries } from './usage-dashboard/reconcile-rows';
import { adoptDueResetsForRefresh, syncResetRefresh } from './usage-dashboard/reset-scheduler';
import {
  hasDueElapsedReset,
  hasElapsedResetHold,
  hasOrdinaryTransportHold,
  isStalePreFailureForProvider,
  markTransportFailedWindows,
  promoteTransportRetriesNow,
  pruneResetTracking,
  reconcileElapsedResetsAfterAccept,
} from './usage-dashboard/reset-tracking';
import {
  clearExhaustedRetryScopes,
  hasPendingRetry,
  narrowUnheldProviders,
  preserveUncoveredInFlight,
  reconcilePendingRetries,
  scheduleScopeRetries,
  syncRetryTimer,
} from './usage-dashboard/retry-scheduler';
import {
  canReadUsage,
  dashboardResetWindows,
  dashboardRows,
  MAX_WINDOW_KEYS,
  MAX_WINDOWS,
  normalizeProviderScope,
  providerInScope,
  providerKey,
  publicationReadAt,
  readingTime,
  rowCount,
  sanitizeUsageDashboard,
  scalarRecordList,
  scopeCovers,
  serializeSectionValue,
  usageResetRowProvider,
  writeCache,
} from './usage-dashboard/sanitize';
import {
  clearResetTracking,
  clearResetTrackingForProviders,
  ensureHost,
  finishUsageChecks,
  hasInFlightResetOutsideScope,
  noteReadings,
  owns,
  publish,
  publishResetVerificationState,
  publishStatus,
  resetPendingFields,
  retire,
  retireInFlight,
  settledStatus,
  stopCadence,
  store,
  withUsageTimeout,
} from './usage-dashboard/state';
import {
  ALL_RETRY_SCOPE,
  type RefreshOutcome,
  type StartUsageRefreshOptions,
  USAGE_DASHBOARD_REQUEST_TIMEOUT_MS,
  USAGE_DASHBOARD_RETRY_DELAY_MS,
  USAGE_DASHBOARD_TTL_MS,
  USAGE_TIMEOUT_CODE,
  type UsageApi,
  type UsageDashboardListener,
  type UsageDashboardSnapshot,
  type UsageRecord,
  type UsageResetVerificationState,
} from './usage-dashboard/types';

export { usageResetRowAccount, usageResetRowProvider, usageResetWindowKeys } from './usage-dashboard/sanitize';
export { withUsageTimeout } from './usage-dashboard/state';
export {
  USAGE_DASHBOARD_CACHE_KEY,
  USAGE_DASHBOARD_REQUEST_TIMEOUT_MS,
  USAGE_DASHBOARD_RETRY_DELAY_MS,
  USAGE_RESET_FOLLOWUP_DELAYS_MS,
  USAGE_RESET_SETTLE_DELAY_MS,
  type UsageApi,
  type UsageDashboardSnapshot,
  type UsageRecord,
  type UsageResetVerificationState,
} from './usage-dashboard/types';

export function getUsageDashboardSnapshot(): UsageDashboardSnapshot {
  ensureHost();
  return store.snapshot;
}

export function subscribeUsageDashboard(listener: UsageDashboardListener): () => void {
  ensureHost();
  store.listeners.add(listener);
  const owner = store.listeners;
  return () => {
    owner.delete(listener);
  };
}

export function getUsageResetVerificationState(): UsageResetVerificationState {
  ensureHost();
  return store.resetVerificationState;
}

export function subscribeUsageResetVerification(listener: () => void): () => void {
  ensureHost();
  store.resetVerificationListeners.add(listener);
  const owner = store.resetVerificationListeners;
  return () => {
    owner.delete(listener);
  };
}

/** Adopts a dashboard produced by a mutation as a live response and retires any
 *  in-flight refresh. Returns false when the payload is not a usable dashboard. */
export function publishUsageDashboard(
  dashboard: unknown,
  options?: {
    readStartedAt?: number;
    providers?: readonly string[];
  }
): boolean {
  const win = ensureHost();
  if (!win) return false;
  const sanitized = sanitizeUsageDashboard(dashboard);
  if (!sanitized || rowCount(sanitized) === 0) return false;
  const providerScope = normalizeProviderScope(options?.providers);
  const pubReadAt = publicationReadAt(sanitized, options?.readStartedAt, providerScope);
  const olderThanPending = store.pending !== null && pubReadAt !== null && pubReadAt < store.pendingStartedAt;
  const preservePending =
    olderThanPending ||
    (store.activeResetRefreshId !== 0 && providerScope !== null && hasInFlightResetOutsideScope(providerScope));
  const now = Date.now();
  if (!preservePending) {
    if (providerScope !== null) preserveUncoveredInFlight(providerScope, now);
    retireInFlight(win);
  }
  const { dashboard: nextDashboard, preservedProviders } =
    preservePending || options?.readStartedAt !== undefined || providerScope !== null
      ? keepNewerReadingsInDashboard(
          store.snapshot.dashboard,
          sanitized,
          {
            source: 'publish',
            providerScope,
            preserveWhenUnmeasured: preservePending,
          },
          store.orderedReadings,
          store.providerPublished
        )
      : { dashboard: sanitized, preservedProviders: new Set<string>() };
  const publishedAt = options?.readStartedAt !== undefined ? Math.min(options.readStartedAt, now) : now;
  writeCache(win, nextDashboard);
  publish({ dashboard: nextDashboard, refreshedAt: now, loading: false, status: 'ready' });
  noteReadings(nextDashboard);
  reconcileElapsedResetsAfterAccept(
    store.elapsedResetState,
    nextDashboard,
    dashboardResetWindows(nextDashboard),
    options?.readStartedAt,
    now,
    providerScope,
    preservedProviders
  );
  noteCommittedPublications(nextDashboard, now, options?.readStartedAt, providerScope, preservedProviders);
  reconcilePendingRetries(win, nextDashboard, publishedAt, providerScope, startUsageRefresh, preservedProviders);
  publishResetVerificationState(now);
  if (store.activeResetRefreshId === 0) syncResetRefresh(win, startUsageRefresh);
  return true;
}

/** Hears every switch of a provider's account in use — automatic or picked
 *  by hand — so subscription usage can follow it to the new account. */
export function subscribeAccountSwitches(listener: (provider: string) => void): () => void {
  ensureHost();
  store.accountSwitchListeners.add(listener);
  const owner = store.accountSwitchListeners;
  return () => {
    owner.delete(listener);
  };
}

/** Replaces the provider's meters with the newly selected account's last-known
 *  quota windows, or with a check in progress when none are recorded. Reset
 *  credits and other quota fields of the old account are dropped; `refreshedAt`
 *  does not advance. */
export function applyAccountUsageWindows(provider: string, windows: unknown): boolean {
  const win = ensureHost();
  if (!win) return false;
  const id = String(provider || '');
  if (id) {
    store.orderedReadings.delete(id);
    store.providerPublished.delete(providerKey(id));
    for (const listener of [...store.accountSwitchListeners]) listener(id);
  }
  const rows = Array.isArray(store.snapshot.dashboard.rows) ? (store.snapshot.dashboard.rows as UsageRecord[]) : [];
  const index = rows.findIndex((row) => String(row?.id || '') === id);
  if (!id || index < 0) return false;
  const accountWindows = scalarRecordList(windows, MAX_WINDOWS, MAX_WINDOW_KEYS);
  const dashboard: UsageRecord = {
    ...store.snapshot.dashboard,
    rows: rows.map((row, position) =>
      position === index
        ? {
            id: row.id,
            label: row.label,
            group: row.group,
            authenticated: row.authenticated,
            windows: accountWindows,
            status: 'checking',
            updatedAt: null,
          }
        : row
    ),
  };
  writeCache(win, dashboard);
  publish({ ...store.snapshot, dashboard });
  store.providerPublished.set(providerKey(id), {
    seq: ++store.publishSeq,
    committedAt: Date.now(),
    unresolvedPreFailure: false,
    protectedWindowKeys: new Set(),
  });
  return true;
}

function isFresh(providerScope: ReadonlySet<string> | null = null): boolean {
  const now = Date.now();
  if (
    rowCount(store.snapshot.dashboard) === 0 ||
    (store.snapshot.dashboard.rows as UsageRecord[]).some((row) => row.status === 'checking')
  ) {
    return false;
  }
  if (hasOrdinaryTransportHold(store.snapshot.dashboard, store.retryStates, providerScope, now)) return true;
  if (
    hasDueElapsedReset(
      store.snapshot.dashboard,
      store.elapsedResetState,
      store.retryStates,
      store.cadenceHolders,
      now,
      providerScope
    )
  ) {
    return false;
  }
  if (hasElapsedResetHold(store.snapshot.dashboard, store.elapsedResetState, store.cadenceHolders, now)) return true;
  if (store.snapshot.refreshedAt <= 0) return false;
  return now - store.snapshot.refreshedAt < USAGE_DASHBOARD_TTL_MS;
}

function failRefresh(
  win: Window,
  timedOut: boolean,
  allowGlobalRetry = true,
  providers?: readonly string[],
  forAuth = false
): void {
  if (timedOut) {
    // The underlying host call may still be unresolved. Retiring its generation
    // is what makes the bounded retry safe to start alongside it: a late
    // fulfillment can no longer publish, persist, or clear newer state.
    store.epoch += 1;
  }
  const retryable =
    allowGlobalRetry &&
    scheduleScopeRetries(win, USAGE_DASHBOARD_RETRY_DELAY_MS, startUsageRefresh, providers, Date.now(), forAuth);
  // Preserve known quotas, but settle account-switch placeholders as unknown.
  finishUsageChecks(win);
  publishStatus((retryable || hasPendingRetry()) && store.snapshot.refreshedAt === 0 ? 'loading' : settledStatus());
}

function noteCommittedPublications(
  dashboard: UsageRecord,
  committedAt: number,
  readStartedAt: number | undefined,
  providerScope: ReadonlySet<string> | null,
  preservedProviders: ReadonlySet<string> | undefined
): void {
  let commitSeq = 0;
  for (const row of dashboardRows(dashboard)) {
    const key = providerKey(usageResetRowProvider(row, ''));
    if (!key) continue;
    if (!providerInScope(key, providerScope)) continue;
    if (preservedProviders?.has(key)) continue;
    const rowUpdatedAt = readingTime(row);
    const unresolvedPreFailure =
      readStartedAt !== undefined &&
      rowUpdatedAt !== null &&
      isStalePreFailureForProvider(store.elapsedResetState, key, readStartedAt) &&
      isStalePreFailureForProvider(store.elapsedResetState, key, rowUpdatedAt);
    if (commitSeq === 0) commitSeq = ++store.publishSeq;
    store.providerPublished.set(key, {
      seq: commitSeq,
      committedAt,
      unresolvedPreFailure,
      protectedWindowKeys: new Set(rowWindowEntries(row).map((entry) => entry.key)),
    });
  }
}

function acceptRefresh(
  win: Window,
  value: unknown,
  readStartedAt?: number,
  providerScope: ReadonlySet<string> | null = null,
  allowGlobalRetry = true,
  providers?: readonly string[],
  startedAtSeq?: number,
  forAuth = false
): boolean {
  const sanitized = sanitizeUsageDashboard(value);
  const stale = rowCount(store.snapshot.dashboard) > 0;
  if (!sanitized || (rowCount(sanitized) === 0 && stale)) {
    // Malformed, or empty while valid rows are known: keep the stale snapshot
    // and the stored cache untouched, and treat it as a failed refresh.
    failRefresh(win, false, allowGlobalRetry, providers, forAuth);
    return false;
  }
  const { dashboard, preservedProviders } = keepNewerReadingsInDashboard(
    store.snapshot.dashboard,
    sanitized,
    {
      source: readStartedAt === undefined ? 'section' : 'refresh',
      incomingStartedAtSeq: startedAtSeq,
      providerScope,
      forAuth,
    },
    store.orderedReadings,
    store.providerPublished
  );
  reconcilePendingRetries(win, dashboard, readStartedAt, providerScope, startUsageRefresh, preservedProviders, forAuth);
  writeCache(win, dashboard);
  const now = Date.now();
  publish({
    dashboard,
    refreshedAt: now,
    loading: false,
    // A well-formed but empty dashboard is a FINAL answer, not a load state.
    status: rowCount(dashboard) > 0 ? 'ready' : 'unavailable',
  });
  noteReadings(dashboard);
  reconcileElapsedResetsAfterAccept(
    store.elapsedResetState,
    dashboard,
    dashboardResetWindows(dashboard),
    readStartedAt,
    now,
    providerScope,
    readStartedAt === undefined ? preservedProviders : undefined
  );
  publishResetVerificationState(now);
  if (store.activeResetRefreshId === 0) syncResetRefresh(win, startUsageRefresh);
  return true;
}

/** Takes the pushed `usage/dashboard` aggregate as a live result. Returns the unfollow. */
function followUsageSection(win: Window, api: UsageApi | undefined): () => void {
  const sections = sectionStoreFor(api);
  if (!sections) return () => undefined;
  let released = false;
  let lastEntry: DesktopSectionEntry | undefined;
  let lastEntryKey: string | null = null;
  // A pushed entry is a live result of the core, not an answer to a request of one epoch: retiring requests (a credential
  // change, a mutation) must not silence the section for the rest of this holder's life.
  const take = (): void => {
    if (released || store.host !== win) return;
    const entry = sections.get('usage', 'dashboard');
    if (!entry) {
      lastEntry = undefined;
      lastEntryKey = null;
      return;
    }
    if (entry === lastEntry) return;
    const entryKey = serializeSectionValue(entry.value);
    if (
      lastEntry !== undefined &&
      entry.revision === lastEntry.revision &&
      entryKey !== null &&
      entryKey === lastEntryKey
    ) {
      lastEntry = entry;
      return;
    }
    lastEntry = entry;
    lastEntryKey = entryKey;
    acceptRefresh(win, entry.value);
  };
  const unsubscribe = sections.subscribe('usage', take);
  void sections.ready().then(take);
  return () => {
    released = true;
    unsubscribe();
  };
}

async function runRefresh(
  win: Window,
  api: UsageApi,
  id: number,
  generation: number,
  providers: readonly string[] | undefined,
  readStartedAt: number,
  startedAtSeq: number,
  providerScope: ReadonlySet<string> | null,
  outcome: RefreshOutcome,
  allowGlobalRetry: boolean,
  forAuth: boolean
): Promise<void> {
  let result: unknown;
  try {
    result = await withUsageTimeout(
      readGlobalCapabilities(api, [
        {
          capability: 'getUsageDashboard',
          args: [
            {
              refresh: true,
              refreshSetup: false,
              ...(providers?.length ? { refreshProviders: [...providers] } : {}),
            },
          ],
        },
      ]),
      USAGE_DASHBOARD_REQUEST_TIMEOUT_MS,
      win
    );
  } catch (cause) {
    // A retired generation has no owner: no publish, no cache write, no retry.
    if (!owns(win, id, generation)) return;
    outcome.failed = true;
    const now = Date.now();
    if (outcome.adoptedDue.length > 0) {
      markTransportFailedWindows(
        store.snapshot.dashboard,
        store.elapsedResetState,
        outcome.adoptedDue,
        readStartedAt,
        providerScope,
        now
      );
    } else {
      for (const key of outcome.chargedTransportKeys) {
        const entry = store.elapsedResetState.get(key);
        if (entry?.status === 'transport-failed') {
          entry.failedAt = Math.max(entry.failedAt ?? 0, now);
        }
      }
    }
    failRefresh(
      win,
      (cause as { code?: string } | null)?.code === USAGE_TIMEOUT_CODE,
      allowGlobalRetry && !outcome.suppressOrdinaryRetry,
      providers,
      forAuth
    );
    return;
  }
  if (!owns(win, id, generation)) return;
  if (
    !acceptRefresh(
      win,
      (result as unknown[])[0],
      readStartedAt,
      providerScope,
      allowGlobalRetry && !outcome.suppressOrdinaryRetry,
      providers,
      startedAtSeq,
      forAuth
    )
  ) {
    outcome.failed = true;
    if (outcome.adoptedDue.length > 0) {
      markTransportFailedWindows(
        store.snapshot.dashboard,
        store.elapsedResetState,
        outcome.adoptedDue,
        readStartedAt,
        providerScope,
        Date.now()
      );
    }
  }
}

/** Credentials changed: refreshes without adopting a request the previous
 *  account started. `providers` scopes the live sweep to the changed provider. */
export function refreshUsageDashboardAfterAuth(
  api: UsageApi | undefined,
  providers?: readonly string[]
): Promise<void> {
  const win = ensureHost();
  const scope = normalizeProviderScope(providers);
  if (scope) {
    preserveUncoveredInFlight(scope, Date.now());
    retireInFlight(win);
    for (const key of scope) store.retryStates.delete(key);
    clearResetTrackingForProviders(scope);
    for (const provider of providers ?? []) {
      store.orderedReadings.delete(provider);
      store.providerPublished.delete(providerKey(provider));
    }
  } else {
    retire();
    clearResetTracking();
    store.orderedReadings.clear();
    store.providerPublished.clear();
  }
  const request = startUsageRefresh(api, { force: true, providers, forAuth: true });
  if (win && scope) syncRetryTimer(win, startUsageRefresh);
  return request.finally(() => {
    if (win && store.host === win && store.cadenceHolders > 0) {
      if (store.activeResetRefreshId === 0 && store.resetTimer === null) syncResetRefresh(win, startUsageRefresh);
      if (store.pending === null) syncRetryTimer(win, startUsageRefresh);
    }
  });
}

function startUsageRefresh(
  api: UsageApi | undefined,
  { force = false, retry = false, providers, fromReset = false, forAuth = false }: StartUsageRefreshOptions = {}
): Promise<void> {
  const win = ensureHost();
  const effectiveProviders =
    !force && !retry && !fromReset && win ? narrowUnheldProviders(providers, Date.now()) : providers;
  const providerScope = normalizeProviderScope(effectiveProviders);
  if (store.pending) {
    const waitFor = store.pendingWaiter ?? store.pending.then(() => false);
    const startHostGen = store.hostGeneration;
    const startRetireGen = store.fullRetireGeneration;
    if (scopeCovers(store.pendingProviders, providerScope)) {
      if (fromReset) return waitFor.then(() => undefined);
      return waitFor.then((retired) => {
        if (!retired || store.hostGeneration !== startHostGen || store.fullRetireGeneration !== startRetireGen) return;
        if (store.pending) return startUsageRefresh(api, { force, retry, providers, fromReset, forAuth });
      });
    }
    return waitFor.then(() => {
      if (store.hostGeneration !== startHostGen || store.fullRetireGeneration !== startRetireGen) return;
      return startUsageRefresh(api, { force, retry, providers, fromReset, forAuth });
    });
  }
  if (!win) return Promise.resolve();
  if (!canReadUsage(api)) {
    // This host cannot serve usage at all. Settle the first paint instead of
    // leaving the surface on an indefinite Loading.
    finishUsageChecks(win);
    publishStatus(settledStatus());
    return Promise.resolve();
  }
  if (!force && isFresh(providerScope)) return Promise.resolve();
  if (force && !retry && !fromReset) {
    clearExhaustedRetryScopes(effectiveProviders);
  }
  const id = ++store.requestSequence;
  const generation = store.epoch;
  const readStartedAt = Date.now();
  const startedAtSeq = store.publishSeq;
  let effectiveForAuth = forAuth;
  if (fromReset && providerScope === null) {
    const globalRetry = store.retryStates.get(ALL_RETRY_SCOPE);
    if (globalRetry?.forAuth) {
      effectiveForAuth = true;
      globalRetry.dueAt = null;
    }
  }
  const { adoptedDue, adoptedResetRefreshId, chargedTransportKeys } = adoptDueResetsForRefresh(
    win,
    readStartedAt,
    providerScope,
    fromReset,
    retry
  );
  const outcome: RefreshOutcome = {
    id,
    failed: false,
    suppressOrdinaryRetry: adoptedDue.length > 0 && !effectiveForAuth,
    chargedTransportKeys,
    adoptedDue,
  };
  let settleWaiter!: (retired: boolean) => void;
  const waiter = new Promise<boolean>((resolve) => {
    settleWaiter = resolve;
  });
  store.pendingId = id;
  store.pendingStartedAt = readStartedAt;
  store.pendingProviders = providerScope;
  store.pendingRawProviders = effectiveProviders?.length ? [...effectiveProviders] : undefined;
  store.pendingIsRetry = retry;
  store.pendingForAuth = effectiveForAuth;
  store.pendingOutcome = outcome;
  store.pendingWaiter = waiter;
  store.releasePendingWaiter = settleWaiter;
  const request = runRefresh(
    win,
    api,
    id,
    generation,
    effectiveProviders,
    readStartedAt,
    startedAtSeq,
    providerScope,
    outcome,
    !fromReset && !retry,
    effectiveForAuth
  ).finally(() => {
    // Ownership is per REQUEST id: an old finally can never release the pending
    // slot of a newer request, nor one a retirement already cleared.
    if (adoptedResetRefreshId !== 0 && store.activeResetRefreshId === adoptedResetRefreshId) {
      store.activeResetRefreshId = 0;
      store.inFlightResetKeys.clear();
    }
    if (store.pendingId !== id) {
      settleWaiter(true);
      return;
    }
    resetPendingFields();
    if (store.pendingWaiter === waiter) {
      store.pendingWaiter = null;
      store.releasePendingWaiter = null;
    }
    settleWaiter(false);
    if (adoptedResetRefreshId !== 0 && store.host === win) {
      const afterNow = Date.now();
      pruneResetTracking(store.elapsedResetState, dashboardResetWindows(store.snapshot.dashboard), afterNow);
      publishResetVerificationState(afterNow);
      syncResetRefresh(win, startUsageRefresh);
    }
    if (store.host === win && store.cadenceHolders > 0) {
      queueMicrotask(() => {
        if (store.host === win && store.cadenceHolders > 0) syncRetryTimer(win, startUsageRefresh);
      });
    }
    // A pending bounded retry keeps the first paint in loading; nothing else
    // may leave the surface waiting forever.
    if (store.snapshot.status === 'loading' && !hasPendingRetry() && store.pending === null) {
      publishStatus(settledStatus());
    }
  });
  store.pending = request;
  publishStatus(store.snapshot.refreshedAt > 0 ? 'ready' : 'loading');
  return waiter.then(() => undefined);
}

/** One in-flight request for the whole renderer. `force` skips the TTL check
 *  (credential changes and retries); everything else is stale-while-revalidate. */
export function refreshUsageDashboard(
  api: UsageApi | undefined,
  options: {
    force?: boolean;
    retry?: boolean;
    providers?: readonly string[];
  } = {}
): Promise<void> {
  return startUsageRefresh(api, options);
}

function scheduleRetirement(): void {
  if (store.retirementQueued) return;
  store.retirementQueued = true;
  queueMicrotask(() => {
    store.retirementQueued = false;
    // A synchronous re-hold (StrictMode's effect replay, a popup toggle) keeps
    // the in-flight request adoptable instead of restarting it. A real teardown
    // drops the cadence, the bounded retry and pending ownership.
    if (store.cadenceHolders > 0) return;
    stopCadence();
    store.cadenceApi = undefined;
    retire();
    if (store.snapshot.status === 'loading') publishStatus(settledStatus());
  });
}

function bindAccountChanges(win: Window, api: UsageApi): void {
  if (store.accountChangesApi === api) return;
  store.releaseAccountChanges?.();
  store.accountChangesApi = api;
  let released = false;
  const receive = (state: SessionSnapshot) => {
    if (released || store.host !== win || store.cadenceHolders === 0) return;
    const change = state?.providerAccountChange;
    if (!change?.provider || !change.accountId || !Number.isFinite(change.at)) return;
    const previous = store.latestAccountChanges.get(change.provider);
    if (
      previous &&
      (change.at < previous.at || (change.at === previous.at && change.accountId === previous.accountId))
    ) {
      return;
    }
    store.latestAccountChanges.set(change.provider, { accountId: change.accountId, at: change.at });
    // Read the CURRENT selection, not meters embedded in a possibly replayed
    // session frame. Retire old requests before the confirming account read.
    applyAccountUsageWindows(change.provider, undefined);
    void refreshUsageDashboardAfterAuth(api, [change.provider]);
  };
  const releaseState = api.subscribeState?.(receive);
  const releaseSessions = api.subscribeSessionState?.(({ snapshot: state }) => receive(state));
  store.releaseAccountChanges = () => {
    released = true;
    releaseState?.();
    releaseSessions?.();
  };
}

/** Keeps the single refresh cadence alive while at least one holder (the always
 *  mounted rail, plus the popup when open) needs it. */
export function holdUsageDashboardCadence(api: UsageApi | undefined): () => void {
  const win = ensureHost();
  const generation = store.hostGeneration;
  const previousApi = store.cadenceApi;
  store.cadenceHolders += 1;
  // A same-window API swap (host bridge replaced) becomes the cadence API, so
  // neither the cadence nor the retry can keep a retired bridge alive.
  if (canReadUsage(api)) store.cadenceApi = api;
  if (win && store.cadenceApi) bindAccountChanges(win, store.cadenceApi);
  if (win && store.releaseCadence === null && canReadUsage(store.cadenceApi)) {
    // The aggregate is pushed (section `usage`, key `dashboard`; desktop-services.md §15 P7): there is no
    // refresh cadence. A read happens only for a credential change (refreshUsageDashboardAfterAuth).
    store.releaseCadence = followUsageSection(win, store.cadenceApi);
    const onVisibility = () => {
      if (store.host !== win || store.cadenceHolders === 0) return;
      if (store.activeResetRefreshId === 0) syncResetRefresh(win, startUsageRefresh);
      syncRetryTimer(win, startUsageRefresh);
    };
    win.document?.addEventListener?.('visibilitychange', onVisibility);
    store.releaseVisibilitySync = () => {
      win.document?.removeEventListener?.('visibilitychange', onVisibility);
    };
    store.releaseReconnectRetry = subscribeRemoteConnectionState(() => {
      if (store.host !== win || store.cadenceHolders === 0) return;
      if (currentRemoteConnectionState() !== 'connected' || win.document?.visibilityState === 'hidden') return;
      if (hasPendingRetry()) {
        const now = Date.now();
        let hasGlobal = false;
        for (const [key, entry] of store.retryStates) {
          if (entry.dueAt !== null) {
            entry.dueAt = now;
            if (key === ALL_RETRY_SCOPE) hasGlobal = true;
          }
        }
        syncRetryTimer(win, startUsageRefresh);
        if (hasGlobal) return;
      }
      if (
        store.activeResetRefreshId === 0 &&
        promoteTransportRetriesNow(store.snapshot.dashboard, store.elapsedResetState, Date.now())
      ) {
        syncResetRefresh(win, startUsageRefresh);
      }
    });
  }
  if (
    win &&
    canReadUsage(store.cadenceApi) &&
    store.activeResetRefreshId === 0 &&
    (store.resetTimer === null || store.cadenceApi !== previousApi)
  ) {
    syncResetRefresh(win, startUsageRefresh);
  }
  if (
    win &&
    canReadUsage(store.cadenceApi) &&
    (store.retryTimer === null || store.cadenceApi !== previousApi) &&
    hasPendingRetry()
  ) {
    syncRetryTimer(win, startUsageRefresh);
  }
  let released = false;
  return () => {
    if (released) return;
    released = true;
    if (generation !== store.hostGeneration) return;
    store.cadenceHolders = Math.max(0, store.cadenceHolders - 1);
    if (store.cadenceHolders === 0) scheduleRetirement();
  };
}
