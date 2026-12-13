import { usageTimestamp } from '../usage-window-text';
import {
  accountOf,
  dashboardRows,
  providerInScope,
  providerKey,
  readingTime,
  usageResetRowProvider,
  usageResetWindowKeys,
} from './sanitize';
import type {
  KeepNewerOptions,
  ProviderPublication,
  RowReconcileResult,
  RowWindowAnalysis,
  RowWindowEntry,
  UsageRecord,
} from './types';

function isErrorOrEmptyRow(row: UsageRecord, current: UsageRecord): boolean {
  if (row.status === 'error' || row.status === 'unavailable' || row.status === 'checking') {
    return true;
  }
  const currentHasWindows = Array.isArray(current.windows) && current.windows.length > 0;
  const incomingHasWindows = Array.isArray(row.windows) && row.windows.length > 0;
  return currentHasWindows && !incomingHasWindows;
}

export function rowWindowEntries(row: UsageRecord): RowWindowEntry[] {
  const windows = Array.isArray(row.windows) ? (row.windows as UsageRecord[]) : [];
  const provider = usageResetRowProvider(row, 'row');
  const keys = usageResetWindowKeys(windows, provider, '');
  return windows.map((win, index) => ({
    key: keys[index],
    window: win,
    resetAt: usageTimestamp(win?.resetAt),
    usedPct: typeof win?.usedPct === 'number' && Number.isFinite(win.usedPct) ? win.usedPct : null,
  }));
}

function analyzeRowWindows(current: UsageRecord, incoming: UsageRecord, now: number): RowWindowAnalysis {
  const currentEntries = rowWindowEntries(current);
  const incomingEntries = rowWindowEntries(incoming);
  const regressedKeys = new Set<string>();
  const rolledKeys = new Set<string>();
  if (currentEntries.length === 0) {
    return {
      currentEntries,
      incomingEntries,
      regressedKeys,
      rolledKeys,
      regressed: false,
      advancesReset: false,
    };
  }
  const incomingByKey = new Map(incomingEntries.map((entry) => [entry.key, entry]));
  for (const curr of currentEntries) {
    const inc = incomingByKey.get(curr.key);
    if (!inc) {
      regressedKeys.add(curr.key);
      continue;
    }
    if (curr.resetAt !== null) {
      if (inc.resetAt !== null && inc.resetAt < curr.resetAt) {
        regressedKeys.add(curr.key);
      } else if (curr.resetAt > now && inc.resetAt === null) {
        regressedKeys.add(curr.key);
      } else if (curr.resetAt <= now && inc.resetAt !== null && inc.resetAt > now && inc.resetAt > curr.resetAt) {
        rolledKeys.add(curr.key);
      } else if (
        curr.resetAt <= now &&
        (inc.resetAt === null || inc.resetAt > now) &&
        curr.usedPct !== null &&
        inc.usedPct !== null &&
        inc.usedPct < curr.usedPct
      ) {
        rolledKeys.add(curr.key);
      }
    }
  }
  return {
    currentEntries,
    incomingEntries,
    regressedKeys,
    rolledKeys,
    regressed: regressedKeys.size > 0,
    advancesReset: regressedKeys.size === 0 && rolledKeys.size > 0,
  };
}

function mergeProtectedWindows(
  current: UsageRecord,
  incoming: UsageRecord,
  analysis: RowWindowAnalysis,
  keepKeys: ReadonlySet<string>,
  preserveCredits: boolean
): UsageRecord {
  const currentByKey = new Map(analysis.currentEntries.map((entry) => [entry.key, entry.window]));
  const seen = new Set<string>();
  const mergedWindows: UsageRecord[] = analysis.incomingEntries.map((entry) => {
    seen.add(entry.key);
    if (keepKeys.has(entry.key)) {
      return currentByKey.get(entry.key) ?? entry.window;
    }
    return entry.window;
  });
  for (const entry of analysis.currentEntries) {
    if (keepKeys.has(entry.key) && !seen.has(entry.key)) {
      mergedWindows.push(entry.window);
    }
  }
  const merged: UsageRecord = { ...incoming, windows: mergedWindows };
  if (preserveCredits && current.resetCredits !== undefined && incoming.resetCredits === undefined) {
    merged.resetCredits = current.resetCredits;
  }
  return merged;
}

/** Two readings are ordered only when they belong to one account: by the stamp both rows carry (so a restart compares
 *  the stored row correctly and another account's row is never ordered against the shown one), else, for a core that
 *  sends none, when the shown row is a reading this document accepted live since the last credential change. */
