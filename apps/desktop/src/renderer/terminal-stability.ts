/** Terminal stability helpers:
 *  - Replay width resolution & initial pane sizing
 *  - Sticky bottom scroll lock across resize, zoom, and window-move until explicit upward scroll
 *  - Idle & unfocused cursor-blink suppression (zero idle repaints)
 *  - WebGL context-loss text preservation with clean DOM fallback & bounded re-attach
 *  - Windows ConPTY narrow-resize prompt/cursor overlap reconciliation */

export interface TerminalDimensions {
  cols: number;
  rows: number;
}

/** Resolves the width/height at which buffered scrollback output should be
 *  replayed: prefers the recorded PTY/session dimensions on the attach payload,
 *  falling back to the locally persisted view geometry. */
export function resolveReplayDimensions(
  ensured: { cols?: unknown; rows?: unknown } | null | undefined,
  saved: { cols: number; rows: number } | null | undefined
): TerminalDimensions | null {
  const cols = Number(ensured?.cols);
  const rows = Number(ensured?.rows);
  if (Number.isFinite(cols) && cols >= 2 && Number.isFinite(rows) && rows >= 1) {
    return { cols: Math.round(cols), rows: Math.round(rows) };
  }
  if (saved && saved.cols >= 2 && saved.rows >= 1) {
    return { cols: saved.cols, rows: saved.rows };
  }
  return null;
}

/** Keeps terminal scroll locked to the bottom across resize, zoom, and
 *  window-move reflows until the user explicitly scrolls upward. */
export class TerminalScrollLock {
  private locked = true;
  private reflowDepth = 0;
  private savedScrollY = 0;

  get isLocked(): boolean {
    return this.locked;
  }

  get scrollY(): number {
    return this.savedScrollY;
  }

  /** Restore initial lock state (e.g. from persisted viewport state). */
  hydrate(atBottom: boolean, scrollY = 0): void {
    this.locked = atBottom;
    this.savedScrollY = Math.max(0, Math.round(scrollY));
  }

  /** Explicit upward user scroll (wheel deltaY < 0, PageUp, touch drag up). */
  onExplicitScrollUp(viewportY: number): void {
    this.locked = false;
    this.savedScrollY = Math.max(0, Math.round(viewportY));
  }

  /** Typing/input re-anchors the viewport to the bottom. */
  onUserInput(): void {
    this.locked = true;
  }

  /** Suppresses spurious scroll-unlock while a resize, zoom, or window-move
   *  reflow transiently shifts `viewportY` relative to `baseY`. */
  withLayoutReflow<T>(work: () => T): T {
    this.reflowDepth += 1;
    try {
      return work();
    } finally {
      this.reflowDepth = Math.max(0, this.reflowDepth - 1);
    }
  }

  /** Called from xterm's `onScroll` listener. */
  onViewportScroll(viewportY: number, baseY: number): void {
    if (this.reflowDepth > 0) return;
    if (viewportY >= baseY) {
      this.locked = true;
      this.savedScrollY = baseY;
    } else {
      this.locked = false;
      this.savedScrollY = Math.max(0, Math.round(viewportY));
    }
  }

  /** Applies the lock state after a fit/resize/zoom/window-move operation. */
  applyAfterLayout(
    term: {
      scrollToBottom(): void;
      scrollToLine(line: number): void;
      buffer: { active: { baseY: number } };
    },
    explicitRestore?: { atBottom: boolean; scrollY: number } | null
  ): void {
    if (explicitRestore) this.hydrate(explicitRestore.atBottom, explicitRestore.scrollY);
    this.withLayoutReflow(() => {
      if (this.locked) {
        term.scrollToBottom();
        this.savedScrollY = term.buffer.active.baseY;
      } else {
        const clamped = Math.min(this.savedScrollY, term.buffer.active.baseY);
        term.scrollToLine(clamped);
        this.savedScrollY = clamped;
      }
    });
  }
}

