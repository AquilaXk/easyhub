import { isScopeEntryHeld, unheldDashboardProviders } from './reset-tracking';
import {
  canReadUsage,
  dashboardRows,
  providerInScope,
  providerKey,
  readingTime,
  usageResetRowProvider,
} from './sanitize';
import { clearRetryTimer, store, trackTimeout } from './state';
import { ALL_RETRY_SCOPE, type RetryScopeState, type StartUsageRefreshFn, type UsageRecord } from './types';

export function hasPendingRetry(): boolean {
  for (const entry of store.retryStates.values()) {
    if (entry.dueAt !== null) return true;
  }
  return false;
}

function providerUpdatedAt(provider: string): number | null {
  const target = providerKey(provider);
  for (const row of dashboardRows(store.snapshot.dashboard)) {
    if (providerKey(usageResetRowProvider(row, '')) === target) return readingTime(row);
  }
  return null;
}

function dispatchDueRetries(win: Window, startRefresh: StartUsageRefreshFn, now = Date.now()): boolean {
  if (store.host !== win || store.cadenceHolders === 0 || !canReadUsage(store.cadenceApi)) return false;
  if (win.document?.visibilityState === 'hidden') return false;
  if (store.pending !== null) return false;
  const dueEntries: [string, RetryScopeState][] = [];
  for (const pair of store.retryStates) {
    if (pair[1].dueAt !== null && pair[1].dueAt <= now) dueEntries.push(pair);
  }
  if (dueEntries.length === 0) return false;
  const hasGlobal = dueEntries.some(([key]) => key === ALL_RETRY_SCOPE);
  let batch = dueEntries;
  if (!hasGlobal) {
    const authEntries = dueEntries.filter(([, entry]) => entry.forAuth);
    if (authEntries.length > 0 && authEntries.length < dueEntries.length) {
      batch = authEntries;
    }
  }
  const providers = hasGlobal
    ? undefined
    : batch.map(([, entry]) => entry.provider).filter((provider): provider is string => provider !== null);
  const allRetries = hasGlobal
    ? batch.some(([key, entry]) => key === ALL_RETRY_SCOPE && entry.retryUsed)
    : batch.every(([, entry]) => entry.retryUsed);
  const forAuth = hasGlobal
    ? batch.some(([key, entry]) => key === ALL_RETRY_SCOPE && entry.forAuth)
    : batch.every(([, entry]) => entry.forAuth);
  for (const [, entry] of batch) {
    entry.dueAt = null;
  }
  void startRefresh(store.cadenceApi, { force: true, retry: allRetries, providers, forAuth });
  return true;
}

export function syncRetryTimer(win: Window, startRefresh: StartUsageRefreshFn): void {
  clearRetryTimer(win);
  if (store.host !== win || store.cadenceHolders === 0) return;
  if (win.document?.visibilityState === 'hidden') return;
  const api = store.cadenceApi;
  if (!canReadUsage(api)) return;
  const now = Date.now();
  if (store.pending === null) dispatchDueRetries(win, startRefresh, now);
  let soonestDueAt: number | null = null;
  for (const entry of store.retryStates.values()) {
    if (entry.dueAt === null) continue;
    if (store.pending !== null && entry.dueAt <= now) continue;
    if (soonestDueAt === null || entry.dueAt < soonestDueAt) soonestDueAt = entry.dueAt;
  }
  if (soonestDueAt === null) return;
  const timerGeneration = store.retryTimerGeneration;
  store.retryTimer = trackTimeout(
    win,
    () => {
      if (store.retryTimerGeneration !== timerGeneration) return;
      store.retryTimer = null;
      if (store.host !== win || store.cadenceHolders === 0) return;
      dispatchDueRetries(win, startRefresh);
      syncRetryTimer(win, startRefresh);
    },
    Math.max(0, soonestDueAt - now)
  );
}

export function reconcilePendingRetries(
  win: Window,
  dashboard: UsageRecord,
  readStartedAt: number | undefined,
  providerScope: ReadonlySet<string> | null,
  startRefresh: StartUsageRefreshFn,
  preservedProviders?: ReadonlySet<string>,
  forAuth = false
): void {
  const rowByProvider = new Map<string, UsageRecord>();
  for (const row of dashboardRows(dashboard)) {
    const key = providerKey(usageResetRowProvider(row, ''));
    if (key) rowByProvider.set(key, row);
  }
  for (const [key, entry] of [...store.retryStates]) {
    if (key === ALL_RETRY_SCOPE) {
      if (providerScope !== null) continue;
      if (readStartedAt !== undefined && readStartedAt < entry.failedAt) continue;
      if (entry.forAuth && !forAuth) continue;
      store.retryStates.delete(key);
      continue;
    }
    if (readStartedAt !== undefined) {
      if (
        readStartedAt >= entry.failedAt &&
        entry.provider !== null &&
        providerInScope(entry.provider, providerScope)
      ) {
        if (entry.forAuth && !forAuth) {
          if (preservedProviders?.has(key)) continue;
          const row = rowByProvider.get(key);
          if (!row || (row.authenticated !== false && readingTime(row) === null)) continue;
        }
        store.retryStates.delete(key);
      }
      continue;
    }
    if (preservedProviders?.has(key)) continue;
    const row = rowByProvider.get(key);
    const updatedAt = row ? readingTime(row) : undefined;
    if (
      updatedAt !== undefined &&
      updatedAt !== null &&
      updatedAt >= entry.failedAt &&
      (entry.baselineUpdatedAt === null || updatedAt > entry.baselineUpdatedAt)
    ) {
      store.retryStates.delete(key);
    }
  }
  syncRetryTimer(win, startRefresh);
}

