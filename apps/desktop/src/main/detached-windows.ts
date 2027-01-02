import type { Display, Rectangle } from 'electron';
import { clampBoundsToWorkArea } from './window-state';

export const DETACHED_WINDOW_KINDS = [
  'conversation',
  'terminal',
  'browser',
  'visualize',
  'studio',
  'settings',
] as const;

export type DetachedWindowKind = (typeof DETACHED_WINDOW_KINDS)[number];

export const DETACHED_PREFERENCE_SYNC_CHANNEL = 'easyhub:detached-preference-sync';

const DEFAULT_DETACHED_BOUNDS: Readonly<
  Record<DetachedWindowKind, { width: number; height: number; minWidth: number; minHeight: number }>
> = Object.freeze({
  conversation: { width: 1120, height: 780, minWidth: 540, minHeight: 420 },
  terminal: { width: 920, height: 620, minWidth: 420, minHeight: 300 },
  browser: { width: 1160, height: 800, minWidth: 520, minHeight: 400 },
  visualize: { width: 1080, height: 760, minWidth: 480, minHeight: 360 },
  studio: { width: 1180, height: 820, minWidth: 560, minHeight: 420 },
  settings: { width: 880, height: 720, minWidth: 520, minHeight: 440 },
});

export interface DetachedWindowSpec {
  readonly kind: DetachedWindowKind;
  readonly targetId: string;
  readonly title?: string;
  /** Optional side panels detached alongside a conversation window. */
  readonly sidePanels?: readonly string[];
  /** Optional terminal identifier for terminal windows. */
  readonly terminalId?: string;
  /** Optional working directory inherited by detached terminal/conversation windows. */
  readonly cwd?: string;
  /** Optional conversation/session ID for draft preservation on close/archive. */
  readonly sessionId?: string;
  /** Requested screen bounds (clamped to the matching monitor workArea). */
  readonly bounds?: Partial<Rectangle>;
}

export interface ManagedWindowLike {
  readonly id: number;
  isDestroyed(): boolean;
  isMinimized?(): boolean;
  restore?(): void;
  show?(): void;
  focus(): void;
  close(): void;
  once(event: 'closed', listener: () => void): unknown;
  readonly webContents?: {
    isDestroyed(): boolean;
    send(channel: string, payload: unknown): void;
  };
}

export interface ScreenLike {
  getDisplayMatching(rect: Rectangle): Pick<Display, 'workArea'>;
  getPrimaryDisplay(): Pick<Display, 'workArea'>;
}

export interface DetachedWindowRecord {
  readonly key: string;
  readonly kind: DetachedWindowKind;
  readonly targetId: string;
  readonly windowId: number;
  readonly sidePanels: readonly string[];
  readonly terminalId: string | null;
  readonly cwd: string | null;
  readonly sessionId: string | null;
  readonly window: ManagedWindowLike;
}

export interface DetachedDraftPreserveContext {
  readonly windowId: number;
  readonly kind: DetachedWindowKind;
  readonly targetId: string;
  readonly sessionId: string | null;
  readonly reason: 'close' | 'archive' | 'dispose';
}

export interface DetachedWindowManagerOptions {
  readonly screen: ScreenLike;
  readonly createWindow: (spec: DetachedWindowSpec, clampedBounds: Partial<Rectangle>) => ManagedWindowLike;
  /** Returns all open app windows (e.g. main + server + detached) for preference sync. */
  readonly getAllWindows?: () => readonly ManagedWindowLike[];
  /** Invoked cleanly when a detached terminal window closes so its terminal session ends. */
  readonly onTerminalWindowClosed?: (terminalId: string, windowId: number) => void | Promise<void>;
  /** Invoked when a detached window closes or archives so drafts are preserved. */
  readonly onDraftPreserve?: (context: DetachedDraftPreserveContext) => void | Promise<void>;
  /** Invoked when a detached window is docked back into the main window. */
  readonly onDockBack?: (record: DetachedWindowRecord) => void;
  readonly onError?: (event: string, error: unknown) => void;
}

export function isDetachedWindowKind(value: unknown): value is DetachedWindowKind {
  return typeof value === 'string' && (DETACHED_WINDOW_KINDS as readonly string[]).includes(value);
}

export function detachedWindowKey(kind: DetachedWindowKind, targetId: string): string {
  return `${kind}:${targetId}`;
}

