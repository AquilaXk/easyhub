// Custom transparent floating panel (`type: 'panel'`) for unsigned macOS builds,
// where macOS NotificationCenter silently drops ad-hoc/unsigned OS Notification toasts.
// Follows the non-focus-stealing `showInactive()` + `setIgnoreMouseEvents(!over, { forward: true })`
// precedent from `desktop-pet-window.ts`.

import { EventEmitter } from 'node:events';
import type { Notification } from 'electron';
import {
  MACOS_NOTIFICATION_AUTO_DISMISS_MS,
  MACOS_NOTIFICATION_MAX_CARDS,
  MACOS_NOTIFICATION_PANEL_HEIGHT,
  MACOS_NOTIFICATION_PANEL_IPC,
  MACOS_NOTIFICATION_PANEL_MARGIN,
  MACOS_NOTIFICATION_PANEL_WIDTH,
  type MacNotificationCardPayload,
  type MacNotificationChimePayload,
  type MacNotificationPanelState,
  type MacNotificationPanelTheme,
} from '../shared/macos-notification-panel';
import {
  clampChimeVolume,
  classifyNotificationTone,
  type NotificationChimeTone,
} from '../shared/notification-chime';
import { boundedNotification } from './connections/server-notifier';

export interface MacNotificationWorkArea {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface MacNotificationPanelBounds {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface MacNotificationPanelWebContents {
  isDestroyed(): boolean;
  send(channel: string, ...args: unknown[]): void;
  ipc: {
    on(channel: string, listener: (event: unknown, ...args: unknown[]) => void): unknown;
    removeListener(channel: string, listener: (event: unknown, ...args: unknown[]) => void): unknown;
  };
}

export interface MacNotificationPanelWindow {
  readonly webContents: MacNotificationPanelWebContents;
  isDestroyed(): boolean;
  isVisible(): boolean;
  destroy(): void;
  hide(): void;
  showInactive(): void;
  setBounds(bounds: MacNotificationPanelBounds): void;
  setIgnoreMouseEvents(ignore: boolean, options?: { forward: boolean }): void;
  setVisibleOnAllWorkspaces(
    visible: boolean,
    options?: { visibleOnFullScreen?: boolean; skipTransformProcessType?: boolean }
  ): void;
  setAlwaysOnTop(flag: boolean, level?: 'floating' | 'normal'): void;
  loadURL(url: string): Promise<void>;
  on(event: 'closed', listener: () => void): unknown;
}

export interface MacNotificationContent {
  readonly title: string;
  readonly body: string;
  readonly tone?: NotificationChimeTone;
}

export type MacNotificationHandle = Pick<Notification, 'on' | 'show' | 'close'> & {
  readonly tone: NotificationChimeTone;
};

/** Escapes HTML special characters so untrusted notification text can never inject markup. */
export function escapeNotificationHtml(text: string): string {
  return String(text ?? '').replace(/[&<>"']/g, (char) => {
    switch (char) {
      case '&':
        return '&amp;';
      case '<':
        return '&lt;';
      case '>':
        return '&gt;';
      case '"':
        return '&quot;';
      case "'":
        return '&#39;';
      default:
        return char;
    }
  });
}

/** Strips unsafe control characters (preserving newlines in body) and enforces EasyHub title/body bounds. */
export function sanitizeNotificationContent(content: MacNotificationContent): {
  title: string;
  body: string;
  tone: NotificationChimeTone;
} {
  // Strip C0 control chars except \n (0x0A) and \t (0x09) to prevent invisible spoofing / NUL truncation.
  const stripControl = (raw: string, allowNewline: boolean): string =>
    String(raw ?? '').replace(allowNewline ? /[\u0000-\u0008\u000B-\u001F\u007F]/g : /[\u0000-\u001F\u007F]/g, ' ');

  const bounded = boundedNotification({
    title: stripControl(content.title, false),
    body: stripControl(content.body, true),
  });
  const tone = content.tone ?? classifyNotificationTone(bounded);
  return { ...bounded, tone };
}

/** Computes the fixed 384x320 top-right panel placement clamped inside the active display work area. */
export function macNotificationPanelBounds(workArea: MacNotificationWorkArea): MacNotificationPanelBounds {
  const x = Math.round(
    Math.max(workArea.x, workArea.x + workArea.width - MACOS_NOTIFICATION_PANEL_WIDTH - MACOS_NOTIFICATION_PANEL_MARGIN)
  );
  const y = Math.round(workArea.y + MACOS_NOTIFICATION_PANEL_MARGIN);
  return {
    x,
    y,
    width: MACOS_NOTIFICATION_PANEL_WIDTH,
    height: MACOS_NOTIFICATION_PANEL_HEIGHT,
  };
}

const PANEL_STYLE = `
:root, :root[data-theme="dark"] {
  color-scheme: dark;
  --surface: rgba(28, 28, 32, 0.94);
  --surface-hover: rgba(38, 38, 44, 0.97);
  --border: rgba(255, 255, 255, 0.14);
  --shadow: 0 10px 28px rgba(0, 0, 0, 0.42), 0 2px 6px rgba(0, 0, 0, 0.28);
  --title: #f5f5f7;
  --body: #c7c7cc;
  --close: #a1a1a6;
  --close-bg-hover: rgba(255, 255, 255, 0.12);
  --close-hover: #ffffff;
  --accent-ok: #5e9eff;
  --accent-error: #ff6b61;
  --ring: #6aa1ff;
}
:root[data-theme="light"] {
  color-scheme: light;
  --surface: rgba(255, 255, 255, 0.96);
  --surface-hover: rgba(248, 248, 250, 0.99);
  --border: rgba(0, 0, 0, 0.12);
  --shadow: 0 10px 28px rgba(0, 0, 0, 0.14), 0 2px 6px rgba(0, 0, 0, 0.08);
  --title: #1d1d1f;
  --body: #48484a;
  --close: #6e6e73;
  --close-bg-hover: rgba(0, 0, 0, 0.07);
  --close-hover: #1d1d1f;
  --accent-ok: #2f6fe4;
  --accent-error: #d93025;
  --ring: #2f6fe4;
}
@media (prefers-color-scheme: light) {
  :root:not([data-theme="dark"]) {
    color-scheme: light;
    --surface: rgba(255, 255, 255, 0.96);
    --surface-hover: rgba(248, 248, 250, 0.99);
    --border: rgba(0, 0, 0, 0.12);
    --shadow: 0 10px 28px rgba(0, 0, 0, 0.14), 0 2px 6px rgba(0, 0, 0, 0.08);
    --title: #1d1d1f;
    --body: #48484a;
    --close: #6e6e73;
    --close-bg-hover: rgba(0, 0, 0, 0.07);
    --close-hover: #1d1d1f;
    --accent-ok: #2f6fe4;
    --accent-error: #d93025;
    --ring: #2f6fe4;
  }
}
* { box-sizing: border-box; }
html, body {
  margin: 0;
  padding: 0;
  width: ${MACOS_NOTIFICATION_PANEL_WIDTH}px;
  height: ${MACOS_NOTIFICATION_PANEL_HEIGHT}px;
  overflow: hidden;
  background: transparent;
  font: 13px/1.42 -apple-system, BlinkMacSystemFont, "SF Pro Text", "Helvetica Neue", system-ui, sans-serif;
  -webkit-font-smoothing: antialiased;
  user-select: none;
}
#notice-stack {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 4px 6px 8px;
  width: 100%;
  height: 100%;
}
.notice-card {
  position: relative;
  display: flex;
  align-items: stretch;
  border-radius: 12px;
  background: var(--surface);
  border: 1px solid var(--border);
  box-shadow: var(--shadow);
  backdrop-filter: blur(18px);
  -webkit-backdrop-filter: blur(18px);
  overflow: hidden;
  transition: background-color 120ms ease, transform 120ms ease;
}
.notice-card:hover {
  background: var(--surface-hover);
}
.notice-accent {
  width: 4px;
  flex: 0 0 4px;
  background: var(--accent-ok);
}
.notice-card.tone-error .notice-accent {
  background: var(--accent-error);
}
.notice-main {
  flex: 1 1 auto;
  min-width: 0;
  border: 0;
  margin: 0;
  padding: 11px 8px 11px 12px;
  background: transparent;
  color: inherit;
  text-align: left;
  font: inherit;
  cursor: pointer;
}
.notice-main:focus-visible, .notice-close:focus-visible {
  outline: 2px solid var(--ring);
  outline-offset: -2px;
  border-radius: 8px;
}
.notice-title {
  color: var(--title);
  font-size: 13px;
  font-weight: 600;
  line-height: 1.35;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.notice-body {
  margin-top: 3px;
  color: var(--body);
  font-size: 12px;
  line-height: 1.4;
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
  overflow-wrap: anywhere;
}
.notice-close {
  flex: 0 0 auto;
  align-self: flex-start;
  width: 26px;
  height: 26px;
  margin: 7px 7px 0 0;
  border: 0;
  border-radius: 7px;
  background: transparent;
  color: var(--close);
  font-size: 16px;
  line-height: 1;
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  justify-content: center;
}
.notice-close:hover {
  background: var(--close-bg-hover);
  color: var(--close-hover);
}
`;

/** Static HTML shell for the floating notification panel; strict CSP forbids inline scripts. */
export function buildMacNotificationPanelHtml(initialTheme: MacNotificationPanelTheme = 'dark'): string {
  const theme = initialTheme === 'light' ? 'light' : 'dark';
  return `<!doctype html><html data-theme="${theme}"><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'"><title>EasyHub notifications</title><style>${PANEL_STYLE}</style></head><body><main id="notice-stack" aria-label="Notifications"></main></body></html>`;
}

export function macNotificationPanelPageUrl(initialTheme: MacNotificationPanelTheme = 'dark'): string {
  return `data:text/html;charset=utf-8,${encodeURIComponent(buildMacNotificationPanelHtml(initialTheme))}`;
}

interface ActiveCard {
  readonly id: string;
  readonly payload: MacNotificationCardPayload;
  readonly emitter: EventEmitter;
  timer: ReturnType<typeof setTimeout> | null;
  closed: boolean;
}

export interface MacNotificationPanelDeps {
  createWindow(bounds: MacNotificationPanelBounds): MacNotificationPanelWindow;
  getDisplayWorkArea(): MacNotificationWorkArea;
  getTheme(): MacNotificationPanelTheme;
  onThemeChanged?(listener: () => void): () => void;
  translate?(key: string): string;
  autoDismissMs?: number;
  setTimeout?: typeof setTimeout;
  clearTimeout?: typeof clearTimeout;
}

export interface MacNotificationPanelManager {
  createNotification(content: MacNotificationContent): MacNotificationHandle;
  playChime(options?: { ok?: boolean; volume?: number }): Promise<'played' | 'suppressed:volume-muted' | 'unsupported'>;
  lastTone(): NotificationChimeTone;
  activeCount(): number;
  dispose(): void;
}

export function createMacNotificationPanelManager(deps: MacNotificationPanelDeps): MacNotificationPanelManager {
  const autoDismissMs = deps.autoDismissMs ?? MACOS_NOTIFICATION_AUTO_DISMISS_MS;
  const scheduleTimer = deps.setTimeout ?? setTimeout;
  const cancelTimer = deps.clearTimeout ?? clearTimeout;

  let panelWindow: MacNotificationPanelWindow | null = null;
  let panelReady = false;
  let loadPromise: Promise<void> | null = null;
  let hovering = false;
  let disposed = false;
  let seq = 0;
  let mostRecentTone: NotificationChimeTone = 'ok';
  const cards: ActiveCard[] = [];
  const pendingChimes: MacNotificationChimePayload[] = [];
  let detachWindowIpc: (() => void) | null = null;

  const isLive = (win: MacNotificationPanelWindow | null): win is MacNotificationPanelWindow =>
    Boolean(win && !win.isDestroyed());

  const currentState = (): MacNotificationPanelState => ({
    theme: deps.getTheme(),
    cards: cards.map((card) => card.payload),
  });

  const pushState = (): void => {
    if (!panelReady || !isLive(panelWindow) || panelWindow.webContents.isDestroyed()) return;
    panelWindow.webContents.send(MACOS_NOTIFICATION_PANEL_IPC.state, currentState());
  };

  const flushPendingChimes = (): void => {
    if (!panelReady || !isLive(panelWindow) || panelWindow.webContents.isDestroyed()) return;
    while (pendingChimes.length > 0) {
      const next = pendingChimes.shift();
      if (next) panelWindow.webContents.send(MACOS_NOTIFICATION_PANEL_IPC.chime, next);
    }
  };

  const hideIfEmpty = (): void => {
    if (cards.length > 0) return;
    hovering = false;
    if (isLive(panelWindow)) {
      panelWindow.setIgnoreMouseEvents(true, { forward: true });
      if (panelWindow.isVisible()) panelWindow.hide();
    }
  };

  const clearCardTimer = (card: ActiveCard): void => {
    if (card.timer !== null) {
      cancelTimer(card.timer);
      card.timer = null;
    }
  };

  const armCardTimer = (card: ActiveCard): void => {
    clearCardTimer(card);
    if (card.closed || hovering || autoDismissMs <= 0) return;
    card.timer = scheduleTimer(() => {
      card.timer = null;
      removeCard(card.id, 'close');
    }, autoDismissMs);
    (card.timer as { unref?: () => void }).unref?.();
  };

  const removeCard = (id: string, event: 'click' | 'close'): void => {
    const index = cards.findIndex((card) => card.id === id);
    if (index < 0) return;
    const [card] = cards.splice(index, 1);
    clearCardTimer(card);
    if (card.closed) return;
    card.closed = true;
    pushState();
    hideIfEmpty();
    card.emitter.emit(event);
  };

  const ensureWindow = (): MacNotificationPanelWindow => {
    if (isLive(panelWindow)) return panelWindow;
    const bounds = macNotificationPanelBounds(deps.getDisplayWorkArea());
    const win = deps.createWindow(bounds);
    panelWindow = win;
    panelReady = false;
    hovering = false;
    win.setAlwaysOnTop(true, 'floating');
    win.setVisibleOnAllWorkspaces(true, {
      visibleOnFullScreen: true,
      skipTransformProcessType: true,
    });
    win.setIgnoreMouseEvents(true, { forward: true });

    const onReady = () => {
      if (panelWindow !== win || disposed) return;
      panelReady = true;
      pushState();
      flushPendingChimes();
      if (cards.length > 0 && isLive(win) && !win.isVisible()) {
        win.showInactive();
      }
    };
    const onHover = (_event: unknown, over: unknown) => {
      if (panelWindow !== win || disposed || !isLive(win)) return;
      const next = over === true;
      hovering = next;
      win.setIgnoreMouseEvents(!next, { forward: true });
      for (const card of cards) {
        if (next) clearCardTimer(card);
        else armCardTimer(card);
      }
    };
    const onClick = (_event: unknown, id: unknown) => {
      if (panelWindow !== win || disposed || typeof id !== 'string') return;
      removeCard(id, 'click');
    };
    const onDismiss = (_event: unknown, id: unknown) => {
      if (panelWindow !== win || disposed || typeof id !== 'string') return;
      removeCard(id, 'close');
    };

    win.webContents.ipc.on(MACOS_NOTIFICATION_PANEL_IPC.ready, onReady);
    win.webContents.ipc.on(MACOS_NOTIFICATION_PANEL_IPC.hover, onHover);
    win.webContents.ipc.on(MACOS_NOTIFICATION_PANEL_IPC.click, onClick);
    win.webContents.ipc.on(MACOS_NOTIFICATION_PANEL_IPC.dismiss, onDismiss);

    detachWindowIpc = () => {
      if (!win.webContents.isDestroyed()) {
        win.webContents.ipc.removeListener(MACOS_NOTIFICATION_PANEL_IPC.ready, onReady);
        win.webContents.ipc.removeListener(MACOS_NOTIFICATION_PANEL_IPC.hover, onHover);
        win.webContents.ipc.removeListener(MACOS_NOTIFICATION_PANEL_IPC.click, onClick);
        win.webContents.ipc.removeListener(MACOS_NOTIFICATION_PANEL_IPC.dismiss, onDismiss);
      }
    };

    win.on('closed', () => {
      if (panelWindow === win) {
        panelWindow = null;
        panelReady = false;
        loadPromise = null;
        detachWindowIpc = null;
      }
    });

    loadPromise = win.loadURL(macNotificationPanelPageUrl(deps.getTheme())).catch(() => {
      if (panelWindow === win) {
        panelReady = false;
        loadPromise = null;
      }
    });
    return win;
  };

  const unsubscribeTheme = deps.onThemeChanged?.(() => {
    pushState();
  });

  return {
    createNotification(content: MacNotificationContent): MacNotificationHandle {
      const sanitized = sanitizeNotificationContent(content);
      const id = `mac-notice-${++seq}`;
      const emitter = new EventEmitter();
      const card: ActiveCard = {
        id,
        payload: {
          id,
          title: sanitized.title,
          body: sanitized.body,
          tone: sanitized.tone,
          dismissLabel: deps.translate?.('Dismiss notification') ?? 'Dismiss notification',
        },
        emitter,
        timer: null,
        closed: false,
      };
      let shown = false;

      const handle: MacNotificationHandle = {
        tone: sanitized.tone,
        on: ((event: string, listener: (...args: unknown[]) => void) => {
          emitter.on(event, listener);
          return handle as unknown as Notification;
        }) as unknown as Notification['on'],
        show() {
          if (disposed || shown || card.closed) return;
          shown = true;
          mostRecentTone = sanitized.tone;
          while (cards.length >= MACOS_NOTIFICATION_MAX_CARDS) {
            const oldest = cards[0];
            if (oldest) removeCard(oldest.id, 'close');
          }
          cards.push(card);
          const win = ensureWindow();
          win.setBounds(macNotificationPanelBounds(deps.getDisplayWorkArea()));
          if (panelReady) {
            pushState();
            win.showInactive();
          }
          armCardTimer(card);
          emitter.emit('show');
        },
        close() {
          if (!shown && !card.closed) {
            card.closed = true;
            emitter.emit('close');
            return;
          }
          removeCard(id, 'close');
        },
      };
      return handle;
    },

    async playChime(options = {}) {
      if (disposed) return 'unsupported';
      const volume = clampChimeVolume(options.volume);
      if (volume === 0) return 'suppressed:volume-muted';
      const payload: MacNotificationChimePayload = {
        ok: options.ok ?? mostRecentTone !== 'error',
        volume,
      };
      ensureWindow();
      if (loadPromise) await loadPromise;
      if (disposed) return 'unsupported';
      if (panelReady && isLive(panelWindow) && !panelWindow.webContents.isDestroyed()) {
        panelWindow.webContents.send(MACOS_NOTIFICATION_PANEL_IPC.chime, payload);
      } else {
        // Cap queued chimes so an unready renderer cannot grow memory unboundedly.
        if (pendingChimes.length >= MACOS_NOTIFICATION_MAX_CARDS) pendingChimes.shift();
        pendingChimes.push(payload);
      }
      return 'played';
    },

    lastTone: () => mostRecentTone,
    activeCount: () => cards.length,

    dispose() {
      if (disposed) return;
      disposed = true;
      unsubscribeTheme?.();
      pendingChimes.length = 0;
      for (const card of [...cards]) {
        removeCard(card.id, 'close');
      }
      detachWindowIpc?.();
      detachWindowIpc = null;
      if (isLive(panelWindow)) {
        panelWindow.destroy();
      }
      panelWindow = null;
      panelReady = false;
      loadPromise = null;
    },
  };
}
