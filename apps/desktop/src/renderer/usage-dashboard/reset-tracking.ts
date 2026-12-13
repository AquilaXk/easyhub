import {
  dashboardCheckedAt,
  dashboardResetWindows,
  dashboardRows,
  providerInScope,
  providerKey,
  usageResetRowProvider,
} from './sanitize';
import {
  ALL_RETRY_SCOPE,
  type DashboardResetWindow,
  type DueResetWindow,
  type ElapsedResetState,
  MAX_RESET_TRANSPORT_RETRIES,
  type RetryScopeState,
  USAGE_DASHBOARD_RETRY_DELAY_MS,
  USAGE_RESET_FOLLOWUP_DELAYS_MS,
  USAGE_RESET_SETTLE_DELAY_MS,
  type UsageRecord,
} from './types';

export function pruneResetTracking(
  elapsedResetState: Map<string, ElapsedResetState>,
  windows: readonly DashboardResetWindow[],
  now: number
): void {
  const activeElapsed = new Set(windows.filter((window) => window.resetAt <= now).map((window) => window.key));
  for (const key of [...elapsedResetState.keys()]) {
    if (!activeElapsed.has(key)) elapsedResetState.delete(key);
  }
}

function resolveWindowReadAt(
  window: DashboardResetWindow,
  readStartedAt: number | undefined,
  checkedAt: number | null,
  now: number
): number {
  if (readStartedAt !== undefined) return Math.min(readStartedAt, now);
  if (window.updatedAt !== null && window.updatedAt > 0) {
    return Math.min(window.updatedAt, checkedAt ?? now, now);
  }
  if (checkedAt !== null) return Math.min(checkedAt, now);
  return now;
}

function advanceElapsedResetAttempt(entry: ElapsedResetState, now: number): void {
  const nextAttempts = entry.attempts + 1;
  entry.attempts = nextAttempts;
  if (nextAttempts > USAGE_RESET_FOLLOWUP_DELAYS_MS.length) {
    entry.nextDueAt = null;
    entry.status = 'exhausted';
  } else {
    entry.nextDueAt = now + USAGE_RESET_FOLLOWUP_DELAYS_MS[nextAttempts - 1];
    entry.status = 'verifying';
  }
}

export function reconcileElapsedResetsAfterAccept(
  elapsedResetState: Map<string, ElapsedResetState>,
  dashboard: UsageRecord,
  windows: readonly DashboardResetWindow[],
  readStartedAt: number | undefined,
  now: number,
  providerScope: ReadonlySet<string> | null = null,
  preservedProviders?: ReadonlySet<string>
): void {
  pruneResetTracking(elapsedResetState, windows, now);
  const checkedAt = dashboardCheckedAt(dashboard);
  for (const window of windows) {
    if (window.resetAt > now) continue;
    if (!providerInScope(window.provider, providerScope)) continue;
    if (preservedProviders?.has(providerKey(window.provider))) continue;
    const windowReadAt = resolveWindowReadAt(window, readStartedAt, checkedAt, now);
    const entry = elapsedResetState.get(window.key);
    if (!entry) {
      const settleAt = window.resetAt + USAGE_RESET_SETTLE_DELAY_MS;
      if (windowReadAt >= settleAt) {
        elapsedResetState.set(window.key, {
          provider: window.provider,
          attempts: 1,
          retryAttempts: 0,
          nextDueAt: now + USAGE_RESET_FOLLOWUP_DELAYS_MS[0],
          failedAt: null,
          status: 'verifying',
        });
      } else {
        elapsedResetState.set(window.key, {
          provider: window.provider,
          attempts: 0,
          retryAttempts: 0,
          nextDueAt: settleAt,
          failedAt: null,
          status: 'waiting',
        });
      }
      continue;
    }

    if (entry.status === 'exhausted') continue;

    if (entry.status === 'transport-failed') {
      const minReadAt = entry.failedAt ?? window.resetAt + USAGE_RESET_SETTLE_DELAY_MS;
      if (windowReadAt < minReadAt) continue;
      entry.failedAt = null;
      entry.retryAttempts = 0;
      advanceElapsedResetAttempt(entry, now);
      continue;
    }

    if (entry.nextDueAt !== null && windowReadAt >= entry.nextDueAt) {
      advanceElapsedResetAttempt(entry, now);
    }
  }
}

export function isSchedulableTransportRetry(entry: ElapsedResetState): boolean {
  return (
    entry.status === 'transport-failed' && entry.retryAttempts < MAX_RESET_TRANSPORT_RETRIES && entry.nextDueAt !== null
  );
}

