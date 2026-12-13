import { requireAllowedKeys } from '../../shared/capability-request';
import type { DesktopModelCatalogOptions, DesktopModelSelection, ToolApprovalDecision } from '../../shared/contract';
import { IMAGE_TYPES } from '../../shared/image-types.generated';
import { requiredString } from '../../shared/scm-input';

const MODEL_SELECTION_KEYS = new Set([
  'provider',
  'model',
  'effort',
  'fast',
  'autoEffort',
  'effortAuto',
  'modelParameters',
  'contextPercent',
  'contextTokens',
  'fallbacks',
  'onlyIfEmpty',
]);
const MODEL_CATALOG_OPTION_KEYS = new Set(['force', 'refresh', 'quick', 'withCatalogState']);
// A secret value has no key here: it travels only through provideSecretInput.
const TOOL_APPROVAL_KEYS = new Set([
  'approved',
  'reason',
  'answers',
  'reply',
  'response',
  'editedArgs',
  'remember',
  'scope',
]);
const TOOL_APPROVAL_RESPONSES = new Set<string>([
  'approve',
  'deny',
  'edit-and-approve',
  'provide-secret',
  'skip',
  'done',
]);

export function requiredModelSelection(value: unknown): DesktopModelSelection {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new TypeError('model selection is invalid.');
  }
  const selection = value as Record<string, unknown>;
  requireAllowedKeys(selection, MODEL_SELECTION_KEYS, 'model selection');
  const effort = selection.effort;
  const fast = selection.fast;
  const autoEffort = selection.autoEffort;
  const effortAuto = selection.effortAuto;
  const modelParameters = selection.modelParameters;
  const contextPercent = selection.contextPercent;
  const contextTokens = selection.contextTokens;
  const onlyIfEmpty = selection.onlyIfEmpty;
  if (onlyIfEmpty !== undefined && typeof onlyIfEmpty !== 'boolean') {
    throw new TypeError('selection.onlyIfEmpty must be a boolean.');
  }
  if (
    contextTokens !== undefined &&
    (typeof contextTokens !== 'number' || !Number.isSafeInteger(contextTokens) || contextTokens < 1)
  ) {
    throw new TypeError('selection.contextTokens must be a positive integer.');
  }
  if (effort !== undefined && typeof effort !== 'string') {
    throw new TypeError('selection.effort must be a string.');
  }
  if (fast !== undefined && typeof fast !== 'boolean') {
    throw new TypeError('selection.fast must be a boolean.');
  }
  if (autoEffort !== undefined && typeof autoEffort !== 'boolean') {
    throw new TypeError('selection.autoEffort must be a boolean.');
  }
  if (effortAuto !== undefined && typeof effortAuto !== 'boolean') {
    throw new TypeError('selection.effortAuto must be a boolean.');
  }
  if (
    modelParameters !== undefined &&
    (!modelParameters ||
      typeof modelParameters !== 'object' ||
      Array.isArray(modelParameters) ||
      Object.entries(modelParameters).some(([key, option]) => !key || typeof option !== 'string'))
  ) {
    throw new TypeError('selection.modelParameters must be a string map.');
  }
  if (
    contextPercent !== undefined &&
    (typeof contextPercent !== 'number' ||
      !Number.isFinite(contextPercent) ||
      contextPercent < 10 ||
      contextPercent > 100 ||
      contextPercent % 10 !== 0)
  ) {
    throw new TypeError('selection.contextPercent must be a 10-point percentage from 10 to 100.');
  }
  // The Lead's fallback chain: leaf selections only (the runtime checks providers).
  const fallbacks = selection.fallbacks;
  if (fallbacks !== undefined && (!Array.isArray(fallbacks) || fallbacks.length > 16)) {
    throw new TypeError('selection.fallbacks must be an array of model selections.');
  }
  const fallbackSelections = (fallbacks as unknown[] | undefined)?.map((entry) => {
    if (entry && typeof entry === 'object' && Object.hasOwn(entry, 'fallbacks')) {
      throw new TypeError('fallback selections must be leaf selections.');
    }
    return requiredModelSelection(entry);
  });
  return {
    provider: requiredString(selection.provider, 'selection.provider', 256),
    ...(fallbackSelections === undefined ? {} : { fallbacks: fallbackSelections }),
    model: requiredString(selection.model, 'selection.model', 512),
    ...(effort === undefined ? {} : { effort: requiredString(effort, 'selection.effort', 64) }),
    ...(fast === undefined ? {} : { fast }),
    ...(autoEffort === undefined ? {} : { autoEffort }),
    ...(effortAuto === undefined ? {} : { effortAuto }),
    ...(modelParameters === undefined ? {} : { modelParameters: { ...(modelParameters as Record<string, string>) } }),
    ...(contextPercent === undefined ? {} : { contextPercent }),
    ...(contextTokens === undefined ? {} : { contextTokens }),
    ...(onlyIfEmpty === true ? { onlyIfEmpty } : {}),
  };
}

