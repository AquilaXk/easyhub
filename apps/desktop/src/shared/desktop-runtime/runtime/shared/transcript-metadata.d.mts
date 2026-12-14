export interface TranscriptSourceFields {
  sender?: string;
  device?: string;
  fromAgent?: string;
}

export function transcriptRouteMetadataFields(value: unknown): Record<string, unknown>;
export function createTranscriptRouteMetadata(
  session: unknown,
  route?: Record<string, unknown>,
  at?: number
): Record<string, unknown>;
export function normalizeMessageAttachments(value: unknown): unknown[];
export function transcriptSourceFields(value: unknown): TranscriptSourceFields;
export function newTranscriptMessageId(): string;
export function stableMessageId(value: unknown): string;
export function persistedUserTranscriptMetadata(value: unknown): Record<string, unknown> | null;
export function transcriptAttachmentFields(value: unknown): Record<string, unknown>;
export function normalizeMessageReactions(value: unknown): Record<string, string[]>;
export function transcriptReactionsField(value: unknown): Record<string, unknown>;
export function persistedAssistantTranscriptMetadata(
  value: unknown,
  fallbackAt?: number
): Record<string, unknown> | null;
