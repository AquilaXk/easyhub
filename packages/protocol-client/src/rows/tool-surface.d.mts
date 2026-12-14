export {
  AGENT_SURFACE_BRIEF_MAX,
  DEFAULT_SUMMARY_MAX,
  displayModelName,
  displayToolPath,
  isMcpToolName,
  normalizeToolName,
  parseMcpToolName,
  parseToolArgs,
  STATUS_SEPARATOR,
  stripToolPrefix,
  truncateToolText,
} from './tool-primitives.mjs';
export {
  extractErrorCause,
  isMemorySurface,
  parseLineDelta,
  summarizeAgentSurfaceBrief,
  summarizeToolResult,
} from './tool-result-summary.mjs';

export interface ToolSurfaceResult {
  label: string;
  summary: string;
  normalizedName: string;
  args: Record<string, unknown>;
}

export interface ToolCategoryEntry {
  key: string;
  category: string;
  active: string;
  done: string;
  noun: string;
  pluralNoun: string;
  effect: boolean;
  count: number;
}

export const STEP: number;

export function classifyToolCategory(name: unknown, args?: unknown): string;
export function toolWorkUnit(name: unknown, args?: unknown, category?: string): Record<string, unknown>;
export function isTaskWaitToolCall(name: unknown, args?: unknown): boolean;
export function summarizeToolArgs(name: unknown, args?: unknown, options?: { max?: number }): string;
export function formatToolSurface(name: unknown, args?: unknown, opts?: Record<string, unknown>): ToolSurfaceResult;
export function toolLoadingTargets(name: unknown, args?: unknown): string[];
export function formatToolActionHeader(
  name: unknown,
  args?: unknown,
  options?: { pending?: boolean; count?: number; category?: string; stableVerbWidth?: boolean; failed?: boolean }
): string;
export function aggregateToolCategoryEntry(name: unknown, args?: unknown, category?: string): ToolCategoryEntry;
export function aggregateToolCategoryEntries(name: unknown, args?: unknown, category?: string): ToolCategoryEntry[];
export function aggregateDoneCategories(calls?: readonly unknown[]): ToolCategoryEntry[];
export function runSync<T>(steps: Generator<unknown, T, unknown>): T;
export function aggregateDoneCategoriesSteps(
  calls?: readonly unknown[]
): Generator<unknown, ToolCategoryEntry[], unknown>;
export function formatAggregateHeader(categories: unknown, options?: Record<string, unknown>): string;
export function formatAggregateDetail(summaries: unknown): string;
export function formatAggregateDetailSteps(summaries: unknown): Generator<unknown, string, unknown>;