export function requiredModelCatalogOptions(value: unknown): DesktopModelCatalogOptions {
  if (value === undefined) return {};
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new TypeError('model catalog options are invalid.');
  }
  const input = value as Record<string, unknown>;
  for (const [key, option] of Object.entries(input)) {
    if (!MODEL_CATALOG_OPTION_KEYS.has(key) || typeof option !== 'boolean') {
      throw new TypeError('model catalog options are invalid.');
    }
  }
  return input as DesktopModelCatalogOptions;
}

export function requiredToolApprovalDecision(value: unknown): ToolApprovalDecision {
  if (
    !value ||
    typeof value !== 'object' ||
    Array.isArray(value) ||
    typeof (value as ToolApprovalDecision).approved !== 'boolean'
  ) {
    throw new TypeError('decision is invalid.');
  }
  requireAllowedKeys(value as Record<string, unknown>, TOOL_APPROVAL_KEYS, 'decision');
  const decision = value as ToolApprovalDecision;
  if (decision.reason !== undefined && (typeof decision.reason !== 'string' || decision.reason.length > 4_096)) {
    throw new TypeError('decision.reason is invalid.');
  }
  const result: ToolApprovalDecision = { approved: decision.approved, reason: decision.reason };
  if (decision.answers !== undefined) result.answers = requiredQuestionAnswers(decision.answers);
  if (decision.reply !== undefined) {
    if (typeof decision.reply !== 'string' || decision.reply.trim().length > 4_000) {
      throw new TypeError('decision.reply is invalid.');
    }
    result.reply = decision.reply.trim();
  }
  if (decision.response !== undefined) {
    if (!TOOL_APPROVAL_RESPONSES.has(decision.response)) throw new TypeError('decision.response is invalid.');
    result.response = decision.response;
  }
  if (decision.remember !== undefined) {
    if (!['once', 'session', 'agent', 'always'].includes(decision.remember))
      throw new TypeError('decision.remember is invalid.');
    result.remember = decision.remember;
  }
  if (decision.scope !== undefined) {
    if (typeof decision.scope !== 'string' || decision.scope.length > 200) {
      throw new TypeError('decision.scope is invalid.');
    }
    result.scope = decision.scope;
  }
  if (decision.editedArgs !== undefined) {
    const edited = decision.editedArgs as unknown;
    // WHY: Matches ask_user::MAX_FORM_FIELDS (16) so full multi-field forms cross the IPC boundary.
    if (
      !edited ||
      typeof edited !== 'object' ||
      Array.isArray(edited) ||
      Object.keys(edited).length > 16 ||
      Object.values(edited).some((value) => typeof value !== 'string' || value.length > 40_000)
    ) {
      throw new TypeError('decision.editedArgs is invalid.');
    }
    result.editedArgs = { ...(edited as Record<string, string>) };
  }
  return result;
}

