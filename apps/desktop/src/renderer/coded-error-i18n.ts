// Clean-room client-side translator for structured backend error and notice codes.
// Resolves localized user-facing summary + recovery via i18n while preserving
// the original diagnostic body for expandable details.
import { codedErrorCode, displayErrorMessage, withoutErrorTrailer } from '../shared/coded-error';
import { t } from './i18n';

export type CodedErrorSeverity = 'error' | 'warning' | 'info';

export interface TranslatedCodedError {
  code: string;
  summary: string;
  recovery: string;
  severity: CodedErrorSeverity;
  rawDetails: string;
}

interface CodeCatalogEntry {
  severity: CodedErrorSeverity;
  summary: () => string;
  recovery: () => string;
}

const MAX_RAW_DETAILS_LENGTH = 12_000;
const IPC_ENVELOPE_PREFIX_RE = /^Error invoking remote method ['"][^'"]+['"]:\s*/i;
const URL_CREDENTIALS_RE = /\b((?:https?|ssh):\/\/)([^/\s:@]+):([^@\s/]+)@/gi;
const MESSAGE_CODE_RE =
  /(?:\[([A-Z][A-Z0-9_]{2,48})\]|\(([A-Z][A-Z0-9_]{2,48})\)|(?:^|:\s*)([A-Z][A-Z0-9_]{2,48})(?::|\s+-))/g;