function resetDueAt(elapsedResetState: ReadonlyMap<string, ElapsedResetState>, window: DashboardResetWindow): number {
  const entry = elapsedResetState.get(window.key);
  return entry?.nextDueAt ?? window.resetAt + USAGE_RESET_SETTLE_DELAY_MS;
}

function isDueForResetRefresh(
  elapsedResetState: ReadonlyMap<string, ElapsedResetState>,
  window: DashboardResetWindow,
  now: number,
  hidden: boolean
): boolean {
  if (window.resetAt > now) return false;
  const entry = elapsedResetState.get(window.key);
  if (!entry) return now >= window.resetAt + USAGE_RESET_SETTLE_DELAY_MS;
  if (entry.status === 'exhausted') return false;
  if (entry.status === 'transport-failed') {
    return !hidden && isSchedulableTransportRetry(entry) && entry.nextDueAt !== null && now >= entry.nextDueAt;
  }
  return entry.nextDueAt !== null && now >= entry.nextDueAt;
}

export function dueResetWindowsFor(
  dashboard: UsageRecord,
  elapsedResetState: ReadonlyMap<string, ElapsedResetState>,
  now: number,
  hidden: boolean
): DueResetWindow[] {
  const out: DueResetWindow[] = [];
  for (const window of dashboardResetWindows(dashboard)) {
    if (!isDueForResetRefresh(elapsedResetState, window, now, hidden)) continue;
    out.push({
      window,
      dueAt: resetDueAt(elapsedResetState, window),
      attempts: elapsedResetState.get(window.key)?.attempts ?? 0,
    });
  }
  return out;
}

export function chargeDispatchedTransportRetries(
  elapsedResetState: Map<string, ElapsedResetState>,
  due: readonly DueResetWindow[],
  requestStartedAt: number,
  requestProviders: ReadonlySet<string> | null
): string[] {
  const charged: string[] = [];
  for (const { window, dueAt } of due) {
    if (dueAt > requestStartedAt || !providerInScope(window.provider, requestProviders)) continue;
    const entry = elapsedResetState.get(window.key);
    if (!entry || !isSchedulableTransportRetry(entry)) continue;
    entry.retryAttempts += 1;
    entry.nextDueAt = null;
    charged.push(window.key);
  }
  return charged;
}

export function markTransportFailedWindows(
  dashboard: UsageRecord,
  elapsedResetState: Map<string, ElapsedResetState>,
  due: readonly DueResetWindow[],
  requestStartedAt: number,
  requestProviders: ReadonlySet<string> | null,
  afterNow: number
): void {
  const currentByKey = new Map(dashboardResetWindows(dashboard).map((window) => [window.key, window]));
  for (const { window, dueAt, attempts } of due) {
    if (dueAt > requestStartedAt || !providerInScope(window.provider, requestProviders)) continue;
    const current = currentByKey.get(window.key);
    if (!current || current.resetAt > afterNow) {
      elapsedResetState.delete(window.key);
      continue;
    }
    const existing = elapsedResetState.get(window.key);
    if (
      existing !== undefined &&
      (existing.status === 'exhausted' ||
        existing.attempts > attempts ||
        (existing.nextDueAt !== null && existing.nextDueAt > dueAt))
    ) {
      continue;
    }
    const nextRetryAttempts = existing?.status === 'transport-failed' ? existing.retryAttempts : 0;
    const failedAt = Math.max(dueAt, afterNow);
    elapsedResetState.set(window.key, {
      provider: window.provider,
      attempts: existing?.attempts ?? attempts,
      retryAttempts: nextRetryAttempts,
      nextDueAt: nextRetryAttempts < MAX_RESET_TRANSPORT_RETRIES ? failedAt + USAGE_DASHBOARD_RETRY_DELAY_MS : null,
      failedAt,
      status: 'transport-failed',
    });
  }
}

export function promoteTransportRetriesNow(
  dashboard: UsageRecord,
  elapsedResetState: Map<string, ElapsedResetState>,
  now: number
): boolean {
  let promoted = false;
  for (const window of dashboardResetWindows(dashboard)) {
    if (window.resetAt > now) continue;
    const entry = elapsedResetState.get(window.key);
    if (entry && isSchedulableTransportRetry(entry)) {
      entry.nextDueAt = now;
      promoted = true;
    }
  }
  return promoted;
}

