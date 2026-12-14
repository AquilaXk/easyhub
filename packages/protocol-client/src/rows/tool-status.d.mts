export type ToolTerminalStatus = '' | 'running' | 'completed' | 'failed' | 'cancelled' | 'denied';
export type ToolStopKind = '' | 'cancelled' | 'interrupted';

export function normalizeToolTerminalStatus(value: unknown): ToolTerminalStatus;
export function leadingResultBlock(text: unknown): string;
export function isUserControlCancellation(text: unknown): boolean;
export function hasBenignExitOutcome(text: unknown): boolean;
export function toolResultEnvelopeStatus(text: unknown): ToolTerminalStatus;
export function toolResultStopKind(text: unknown): ToolStopKind;
export function toolResultControlStatus(text: unknown): '' | 'cancelled';
export function isCancelAction(args: unknown): boolean;
export function cancelledCallWasStopped(
  text: unknown,
  options?: { args?: unknown; errored?: boolean; command?: boolean }
): boolean;
export function toolResultTerminalStatus(text: unknown): ToolTerminalStatus;
