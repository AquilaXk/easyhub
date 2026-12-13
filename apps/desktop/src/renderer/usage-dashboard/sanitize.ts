import { usageTimestamp } from '../usage-window-text';
import { type DashboardResetWindow, USAGE_DASHBOARD_CACHE_KEY, type UsageApi, type UsageRecord } from './types';

// Bounds for anything that reaches the UI or the persisted cache. The usage
// dashboard is a small fixed-shape document; a capability response that does
// not fit it is refused rather than trusted.
const MAX_DASHBOARD_KEYS = 32;
const MAX_ROWS = 24;
const MAX_ROW_KEYS = 32;
export const MAX_WINDOWS = 12;
export const MAX_WINDOW_KEYS = 16;
const MAX_RESET_CREDITS = 24;
const MAX_CREDIT_KEYS = 12;
const MAX_STRING_LENGTH = 512;
const UNSAFE_KEYS = new Set(['__proto__', 'constructor', 'prototype']);

function scalarValue(value: unknown): unknown {
  if (value === null) return null;
  if (typeof value === 'boolean') return value;
  if (typeof value === 'number') return Number.isFinite(value) ? value : undefined;
  if (typeof value === 'string') return value.slice(0, MAX_STRING_LENGTH);
  return undefined;
}

/** Scalar-only copy: nested objects, arrays, functions and prototype keys are
 *  dropped, so nothing unbounded can be serialized into localStorage. */
function scalarRecord(value: unknown, maxKeys: number): UsageRecord | null {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return null;
  const source = value as UsageRecord;
  const out: UsageRecord = {};
  let kept = 0;
  for (const key of Object.keys(source)) {
    if (kept >= maxKeys) break;
    if (UNSAFE_KEYS.has(key)) continue;
    const scalar = scalarValue(source[key]);
    if (scalar === undefined) continue;
    out[key] = scalar;
    kept += 1;
  }
  return out;
}

export function scalarRecordList(value: unknown, limit: number, maxKeys: number): UsageRecord[] {
  if (!Array.isArray(value)) return [];
  const out: UsageRecord[] = [];
  for (const entry of value) {
    if (out.length >= limit) break;
    const sanitized = scalarRecord(entry, maxKeys);
    if (sanitized) out.push(sanitized);
  }
  return out;
}

function sanitizeResetCredits(value: unknown): UsageRecord | null {
  const credits = scalarRecord(value, MAX_ROW_KEYS);
  if (!credits) return null;
  const available = (value as UsageRecord).availableCredits;
  if (Array.isArray(available)) {
    credits.availableCredits = scalarRecordList(available, MAX_RESET_CREDITS, MAX_CREDIT_KEYS);
  }
  return credits;
}

function sanitizeRow(value: unknown): UsageRecord | null {
  const row = scalarRecord(value, MAX_ROW_KEYS);
  if (!row) return null;
  const source = value as UsageRecord;
  // Every field the usage surface reads survives: id/label/group/authenticated
  // stay as scalars, quota windows and reset credits keep their own scalars.
  if (Array.isArray(source.windows)) {
    row.windows = scalarRecordList(source.windows, MAX_WINDOWS, MAX_WINDOW_KEYS);
  }
  const resetCredits = sanitizeResetCredits(source.resetCredits);
  if (resetCredits) row.resetCredits = resetCredits;
  const credits = scalarRecord(source.credits, MAX_CREDIT_KEYS);
  if (credits) row.credits = credits;
  return row;
}

/** Returns a bounded copy of a usage dashboard, or null when the payload is
 *  not one (missing/!Array rows, non-object, hostile shape). */
export function sanitizeUsageDashboard(value: unknown): UsageRecord | null {
  const dashboard = scalarRecord(value, MAX_DASHBOARD_KEYS);
  if (!dashboard) return null;
  const source = value as UsageRecord;
  if (!Array.isArray(source.rows)) return null;
  const rows: UsageRecord[] = [];
  for (const entry of source.rows) {
    if (rows.length >= MAX_ROWS) break;
    const row = sanitizeRow(entry);
    if (row) rows.push(row);
  }
  dashboard.rows = rows;
  return dashboard;
}

export function rowCount(dashboard: UsageRecord): number {
  return Array.isArray(dashboard.rows) ? dashboard.rows.length : 0;
}

export function readCache(win: Window): UsageRecord {
  try {
    // The seed is validated exactly like a live response: a poisoned cache key
    // must not be able to inject anything the capability could not return.
    return sanitizeUsageDashboard(JSON.parse(win.localStorage.getItem(USAGE_DASHBOARD_CACHE_KEY) || 'null')) || {};
  } catch {
    return {};
  }
}

export function writeCache(win: Window, value: UsageRecord): void {
  try {
    win.localStorage.setItem(USAGE_DASHBOARD_CACHE_KEY, JSON.stringify(value));
  } catch {
    // Usage stays available in memory when persistent storage is unavailable.
  }
}