/**
 * Clamps detached window bounds safely against the matching monitor's workArea (or primary display when
 * coordinates are absent or invalid), guaranteeing the detached window is always visible across multi-monitor setups.
 */
export function resolveDetachedWindowBounds(
  kind: DetachedWindowKind,
  requested: Partial<Rectangle> | undefined,
  screenLike: ScreenLike
): Partial<Rectangle> {
  const defaults = DEFAULT_DETACHED_BOUNDS[kind];
  const width =
    typeof requested?.width === 'number' && Number.isFinite(requested.width) && requested.width > 0
      ? Math.round(requested.width)
      : defaults.width;
  const height =
    typeof requested?.height === 'number' && Number.isFinite(requested.height) && requested.height > 0
      ? Math.round(requested.height)
      : defaults.height;
  const hasPosition =
    typeof requested?.x === 'number' &&
    Number.isFinite(requested.x) &&
    typeof requested?.y === 'number' &&
    Number.isFinite(requested.y);

  const probeRect: Rectangle = {
    x: hasPosition ? Math.round(requested.x as number) : 0,
    y: hasPosition ? Math.round(requested.y as number) : 0,
    width,
    height,
  };

  const display = hasPosition ? screenLike.getDisplayMatching(probeRect) : screenLike.getPrimaryDisplay();
  const workArea = display?.workArea ?? screenLike.getPrimaryDisplay().workArea;

  return clampBoundsToWorkArea(
    hasPosition ? probeRect : { width, height },
    workArea,
    defaults.minWidth,
    defaults.minHeight
  );
}

/**
 * Broadcasts a preference update payload to every live window's webContents.
 * Optionally excludes the originating window ID to prevent echo loops.
 */
export function broadcastPreferenceSync(
  windows: readonly ManagedWindowLike[],
  patch: Record<string, unknown>,
  options: { excludeWindowId?: number; channel?: string } = {}
): number {
  const channel = options.channel ?? DETACHED_PREFERENCE_SYNC_CHANNEL;
  let delivered = 0;
  for (const win of windows) {
    if (!win || win.isDestroyed()) continue;
    if (options.excludeWindowId !== undefined && win.id === options.excludeWindowId) continue;
    const contents = win.webContents;
    if (!contents || contents.isDestroyed()) continue;
    try {
      contents.send(channel, patch);
      delivered += 1;
    } catch {
      // Window closed mid-broadcast; continue delivering to remaining windows.
    }
  }
  return delivered;
}

export class DetachedWindowManager {
  private readonly recordsByKey = new Map<string, DetachedWindowRecord>();
  private readonly recordsByWindowId = new Map<number, DetachedWindowRecord>();
  private readonly finalizedWindowIds = new Set<number>();

  constructor(private readonly options: DetachedWindowManagerOptions) {}

  get size(): number {
    return this.recordsByKey.size;
  }

  list(): DetachedWindowRecord[] {
    return [...this.recordsByKey.values()];
  }

  getByKey(kind: DetachedWindowKind, targetId: string): DetachedWindowRecord | undefined {
    return this.recordsByKey.get(detachedWindowKey(kind, targetId));
  }

  getByWindowId(windowId: number): DetachedWindowRecord | undefined {
    return this.recordsByWindowId.get(windowId);
  }

  /**
   * Opens a detached OS window for the requested target, or focuses the existing detached window
   * if the same `(kind, targetId)` is already open.
   */
  open(spec: DetachedWindowSpec): DetachedWindowRecord {
    const key = detachedWindowKey(spec.kind, spec.targetId);
    const existing = this.recordsByKey.get(key);
    if (existing && !existing.window.isDestroyed()) {
      if (existing.window.isMinimized?.()) existing.window.restore?.();
      existing.window.show?.();
      existing.window.focus();
      return existing;
    }
    if (existing) {
      this.removeRecord(existing);
    }

    const clampedBounds = resolveDetachedWindowBounds(spec.kind, spec.bounds, this.options.screen);
    const win = this.options.createWindow(spec, clampedBounds);
    const record: DetachedWindowRecord = {
      key,
      kind: spec.kind,
      targetId: spec.targetId,
      windowId: win.id,
      sidePanels: spec.sidePanels ? [...spec.sidePanels] : [],
      terminalId: spec.kind === 'terminal' ? (spec.terminalId ?? spec.targetId) : null,
      cwd: typeof spec.cwd === 'string' && spec.cwd.trim() ? spec.cwd.trim() : null,
      sessionId: spec.sessionId ?? (spec.kind === 'conversation' ? spec.targetId : null),
      window: win,
    };

    this.recordsByKey.set(key, record);
    this.recordsByWindowId.set(win.id, record);
    win.once('closed', () => {
      this.finalizeRecord(record, 'close');
    });
    return record;
  }

