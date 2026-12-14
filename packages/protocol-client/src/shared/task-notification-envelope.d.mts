export {
  backgroundTaskHeaderStatus,
  isBracketedShellNotificationEnvelope,
  isInternalRuntimeNotificationText,
} from './tool-execution-contract.mjs';

export interface ParsedTaskNotification {
  taskId: string;
  tag: string;
  surface: string;
  status: 'completed' | 'failed' | 'cancelled';
  summary: string;
  result: string;
  error: string;
  exitCode: number | null;
  outputFile: string;
}

export function taskCompletionSummary(options?: {
  surface?: string;
  id?: string;
  tag?: string;
  status?: string;
  error?: string;
  detail?: string;
}): string;
export function renderTaskCompletionEnvelope(options?: {
  surface?: string;
  id?: string;
  tag?: string;
  status?: string;
  result?: string;
  error?: string;
  detail?: string;
}): string;
export function renderAgentCompletionEnvelope(options?: Record<string, unknown>): string;
export function parseTaskNotification(text: unknown): ParsedTaskNotification | null;
export function taskNotificationHasBody(text: unknown): boolean;
export function taskNotificationId(text: unknown): string;
export function renderShellCompletionEnvelope(options?: Record<string, unknown>): string;
export function renderShellCompletionNotice(options: Record<string, unknown>): string;
export function shellCompletionInstruction(options?: {
  jobId?: string;
  status?: string;
  exitCode?: number | null;
}): string;