/** The host can read the usage dashboard through one of its capability paths. */
export function canReadUsage(api: UsageApi | undefined): api is UsageApi {
  return typeof api?.invokeCapability === 'function' || typeof api?.readCapabilities === 'function';
}

export function setsEqual<T>(left: ReadonlySet<T>, right: ReadonlySet<T>): boolean {
  if (left.size !== right.size) return false;
  for (const value of left) {
    if (!right.has(value)) return false;
  }
  return true;
}

export function dashboardRows(dashboard: UsageRecord): UsageRecord[] {
  return Array.isArray(dashboard.rows) ? (dashboard.rows as UsageRecord[]) : [];
}

export function readingTime(row: UsageRecord): number | null {
  return typeof row.updatedAt === 'number' ? row.updatedAt : null;
}

export function accountOf(row: UsageRecord): string | null {
  return typeof row.credentialStamp === 'string' && row.credentialStamp ? row.credentialStamp : null;
}

export function usageResetRowProvider(row: UsageRecord, fallback: string): string {
  return String(row.id || row.label || fallback).trim() || fallback;
}

export function usageResetRowAccount(row: UsageRecord): string {
  return accountOf(row) ?? (typeof row.accountId === 'string' ? row.accountId.trim() : '');
}

export function usageResetWindowKeys(windows: readonly UsageRecord[], provider: string, account = ''): string[] {
  const normalizedProvider = provider.trim();
  const normalizedAccount = account.trim();
  const seenLabels = new Map<string, number>();
  return windows.map((window, winIndex) => {
    const base =
      String(window.id || window.window || window.period || window.label || `window:${winIndex}`)
        .trim()
        .toLowerCase() || `window:${winIndex}`;
    const occ = seenLabels.get(base) ?? 0;
    seenLabels.set(base, occ + 1);
    return `${normalizedProvider}\u001f${normalizedAccount}\u001f${base}\u001f${occ}`;
  });
}

export function providerKey(provider: string): string {
  return provider.trim().toLowerCase();
}

export function normalizeProviderScope(providers: readonly string[] | undefined): ReadonlySet<string> | null {
  if (!providers?.length) return null;
  const scope = new Set<string>();
  for (const provider of providers) {
    const normalized = providerKey(provider);
    if (normalized) scope.add(normalized);
  }
  return scope.size > 0 ? scope : null;
}

export function providerInScope(provider: string, scope: ReadonlySet<string> | null): boolean {
  return scope === null || scope.has(providerKey(provider));
}

export function dashboardCheckedAt(dashboard: UsageRecord): number | null {
  return typeof dashboard.checkedAt === 'number' && Number.isFinite(dashboard.checkedAt) && dashboard.checkedAt > 0
    ? dashboard.checkedAt
    : null;
}

export function serializeSectionValue(value: unknown): string | null {
  try {
    return JSON.stringify(value) ?? null;
  } catch {
    return null;
  }
}

export function dashboardResetWindows(dashboard: UsageRecord): DashboardResetWindow[] {
  const out: DashboardResetWindow[] = [];
  const rows = dashboardRows(dashboard);
  for (let rowIndex = 0; rowIndex < rows.length; rowIndex += 1) {
    const row = rows[rowIndex];
    const windows = Array.isArray(row.windows) ? (row.windows as UsageRecord[]) : [];
    const provider = usageResetRowProvider(row, `row:${rowIndex}`);
    const account = usageResetRowAccount(row);
    const updatedAt = readingTime(row);
    const keys = usageResetWindowKeys(windows, provider, account);
    for (let winIndex = 0; winIndex < windows.length; winIndex += 1) {
      const resetAt = usageTimestamp(windows[winIndex]?.resetAt);
      if (resetAt === null) continue;
      out.push({
        key: keys[winIndex],
        provider,
        resetAt,
        updatedAt,
      });
    }
  }
  return out;
}

export function scopeCovers(inFlight: ReadonlySet<string> | null, requested: ReadonlySet<string> | null): boolean {
  if (inFlight === null) return true;
  if (requested === null) return false;
  for (const provider of requested) {
    if (!inFlight.has(provider)) return false;
  }
  return true;
}

export function publicationReadAt(
  dashboard: UsageRecord,
  readStartedAt: number | undefined,
  providerScope: ReadonlySet<string> | null
): number | null {
  if (readStartedAt !== undefined) return readStartedAt;
  const checkedAt = dashboardCheckedAt(dashboard);
  let newestRowAt: number | null = null;
  for (const row of dashboardRows(dashboard)) {
    const provider = usageResetRowProvider(row, '');
    if (provider && !providerInScope(provider, providerScope)) continue;
    const at = readingTime(row);
    if (at !== null && at > 0 && (newestRowAt === null || at > newestRowAt)) newestRowAt = at;
  }
  if (newestRowAt !== null) return checkedAt !== null ? Math.min(newestRowAt, checkedAt) : newestRowAt;
  return checkedAt;
}
