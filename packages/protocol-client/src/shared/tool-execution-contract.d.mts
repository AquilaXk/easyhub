export const TOOL_SYNC_EXECUTION_CONTRACT: string;
export const TOOL_ASYNC_EXECUTION_CONTRACT: string;
export const TOOL_MANUAL_CONTROL_CONTRACT: string;
export const CONTROL_MARKER_RE: RegExp;

export function backgroundTaskHeaderStatus(text: unknown): string;
export function shouldPersistModelVisibleToolCompletion(text: unknown, meta?: Record<string, unknown>): boolean;
export function isBracketedShellNotificationEnvelope(text: unknown): boolean;
export function isInternalRuntimeNotificationText(text: unknown): boolean;
export function normalizeToolNotifyContext(context?: Record<string, unknown>): Record<string, unknown>;
export function toolCompletionInstruction(options?: {
  surface?: string;
  id?: string;
  tag?: string;
  status?: string;
  error?: string;
  detail?: string;
}): string;
export function isModelVisibleToolCompletionWrapper(text: unknown): boolean;
export function isTranscriptHiddenControlToolName(name: unknown): boolean;
export function isTranscriptSkillToolName(name: unknown): boolean;
export function isTranscriptHiddenToolItem(item: unknown): boolean;
export function isTranscriptCancelledStatusText(text: unknown): boolean;
export function isProcessRestartStatusText(text: unknown): boolean;
export function isInternalTranscriptDisplayText(text: unknown, options?: { lenientWrapper?: boolean }): boolean;
export function modelVisibleToolCompletionMessage(
  text: unknown,
  meta?: Record<string, unknown>
): Record<string, unknown> | null;
export function notifyToolCompletion(options?: Record<string, unknown>): void;
