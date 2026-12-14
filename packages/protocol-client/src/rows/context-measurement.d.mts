export type ContextMeasurementSource = 'last_api_request' | 'unavailable' | 'pending';

export interface ContextMeasurement {
  tokens: number | null;
  source: ContextMeasurementSource;
  updatedAt: number | null;
}

export interface ContextMeasurementStats {
  currentContextTokens: number | null;
  currentEstimatedContextTokens: number;
  currentContextSource: ContextMeasurementSource;
  currentContextUpdatedAt: number | null;
}

export interface MeasuredContextUsage {
  used: number | null;
  limit: number;
  percent: number | null;
  known: boolean;
  source: ContextMeasurementSource;
  updatedAt: number | null;
  estimated: boolean;
}

export function sessionContextMeasurement(
  session: Record<string, unknown> | null | undefined,
  hasConversationActivity?: boolean
): ContextMeasurement;
export function contextMeasurementStats(context: Record<string, unknown> | null | undefined): ContextMeasurementStats;
export function contextPercent(tokens: number | null | undefined, limit: number | null | undefined): number | null;
export function measuredContextUsage(input?: {
  stats?: unknown;
  contextWindow?: unknown;
  displayContextWindow?: unknown;
  rawContextWindow?: unknown;
}): MeasuredContextUsage;
export function contextMeasurementLabel(source: unknown): string;