export function isScopeEntryHeld(entry: RetryScopeState | undefined, now: number): boolean {
  return entry !== undefined && (entry.dueAt === null || entry.dueAt > now);
}

export function isProviderRetryHeld(
  retryStates: ReadonlyMap<string, RetryScopeState>,
  provider: string,
  now: number
): boolean {
  if (isScopeEntryHeld(retryStates.get(ALL_RETRY_SCOPE), now)) return true;
  const key = providerKey(provider);
  return key.length > 0 && isScopeEntryHeld(retryStates.get(key), now);
}

export function hasDueElapsedReset(
  dashboard: UsageRecord,
  elapsedResetState: ReadonlyMap<string, ElapsedResetState>,
  retryStates: ReadonlyMap<string, RetryScopeState>,
  cadenceHolders: number,
  now: number,
  providerScope: ReadonlySet<string> | null = null
): boolean {
  for (const window of dashboardResetWindows(dashboard)) {
    if (window.resetAt > now) continue;
    if (!providerInScope(window.provider, providerScope)) continue;
    if (isProviderRetryHeld(retryStates, window.provider, now)) continue;
    const entry = elapsedResetState.get(window.key);
    if (!entry) {
      if (cadenceHolders === 0 || window.resetAt + USAGE_RESET_SETTLE_DELAY_MS <= now) return true;
      continue;
    }
    if (entry.status === 'exhausted') continue;
    if (entry.status === 'transport-failed') {
      if (isSchedulableTransportRetry(entry) && entry.nextDueAt !== null && entry.nextDueAt <= now) return true;
      continue;
    }
    if (entry.nextDueAt !== null && entry.nextDueAt <= now) return true;
  }
  return false;
}

export function hasElapsedResetHold(
  dashboard: UsageRecord,
  elapsedResetState: ReadonlyMap<string, ElapsedResetState>,
  cadenceHolders: number,
  now: number
): boolean {
  for (const window of dashboardResetWindows(dashboard)) {
    if (window.resetAt > now) continue;
    const entry = elapsedResetState.get(window.key);
    if (!entry) {
      if (cadenceHolders > 0 && window.resetAt + USAGE_RESET_SETTLE_DELAY_MS > now) return true;
      continue;
    }
    if (entry.status === 'exhausted') continue;
    if (entry.status === 'transport-failed') {
      if (!isSchedulableTransportRetry(entry) || (entry.nextDueAt !== null && entry.nextDueAt > now)) return true;
      continue;
    }
    if (entry.nextDueAt !== null && entry.nextDueAt > now) return true;
  }
  return false;
}

export function unheldDashboardProviders(
  dashboard: UsageRecord,
  retryStates: ReadonlyMap<string, RetryScopeState>,
  now: number
): string[] | null {
  const rows = dashboardRows(dashboard);
  if (rows.length === 0) return null;
  let anyHeld = false;
  const unheld: string[] = [];
  const seen = new Set<string>();
  for (const row of rows) {
    if (row.authenticated === false) continue;
    const raw = typeof row.id === 'string' && row.id ? row.id : usageResetRowProvider(row, '');
    const key = providerKey(raw);
    if (!key || seen.has(key)) continue;
    seen.add(key);
    if (isScopeEntryHeld(retryStates.get(key), now)) {
      anyHeld = true;
    } else {
      unheld.push(raw);
    }
  }
  return anyHeld ? unheld : null;
}

export function hasOrdinaryTransportHold(
  dashboard: UsageRecord,
  retryStates: ReadonlyMap<string, RetryScopeState>,
  providerScope: ReadonlySet<string> | null,
  now: number
): boolean {
  if (isScopeEntryHeld(retryStates.get(ALL_RETRY_SCOPE), now)) {
    return true;
  }
  if (providerScope !== null) {
    for (const key of providerScope) {
      if (!isScopeEntryHeld(retryStates.get(key), now)) return false;
    }
    return true;
  }
  const unheld = unheldDashboardProviders(dashboard, retryStates, now);
  return unheld !== null && unheld.length === 0;
}

export function isStalePreFailureForProvider(
  elapsedResetState: ReadonlyMap<string, ElapsedResetState>,
  providerNormalized: string,
  readAt: number | undefined
): boolean {
  if (readAt === undefined) return false;
  for (const entry of elapsedResetState.values()) {
    if (entry.status !== 'transport-failed' || entry.failedAt === null) continue;
    if (providerKey(entry.provider) === providerNormalized && readAt < entry.failedAt) return true;
  }
  return false;
}
