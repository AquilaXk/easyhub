export interface BrowserConsoleArgument {
  type?: string;
  subtype?: string;
  value?: unknown;
  description?: string;
  preview?: {
    description?: string;
    overflow?: boolean;
    properties?: Array<{ name?: string; value?: string }>;
  };
}

export interface FormatConsoleArgumentsOptions {
  /** Applied to EACH argument BEFORE per-arg or total budget truncation so
   *  secrets are never split or leaked across a truncation boundary. */
  sanitize?: (value: string) => string;
  maxArgChars?: number;
  maxTotalChars?: number;
}

const MAX_PREVIEW_PROPERTIES = 12;
const DEFAULT_MAX_ARG_CHARS = 2_000;
const DEFAULT_MAX_TOTAL_CHARS = 4_000;
const HARD_RAW_ARG_CAP = 64_000;

function formatArgument(argument: BrowserConsoleArgument | undefined): string {
  if (!argument) return '';
  if (argument.value !== undefined) {
    if (typeof argument.value === 'string') return argument.value;
    try {
      return JSON.stringify(argument.value) ?? String(argument.value);
    } catch {
      return String(argument.value);
    }
  }
  const preview = argument.preview;
  const properties = preview?.properties?.slice(0, MAX_PREVIEW_PROPERTIES) || [];
  if (properties.length) {
    const body = properties.map((property) => `${property.name}: ${property.value}`).join(', ');
    const overflow = preview?.overflow || (preview?.properties?.length || 0) > properties.length ? ', …' : '';
    const label = preview?.description && preview.description !== 'Object' ? `${preview.description} ` : '';
    return `${label}{${body}${overflow}}`;
  }
  return argument.description || preview?.description || argument.subtype || argument.type || '';
}

export function formatConsoleArguments(
  args: BrowserConsoleArgument[],
  options?: FormatConsoleArgumentsOptions
): string {
  const sanitize = options?.sanitize;
  const maxArgChars = options?.maxArgChars ?? DEFAULT_MAX_ARG_CHARS;
  const maxTotalChars = options?.maxTotalChars ?? DEFAULT_MAX_TOTAL_CHARS;
  const parts: string[] = [];
  let total = 0;
  let truncated = false;
  for (const argument of args) {
    const raw = formatArgument(argument);
    if (!raw) continue;
    // Mask secrets per argument BEFORE applying per-arg or total budget truncation.
    const boundedRaw = raw.length > HARD_RAW_ARG_CAP ? raw.slice(0, HARD_RAW_ARG_CAP) : raw;
    const masked = sanitize ? sanitize(boundedRaw) : boundedRaw;
    const clippedArg = masked.length > maxArgChars ? `${masked.slice(0, maxArgChars)} [truncated]` : masked;
    const separator = parts.length > 0 ? 1 : 0;
    if (total + separator + clippedArg.length > maxTotalChars) {
      const remaining = Math.max(0, maxTotalChars - total - separator);
      if (remaining > 0) parts.push(clippedArg.slice(0, remaining));
      truncated = true;
      break;
    }
    parts.push(clippedArg);
    total += separator + clippedArg.length;
  }
  const joined = parts.join(' ');
  return truncated ? `${joined} [truncated]` : joined;
}

/** Chromium counts lines from zero; a reader counts from one. */
export function formatConsoleSource(url: string, lineNumber?: unknown): string {
  if (!url) return '';
  const line = Number(lineNumber);
  return Number.isFinite(line) ? ` (${url}:${Math.trunc(line) + 1})` : ` (${url})`;
}
