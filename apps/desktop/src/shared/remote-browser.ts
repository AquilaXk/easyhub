import { normalizeBrowserPageControl } from './browser-page-control';
import { MAIN_BROWSER_PAGE_PREFIX } from './contract-browser';
import type {
  DesktopBrowserImportRequest,
  DesktopBrowserPasswordImportCommand,
  DesktopRemoteBrowserControl,
  DesktopRemoteBrowserPageInput,
  DesktopRemoteBrowserStreamOptions,
  DesktopRemoteBrowserViewport,
} from './contract';

/** Encrypted relay push carrying a DesktopRemoteBrowserStreamFrame. */
export const REMOTE_BROWSER_FRAME_EVENT = 'browserRemoteFrame';
/** Encrypted relay push carrying a DesktopBrowserOpenRequest for an agent
 * handoff (explicit reveal) or hide, so paired clients open the same surface. */
export const REMOTE_BROWSER_OPEN_EVENT = 'browserOpenRequested';

/** Encrypted relay push carrying the full DesktopRemoteBrowserTab[] list. */
export const REMOTE_BROWSER_TABS_EVENT = 'browserRemoteTabs';
/** Encrypted relay push carrying a DesktopBrowserImportProgress. */
export const REMOTE_BROWSER_IMPORT_PROGRESS_EVENT = 'browserProfileImportProgress';

/** Chrome on Android: the mobile identity of the host's own Chromium engine. */
export const MOBILE_CHROME_USER_AGENT =
  'Mozilla/5.0 (Linux; Android 14; Pixel 7) ' +
  'AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Mobile Safari/537.36';

/** Desktop-service event carrying a DesktopBrowserOpenRequest to the relay,
 * which forwards it to paired clients as REMOTE_BROWSER_OPEN_EVENT. */
export const BROWSER_OPEN_REQUESTED_DESKTOP_EVENT = 'browser-open-requested';

const MAX_REMOTE_BROWSER_TEXT = 2_000;
const MAX_STREAM_DIMENSION = 4_096;
/** The emulated viewport bounds the pane's own device presets use. */
const MIN_DRIVE_DIMENSION = 200;
const MAX_DRIVE_DIMENSION = 3_840;
const MIN_DRIVE_SCALE = 0.5;
const MAX_DRIVE_SCALE = 4;

/** The viewport a phone pane asks the host for: its content box (CSS px) and
 * device pixel ratio, held inside the emulation bounds; null without a box. */
export function remoteBrowserDriveViewport(
  box: { width: number; height: number } | null | undefined,
  devicePixelRatio: number
): DesktopRemoteBrowserViewport | null {
  if (!box || !(box.width > 0) || !(box.height > 0)) return null;
  const dimension = (value: number) => Math.min(MAX_DRIVE_DIMENSION, Math.max(MIN_DRIVE_DIMENSION, Math.round(value)));
  const ratio = Number.isFinite(devicePixelRatio) && devicePixelRatio > 0 ? devicePixelRatio : 1;
  return {
    width: dimension(box.width),
    height: dimension(box.height),
    deviceScaleFactor: Math.min(MAX_DRIVE_SCALE, Math.max(MIN_DRIVE_SCALE, Math.round(ratio * 1_000) / 1_000)),
  };
}

/** A viewport to emulate, held to the bounds the pane's own presets use. */
function normalizeDriveViewport(input: Record<string, unknown>): DesktopRemoteBrowserViewport {
  const { width, height, deviceScaleFactor } = input;
  const dimension = (value: unknown): value is number =>
    Number.isSafeInteger(value) && Number(value) >= MIN_DRIVE_DIMENSION && Number(value) <= MAX_DRIVE_DIMENSION;
  if (!dimension(width) || !dimension(height)) {
    throw new TypeError('remote browser viewport size is invalid.');
  }
  if (
    typeof deviceScaleFactor !== 'number' ||
    !Number.isFinite(deviceScaleFactor) ||
    deviceScaleFactor < MIN_DRIVE_SCALE ||
    deviceScaleFactor > MAX_DRIVE_SCALE
  ) {
    throw new TypeError('remote browser viewport scale is invalid.');
  }
  return { width, height, deviceScaleFactor };
}