export const TERMINAL_CURSOR_IDLE_MS = 5_000;

export interface CursorBlinkTarget {
  options?: { cursorBlink?: boolean };
}

/** Eliminates idle blinking-cursor repaints when the terminal is unfocused,
 *  hidden, inactive, or idle beyond `idleMs`. */
export class TerminalCursorBlinkController {
  private active = false;
  private focused = false;
  private pageVisible = true;
  private windowFocused = true;
  private idle = false;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private disposed = false;

  constructor(
    private readonly target: CursorBlinkTarget,
    private readonly idleMs = TERMINAL_CURSOR_IDLE_MS,
    private readonly setTimeoutFn: (callback: () => void, ms: number) => ReturnType<typeof setTimeout> = (fn, ms) =>
      setTimeout(fn, ms),
    private readonly clearTimeoutFn: (id: ReturnType<typeof setTimeout>) => void = (id) => clearTimeout(id)
  ) {
    this.sync();
  }

  get blinking(): boolean {
    return this.target.options?.cursorBlink === true;
  }

  setActive(active: boolean): void {
    this.active = active;
    if (active) this.noteActivity();
    else this.sync();
  }

  setFocused(focused: boolean): void {
    this.focused = focused;
    if (focused) this.noteActivity();
    else this.sync();
  }

  setPageVisible(visible: boolean): void {
    this.pageVisible = visible;
    if (visible) this.noteActivity();
    else this.sync();
  }

  setWindowFocused(focused: boolean): void {
    this.windowFocused = focused;
    if (focused) this.noteActivity();
    else this.sync();
  }

  /** Records user keystroke or terminal output activity and resets the idle timer. */
  noteActivity(): void {
    if (this.disposed) return;
    this.idle = false;
    this.armIdleTimer();
    this.sync();
  }

  dispose(): void {
    this.disposed = true;
    this.clearIdleTimer();
    this.apply(false);
  }

  private clearIdleTimer(): void {
    if (this.timer !== null) {
      this.clearTimeoutFn(this.timer);
      this.timer = null;
    }
  }

  private armIdleTimer(): void {
    this.clearIdleTimer();
    if (!this.shouldBlinkWithoutIdle() || this.idleMs <= 0) return;
    this.timer = this.setTimeoutFn(() => {
      this.timer = null;
      if (this.disposed) return;
      this.idle = true;
      this.sync();
    }, this.idleMs);
  }

  private shouldBlinkWithoutIdle(): boolean {
    return !this.disposed && this.active && this.focused && this.pageVisible && this.windowFocused;
  }

  private sync(): void {
    const want = this.shouldBlinkWithoutIdle() && !this.idle;
    if (!want) this.clearIdleTimer();
    this.apply(want);
  }

  private apply(value: boolean): void {
    if (this.target.options && this.target.options.cursorBlink !== value) {
      this.target.options.cursorBlink = value;
    }
  }
}

export interface WebglRecoveryAddon {
  onContextLoss(handler: () => void): { dispose(): void };
  clearTextureAtlas?(): void;
  dispose(): void;
}

export interface WebglRecoveryHost<A extends WebglRecoveryAddon = WebglRecoveryAddon> {
  term: {
    rows: number;
    element?: HTMLElement | null;
    loadAddon(addon: A): void;
    refresh(start: number, end: number): void;
  };
  createAddon(): A;
  maxRetries?: number;
}

/** Preserves terminal text across WebGL context loss: immediately disposes the
 *  broken WebGL renderer, repaints the entire viewport on xterm's DOM fallback,
 *  and allows bounded re-attachment on subsequent activation/recovery. */
export class TerminalWebglRecovery<A extends WebglRecoveryAddon = WebglRecoveryAddon> {
  private addon: A | null = null;
  private lossDisposable: { dispose(): void } | null = null;
  private lossCount = 0;
  private permanentlyDisabled = false;
  private readonly maxRetries: number;