  /** Notifies draft preservation before archiving a detached conversation window and closes it. */
  archive(kind: DetachedWindowKind, targetId: string): boolean {
    const record = this.recordsByKey.get(detachedWindowKey(kind, targetId));
    if (!record) return false;
    this.finalizeRecord(record, 'archive');
    if (!record.window.isDestroyed()) {
      try {
        record.window.close();
      } catch (error) {
        this.options.onError?.('detached-window-archive-close', error);
      }
    }
    return true;
  }

  /** Docks a detached window back into the primary shell and closes its OS window. */
  dockBack(kind: DetachedWindowKind, targetId: string): boolean {
    const record = this.recordsByKey.get(detachedWindowKey(kind, targetId));
    if (!record) return false;
    // Mark finalized before closing so docking a terminal back does NOT terminate the live terminal.
    this.finalizedWindowIds.add(record.windowId);
    this.removeRecord(record);
    try {
      this.options.onDockBack?.(record);
    } catch (error) {
      this.options.onError?.('detached-window-dock-back', error);
    }
    if (!record.window.isDestroyed()) {
      try {
        record.window.close();
      } catch (error) {
        this.options.onError?.('detached-window-dock-close', error);
      }
    }
    return true;
  }

  /** Broadcasts a preference patch across all tracked detached windows (plus any windows returned by `getAllWindows`). */
  syncPreferences(patch: Record<string, unknown>, excludeWindowId?: number): number {
    const seen = new Map<number, ManagedWindowLike>();
    for (const win of this.options.getAllWindows?.() ?? []) {
      if (win && !win.isDestroyed()) seen.set(win.id, win);
    }
    for (const record of this.recordsByKey.values()) {
      if (!record.window.isDestroyed()) seen.set(record.windowId, record.window);
    }
    return broadcastPreferenceSync([...seen.values()], patch, { excludeWindowId });
  }

  /** Cleanly closes all detached windows during app quit and fires terminal/draft hooks once per window. */
  disposeAll(): void {
    const snapshot = [...this.recordsByKey.values()];
    for (const record of snapshot) {
      this.finalizeRecord(record, 'dispose');
      if (!record.window.isDestroyed()) {
        try {
          record.window.close();
        } catch (error) {
          this.options.onError?.('detached-window-dispose-close', error);
        }
      }
    }
    this.recordsByKey.clear();
    this.recordsByWindowId.clear();
  }

  private removeRecord(record: DetachedWindowRecord): void {
    if (this.recordsByKey.get(record.key) === record) this.recordsByKey.delete(record.key);
    if (this.recordsByWindowId.get(record.windowId) === record) this.recordsByWindowId.delete(record.windowId);
  }

  private finalizeRecord(record: DetachedWindowRecord, reason: 'close' | 'archive' | 'dispose'): void {
    if (this.finalizedWindowIds.has(record.windowId)) return;
    this.finalizedWindowIds.add(record.windowId);
    this.removeRecord(record);

    if (record.kind === 'conversation' || record.sessionId !== null) {
      try {
        void Promise.resolve(
          this.options.onDraftPreserve?.({
            windowId: record.windowId,
            kind: record.kind,
            targetId: record.targetId,
            sessionId: record.sessionId,
            reason,
          })
        ).catch((error: unknown) => this.options.onError?.('detached-window-draft-preserve', error));
      } catch (error) {
        this.options.onError?.('detached-window-draft-preserve', error);
      }
    }

    if (record.kind === 'terminal' && record.terminalId) {
      try {
        void Promise.resolve(this.options.onTerminalWindowClosed?.(record.terminalId, record.windowId)).catch(
          (error: unknown) => this.options.onError?.('detached-window-terminal-close', error)
        );
      } catch (error) {
        this.options.onError?.('detached-window-terminal-close', error);
      }
    }
  }
}
