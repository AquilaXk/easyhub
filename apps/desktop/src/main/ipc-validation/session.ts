import { MAX_PROMPT_LENGTH, requireAllowedKeys, validateStructuredValue } from '../../shared/capability-request';
import {
  DESKTOP_TRANSCRIPT_HISTORY_PAGE_ITEMS,
  type DesktopAbortOptions,
  type DesktopNewTaskDraft,
  type DesktopPromptContent,
  type DesktopSubmitOptions,
  type DesktopTranscriptHistoryRequest,
  type DesktopTurnTakeover,
} from '../../shared/contract';
import { validTranscriptHistoryCursor, validTranscriptHistoryPosition } from '../../shared/contract-session';
import {
  canonicalPromptFileMimeType,
  MAX_PROMPT_FILE_BASE64_LENGTH,
  MAX_PROMPT_FILE_BASE64_TOTAL,
  MAX_PROMPT_FILE_MIME_LENGTH,
  MAX_PROMPT_FILES,
  MAX_PROMPT_IMAGE_BASE64_LENGTH,
  MAX_PROMPT_IMAGE_BASE64_TOTAL,
  MAX_PROMPT_IMAGES,
  PROMPT_IMAGE_MIME_PATTERN,
} from '../../shared/prompt-limits';
import { requiredString } from '../../shared/scm-input';
import { hasControlCharacter } from '../ipc-control-chars';
import { requiredModelSelection } from './models-and-approvals';

const SUBMIT_OPTION_KEYS = new Set([
  'id',
  'submittedAt',
  'displayText',
  'goalCommand',
  'retryFailedTurn',
  'priority',
  'pastedImages',
  'pastedTexts',
  'kickoff',
]);
const ABORT_OPTION_KEYS = new Set(['restorePrompt', 'submissionId']);
const TURN_TAKEOVER_KEYS = new Set(['opId', 'turnId', 'queuedId']);
const NEW_TASK_DRAFT_KEYS = new Set(['projectPath', 'route', 'workflowId', 'orchestrationMode', 'worktree']);

export function projectDisplayName(value: unknown): string {
  if (typeof value !== 'string') throw new TypeError('alias must be a string.');
  const text = value.trim();
  if (text.length > 120 || hasControlCharacter(text)) {
    throw new TypeError('alias is invalid.');
  }
  return text;
}

export function sessionDisplayName(value: unknown): string {
  if (typeof value !== 'string') throw new TypeError('title must be a string.');
  const text = value.trim();
  if (!text || text.length > 1_024 || hasControlCharacter(text)) {
    throw new TypeError('title is invalid.');
  }
  return text;
}

export function requiredFileSearchLimit(value: unknown): number {
  if (value === undefined) return 50;
  if (!Number.isInteger(value) || (value as number) < 1 || (value as number) > 200) {
    throw new TypeError('limit is invalid.');
  }
  return value as number;
}

/** The most rows a session's shared transcript window retains: a growth
 *  request past it (an older client paging by window size) is held there.
 *  Deeper history is read by position (requiredTranscriptHistoryRequest). */
export const TRANSCRIPT_WINDOW_MAX_ITEMS = 8_192;

/** Absent (JSON transports carry an omitted argument as null): re-read the
 *  session's current transcript window without growing it. A larger window
 *  is held at TRANSCRIPT_WINDOW_MAX_ITEMS rows. */
export function requiredTranscriptItemLimit(value: unknown): number | undefined {
  if (value === undefined || value === null) return undefined;
  if (!Number.isSafeInteger(value) || (value as number) < 1) {
    throw new TypeError('transcript item limit is invalid.');
  }
  return Math.min(value as number, TRANSCRIPT_WINDOW_MAX_ITEMS);
}

const TRANSCRIPT_ROW_ID_MAX_CHARS = 512;

/** A historical-position read: exactly one boundary row id (`before` or
 *  `after`), at most DESKTOP_TRANSCRIPT_HISTORY_PAGE_ITEMS rows, and an
 *  optional positive byte budget. */
export function requiredTranscriptHistoryRequest(value: unknown): DesktopTranscriptHistoryRequest {
  const input = value && typeof value === 'object' ? (value as Record<string, unknown>) : null;
  const id = input?.before ?? input?.after;
  const both = input?.before != null && input?.after != null;
  const limit = input?.limit;
  const budget = input?.byteBudget;
  if (
    !input ||
    both ||
    typeof id !== 'string' ||
    !id ||
    id.length > TRANSCRIPT_ROW_ID_MAX_CHARS ||
    !Number.isInteger(limit) ||
    (limit as number) < 1 ||
    (limit as number) > DESKTOP_TRANSCRIPT_HISTORY_PAGE_ITEMS ||
    (budget !== undefined && budget !== null && (!Number.isSafeInteger(budget) || (budget as number) < 1)) ||
    (input.position != null && !validTranscriptHistoryPosition(input.position)) ||
    (input.cursor != null && !validTranscriptHistoryCursor(input.cursor))
  ) {
    throw new TypeError('transcript history request is invalid.');
  }
  return {
    ...(input.before != null ? { before: id } : { after: id }),
    limit: limit as number,
    ...(typeof budget === 'number' ? { byteBudget: budget } : {}),
    ...(typeof input.position === 'string' ? { position: input.position } : {}),
    ...(typeof input.cursor === 'string' ? { cursor: input.cursor } : {}),
  };
}