  constructor(private readonly host: WebglRecoveryHost<A>) {
    this.maxRetries = host.maxRetries ?? 2;
  }

  get activeAddon(): A | null {
    return this.addon;
  }

  get isPermanentlyDisabled(): boolean {
    return this.permanentlyDisabled;
  }

  get contextLossCount(): number {
    return this.lossCount;
  }

  enable(): boolean {
    if (this.addon || this.permanentlyDisabled || !this.host.term.element) return false;
    let candidate: A;
    try {
      candidate = this.host.createAddon();
    } catch {
      this.permanentlyDisabled = true;
      return false;
    }
    let lossListener: { dispose(): void } | null = null;
    try {
      lossListener = candidate.onContextLoss(() => {
        lossListener?.dispose();
        if (this.lossDisposable === lossListener) this.lossDisposable = null;
        try {
          candidate.dispose();
        } catch {
          /* already released */
        }
        if (this.addon === candidate) this.addon = null;
        this.lossCount += 1;
        if (this.lossCount >= this.maxRetries) {
          this.permanentlyDisabled = true;
        }
        // Immediately repaint on xterm's DOM fallback so all terminal text is preserved.
        try {
          this.host.term.refresh(0, Math.max(0, this.host.term.rows - 1));
        } catch {
          /* terminal disposed */
        }
      });
      this.host.term.loadAddon(candidate);
      this.addon = candidate;
      this.lossDisposable = lossListener;
      return true;
    } catch {
      lossListener?.dispose();
      try {
        candidate.dispose();
      } catch {
        /* load failure */
      }
      this.permanentlyDisabled = true;
      return false;
    }
  }

  /** Drops only the context-loss listener before `term.dispose()` so addon
   *  teardown never triggers a spurious context-loss fallback. */
  detachContextLoss(): void {
    this.lossDisposable?.dispose();
    this.lossDisposable = null;
  }

  /** Releases WebGL intentionally (e.g. tab hidden/unmounted) without counting
   *  against context-loss retries or marking WebGL permanently unavailable. */
  release(): void {
    const current = this.addon;
    this.detachContextLoss();
    this.addon = null;
    if (!current) return;
    try {
      current.dispose();
    } catch {
      /* context already lost */
    }
  }

  /** Re-attempts WebGL attachment after a transient context loss (bounded by maxRetries). */
  reattach(): boolean {
    if (this.addon || this.permanentlyDisabled) return false;
    const attached = this.enable();
    if (attached) {
      this.clearTextureAtlas();
      try {
        this.host.term.refresh(0, Math.max(0, this.host.term.rows - 1));
      } catch {
        /* ignore */
      }
    }
    return attached;
  }

  clearTextureAtlas(): void {
    try {
      this.addon?.clearTextureAtlas?.();
    } catch {
      /* rebuilds lazily */
    }
  }
}

/** Reconciles Windows ConPTY prompt/cursor overlap after narrowing a terminal:
 *  clears stale glyph caches, refreshes the full screen immediately and after
 *  ConPTY's post-resize redraw frame, and keeps bottom scroll lock intact. */
export function reconcileWindowsNarrowResize(params: {
  isWindows: boolean;
  previousCols: number;
  nextCols: number;
  term: {
    rows: number;
    refresh(start: number, end: number): void;
    scrollToBottom(): void;
  };
  clearTextureAtlas?: () => void;
  scrollLocked: boolean;
  scheduleFollowUp?: (callback: () => void) => void;
}): boolean {
  if (!params.isWindows || params.previousCols <= 0 || params.nextCols >= params.previousCols) {
    return false;
  }
  const repaint = () => {
    try {
      params.clearTextureAtlas?.();
      params.term.refresh(0, Math.max(0, params.term.rows - 1));
      if (params.scrollLocked) params.term.scrollToBottom();
    } catch {
      /* disposed mid-repaint */
    }
  };
  repaint();
  params.scheduleFollowUp?.(repaint);
  return true;
}
