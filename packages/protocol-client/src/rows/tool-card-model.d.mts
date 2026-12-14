import type { ToolTerminalStatus } from './tool-status.mjs';

export interface LineDeltaTokenPart {
  text: string;
  delta?: '+' | '-';
}

export interface BridgeDescribeResult {
  described: string[];
  missing: string[];
  blocked: string[];
}

export type ToolOutcomeTone = 'running' | 'warning' | 'error' | 'success';

export interface DerivedToolCardModel {
  aggregate: boolean;
  pending: boolean;
  labelText: string;
  summaryText: string;
  headerFailureText: string;
  detailLine: string;
  detailIsPlaceholder: boolean;
  terminalStatus: ToolTerminalStatus;
  via?: 'call_tool';
  hasDisplayResult?: boolean;
  hasDisplayBody?: boolean;
  displayedResultBodyText?: string;
  firstResultLine?: string;
  totalLines?: number;
  resultSummary?: string;
  resultSummaryDisplay?: string;
  shellCollapsedSummary?: string;
  agentSurfaceBrief?: string;
  toolArgPath?: string;
  normalizedName?: string;
  label?: string;
  parsedArgs?: Record<string, unknown>;
  isShellSurface?: boolean;
  isSkillSurface?: boolean;
  isAgentSurfaceCard?: boolean;
  isAgentResponse?: boolean;
  isBackgroundResponse?: boolean;
  isBackgroundMetadataResult?: boolean;
  backgroundMeta?: Record<string, unknown> | null;
  [key: string]: unknown;
}

export const HEADER_FAILURE_STATUS_MAX: number;
export const MIN_RESULT_LINE_CHARS: number;
export const RESULT_LINE_HARD_MAX: number;
export const SUMMARY_MAX_CHARS: number;
export const SKILL_SURFACE_NAMES: ReadonlySet<string>;

export function normalizeCountMap(value?: Record<string, unknown>): Record<string, unknown>;
export function safeInlineText(value: unknown): string;
export function splitLineDeltaTokens(text: unknown): LineDeltaTokenPart[];
export function clampFailureCount(errorCount: unknown, groupCount: number, isError: boolean): number;
export function deriveToolOutcomeTone(options?: {
  pending?: boolean;
  groupCount?: number;
  callFailedCount?: number;
  exitFailedCount?: number;
  terminalStatus?: unknown;
  partialMutation?: boolean;
}): ToolOutcomeTone;
export function displayTerminalStatus(value: unknown): string;
export function mergeTerminalDetail(status: unknown, detail: unknown): string;
export function normalizeTerminalStatus(value: unknown): ToolTerminalStatus;
export function prefixElapsed(detail: unknown, elapsed?: string): string;
export function resultTerminalStatus(value: unknown): ToolTerminalStatus;
export function shellResultElapsed(value: unknown): string;
export function shellResultStatus(value: unknown): string;
export function stripLeadingStatusMarkerFromText(text: unknown): string;
export function stripLeadingStatusMarkerLines(lines: unknown): string[];
export function isShellTool(normalizedName: unknown, label?: unknown): boolean;
export function shellDisplayStatus(status: unknown): string;
export function shellHeader(args: unknown): string;
export function agentActionSummary(args: unknown): string;
export function agentActionTitle(args: unknown, resultText?: string): string;
export function agentResponseTitle(args: unknown, count?: number, resultText?: string): string;
export function agentTerminalDetail(result: unknown): string;
export function hasAgentResponseResult(result: unknown): boolean;
export function isAgentResponseResult(result: unknown): boolean;
export function isAgentTool(name: unknown): boolean;
export function backgroundTaskActionTitle(args: unknown): string;
export function backgroundTaskDetail(meta: unknown): string;
export function backgroundTaskElapsed(meta: unknown): string;
export function backgroundTaskFailureDetail(meta: unknown): string;
export function backgroundTaskResultTitle(meta: unknown): string;
export function isBackgroundTaskResponseArgs(args: unknown): boolean;
export function isBackgroundTaskTool(name: unknown): boolean;
export function resolveBackgroundTaskMeta(args: unknown, result: unknown): Record<string, unknown> | null;
export function bridgeDescribeResult(resultText: unknown): BridgeDescribeResult | null;
export function genericCompletedDetail(input: Record<string, unknown>): string;
export function shouldPrefixSyncElapsed(name: unknown): boolean;
export function toolSearchLoadedSummary(resultText: unknown): string;
export function plural(count: number, singular: string, pluralText?: string): string;
export function deriveToolCardModel(
  input?: Record<string, unknown>,
  options?: {
    truncate?: (text: string, width: number) => string;
    maxResultChars?: number;
    translate?: (key: string, original: string, options?: Record<string, unknown>) => string;
  }
): DerivedToolCardModel;
