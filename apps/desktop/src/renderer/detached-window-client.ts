// Renderer-side Separate Window Mode coordinator:
// - Detach conversations (with side panels), terminal, browser, Visualize, Studio, Settings
// - Drag-out & drag-back-in transfer payloads
// - Cross-window preference synchronization via BroadcastChannel + localStorage
// - Draft preservation on window close/archive
// - Detached terminal teardown notification when a detached terminal window closes
import { safeLocalStorage } from './local-storage';

export type DetachableSurfaceKind = 'conversation' | 'terminal' | 'browser' | 'visualize' | 'studio' | 'settings';

export interface DetachedWindowDescriptor {
  windowId: string;
  kind: DetachableSurfaceKind;
  targetId: string;
  title: string;
  /** Optional side-panel state carried with a detached conversation. */
  sidePanelView?: string | null;
  terminalId?: string | null;
  /** Optional working directory inherited when detaching a terminal or conversation. */
  cwd?: string | null;
  detachedAt: number;
}

export interface DetachedWindowDragPayload {
  kind: DetachableSurfaceKind;
  targetId: string;
  title: string;
  sidePanelView?: string | null;
  terminalId?: string | null;
  cwd?: string | null;
}

export type CrossWindowSyncMessage =
  | { type: 'pref-sync'; key: string; value: string | null; originId: string }
  | { type: 'dock-back'; payload: DetachedWindowDragPayload; originId: string }
  | { type: 'terminal-closed'; terminalId: string; originId: string }
  | { type: 'draft-preserved'; targetId: string; draft: string; originId: string };

export const DETACHED_WINDOW_MIME = 'application/x-easyhub-detach-window';
export const DETACHED_WINDOWS_STORAGE_KEY = 'easyhub.desktop.detached-windows.v1';
export const PRESERVED_DRAFTS_STORAGE_KEY = 'easyhub.desktop.detached-drafts.v1';
const SYNC_CHANNEL_NAME = 'easyhub-window-sync-v1';
const CHANGE_EVENT = 'easyhub:detached-windows-changed';

const INSTANCE_ID = `win-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`;

function readDescriptors(): DetachedWindowDescriptor[] {
  try {
    const raw = safeLocalStorage()?.getItem(DETACHED_WINDOWS_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as unknown;
    return Array.isArray(parsed)
      ? parsed.filter(
          (entry): entry is DetachedWindowDescriptor =>
            Boolean(entry) &&
            typeof entry === 'object' &&
            typeof (entry as DetachedWindowDescriptor).windowId === 'string' &&
            typeof (entry as DetachedWindowDescriptor).targetId === 'string'
        )
      : [];
  } catch {
    return [];
  }
}

function writeDescriptors(list: DetachedWindowDescriptor[]): void {
  safeLocalStorage()?.setItem(DETACHED_WINDOWS_STORAGE_KEY, JSON.stringify(list));
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new window.Event(CHANGE_EVENT));
  }
}

export function listDetachedWindows(): DetachedWindowDescriptor[] {
  return readDescriptors();
}

export function isDetachedTarget(kind: DetachableSurfaceKind, targetId: string): boolean {
  return readDescriptors().some((entry) => entry.kind === kind && entry.targetId === targetId);
}

/** Build a deep-link query URL for launching a detached window. */
export function buildDetachedWindowUrl(baseHref: string, payload: DetachedWindowDragPayload): string {
  const url = new URL(baseHref);
  url.searchParams.set('detached', '1');
  url.searchParams.set('surface', payload.kind);
  url.searchParams.set('target', payload.targetId);
  if (payload.sidePanelView) url.searchParams.set('sidePanel', payload.sidePanelView);
  if (payload.terminalId) url.searchParams.set('terminalId', payload.terminalId);
  if (payload.cwd?.trim()) url.searchParams.set('cwd', payload.cwd.trim());
  return url.toString();
}