/** Live-view size a client asks for, in device pixels, and a take-over's fit. */
export function normalizeRemoteBrowserStreamOptions(value: unknown): DesktopRemoteBrowserStreamOptions {
  const input = value && typeof value === 'object' ? (value as Record<string, unknown>) : {};
  const dimension = (name: 'maxWidth' | 'maxHeight'): number => {
    const number = input[name];
    if (typeof number !== 'number' || !Number.isFinite(number) || number < 64 || number > MAX_STREAM_DIMENSION) {
      throw new TypeError(`remote browser stream ${name} is invalid.`);
    }
    return Math.round(number);
  };
  const options: DesktopRemoteBrowserStreamOptions = {
    maxWidth: dimension('maxWidth'),
    maxHeight: dimension('maxHeight'),
  };
  if (input.fit === null) {
    // An explicit release of the subscription's take-over.
    options.fit = null;
  } else if (input.fit !== undefined) {
    if (typeof input.fit !== 'object') throw new TypeError('remote browser stream fit is invalid.');
    options.fit = normalizeDriveViewport(input.fit as Record<string, unknown>);
  }
  return options;
}

export function normalizeRemoteBrowserControl(value: unknown): DesktopRemoteBrowserControl {
  if (!value || typeof value !== 'object') {
    throw new TypeError('remote browser control is invalid.');
  }
  const input = value as Record<string, unknown>;
  const type = String(input.type || '');
  if (type === 'navigate') {
    if (typeof input.url !== 'string' || input.url.length < 1 || input.url.length > 4_096) {
      throw new TypeError('remote browser url is invalid.');
    }
    return { type, url: input.url };
  }
  if (type === 'back' || type === 'forward' || type === 'reload' || type === 'stop' || type === 'new-tab') {
    return { type };
  }
  if (type === 'select-tab' || type === 'close-tab') {
    // A session page id, as the local pane's tab controls take.
    if (typeof input.tabId !== 'string' || input.tabId.length > 80 || !/^p\d+$/u.test(input.tabId)) {
      throw new TypeError('remote browser tab id is invalid.');
    }
    return { type, tabId: input.tabId };
  }
  if (type === 'viewport') {
    return { type, ...normalizeDriveViewport(input) };
  }
  if (
    type === 'pointer' ||
    type === 'wheel' ||
    type === 'text' ||
    type === 'key' ||
    type === 'composition' ||
    type === 'composition-end' ||
    type === 'answer-dialog'
  ) {
    if (
      typeof input.documentId !== 'string' ||
      input.documentId.length > 64 ||
      !/^p[1-9]\d*:\d+$/u.test(input.documentId)
    ) {
      throw new TypeError('remote browser document id is invalid.');
    }
    if (
      (type === 'text' || type === 'composition' || type === 'composition-end') &&
      (typeof input.text !== 'string' || input.text.length > MAX_REMOTE_BROWSER_TEXT)
    ) {
      throw new TypeError('remote browser text is invalid.');
    }
    // The local pane's validator owns phases, buttons, modifiers, click counts,
    // bounded coordinates/deltas and dialog answers, so both surfaces admit
    // the same input.
    return normalizeBrowserPageControl(input) as DesktopRemoteBrowserPageInput;
  }
  throw new TypeError(`unknown remote browser control "${type || '(none)'}".`);
}

/** A main-workspace browser page id: the only pages a client may list, open or close. */
export function normalizeRemoteBrowserTabId(value: unknown): string {
  if (
    typeof value !== 'string' ||
    !value.startsWith(MAIN_BROWSER_PAGE_PREFIX) ||
    value.length > 256 ||
    !/^[A-Za-z0-9_-]+$/u.test(value)
  ) {
    throw new TypeError('Browser page is not a main tab page.');
  }
  return value;
}

export function normalizeBrowserHistoryQuery(value: unknown): string {
  if (typeof value !== 'string' || value.length > 500) {
    throw new TypeError('Browser history query is invalid.');
  }
  return value;
}

export function normalizeBrowserCredentialId(value: unknown): string {
  if (typeof value !== 'string' || !/^[a-f0-9]{24}$/.test(value)) {
    throw new TypeError('Stored browser credential id is invalid.');
  }
  return value;
}

const LOCAL_IMPORT_ITEMS: readonly DesktopBrowserImportRequest['items'][number][] = ['passwords', 'history'];
/** A paired client may import history only: a password import copies the host's saved passwords, and nobody at the
 *  host confirms a client's request, so it stays a local act of the desktop's own dialog. Exactly one item, as the
 *  core's check (`browser_validate.rs`) allows. */
const REMOTE_IMPORT_ITEMS: readonly DesktopBrowserImportRequest['items'][number][] = ['history'];
const REMOTE_IMPORT_MAX_ITEMS = 1;