export function scheduleScopeRetries(
  win: Window,
  delayMs: number,
  startRefresh: StartUsageRefreshFn,
  providers?: readonly string[],
  failedAt = Date.now(),
  forAuth = false
): boolean {
  const api = store.cadenceHolders > 0 ? store.cadenceApi : undefined;
  if (win.document?.visibilityState === 'hidden' || typeof api?.invokeCapability !== 'function') {
    return false;
  }
  const scopes: { key: string; provider: string | null }[] = providers?.length
    ? providers.map((provider) => ({ key: providerKey(provider), provider })).filter((entry) => entry.key.length > 0)
    : [{ key: ALL_RETRY_SCOPE, provider: null }];
  let armed = false;
  const dueAt = failedAt + Math.max(0, delayMs);
  for (const { key, provider } of scopes) {
    const existing = store.retryStates.get(key);
    if (existing?.retryUsed) continue;
    store.retryStates.set(key, {
      provider,
      retryUsed: true,
      failedAt,
      dueAt,
      baselineUpdatedAt: provider !== null ? providerUpdatedAt(provider) : null,
      forAuth: existing?.forAuth || forAuth,
    });
    armed = true;
  }
  if (armed) syncRetryTimer(win, startRefresh);
  return armed;
}

export function narrowUnheldProviders(
  providers: readonly string[] | undefined,
  now: number
): readonly string[] | undefined {
  if (providers?.length) {
    const unheld = providers.filter((provider) => !isScopeEntryHeld(store.retryStates.get(providerKey(provider)), now));
    return unheld.length > 0 && unheld.length < providers.length ? unheld : providers;
  }
  const unheld = unheldDashboardProviders(store.snapshot.dashboard, store.retryStates, now);
  return unheld !== null && unheld.length > 0 ? unheld : providers;
}

export function clearExhaustedRetryScopes(providers: readonly string[] | undefined): void {
  if (providers?.length) {
    for (const provider of providers) {
      const key = providerKey(provider);
      const existing = key ? store.retryStates.get(key) : undefined;
      if (existing && existing.dueAt === null) store.retryStates.delete(key);
    }
    return;
  }
  for (const [key, existing] of [...store.retryStates]) {
    if (existing.dueAt === null) store.retryStates.delete(key);
  }
}

export function preserveUncoveredInFlight(scope: ReadonlySet<string>, now: number): void {
  if (store.pending === null) return;
  if (store.pendingRawProviders?.length) {
    for (const provider of store.pendingRawProviders) {
      const key = providerKey(provider);
      if (!key || scope.has(key)) continue;
      const existing = store.retryStates.get(key);
      store.retryStates.set(key, {
        provider,
        retryUsed: existing?.retryUsed ?? store.pendingIsRetry,
        failedAt: existing?.failedAt ?? (store.pendingStartedAt || now),
        dueAt: now,
        baselineUpdatedAt: existing?.baselineUpdatedAt ?? providerUpdatedAt(provider),
        forAuth: existing?.forAuth || store.pendingForAuth,
      });
    }
  } else if (store.pendingProviders === null && (store.pendingIsRetry || store.pendingForAuth)) {
    const existing = store.retryStates.get(ALL_RETRY_SCOPE);
    store.retryStates.set(ALL_RETRY_SCOPE, {
      provider: null,
      retryUsed: existing?.retryUsed ?? store.pendingIsRetry,
      failedAt: existing?.failedAt ?? (store.pendingStartedAt || now),
      dueAt: now,
      baselineUpdatedAt: null,
      forAuth: existing?.forAuth || store.pendingForAuth,
    });
  }
  if (store.pendingOutcome?.chargedTransportKeys.length) {
    for (const key of store.pendingOutcome.chargedTransportKeys) {
      const entry = store.elapsedResetState.get(key);
      if (entry?.status === 'transport-failed' && !providerInScope(entry.provider, scope)) {
        entry.retryAttempts = Math.max(0, entry.retryAttempts - 1);
        entry.nextDueAt = now;
      }
    }
  }
}