/** Reads the inherited working directory (`cwd`) from a detached window's URL or descriptor. */
export function readDetachedWindowCwd(href?: string): string | null {
  try {
    const rawHref = href ?? (typeof window !== 'undefined' ? window.location?.href : '');
    if (!rawHref) return null;
    const url = new URL(rawHref);
    if (url.searchParams.get('detached') !== '1') return null;
    const fromQuery = url.searchParams.get('cwd')?.trim();
    if (fromQuery) return fromQuery;
    const surface = url.searchParams.get('surface');
    const target = url.searchParams.get('target');
    if (surface && target) {
      const match = readDescriptors().find((entry) => entry.kind === surface && entry.targetId === target);
      if (match?.cwd?.trim()) return match.cwd.trim();
    }
    return null;
  } catch {
    return null;
  }
}

/** Detaches a surface into an independent OS window (or registers it when opened via Electron IPC). */
export function detachSurfaceToWindow(
  payload: DetachedWindowDragPayload,
  opener?: (url: string, payload: DetachedWindowDragPayload) => boolean
): DetachedWindowDescriptor {
  const existing = readDescriptors();
  const windowId = `detached-${payload.kind}-${payload.targetId}-${Date.now().toString(36)}`;
  const descriptor: DetachedWindowDescriptor = {
    windowId,
    kind: payload.kind,
    targetId: payload.targetId,
    title: payload.title,
    sidePanelView: payload.sidePanelView ?? null,
    terminalId: payload.terminalId ?? null,
    cwd: payload.cwd?.trim() || null,
    detachedAt: Date.now(),
  };
  const next = [
    ...existing.filter((entry) => !(entry.kind === payload.kind && entry.targetId === payload.targetId)),
    descriptor,
  ];
  writeDescriptors(next);
  if (typeof window !== 'undefined') {
    const href = window.location?.href || 'http://localhost/';
    const url = buildDetachedWindowUrl(href, payload);
    const handled = opener?.(url, payload) ?? false;
    if (!handled && typeof window.open === 'function') {
      window.open(url, windowId, 'noopener,width=980,height=720');
    }
  }
  return descriptor;
}

/** Docks a detached surface back into the main window and notifies peer windows. */
export function redockSurfaceFromWindow(
  kind: DetachableSurfaceKind,
  targetId: string,
  title = '',
  broadcast: (message: CrossWindowSyncMessage) => void = broadcastCrossWindowMessage
): void {
  const current = readDescriptors();
  const match = current.find((entry) => entry.kind === kind && entry.targetId === targetId);
  writeDescriptors(current.filter((entry) => !(entry.kind === kind && entry.targetId === targetId)));
  broadcast({
    type: 'dock-back',
    originId: INSTANCE_ID,
    payload: {
      kind,
      targetId,
      title: match?.title || title,
      sidePanelView: match?.sidePanelView ?? null,
      terminalId: match?.terminalId ?? null,
      cwd: match?.cwd ?? null,
    },
  });
}

/** Closes a detached window record; if it was a terminal window, triggers terminal termination callback. */
export function handleDetachedWindowClosed(
  windowId: string,
  options: {
    draftText?: string;
    onEndTerminal?: (terminalId: string) => void;
    broadcast?: (message: CrossWindowSyncMessage) => void;
  } = {}
): DetachedWindowDescriptor | null {
  const current = readDescriptors();
  const found = current.find((entry) => entry.windowId === windowId) ?? null;
  if (!found) return null;
  writeDescriptors(current.filter((entry) => entry.windowId !== windowId));
  const send = options.broadcast ?? broadcastCrossWindowMessage;
  if (typeof options.draftText === 'string' && options.draftText.length > 0) {
    preserveDetachedDraft(found.targetId, options.draftText, send);
  }
  if (found.kind === 'terminal') {
    const terminalId = found.terminalId || found.targetId;
    options.onEndTerminal?.(terminalId);
    send({ type: 'terminal-closed', terminalId, originId: INSTANCE_ID });
  }
  return found;
}