/** The request of the desktop's own dialog (ipc-browser.ts). */
export function normalizeBrowserImportRequest(value: unknown): DesktopBrowserImportRequest {
  return normalizeImportRequest(value, LOCAL_IMPORT_ITEMS, LOCAL_IMPORT_ITEMS.length);
}

/** The request of a paired client (the host's command and remote entries). */
export function normalizeRemoteBrowserImportRequest(value: unknown): DesktopBrowserImportRequest {
  return normalizeImportRequest(value, REMOTE_IMPORT_ITEMS, REMOTE_IMPORT_MAX_ITEMS);
}

const PASSWORD_IMPORT_KINDS: readonly DesktopBrowserPasswordImportCommand['kind'][] = [
  'guide-start',
  'guide-status',
  'open-chrome',
  'pick-file',
  'use-dropped-file',
  'import-file',
  'resolve-conflicts',
  'undo',
  'close',
];
const DROPPED_PATH_MAX_CHARS = 4_096;

/** A step of the desktop's own guided password import (ipc-browser.ts). Only the dialog on this PC sends one. */
export function normalizePasswordImportCommand(value: unknown): DesktopBrowserPasswordImportCommand {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new TypeError('Password import command must be an object.');
  }
  const input = value as Record<string, unknown>;
  const kind = PASSWORD_IMPORT_KINDS.find((candidate) => candidate === input.kind);
  if (!kind) throw new TypeError('Password import step is invalid.');
  if (kind === 'use-dropped-file') {
    const path = input.path;
    if (typeof path !== 'string' || !path || path.length > DROPPED_PATH_MAX_CHARS || path.includes('\0')) {
      throw new TypeError('Dropped file path is invalid.');
    }
    return { kind, path };
  }
  if (kind === 'import-file') {
    if (typeof input.token !== 'string' || !/^[0-9a-f]{32}$/.test(input.token)) {
      throw new TypeError('Password file token is invalid.');
    }
    if (typeof input.deleteAfter !== 'boolean') throw new TypeError('Password file delete choice is invalid.');
    return { kind, token: input.token, deleteAfter: input.deleteAfter };
  }
  if (kind === 'resolve-conflicts') {
    if (typeof input.overwrite !== 'boolean') throw new TypeError('Password conflict choice is invalid.');
    return { kind, overwrite: input.overwrite };
  }
  return { kind } as DesktopBrowserPasswordImportCommand;
}

function normalizeImportRequest(
  value: unknown,
  allowed: readonly DesktopBrowserImportRequest['items'][number][],
  maxItems: number
): DesktopBrowserImportRequest {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new TypeError('Browser import request must be an object.');
  }
  const request = value as Record<string, unknown>;
  const jobId = String(request.jobId || '');
  const sourceId = String(request.sourceId || '');
  const profileId = String(request.profileId || '');
  const items = Array.isArray(request.items) ? request.items.map((item) => String(item)) : [];
  if (!/^[a-zA-Z0-9_-]{8,120}$/.test(jobId)) throw new TypeError('Browser import job id is invalid.');
  if (!sourceId || sourceId.length > 100) throw new TypeError('Browser import source id is invalid.');
  if (!profileId || profileId.length > 200) throw new TypeError('Browser import profile id is invalid.');
  if (
    !items.length ||
    items.length > maxItems ||
    items.some((item) => !(allowed as readonly string[]).includes(item))
  ) {
    throw new TypeError('Browser import items are invalid.');
  }
  return {
    jobId,
    sourceId,
    profileId,
    items: items as DesktopBrowserImportRequest['items'],
    administratorApproved: request.administratorApproved === true,
  };
}

interface RemoteBrowserImageBounds {
  left: number;
  top: number;
  width: number;
  height: number;
}

/** Map a pointer through an object-fit:contain image, rejecting letterbox taps. */
export function remoteBrowserImagePoint(
  bounds: RemoteBrowserImageBounds,
  source: { width: number; height: number },
  client: { x: number; y: number }
): { x: number; y: number } | null {
  if (bounds.width <= 0 || bounds.height <= 0 || source.width <= 0 || source.height <= 0) {
    return null;
  }
  const scale = Math.min(bounds.width / source.width, bounds.height / source.height);
  const width = source.width * scale;
  const height = source.height * scale;
  const left = bounds.left + (bounds.width - width) / 2;
  const top = bounds.top + (bounds.height - height) / 2;
  if (client.x < left || client.x > left + width || client.y < top || client.y > top + height) {
    return null;
  }
  return {
    x: Math.min(source.width, Math.max(0, (client.x - left) / scale)),
    y: Math.min(source.height, Math.max(0, (client.y - top) / scale)),
  };
}
