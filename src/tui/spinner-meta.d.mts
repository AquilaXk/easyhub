import type { QuietProgressParts } from '../../packages/protocol-client/src/rows/quiet-progress.mjs';

export type SpinnerThinkingParts = { kind: 'thinking'; effort: string } | { kind: 'thought'; seconds: number } | null;

export interface SpinnerThinkingOptions {
  thinking?: boolean;
  thinkingSince?: number;
  thinkingMs?: number;
  effort?: string;
}

export interface SpinnerMeta {
  tokensCount: string;
  thinkingParts: SpinnerThinkingParts;
  tokensText: string;
  showTokens: boolean;
  thinkingText: string;
  thinkingActive: boolean;
  quietParts: QuietProgressParts | null;
  quietText: string;
}

export function spinnerThinkingParts(options?: SpinnerThinkingOptions): SpinnerThinkingParts;
export function spinnerThinkingLabel(options?: SpinnerThinkingOptions): string;
export function buildSpinnerMeta(options?: {
  elapsedMs?: number;
  outputTokens?: number;
  thinking?: boolean;
  thinkingSince?: number;
  thinkingMs?: number;
  effort?: string;
  quiet?: unknown;
  now?: number;
  verbose?: boolean;
}): SpinnerMeta;
export function isReducedMotion(env?: Record<string, string | undefined>): boolean;
