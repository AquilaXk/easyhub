import { measuredContextUsage } from '../../../../packages/protocol-client/src/rows/context-measurement.mjs';

interface ContextUsageInput {
  usedTokens?: unknown;
  autoCompactTokenLimit?: unknown;
  displayContextWindow?: unknown;
  contextWindow?: unknown;
  rawContextWindow?: unknown;
}

interface ContextDisplayUsageInput extends ContextUsageInput {
  sessionId?: unknown;
  stats?: unknown;
  fallbackUsedTokens?: unknown;
  /** Exact routed window; when set it is the displayed window. */
  contextTokens?: unknown;
}

export function nonNegativeNumber(value: unknown): number {
  const number = Number(value);
  return Number.isFinite(number) ? Math.max(0, number) : 0;
}

export function resolveContextDisplayUsage(input: ContextDisplayUsageInput) {
  const exactWindow = nonNegativeNumber(input.contextTokens);
  return measuredContextUsage({
    ...input,
    ...(exactWindow > 0 ? { displayContextWindow: exactWindow } : {}),
    stats: String(input.sessionId || '').trim() ? input.stats : {},
  }) as {
    used: number | null;
    limit: number;
    percent: number | null;
    known: boolean;
    source: 'last_api_request' | 'pending' | 'unavailable';
    updatedAt: number | null;
    estimated: false;
  };
}

/** Formats measured context usage cleanly without an approximate `~` prefix. */
export function formatMeasuredContextDetail(used: number | null, limit: number): string {
  const fmt = (tokens: number): string => {
    if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(1).replace(/\.0$/, '')}M`;
    if (tokens >= 1_000) return `${Math.round(tokens / 1_000)}K`;
    return String(Math.round(tokens));
  };
  if (used === null || !Number.isFinite(used)) {
    return limit > 0 ? `0 / ${fmt(limit)}` : '—';
  }
  const safeUsed = Math.max(0, used);
  if (limit <= 0) return fmt(safeUsed);
  const pct = Math.min(100, Math.round((safeUsed / limit) * 100));
  return `${fmt(safeUsed)} / ${fmt(limit)} (${pct}%)`;
}
