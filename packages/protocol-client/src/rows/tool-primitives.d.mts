export const DEFAULT_SUMMARY_MAX: number;
export const AGENT_SURFACE_BRIEF_MAX: number;
export const STATUS_SEPARATOR: string;

export interface McpToolIdentity {
  server: string;
  tool: string;
}

export interface ToolCallDisplayIdentity {
  name: unknown;
  args: unknown;
  via?: 'call_tool';
}

export function stripToolPrefix(name: unknown): string;
export function rememberMcpToolIdentity(name: unknown, server: unknown, tool: unknown): void;
export function knownMcpToolIdentity(name: unknown): McpToolIdentity | null;
export function parseMcpToolName(nameOrTool: unknown): McpToolIdentity | null;
export function isMcpToolName(name: unknown): boolean;
export function isSelfMcpToolName(name: unknown): boolean;
export function isExternalMcpToolName(name: unknown): boolean;
export function titleCaseMcpServer(server: unknown): string;
export function normalizeToolName(name: unknown): string;
export function truncateToolText(value: unknown, max?: number): string;
export function truncateSingleLine(value: unknown, max?: number): string;
export function truncateCommand(value: unknown, max?: number): string;
export function parseToolArgs(args: unknown): Record<string, unknown>;
export function toolCallDisplayIdentity(name: unknown, args: unknown): ToolCallDisplayIdentity;
export function displayToolPath(path: unknown): string;
export function compactParts(parts: readonly unknown[]): string;
export function quoted(value: unknown, max?: number): string;
export function firstText(...values: unknown[]): string;
export function splitToolSearchSelection(value: unknown): string[];
export function toolSearchDisplayLabel(args?: Record<string, unknown>): string;
export function displayToolSearchTarget(value: unknown): string;
export function titleizeToolName(name: unknown): string;
export function displayAgentName(value: unknown): string;
export function displayModelName(model: unknown, provider?: unknown, displayHint?: unknown): string;
export function bridgeAgentModelSummary(args: unknown): string;
export function summarizeLineWindow(a: unknown): string;
export function summarizePatch(patch: unknown, basePath?: unknown): string;
export function collectionCount(...values: unknown[]): number;
export function formatCountedUnit(count: number, singular: string, pluralText?: string): string;
export function patchFileCount(args?: Record<string, unknown>): number;
export function codeGraphLabel(args: unknown): string;
export function codeGraphSummary(args: unknown, max?: number): string;
export function pluralize(count: number, singular: string, pluralText?: string): string;
export function titleWord(value: unknown): string;
export function titleStatus(value: unknown): string;