export function requiredSessionMessageCount(value: unknown): number {
  if (!Number.isInteger(value) || (value as number) < 0 || (value as number) > 10_000_000) {
    throw new TypeError('session message count is invalid.');
  }
  return value as number;
}

function requiredBase64Data(data: unknown, maxLength: number, message: string): string {
  if (typeof data !== 'string' || !data || data.length > maxLength || !/^[A-Za-z0-9+/]*={0,2}$/.test(data)) {
    throw new TypeError(message);
  }
  return data;
}

function promptImagePart(part: Record<string, unknown>) {
  const mimeType = requiredString(part.mimeType, 'image mime type', 64).toLowerCase();
  if (!PROMPT_IMAGE_MIME_PATTERN.test(mimeType)) {
    throw new TypeError('image type is unsupported.');
  }
  const data = requiredBase64Data(part.data, MAX_PROMPT_IMAGE_BASE64_LENGTH, 'image data is invalid.');
  return { type: 'image' as const, data, mimeType };
}

function promptFilePart(part: Record<string, unknown>) {
  const mimeType = canonicalPromptFileMimeType(
    requiredString(part.mimeType, 'file mime type', MAX_PROMPT_FILE_MIME_LENGTH)
  );
  if (!mimeType) throw new TypeError('file type is unsupported.');
  const data = requiredBase64Data(part.data, MAX_PROMPT_FILE_BASE64_LENGTH, 'file data is invalid.');
  const filename = typeof part.filename === 'string' ? part.filename.slice(0, 160) : '';
  return { type: 'file' as const, data, mimeType, ...(filename ? { filename } : {}) };
}

export function requiredPromptContent(value: unknown): DesktopPromptContent {
  if (typeof value === 'string') {
    if (!value.trim() || value.length > MAX_PROMPT_LENGTH) throw new TypeError('prompt is invalid.');
    return value;
  }
  if (!Array.isArray(value) || value.length === 0 || value.length > 32) {
    throw new TypeError('prompt content is invalid.');
  }
  let textLength = 0;
  let imageLength = 0;
  let imageCount = 0;
  let fileLength = 0;
  let fileCount = 0;
  let hasContent = false;
  const content = value.map((entry) => {
    if (!entry || typeof entry !== 'object' || Array.isArray(entry)) {
      throw new TypeError('prompt part is invalid.');
    }
    const part = entry as Record<string, unknown>;
    if (part.type === 'text') {
      if (typeof part.text !== 'string') throw new TypeError('prompt text part is invalid.');
      textLength += part.text.length;
      if (textLength > MAX_PROMPT_LENGTH) throw new TypeError('prompt text is too large.');
      if (part.text.trim()) hasContent = true;
      return { type: 'text' as const, text: part.text };
    }
    if (part.type === 'image') {
      imageCount += 1;
      if (imageCount > MAX_PROMPT_IMAGES) throw new TypeError('too many prompt images.');
      const image = promptImagePart(part);
      imageLength += image.data.length;
      if (imageLength > MAX_PROMPT_IMAGE_BASE64_TOTAL) throw new TypeError('prompt images are too large.');
      hasContent = true;
      return image;
    }
    if (part.type === 'file') {
      fileCount += 1;
      if (fileCount > MAX_PROMPT_FILES) throw new TypeError('too many prompt files.');
      const file = promptFilePart(part);
      fileLength += file.data.length;
      if (fileLength > MAX_PROMPT_FILE_BASE64_TOTAL) throw new TypeError('prompt files are too large.');
      hasContent = true;
      return file;
    }
    throw new TypeError('prompt part type is unsupported.');
  });
  if (!hasContent) throw new TypeError('prompt is empty.');
  return content;
}