const CODE_CATALOG: Readonly<Record<string, CodeCatalogEntry>> = {
  // Storage & filesystem
  ENOSPC: {
    severity: 'error',
    summary: () => t('Disk space is full.'),
    recovery: () => t('Free up disk space, then try again.'),
  },
  EDQUOT: {
    severity: 'error',
    summary: () => t('Disk quota exceeded.'),
    recovery: () => t('Free up space or raise your storage quota, then try again.'),
  },
  EACCES: {
    severity: 'error',
    summary: () => t('Permission denied for this file or folder.'),
    recovery: () => t('Check file permissions, then try again.'),
  },
  EPERM: {
    severity: 'error',
    summary: () => t('Permission denied for this file or folder.'),
    recovery: () => t('Check file permissions, then try again.'),
  },
  ENOENT: {
    severity: 'error',
    summary: () => t('The requested file or folder could not be found.'),
    recovery: () => t('Check the path and try again.'),
  },
  EBUSY: {
    severity: 'warning',
    summary: () => t('The file or resource is currently in use.'),
    recovery: () => t('Close any app using it, then try again.'),
  },
  ENAMETOOLONG: {
    severity: 'error',
    summary: () => t('The file path is too long.'),
    recovery: () => t('Move or rename the target to a shorter path.'),
  },
  EISDIR: {
    severity: 'error',
    summary: () => t('Expected a file, but found a folder.'),
    recovery: () => t('Choose a file instead and try again.'),
  },
  ENOTDIR: {
    severity: 'error',
    summary: () => t('Expected a folder, but found a file.'),
    recovery: () => t('Check the path and try again.'),
  },
  SELECTED_FILE_GRANT_UNAVAILABLE: {
    severity: 'warning',
    summary: () => t('Access to the selected file expired.'),
    recovery: () => t('Pick the file again to grant access.'),
  },
  PROJECT_UNAVAILABLE: {
    severity: 'warning',
    summary: () => t('This project is no longer available.'),
    recovery: () => t('Reopen the project folder and try again.'),
  },

  // Providers, auth & quota
  QUOTA_EXHAUSTED: {
    severity: 'warning',
    summary: () => t('You reached the provider usage quota.'),
    recovery: () => t('Wait for the quota to reset, or switch to another account or model.'),
  },
  AUTH_REQUIRED: {
    severity: 'warning',
    summary: () => t('Sign-in is required to continue.'),
    recovery: () => t('Sign in to the provider account, then try again.'),
  },
  RATE_LIMITED: {
    severity: 'warning',
    summary: () => t('Requests are temporarily rate-limited.'),
    recovery: () => t('Wait a moment, then try again.'),
  },
  CONTEXT_OVERFLOW: {
    severity: 'warning',
    summary: () => t('The request exceeds the model context limit.'),
    recovery: () => t('Compact the conversation, or start a new one.'),
  },

  // Git & Source Control safety
  FORBIDDEN_FORCE_PUSH: {
    severity: 'error',
    summary: () => t('Force-pushing to this branch is blocked.'),
    recovery: () => t('Use a regular push or switch to a feature branch.'),
  },
  STALE_REF: {
    severity: 'warning',
    summary: () => t('The reference is out of date.'),
    recovery: () => t('Refresh or fetch the latest changes, then try again.'),
  },
  MERGE_CONFLICT: {
    severity: 'warning',
    summary: () => t('Merge conflicts must be resolved first.'),
    recovery: () => t('Resolve all conflicted files, then continue.'),
  },
  DIRTY_WORKTREE: {
    severity: 'warning',
    summary: () => t('Uncommitted changes block this Git action.'),
    recovery: () => t('Commit or clean up your local changes, then try again.'),
  },

  // Approvals, Computer Use & Remote
  APPROVAL_DENIED: {
    severity: 'info',
    summary: () => t('The requested action was denied.'),
    recovery: () => t('Review the request and approve it if you want to proceed.'),
  },
  USER_INTERACTED: {
    severity: 'info',
    summary: () => t('Automation paused because you took control.'),
    recovery: () => t('Resume when you are ready for the agent to continue.'),
  },
  REMOTE_DESKTOP_ONLY: {
    severity: 'warning',
    summary: () => t('This setting can only be changed at the host computer.'),
    recovery: () => t('Confirm it directly in the desktop app.'),
  },

  // MCP, tools & documents
  MCP_SPAWN_FAILED: {
    severity: 'error',
    summary: () => t('Failed to start the MCP server.'),
    recovery: () => t('Check the server command, arguments, and runtime path in MCP settings.'),
  },
  MCP_TIMEOUT: {
    severity: 'warning',
    summary: () => t('The MCP server did not respond in time.'),
    recovery: () => t('Check the server status or restart it, then try again.'),
  },
  HWP_ENCRYPTED: {
    severity: 'warning',
    summary: () => t('This HWP document is password-protected.'),
    recovery: () => t('Remove the password or export an unencrypted copy, then try again.'),
  },
  ARCHIVE_LIMIT_EXCEEDED: {
    severity: 'error',
    summary: () => t('The archive exceeds safety size or entry limits.'),
    recovery: () => t('Extract only the needed files and try again.'),
  },

  // Memory, rooms & schedules
  MEMORY_RUNTIME_FAILED: {
    severity: 'error',
    summary: () => t('The memory database failed to start.'),
    recovery: () => t('Review the details, then try again.'),
  },
  MEMORY_RUNTIME_UNSUPPORTED_PATH: {
    severity: 'error',
    summary: () => t('The memory database cannot run in this folder.'),
    recovery: () => t('Choose a local folder with standard filesystem permissions.'),
  },
  ROOM_MEMBER_SWITCHED_OFF: {
    severity: 'warning',
    summary: () => t('The selected bot is switched off.'),
    recovery: () => t('Turn the bot on, then send the message again.'),
  },
  SCHEDULE_NAME_TAKEN: {
    severity: 'warning',
    summary: () => t('Another schedule already uses that name.'),
    recovery: () => t('Choose a different name and try again.'),
  },
  SCHEDULE_RENAME_RUNNING: {
    severity: 'warning',
    summary: () => t('Cannot rename the schedule while it is running.'),
    recovery: () => t('Wait for the run to finish, then try again.'),
  },
  SCHEDULE_RENAME_RELOAD_FAILED: {
    severity: 'warning',
    summary: () => t('The schedule was renamed, but the scheduler failed to reload.'),
    recovery: () => t('Restart the scheduler or try again.'),
  },
  SCHEDULE_RENAME_UNCERTAIN: {
    severity: 'warning',
    summary: () => t('Could not confirm whether the schedule rename finished.'),
    recovery: () => t('Refresh the schedule list to verify.'),
  },
};