function requiredQuestionAnswers(value: unknown): NonNullable<ToolApprovalDecision['answers']> {
  if (!Array.isArray(value) || value.length > 4) throw new TypeError('decision.answers is invalid.');
  return value.map((entry) => {
    if (entry === null) return null;
    if (!entry || typeof entry !== 'object' || Array.isArray(entry))
      throw new TypeError('decision.answers is invalid.');
    requireAllowedKeys(entry as Record<string, unknown>, new Set(['selected', 'text']), 'decision.answers');
    const { selected, text } = entry as { selected?: unknown; text?: unknown };
    if (
      !Array.isArray(selected) ||
      selected.length > 4 ||
      selected.some((label) => typeof label !== 'string' || label.length > 200)
    ) {
      throw new TypeError('decision.answers is invalid.');
    }
    if (text !== undefined && (typeof text !== 'string' || text.length > 4_000)) {
      throw new TypeError('decision.answers is invalid.');
    }
    return text === undefined ? { selected: selected as string[] } : { selected: selected as string[], text };
  });
}

export function requiredExternalUrl(value: unknown): string {
  const input = requiredString(value, 'url', 8_192);
  let url: URL;
  try {
    url = new URL(input);
  } catch {
    throw new TypeError('url is invalid.');
  }
  if (url.protocol !== 'http:' && url.protocol !== 'https:' && url.protocol !== 'mailto:') {
    throw new TypeError('url protocol is unsupported.');
  }
  return url.toString();
}

// The images a transcript can hold are the ones every model provider takes: the generated table's `providerTakes`
// types, each by the extension a file of it is written with.
const ATTACHMENT_IMAGE_EXTENSIONS = new Map<string, string>(
  IMAGE_TYPES.filter((type) => type.providerTakes && type.primary).map((type) => [type.mime, type.extension])
);
const ATTACHMENT_IMAGE_DATA_URL_RE = /^data:([a-z]+\/[a-z0-9.+-]+);base64,([A-Za-z0-9+/]+={0,2})$/i;
const MAX_ATTACHMENT_IMAGE_BYTES = 64 * 1024 * 1024;

/**
 * Transcript attachment chip → OS viewer. Only a base64 data URL carrying a
 * raster image passes: SVG and every other markup-bearing type stay out,
 * because their OS handler can be a browser, which would then run script from
 * a file this process itself just wrote.
 */
export function requiredAttachmentImage(value: unknown): { bytes: Buffer; extension: string } {
  if (typeof value !== 'string') throw new TypeError('image must be a string.');
  const match = ATTACHMENT_IMAGE_DATA_URL_RE.exec(value.trim());
  const extension = match && ATTACHMENT_IMAGE_EXTENSIONS.get(match[1].toLowerCase());
  if (!match || !extension) throw new TypeError('image data URL is unsupported.');
  const bytes = Buffer.from(match[2], 'base64');
  if (bytes.length === 0 || bytes.length > MAX_ATTACHMENT_IMAGE_BYTES) {
    throw new TypeError('image data URL is invalid.');
  }
  return { bytes, extension };
}

/**
 * Filename stem for that temp copy. The submitted name is a label only: it is
 * stripped to word characters, so no separator, extension, or traversal
 * segment from the renderer survives into the path.
 */
export function attachmentImageBaseName(value: unknown): string {
  const label =
    typeof value === 'string'
      ? value
          .replace(/\.[^./\\]*$/, '')
          .replace(/[^\w-]+/g, '-')
          .replace(/^-+|-+$/g, '')
          .slice(0, 60)
      : '';
  return label || 'image';
}

const MAX_DATA_URL_BYTES = 256 * 1024 * 1024;
const MIME_EXTENSIONS = new Map<string, string>([
  ['application/pdf', 'pdf'],
  ['application/json', 'json'],
  ['text/plain', 'txt'],
  ['text/markdown', 'md'],
  ['text/csv', 'csv'],
  // The raster types a provider takes and BMP, each by its written extension.
  ...IMAGE_TYPES.filter((type) => (type.providerTakes || type.extension === 'bmp') && type.primary).map(
    (type): [string, string] => [type.mime, type.extension]
  ),
  ['audio/mpeg', 'mp3'],
  ['video/mp4', 'mp4'],
]);
// Allowlist of inert document, media and plain-text types. Anything else
// (scripts, installers, control-panel items, markup a browser would run) is
// never handed to the OS from a file this process just wrote.
const OPENABLE_ATTACHMENT_EXTENSIONS = new Set([
  // Every image the table knows but markup (SVG), which an OS handler could run.
  ...IMAGE_TYPES.filter((type) => !type.markup).map((type) => type.extension),
  ...['pdf', 'doc', 'docx', 'dot', 'dotx', 'xls', 'xlsx', 'ppt', 'pptx', 'odt', 'ods', 'odp', 'rtf'],
  ...['txt', 'md', 'csv', 'tsv', 'json', 'log', 'yaml', 'yml', 'toml', 'ini'],
  ...['mp3', 'wav', 'ogg', 'flac', 'm4a', 'mp4', 'webm', 'mov', 'mkv'],
]);

