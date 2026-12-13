import {
  chargeDispatchedTransportRetries,
  dueResetWindowsFor,
  isSchedulableTransportRetry,
  markTransportFailedWindows,
  pruneResetTracking,
} from './reset-tracking';
import { canReadUsage, dashboardResetWindows, providerInScope, scopeCovers } from './sanitize';
import { clearResetTimer, markInFlightResetWindows, publishResetVerificationState, store, trackTimeout } from './state';
import {
  type DueResetWindow,
  MAX_RESET_TIMER_DELAY_MS,
  type StartUsageRefreshFn,
  USAGE_RESET_SETTLE_DELAY_MS,
} from './types';

async function runResetRefresh(win: Window, timerGeneration: number, startRefresh: StartUsageRefreshFn): Promise<void> {
  if (
    store.host !== win ||
    store.resetTimerGeneration !== timerGeneration ||
    store.cadenceHolders === 0 ||
    !canReadUsage(store.cadenceApi)
  )
    return;
  const now = Date.now();
  const hidden = win.document?.visibilityState === 'hidden';
  let due = dueResetWindowsFor(store.snapshot.dashboard, store.elapsedResetState, now, hidden);
  if (due.length === 0) {
    syncResetRefresh(win, startRefresh);
    return;
  }

  const refreshId = ++store.resetRefreshSequence;
  store.activeResetRefreshId = refreshId;
  let wasRetired = false;
  try {
    for (let pass = 0; pass < 2; pass += 1) {
      markInFlightResetWindows(due, Date.now());

      let waitedForScoped = false;
      while (store.pending !== null && !scopeCovers(store.pendingProviders, null)) {
        waitedForScoped = true;
        const waitFor = store.pendingWaiter ?? store.pending.then(() => false);
        await waitFor;
        wasRetired = store.host !== win || store.activeResetRefreshId !== refreshId;
        if (wasRetired || store.cadenceHolders === 0 || !canReadUsage(store.cadenceApi)) return;
      }
      if (waitedForScoped) {
        const recheckNow = Date.now();
        due = dueResetWindowsFor(
          store.snapshot.dashboard,
          store.elapsedResetState,
          recheckNow,
          win.document?.visibilityState === 'hidden'
        );
        if (due.length === 0) break;
        markInFlightResetWindows(due, recheckNow);
      }

      const adoptedExisting = store.pending !== null;
      const request = startRefresh(store.cadenceApi, { force: true, fromReset: true });
      const outcome = store.pendingOutcome;
      const requestStartedAt = store.pendingStartedAt || Date.now();
      const requestProviders = store.pendingProviders;
      if (outcome) {
        const charged = chargeDispatchedTransportRetries(
          store.elapsedResetState,
          due,
          requestStartedAt,
          requestProviders
        );
        if (charged.length > 0) outcome.chargedTransportKeys.push(...charged);
        if (
          charged.length > 0 ||
          (adoptedExisting && requestProviders === null && due.some(({ dueAt }) => dueAt <= requestStartedAt))
        ) {
          outcome.suppressOrdinaryRetry = true;
        }
      }
      await request;

      wasRetired = store.host !== win || store.activeResetRefreshId !== refreshId;
      if (wasRetired) return;

      const afterNow = Date.now();
      if (outcome?.failed) {
        markTransportFailedWindows(
          store.snapshot.dashboard,
          store.elapsedResetState,
          due,
          requestStartedAt,
          requestProviders,
          afterNow
        );
      }

      const hasUncoveredDue =
        adoptedExisting &&
        due.some(
          ({ window, dueAt }) => dueAt > requestStartedAt || !providerInScope(window.provider, requestProviders)
        );
      if (!hasUncoveredDue || store.cadenceHolders === 0 || !canReadUsage(store.cadenceApi)) break;

      due = dueResetWindowsFor(
        store.snapshot.dashboard,
        store.elapsedResetState,
        afterNow,
        win.document?.visibilityState === 'hidden'
      );
      if (due.length === 0) break;
    }
  } finally {
    wasRetired = store.host !== win || store.activeResetRefreshId !== refreshId;
    if (store.activeResetRefreshId === refreshId) {
      store.activeResetRefreshId = 0;
      store.inFlightResetKeys.clear();
    }
  }
  if (wasRetired) return;

  const afterNow = Date.now();
  pruneResetTracking(store.elapsedResetState, dashboardResetWindows(store.snapshot.dashboard), afterNow);
  publishResetVerificationState(afterNow);
  syncResetRefresh(win, startRefresh);
}