export const SUPPORTED_CODED_ERROR_CODES: readonly string[] = Object.freeze(Object.keys(CODE_CATALOG));

function cleanRawDetails(reason: unknown): string {
  if (reason === null || reason === undefined) return '';
  let text = '';
  if (typeof reason === 'string') {
    text = reason;
  } else if (reason instanceof Error) {
    text = displayErrorMessage(reason);
  } else if (typeof reason === 'object') {
    const obj = reason as Record<string, unknown>;
    const candidate = obj.rawDetails ?? obj.details ?? obj.message;
    text = typeof candidate === 'string' ? candidate : displayErrorMessage(reason);
  } else {
    text = String(reason);
  }
  let cleaned = text.replace(/\r\n?/g, '\n').trim();
  for (let pass = 0; pass < 3; pass += 1) {
    const next = cleaned
      .replace(IPC_ENVELOPE_PREFIX_RE, '')
      .replace(/^Error:\s*/i, '')
      .trim();
    if (next === cleaned) break;
    cleaned = next;
  }
  cleaned = cleaned.replace(URL_CREDENTIALS_RE, '$1[credentials]@');
  if (cleaned.length > MAX_RAW_DETAILS_LENGTH) {
    return `${cleaned.slice(0, MAX_RAW_DETAILS_LENGTH).trimEnd()}\n…`;
  }
  return cleaned;
}

function normalizeKnownCode(candidate: unknown): string | null {
  if (typeof candidate !== 'string') return null;
  const normalized = candidate.trim().toUpperCase();
  return Object.hasOwn(CODE_CATALOG, normalized) ? normalized : null;
}

function codeFromMessage(message: string): string | null {
  if (!message) return null;
  MESSAGE_CODE_RE.lastIndex = 0;
  let match = MESSAGE_CODE_RE.exec(message);
  while (match) {
    const found = normalizeKnownCode(match[1] ?? match[2] ?? match[3]);
    if (found) return found;
    match = MESSAGE_CODE_RE.exec(message);
  }
  return null;
}

/** Extracts a registered structured backend error/notice code, or null if none matches. */
export function extractCodedErrorCode(reason: unknown): string | null {
  if (reason === null || reason === undefined) return null;
  const stripped = withoutErrorTrailer(reason);
  const trailerCode = normalizeKnownCode(codedErrorCode(stripped));
  if (trailerCode) return trailerCode;

  if (typeof stripped === 'object' && stripped !== null) {
    const record = stripped as Record<string, unknown>;
    for (const field of ['code', 'errorCode', 'noticeCode'] as const) {
      const direct = normalizeKnownCode(record[field]);
      if (direct) return direct;
    }
    if (record.cause && record.cause !== stripped) {
      const causeCode = extractCodedErrorCode(record.cause);
      if (causeCode) return causeCode;
    }
  }

  return codeFromMessage(cleanRawDetails(stripped));
}

/** Translates a structured coded error/notice via i18n while keeping raw diagnostic text.
 *  Returns null when `reason` carries no registered code. */
export function translateCodedError(reason: unknown): TranslatedCodedError | null {
  const code = extractCodedErrorCode(reason);
  if (!code) return null;
  const entry = CODE_CATALOG[code];
  const rawDetails = cleanRawDetails(withoutErrorTrailer(reason));
  return {
    code,
    summary: entry.summary(),
    recovery: entry.recovery(),
    severity: entry.severity,
    rawDetails,
  };
}

/** Formats any failure for UI display: uses the localized coded translation when
 *  recognized, or falls back cleanly while always preserving raw diagnostic text. */
export function formatCodedErrorMessage(
  reason: unknown,
  fallbackSummary?: string
): {
  code: string | null;
  summary: string;
  recovery: string;
  severity: CodedErrorSeverity;
  rawDetails: string;
} {
  const translated = translateCodedError(reason);
  if (translated) return translated;
  const rawDetails = cleanRawDetails(withoutErrorTrailer(reason));
  return {
    code: null,
    summary: fallbackSummary || rawDetails || t('Something went wrong.'),
    recovery: '',
    severity: 'error',
    rawDetails,
  };
}