/** Decodes a base64 or percent-encoded `data:` URL. */
function decodeDataUrl(value: unknown): { mime: string; bytes: Buffer } {
  if (typeof value !== 'string') throw new TypeError('data URL must be a string.');
  const match = /^data:([^,]*),([\s\S]*)$/i.exec(value.trim());
  if (!match) throw new TypeError('data URL is invalid.');
  const params = match[1].split(';').map((part) => part.trim());
  const mime = (params[0] || 'text/plain').toLowerCase();
  const base64 = params.slice(1).some((part) => part.toLowerCase() === 'base64');
  let bytes: Buffer;
  if (base64) {
    if (!/^[A-Za-z0-9+/\s]*={0,2}\s*$/.test(match[2])) throw new TypeError('data URL is invalid.');
    bytes = Buffer.from(match[2], 'base64');
  } else {
    try {
      bytes = Buffer.from(decodeURIComponent(match[2]), 'utf8');
    } catch {
      throw new TypeError('data URL is invalid.');
    }
  }
  if (bytes.length > MAX_DATA_URL_BYTES) throw new TypeError('data URL is too large.');
  return { mime, bytes };
}

/** Source of "Save link as": an http(s) URL or a data URL. */
export function requiredSaveSource(
  value: unknown
): { kind: 'data'; mime: string; bytes: Buffer } | { kind: 'http'; url: string } {
  const text = requiredString(value, 'source', 64 * 1024 * 1024).trim();
  if (/^data:/i.test(text)) return { kind: 'data', ...decodeDataUrl(text) };
  let url: URL;
  try {
    url = new URL(text);
  } catch {
    throw new TypeError('source is invalid.');
  }
  if (url.protocol !== 'http:' && url.protocol !== 'https:') throw new TypeError('source protocol is unsupported.');
  return { kind: 'http', url: url.toString() };
}

/** A file name safe to offer as a dialog default: no separators or reserved characters. */
export function sanitizedFileName(value: unknown, fallback = 'download'): string {
  const name =
    typeof value === 'string'
      ? value
          // biome-ignore lint/suspicious/noControlCharactersInRegex: control characters are what is stripped.
          .replace(/[\u0000-\u001f<>:"/\\|?*]+/g, '-')
          .replace(/^[\s.-]+|[\s.]+$/g, '')
          .slice(0, 120)
      : '';
  return name || fallback;
}

/** Any attachment → OS app: bytes plus a stem and an extension that cannot launch code. */
export function requiredAttachmentFile(
  dataUrl: unknown,
  name: unknown
): { bytes: Buffer; baseName: string; extension: string } {
  const { mime, bytes } = decodeDataUrl(dataUrl);
  if (bytes.length === 0) throw new TypeError('attachment data URL is empty.');
  const named = typeof name === 'string' ? /\.([A-Za-z0-9]{1,10})$/.exec(name.trim())?.[1].toLowerCase() : undefined;
  const textKind = mime.startsWith('text/') || /^application\/(?:json|xml|x-yaml)$|\+(?:json|xml)$/.test(mime);
  const derived = MIME_EXTENSIONS.get(mime);
  const extension =
    [named, derived].find((candidate) => candidate && OPENABLE_ATTACHMENT_EXTENSIONS.has(candidate)) ||
    (textKind ? 'txt' : undefined);
  if (!extension) throw new TypeError('attachment type cannot be opened.');
  return { bytes, baseName: attachmentImageBaseName(name), extension };
}

export function requiredZoomFactor(value: unknown): number {
  if (typeof value !== 'number' || !Number.isFinite(value) || value < 0.2 || value > 10) {
    throw new TypeError('zoom factor is invalid.');
  }
  return Math.round(value * 100) / 100;
}