export function requiredSubmitOptions(value: unknown): DesktopSubmitOptions {
  if (value === undefined) return {};
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new TypeError('submit options are invalid.');
  }
  validateStructuredValue(value);
  const input = value as Record<string, unknown>;
  requireAllowedKeys(input, SUBMIT_OPTION_KEYS, 'submit options');
  if (
    input.id !== undefined &&
    (typeof input.id !== 'string' || !input.id.trim() || input.id.length > 256 || hasControlCharacter(input.id))
  ) {
    throw new TypeError('submit id is invalid.');
  }
  if (
    input.submittedAt !== undefined &&
    (!Number.isSafeInteger(input.submittedAt) || (input.submittedAt as number) <= 0)
  ) {
    throw new TypeError('submit timestamp is invalid.');
  }
  if (input.retryFailedTurn !== undefined && typeof input.retryFailedTurn !== 'boolean') {
    throw new TypeError('submit retryFailedTurn is invalid.');
  }
  if (input.kickoff !== undefined && typeof input.kickoff !== 'boolean') {
    throw new TypeError('submit kickoff is invalid.');
  }
  const priority = input.priority;
  if (priority !== undefined && priority !== 'now' && priority !== 'next' && priority !== 'later') {
    throw new TypeError('submit priority is invalid.');
  }
  if (
    input.displayText !== undefined &&
    (typeof input.displayText !== 'string' || input.displayText.length > MAX_PROMPT_LENGTH)
  ) {
    throw new TypeError('submit display text is invalid.');
  }
  if (
    input.goalCommand !== undefined &&
    (typeof input.goalCommand !== 'string' || !input.goalCommand.trim() || input.goalCommand.length > MAX_PROMPT_LENGTH)
  ) {
    throw new TypeError('goal command is invalid.');
  }
  return value as DesktopSubmitOptions;
}

export function requiredAbortOptions(value: unknown): DesktopAbortOptions {
  if (value === undefined) return {};
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new TypeError('abort options are invalid.');
  }
  const input = value as Record<string, unknown>;
  requireAllowedKeys(input, ABORT_OPTION_KEYS, 'abort options');
  if (input.restorePrompt !== undefined && typeof input.restorePrompt !== 'boolean') {
    throw new TypeError('abort restorePrompt is invalid.');
  }
  if (input.submissionId !== undefined) {
    requiredString(input.submissionId, 'abort submission id', 1_024);
  }
  return value as DesktopAbortOptions;
}

export function requiredTurnTakeover(value: unknown): DesktopTurnTakeover {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new TypeError('turn takeover is invalid.');
  }
  const input = value as Record<string, unknown>;
  requireAllowedKeys(input, TURN_TAKEOVER_KEYS, 'turn takeover');
  requiredString(input.opId, 'turn takeover op id', 1_024);
  requiredString(input.turnId, 'turn takeover turn id', 1_024);
  requiredString(input.queuedId, 'turn takeover queued id', 1_024);
  return value as DesktopTurnTakeover;
}

export function requiredNewTaskDraft(value: unknown): DesktopNewTaskDraft {
  if (value === undefined) return {};
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new TypeError('new task draft is invalid.');
  }
  validateStructuredValue(value);
  const input = value as Record<string, unknown>;
  requireAllowedKeys(input, NEW_TASK_DRAFT_KEYS, 'new task draft');
  const projectPath = input.projectPath === undefined ? '' : requiredString(input.projectPath, 'projectPath');
  const route = input.route === undefined ? undefined : requiredModelSelection(input.route);
  const workflowId = input.workflowId === undefined ? '' : requiredString(input.workflowId, 'workflowId', 256);
  const orchestrationMode = input.orchestrationMode as DesktopNewTaskDraft['orchestrationMode'];
  if (orchestrationMode !== undefined && !['none', 'focused', 'balanced', 'swarm'].includes(orchestrationMode)) {
    throw new TypeError('orchestrationMode is invalid.');
  }
  let worktree: DesktopNewTaskDraft['worktree'];
  if (input.worktree !== undefined) {
    const value = input.worktree;
    if (!value || typeof value !== 'object' || Array.isArray(value)) throw new TypeError('worktree is invalid.');
    const record = value as Record<string, unknown>;
    requireAllowedKeys(record, new Set(['confirmLarge', 'branch', 'create', 'fromDefault']), 'new task worktree');
    if (record.confirmLarge !== undefined && typeof record.confirmLarge !== 'boolean') {
      throw new TypeError('worktree.confirmLarge must be a boolean.');
    }
    if (record.fromDefault !== undefined && typeof record.fromDefault !== 'boolean') {
      throw new TypeError('worktree.fromDefault must be a boolean.');
    }
    worktree = record.confirmLarge === true ? { confirmLarge: true } : {};
    if (record.fromDefault === true) worktree.fromDefault = true;
    if (record.branch !== undefined) worktree.branch = requiredString(record.branch, 'worktree.branch');
    if (record.create !== undefined) {
      if (typeof record.create !== 'boolean' || !worktree.branch) {
        throw new TypeError('worktree.create requires a branch and must be a boolean.');
      }
      worktree.create = record.create;
    }
  }
  return {
    ...(projectPath ? { projectPath } : {}),
    ...(route ? { route } : {}),
    ...(workflowId ? { workflowId } : {}),
    ...(orchestrationMode !== undefined ? { orchestrationMode } : {}),
    ...(worktree ? { worktree } : {}),
  };
}