/** Preserves draft text when a detached conversation window closes or is archived. */
export function preserveDetachedDraft(
  targetId: string,
  draft: string,
  broadcast: (message: CrossWindowSyncMessage) => void = broadcastCrossWindowMessage
): void {
  const storage = safeLocalStorage();
  if (storage) {
    let map: Record<string, string> = {};
    try {
      const parsed = JSON.parse(storage.getItem(PRESERVED_DRAFTS_STORAGE_KEY) || '{}') as unknown;
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
        map = parsed as Record<string, string>;
      }
    } catch {
      map = {};
    }
    map[targetId] = draft;
    storage.setItem(PRESERVED_DRAFTS_STORAGE_KEY, JSON.stringify(map));
  }
  broadcast({ type: 'draft-preserved', targetId, draft, originId: INSTANCE_ID });
}

export function takePreservedDetachedDraft(targetId: string): string | null {
  const storage = safeLocalStorage();
  if (!storage) return null;
  try {
    const parsed = JSON.parse(storage.getItem(PRESERVED_DRAFTS_STORAGE_KEY) || '{}') as Record<string, unknown>;
    const value = typeof parsed[targetId] === 'string' ? (parsed[targetId] as string) : null;
    if (value !== null) {
      delete parsed[targetId];
      storage.setItem(PRESERVED_DRAFTS_STORAGE_KEY, JSON.stringify(parsed));
    }
    return value;
  } catch {
    return null;
  }
}

/** True when a drag-end pointer dropped outside the current window bounds (detach gesture). */
export function isDragOutsideWindow(
  point: { clientX: number; clientY: number },
  bounds: { width: number; height: number },
  margin = 24
): boolean {
  return (
    point.clientX < -margin ||
    point.clientY < -margin ||
    point.clientX > bounds.width + margin ||
    point.clientY > bounds.height + margin
  );
}

export function broadcastCrossWindowMessage(message: CrossWindowSyncMessage): void {
  if (typeof BroadcastChannel !== 'undefined') {
    try {
      const channel = new BroadcastChannel(SYNC_CHANNEL_NAME);
      channel.postMessage(message);
      channel.close();
    } catch {
      // Ignore BroadcastChannel failures in restricted environments.
    }
  }
}

/** Synchronizes a preference key across open desktop windows. */
export function syncPreferenceAcrossWindows(key: string, value: string | null): void {
  const storage = safeLocalStorage();
  if (storage) {
    if (value === null) storage.removeItem(key);
    else storage.setItem(key, value);
  }
  broadcastCrossWindowMessage({ type: 'pref-sync', key, value, originId: INSTANCE_ID });
}

export function subscribeCrossWindowSync(listener: (message: CrossWindowSyncMessage) => void): () => void {
  if (typeof BroadcastChannel === 'undefined') return () => undefined;
  let channel: BroadcastChannel | null = null;
  try {
    channel = new BroadcastChannel(SYNC_CHANNEL_NAME);
    channel.onmessage = (event: MessageEvent<CrossWindowSyncMessage>) => {
      const data = event.data;
      if (!data || typeof data !== 'object' || data.originId === INSTANCE_ID) return;
      listener(data);
    };
  } catch {
    return () => undefined;
  }
  return () => {
    channel?.close();
  };
}

export function subscribeDetachedWindows(listener: () => void): () => void {
  if (typeof window === 'undefined') return () => undefined;
  const onStorage = (event: StorageEvent) => {
    if (event.key === DETACHED_WINDOWS_STORAGE_KEY) listener();
  };
  window.addEventListener(CHANGE_EVENT, listener);
  window.addEventListener('storage', onStorage);
  return () => {
    window.removeEventListener(CHANGE_EVENT, listener);
    window.removeEventListener('storage', onStorage);
  };
}
