import type { Writable } from 'node:stream';

export const DEFAULT_MAX_PENDING_FRAMES: number;
export const DEFAULT_MAX_PENDING_BYTES: number;
export const DEFAULT_MAX_TRANSIENT_RETRIES: number;
export const DEFAULT_RETRY_BASE_DELAY_MS: number;
export const DEFAULT_RETRY_MAX_DELAY_MS: number;
export const DEFAULT_DRAIN_TIMEOUT_MS: number;

export class StdioOutputQueueOverflowError extends Error {
  code: 'ERR_STDIO_QUEUE_OVERFLOW';
}

export interface StdioOutputGuardOptions {
  stdout?: Writable;
  stderr?: Writable;
  consoleTarget?: Console;
  maxPendingFrames?: number;
  maxPendingBytes?: number;
  maxTransientRetries?: number;
  retryBaseDelayMs?: number;
  retryMaxDelayMs?: number;
  drainTimeoutMs?: number | null;
  sleep?: (ms: number) => Promise<void>;
}

export interface StdioOutputGuard {
  writeFrame(data: string | Buffer | Uint8Array): Promise<void>;
  flush(): Promise<void>;
  stats(): { pendingFrames: number; pendingBytes: number; restored: boolean };
  restore(): void;
}

export function installStdioOutputGuard(options?: StdioOutputGuardOptions): StdioOutputGuard;
