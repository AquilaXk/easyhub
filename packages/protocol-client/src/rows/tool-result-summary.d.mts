export const TOOL_RESULT_UI_KEYS: readonly string[];

export interface LineDeltaTotals {
  added: number;
  removed: number;
  seen: boolean;
}

export function isEmptyLookupResult(text: unknown): boolean;
export function parseLineDelta(delta: unknown): LineDeltaTotals;
export function formatLineDelta(totals: Partial<LineDeltaTotals> | null | undefined): string;
export function parseUpdateSummary(text: unknown): Record<string, unknown> | null;
export function textBetweenTag(text: unknown, tag: string): string;
export function extractErrorCause(resultText: unknown): string;
export function summarizeToolResult(
  name: unknown,
  args: unknown,
  resultText: unknown,
  isError?: boolean,
  translate?: (key: string, original: string, options?: Record<string, unknown>) => string
): string;
export function summarizeAgentSurfaceBrief(
  name: unknown,
  args: unknown,
  resultText: unknown,
  options?: { isError?: boolean; isResponse?: boolean }
): string;
export function isMemorySurface(label: unknown): boolean;