function sameAccountReadings(
  current: UsageRecord,
  incoming: UsageRecord,
  id: string,
  orderedReadings: ReadonlySet<string>
): boolean {
  const shown = accountOf(current);
  const sent = accountOf(incoming);
  return shown && sent ? shown === sent : orderedReadings.has(id);
}

function reconcileAuthRefreshRow(
  current: UsageRecord,
  row: UsageRecord,
  id: string,
  key: string,
  shownAccount: string | null,
  sentAccount: string | null,
  at: number | null,
  currentAt: number | null,
  published: ProviderPublication | undefined,
  incomingStartedAtSeq: number | undefined,
  orderedReadings: ReadonlySet<string>,
  providerPublished: Map<string, ProviderPublication>
): RowReconcileResult {
  if (published !== undefined && incomingStartedAtSeq !== undefined && incomingStartedAtSeq < published.seq) {
    return { row: current, kept: true, preserved: true };
  }
  const sameStamp = Boolean(shownAccount && sentAccount && shownAccount === sentAccount);
  if (sameStamp && at === null && currentAt !== null) {
    return { row: current, kept: true, preserved: true };
  }
  const newerForAuth = sameAccountReadings(current, row, id, orderedReadings) ? currentAt : null;
  if (at !== null && newerForAuth !== null && at < newerForAuth) {
    return { row: current, kept: true, preserved: true };
  }
  if (key) providerPublished.delete(key);
  if (sameStamp && row.status === 'partial' && current.resetCredits !== undefined && row.resetCredits === undefined) {
    return { row: { ...row, resetCredits: current.resetCredits }, kept: true, preserved: false };
  }
  return { row, kept: false, preserved: false };
}

function protectedWindowKeysForRow(
  row: UsageRecord,
  source: KeepNewerOptions['source'],
  published: ProviderPublication | undefined,
  analysis: RowWindowAnalysis,
  dropsResetCredits: boolean
): Set<string> {
  const keepKeys = new Set<string>();
  if (row.status === 'partial') {
    if (published !== undefined) {
      for (const wKey of published.protectedWindowKeys) {
        if (!analysis.rolledKeys.has(wKey)) keepKeys.add(wKey);
      }
      for (const wKey of analysis.regressedKeys) keepKeys.add(wKey);
    } else if (dropsResetCredits) {
      for (const entry of analysis.currentEntries) {
        if (!analysis.rolledKeys.has(entry.key)) keepKeys.add(entry.key);
      }
      for (const wKey of analysis.regressedKeys) keepKeys.add(wKey);
    }
    return keepKeys;
  }
  if (
    source === 'section' &&
    published !== undefined &&
    !published.unresolvedPreFailure &&
    (analysis.regressed || dropsResetCredits)
  ) {
    for (const wKey of published.protectedWindowKeys) {
      if (!analysis.rolledKeys.has(wKey)) keepKeys.add(wKey);
    }
    for (const wKey of analysis.regressedKeys) keepKeys.add(wKey);
  }
  return keepKeys;
}

function settlePublishedAfterAccept(
  key: string,
  source: KeepNewerOptions['source'],
  row: UsageRecord,
  published: ProviderPublication,
  analysis: RowWindowAnalysis,
  providerPublished: Map<string, ProviderPublication>
): void {
  if (
    (source === 'refresh' && row.status !== 'partial') ||
    published.unresolvedPreFailure ||
    (published.protectedWindowKeys.size === 0 && analysis.advancesReset)
  ) {
    if (key) providerPublished.delete(key);
    return;
  }
  for (const wKey of analysis.rolledKeys) published.protectedWindowKeys.delete(wKey);
  if (published.protectedWindowKeys.size === 0 && analysis.rolledKeys.size > 0 && key) {
    providerPublished.delete(key);
  }
}

