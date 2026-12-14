export interface DescribedError {
  kind: string;
  summary: string;
  recovery: string;
  recoveryTemplate: string;
  params: Record<string, string> | null;
  severity: 'error' | 'warning' | 'info';
  showDetails: boolean;
  retryable: boolean;
  providerKind: string;
  resetAt: number | null;
  retryAfterMs: number | null;
  details: string;
  fingerprint: string;
}

export function safeErrorDetails(value: unknown): string;
export function isRejected429(value: unknown): boolean;
export function namesUnavailableModel(error: unknown): boolean;
export function describeError(value: unknown): DescribedError;
