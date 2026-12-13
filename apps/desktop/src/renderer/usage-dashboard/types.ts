import type { DesktopApi } from '../../shared/contract';

export type UsageApi = Partial<
  Pick<DesktopApi, 'invokeCapability' | 'readCapabilities' | 'subscribeState' | 'subscribeSessionState' | 'sections'>
>;
export type UsageRecord = Record<string, unknown>;

/** Lifecycle of the LIVE result, independent of what currently paints:
 *   idle        — nothing requested yet (a stale seed may already paint)
 *   loading     — a request or its bounded retry is outstanding, no live result
 *   ready       — a valid live dashboard was accepted
 *   unavailable — the request path settled without a usable dashboard */
export type UsageDashboardStatus = 'idle' | 'loading' | 'ready' | 'unavailable';

export type UsageDashboardSnapshot = {
  dashboard: UsageRecord;
  /** Time of the last accepted LIVE result; 0 while only the seed is known. */
  refreshedAt: number;
  /** Convenience mirror of `status === "loading"`. */
  loading: boolean;
  status: UsageDashboardStatus;
};

export const USAGE_DASHBOARD_CACHE_KEY = 'easyhub.desktop.sidebar-usage.v1';
/** A snapshot younger than this satisfies an open/prewarm without a request. */
export const USAGE_DASHBOARD_TTL_MS = 5 * 60_000;
export const USAGE_DASHBOARD_RETRY_DELAY_MS = 15_000;
export const USAGE_DASHBOARD_REQUEST_TIMEOUT_MS = 30_000;
export const USAGE_RESET_SETTLE_DELAY_MS = 2_000;
export const USAGE_RESET_FOLLOWUP_DELAYS_MS = [5_000, 15_000, 30_000] as const;
export const MAX_RESET_TRANSPORT_RETRIES = 1;
export const MAX_RESET_TIMER_DELAY_MS = 24 * 86_400_000;
export const ALL_RETRY_SCOPE = '*';
export const USAGE_TIMEOUT_CODE = 'usage-timeout';

export type UsageResetVerificationState = {
  failedWindowKeys: ReadonlySet<string>;
  verifyingWindowKeys: ReadonlySet<string>;
};

export type DashboardResetWindow = {
  key: string;
  provider: string;
  resetAt: number;
  updatedAt: number | null;
};

export type ElapsedResetState = {
  provider: string;
  attempts: number;
  retryAttempts: number;
  nextDueAt: number | null;
  failedAt: number | null;
  status: 'waiting' | 'verifying' | 'transport-failed' | 'exhausted';
};

export type DueResetWindow = {
  window: DashboardResetWindow;
  dueAt: number;
  attempts: number;
};

export type RefreshOutcome = {
  id: number;
  failed: boolean;
  suppressOrdinaryRetry: boolean;
  chargedTransportKeys: string[];
  adoptedDue: DueResetWindow[];
};

export type RetryScopeState = {
  provider: string | null;
  retryUsed: boolean;
  failedAt: number;
  dueAt: number | null;
  baselineUpdatedAt: number | null;
  forAuth: boolean;
};

export type ProviderPublication = {
  seq: number;
  committedAt: number;
  unresolvedPreFailure: boolean;
  protectedWindowKeys: Set<string>;
};

export type KeepNewerOptions = {
  source: 'refresh' | 'section' | 'publish';
  incomingStartedAtSeq?: number;
  providerScope?: ReadonlySet<string> | null;
  forAuth?: boolean;
  preserveWhenUnmeasured?: boolean;
};

export type RowWindowEntry = {
  key: string;
  window: UsageRecord;
  resetAt: number | null;
  usedPct: number | null;
};

export type RowWindowAnalysis = {
  currentEntries: RowWindowEntry[];
  incomingEntries: RowWindowEntry[];
  regressedKeys: Set<string>;
  rolledKeys: Set<string>;
  regressed: boolean;
  advancesReset: boolean;
};

export type RowReconcileResult = {
  row: UsageRecord;
  kept: boolean;
  preserved: boolean;
};

export const EMPTY_RESET_VERIFICATION_STATE: UsageResetVerificationState = {
  failedWindowKeys: new Set(),
  verifyingWindowKeys: new Set(),
};

export const EMPTY_SNAPSHOT: UsageDashboardSnapshot = {
  dashboard: {},
  refreshedAt: 0,
  loading: false,
  status: 'idle',
};

export type UsageDashboardListener = (snapshot: UsageDashboardSnapshot) => void;

export type StartUsageRefreshOptions = {
  force?: boolean;
  retry?: boolean;
  providers?: readonly string[];
  fromReset?: boolean;
  forAuth?: boolean;
};

export type StartUsageRefreshFn = (api: UsageApi | undefined, options?: StartUsageRefreshOptions) => Promise<void>;