export function syncResetRefresh(win: Window, startRefresh: StartUsageRefreshFn): void {
  clearResetTimer(win);
  if (
    store.host !== win ||
    store.cadenceHolders === 0 ||
    !canReadUsage(store.cadenceApi) ||
    store.activeResetRefreshId !== 0
  )
    return;
  const now = Date.now();
  const hidden = win.document?.visibilityState === 'hidden';
  const windows = dashboardResetWindows(store.snapshot.dashboard);
  pruneResetTracking(store.elapsedResetState, windows, now);
  publishResetVerificationState(now);

  let soonestDelay: number | null = null;
  const consider = (delay: number) => {
    if (soonestDelay === null || delay < soonestDelay) soonestDelay = delay;
  };

  for (const window of windows) {
    if (window.resetAt > now) {
      const targetDelay = window.resetAt - now + USAGE_RESET_SETTLE_DELAY_MS;
      consider(Math.min(targetDelay, MAX_RESET_TIMER_DELAY_MS));
      continue;
    }

    const entry = store.elapsedResetState.get(window.key);
    if (!entry) {
      consider(Math.min(Math.max(0, window.resetAt + USAGE_RESET_SETTLE_DELAY_MS - now), MAX_RESET_TIMER_DELAY_MS));
      continue;
    }
    if (entry.status === 'exhausted') continue;
    if (entry.status === 'transport-failed') {
      if (!hidden && isSchedulableTransportRetry(entry) && entry.nextDueAt !== null) {
        consider(Math.min(Math.max(0, entry.nextDueAt - now), MAX_RESET_TIMER_DELAY_MS));
      }
    } else if (entry.nextDueAt !== null) {
      consider(Math.min(Math.max(0, entry.nextDueAt - now), MAX_RESET_TIMER_DELAY_MS));
    }
  }

  if (soonestDelay === null) return;
  const timerGeneration = store.resetTimerGeneration;
  store.resetTimer = trackTimeout(
    win,
    () => {
      if (store.resetTimerGeneration !== timerGeneration) return;
      store.resetTimer = null;
      if (store.host !== win || store.cadenceHolders === 0) return;
      void runResetRefresh(win, timerGeneration, startRefresh);
    },
    soonestDelay
  );
}

export function adoptDueResetsForRefresh(
  win: Window,
  readStartedAt: number,
  providerScope: ReadonlySet<string> | null,
  fromReset: boolean,
  retry: boolean
): { adoptedDue: DueResetWindow[]; adoptedResetRefreshId: number; chargedTransportKeys: string[] } {
  const adoptedDue =
    !fromReset && !retry && providerScope === null && store.activeResetRefreshId === 0
      ? dueResetWindowsFor(store.snapshot.dashboard, store.elapsedResetState, readStartedAt, false)
      : [];
  if (adoptedDue.length === 0) {
    return { adoptedDue, adoptedResetRefreshId: 0, chargedTransportKeys: [] };
  }
  clearResetTimer(win);
  const chargedTransportKeys = chargeDispatchedTransportRetries(
    store.elapsedResetState,
    adoptedDue,
    readStartedAt,
    providerScope
  );
  const adoptedResetRefreshId = ++store.resetRefreshSequence;
  store.activeResetRefreshId = adoptedResetRefreshId;
  markInFlightResetWindows(adoptedDue, readStartedAt);
  return { adoptedDue, adoptedResetRefreshId, chargedTransportKeys };
}