function reconcileIncomingRow(
  row: UsageRecord,
  current: UsageRecord,
  id: string,
  key: string,
  now: number,
  options: KeepNewerOptions,
  orderedReadings: ReadonlySet<string>,
  providerPublished: Map<string, ProviderPublication>
): RowReconcileResult {
  const {
    source,
    incomingStartedAtSeq,
    providerScope = null,
    forAuth = false,
    preserveWhenUnmeasured = false,
  } = options;
  if (providerScope !== null && key.length > 0 && !providerInScope(key, providerScope)) {
    return { row: current, kept: true, preserved: true };
  }

  const shownAccount = accountOf(current);
  const sentAccount = accountOf(row);
  if (row.authenticated === false || (shownAccount && sentAccount && shownAccount !== sentAccount)) {
    if (key) providerPublished.delete(key);
    return { row, kept: false, preserved: false };
  }

  const at = readingTime(row);
  const currentAt = readingTime(current);
  const published = key ? providerPublished.get(key) : undefined;

  if (source === 'refresh' && forAuth) {
    return reconcileAuthRefreshRow(
      current,
      row,
      id,
      key,
      shownAccount,
      sentAccount,
      at,
      currentAt,
      published,
      incomingStartedAtSeq,
      orderedReadings,
      providerPublished
    );
  }

  if (current.status === 'checking') {
    if (published !== undefined && incomingStartedAtSeq !== undefined && incomingStartedAtSeq < published.seq) {
      return { row: current, kept: true, preserved: true };
    }
    if (key) providerPublished.delete(key);
    return { row, kept: false, preserved: false };
  }

  const newer = sameAccountReadings(current, row, id, orderedReadings) ? currentAt : null;
  if (at !== null && newer !== null && at < newer) {
    return { row: current, kept: true, preserved: true };
  }

  if (source === 'publish') {
    if (preserveWhenUnmeasured && at === null && currentAt !== null) {
      return { row: current, kept: true, preserved: true };
    }
    return { row, kept: false, preserved: false };
  }

  const incomplete = isErrorOrEmptyRow(row, current);
  if (at === null && currentAt !== null) {
    return { row: current, kept: true, preserved: true };
  }
  if (incomplete && (currentAt !== null || published !== undefined || current.resetCredits !== undefined)) {
    return { row: current, kept: true, preserved: true };
  }

  const analysis = analyzeRowWindows(current, row, now);
  const dropsResetCredits = current.resetCredits !== undefined && row.resetCredits === undefined;

  if (
    source === 'refresh' &&
    published !== undefined &&
    incomingStartedAtSeq !== undefined &&
    incomingStartedAtSeq < published.seq &&
    (!published.unresolvedPreFailure ||
      incomplete ||
      analysis.regressed ||
      (row.status === 'partial' && !analysis.advancesReset))
  ) {
    return { row: current, kept: true, preserved: true };
  }

  const keepKeys = protectedWindowKeysForRow(row, source, published, analysis, dropsResetCredits);
  if (keepKeys.size > 0) {
    const hasAddedWindows = analysis.incomingEntries.some((entry) => !keepKeys.has(entry.key));
    const allCurrentKept =
      !hasAddedWindows &&
      analysis.currentEntries.length > 0 &&
      analysis.currentEntries.every((entry) => keepKeys.has(entry.key));
    if (allCurrentKept) {
      return { row: current, kept: true, preserved: true };
    }
    if (published !== undefined) {
      for (const wKey of analysis.rolledKeys) published.protectedWindowKeys.delete(wKey);
    }
    return { row: mergeProtectedWindows(current, row, analysis, keepKeys, true), kept: true, preserved: false };
  }

  if (published !== undefined) {
    settlePublishedAfterAccept(key, source, row, published, analysis, providerPublished);
  }

  if (row.status === 'partial' && dropsResetCredits) {
    return { row: { ...row, resetCredits: current.resetCredits }, kept: true, preserved: false };
  }

  return { row, kept: false, preserved: false };
}

/** A provider's reading taken before the one it shows was overtaken on its way (a refresh answered from the read
 *  already running, a section snapshot older than a push): the shown row stays. An unmeasured/empty row cannot
 *  overwrite a measured row for the same account outside an explicit auth refresh. */
export function keepNewerReadingsInDashboard(
  currentDashboard: UsageRecord,
  incoming: UsageRecord,
  options: KeepNewerOptions,
  orderedReadings: ReadonlySet<string>,
  providerPublished: Map<string, ProviderPublication>
): { dashboard: UsageRecord; preservedProviders: Set<string> } {
  const { providerScope = null } = options;
  const shown = new Map(dashboardRows(currentDashboard).map((row) => [String(row.id || ''), row]));
  const preservedProviders = new Set<string>();
  const now = Date.now();
  let kept = false;
  const incomingIds = new Set<string>();
  const rows = dashboardRows(incoming).map((row) => {
    const id = String(row.id || '');
    incomingIds.add(id);
    const current = shown.get(id);
    if (!current) return row;
    const key = providerKey(usageResetRowProvider(row, ''));
    const result = reconcileIncomingRow(row, current, id, key, now, options, orderedReadings, providerPublished);
    if (result.kept) kept = true;
    if (result.preserved && key) preservedProviders.add(key);
    return result.row;
  });
  if (providerScope !== null) {
    for (const [id, current] of shown) {
      if (incomingIds.has(id)) continue;
      const key = providerKey(usageResetRowProvider(current, ''));
      if (key && !providerInScope(key, providerScope)) {
        kept = true;
        preservedProviders.add(key);
        rows.push(current);
      }
    }
  }
  return { dashboard: kept ? { ...incoming, rows } : incoming, preservedProviders };
}
