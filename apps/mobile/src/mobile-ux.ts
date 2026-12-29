// Mobile UX primitives: foldable/tablet layout restoration, touch-keyboard Enter
// newline policy, Android Back overlay stack, side-panel first-tap guard,
// swipe-right suggestion accept gesture, phone light/dark terminal & composer
// themes, separate Copy/Undo touch targets, Markdown default view setting,
// interrupted-read auto-retry, and finger-down dictation binding.

export const FOLDABLE_UNFOLDED_MIN_WIDTH_PX = 600;
export const PHONE_COMPOSER_STATUS_BAR_GAP_PX = 8;
export const MIN_TOUCH_TARGET_PX = 44;

export interface MobileLayoutInput {
  readonly width: number;
  readonly height: number;
  readonly unfolded?: boolean;
  readonly hasTouch?: boolean;
}

export interface MobileLayoutState {
  readonly mode: 'desktop-tablet' | 'phone';
  readonly showSidebar: boolean;
  /** Disable expensive backdrop-filter blur on phone viewports for smooth scrolling. */
  readonly disableBackdropBlur: boolean;
  readonly statusBarComposerGapPx: number;
  /** Studio uses conversation-style layout on phone screens. */
  readonly studioConversationLayout: boolean;
}

/** Restores desktop/tablet layout & sidebar when unfolded or on tablet widths;
 *  enables smooth phone layout optimizations on narrow screens. */
export function resolveMobileLayout(input: MobileLayoutInput): MobileLayoutState {
  const isTabletOrUnfolded = input.unfolded === true || input.width >= FOLDABLE_UNFOLDED_MIN_WIDTH_PX;
  if (isTabletOrUnfolded) {
    return {
      mode: 'desktop-tablet',
      showSidebar: true,
      disableBackdropBlur: false,
      statusBarComposerGapPx: 0,
      studioConversationLayout: false,
    };
  }
  return {
    mode: 'phone',
    showSidebar: false,
    disableBackdropBlur: true,
    statusBarComposerGapPx: PHONE_COMPOSER_STATUS_BAR_GAP_PX,
    studioConversationLayout: true,
  };
}

export interface KeyPressLike {
  readonly key: string;
  readonly shiftKey?: boolean;
  readonly ctrlKey?: boolean;
  readonly metaKey?: boolean;
  readonly isComposing?: boolean;
}

/** Keeps Enter as newline on touch/mobile keyboards (explicit Send button submits);
 *  desktop keyboards keep Enter to send and Shift+Enter for newline. */
export function shouldInsertNewlineOnEnter(event: KeyPressLike, isTouchKeyboard: boolean): boolean {
  if (event.key !== 'Enter' || event.isComposing) return false;
  if (isTouchKeyboard) {
    // Allow Ctrl/Cmd+Enter from an attached hardware keyboard to submit.
    return !(event.ctrlKey || event.metaKey);
  }
  return Boolean(event.shiftKey);
}

/** LIFO stack of active overlays/sheets/panels so Android Back closes the topmost
 *  surface cleanly instead of navigating away or backgrounding the app. */
export class BackLayerStack {
  private readonly layers: Array<{ readonly id: string; readonly close: () => void }> = [];

  get size(): number {
    return this.layers.length;
  }

  topId(): string | null {
    return this.layers.at(-1)?.id ?? null;
  }

  push(id: string, close: () => void): () => void {
    this.remove(id);
    this.layers.push({ id, close });
    return () => this.remove(id);
  }

  remove(id: string): boolean {
    const idx = this.layers.findIndex((layer) => layer.id === id);
    if (idx < 0) return false;
    this.layers.splice(idx, 1);
    return true;
  }

  /** Closes the topmost overlay/sheet and returns true; false when nothing is open. */
  handleBack(): boolean {
    const top = this.layers.pop();
    if (!top) return false;
    top.close();
    return true;
  }

  clear(): void {
    this.layers.length = 0;
  }
}

/** Fixes first tap being ignored after opening a side panel on Android WebView
 *  (caused by lingering focus on an obscured composer/input behind the drawer). */
export function prepareSidePanelFocus(panel: HTMLElement, doc: Document = panel.ownerDocument): void {
  const active = doc.activeElement;
  const htmlElCtor = doc.defaultView?.HTMLElement;
  if (active && htmlElCtor && active instanceof htmlElCtor && !panel.contains(active)) {
    active.blur();
  }
  if (!panel.hasAttribute('tabindex')) panel.setAttribute('tabindex', '-1');
  panel.focus({ preventScroll: true });
}

export interface SwipeAcceptOptions {
  readonly thresholdPx?: number;
  readonly maxVerticalRatio?: number;
  readonly onAccept: () => void;
}

export interface TouchPointLike {
  readonly clientX: number;
  readonly clientY: number;
}

export interface SwipeGestureController {
  onTouchStart(touches: readonly TouchPointLike[]): void;
  onTouchMove(touches: readonly TouchPointLike[]): void;
  onTouchEnd(touches: readonly TouchPointLike[]): boolean;
  onTouchCancel(): void;
}

/** Horizontal swipe-right gesture to accept a next-message suggestion without
 *  interfering with vertical scrolling or pinch gestures. */
export function createSwipeAcceptGesture(options: SwipeAcceptOptions): SwipeGestureController {
  const thresholdPx = options.thresholdPx ?? 48;
  const maxVerticalRatio = options.maxVerticalRatio ?? 0.5;
  let startX = 0;
  let startY = 0;
  let lastX = 0;
  let lastY = 0;
  let tracking = false;
  let cancelled = false;

  return {
    onTouchStart(touches) {
      const pt = touches.length === 1 ? touches[0] : undefined;
      if (!pt) {
        tracking = false;
        cancelled = true;
        return;
      }
      startX = pt.clientX;
      startY = pt.clientY;
      lastX = pt.clientX;
      lastY = pt.clientY;
      tracking = true;
      cancelled = false;
    },

    onTouchMove(touches) {
      const pt = tracking && touches.length === 1 ? touches[0] : undefined;
      if (!pt) {
        tracking = false;
        cancelled = true;
        return;
      }
      lastX = pt.clientX;
      lastY = pt.clientY;
      const dx = lastX - startX;
      const dy = Math.abs(lastY - startY);
      // Abort early if user is scrolling vertically or swiping left.
      if (dx < -12 || (dy > 16 && dy > Math.max(1, dx) * maxVerticalRatio)) {
        tracking = false;
        cancelled = true;
      }
    },

    onTouchEnd(touches) {
      if (!tracking || cancelled) {
        tracking = false;
        return false;
      }
      const pt = touches[0];
      const endX = pt ? pt.clientX : lastX;
      const endY = pt ? pt.clientY : lastY;
      tracking = false;
      const dx = endX - startX;
      const dy = Math.abs(endY - startY);
      if (dx >= thresholdPx && dy <= dx * maxVerticalRatio) {
        options.onAccept();
        return true;
      }
      return false;
    },

    onTouchCancel() {
      tracking = false;
      cancelled = true;
    },
  };
}

export interface PhoneThemeTokens {
  readonly scheme: 'light' | 'dark';
  readonly terminalBg: string;
  readonly terminalFg: string;
  readonly terminalCursor: string;
  readonly composerBg: string;
  readonly composerFg: string;
  readonly composerBorder: string;
}

export const PHONE_THEMES: Readonly<Record<'light' | 'dark', PhoneThemeTokens>> = Object.freeze({
  light: Object.freeze({
    scheme: 'light',
    terminalBg: '#f7f7f7',
    terminalFg: '#1a1a1e',
    terminalCursor: '#111114',
    composerBg: '#ffffff',
    composerFg: '#141417',
    composerBorder: '#dcdce2',
  }),
  dark: Object.freeze({
    scheme: 'dark',
    terminalBg: '#111111',
    terminalFg: '#e9e9e9',
    terminalCursor: '#f5f5f7',
    composerBg: '#181818',
    composerFg: '#e9e9e9',
    composerBorder: '#2c2c32',
  }),
});

export function resolvePhoneThemeTokens(scheme: string | null | undefined): PhoneThemeTokens {
  return scheme === 'light' ? PHONE_THEMES.light : PHONE_THEMES.dark;
}

export interface ComposerTouchAction {
  readonly id: 'copy' | 'undo';
  readonly icon: 'copy' | 'undo-2';
  readonly label: string;
  readonly minTouchTargetPx: number;
}

/** Separate Copy and Undo touch icons with full 44px touch targets. */
export const MOBILE_COMPOSER_ACTIONS: readonly ComposerTouchAction[] = Object.freeze([
  Object.freeze({ id: 'copy', icon: 'copy', label: 'Copy', minTouchTargetPx: MIN_TOUCH_TARGET_PX }),
  Object.freeze({ id: 'undo', icon: 'undo-2', label: 'Undo', minTouchTargetPx: MIN_TOUCH_TARGET_PX }),
]);

export type MarkdownViewMode = 'rendered' | 'source';

export function resolveMarkdownViewDefault(stored: string | null | undefined): MarkdownViewMode {
  return stored === 'source' ? 'source' : 'rendered';
}

export interface RetryInterruptedReadOptions {
  readonly maxRetries?: number;
  readonly delayMs?: number;
  readonly isInterrupted?: (error: unknown) => boolean;
  readonly sleep?: (ms: number) => Promise<void>;
  readonly signal?: AbortSignal;
}

function defaultIsInterrupted(error: unknown): boolean {
  if (!error || typeof error !== 'object') return false;
  const err = error as { code?: unknown; message?: unknown; detail?: { kind?: unknown } };
  if (err.detail?.kind === 'connectionLost') return true;
  if (err.code === 'REMOTE_CONNECTION_INTERRUPTED') return true;
  return /interrupted|connection lost|socket closed/iu.test(String(err.message ?? ''));
}

/** Automatically retries interrupted read operations (bounded) once the link recovers. */
export async function retryInterruptedRead<T>(
  read: () => Promise<T>,
  options: RetryInterruptedReadOptions = {}
): Promise<T> {
  const maxRetries = Math.max(0, options.maxRetries ?? 2);
  const delayMs = Math.max(0, options.delayMs ?? 150);
  const isInterrupted = options.isInterrupted ?? defaultIsInterrupted;
  const sleep = options.sleep ?? ((ms: number) => new Promise<void>((r) => setTimeout(r, ms)));

  let attempt = 0;
  for (;;) {
    try {
      return await read();
    } catch (error) {
      if (attempt >= maxRetries || options.signal?.aborted || !isInterrupted(error)) {
        throw error;
      }
      attempt += 1;
      await sleep(delayMs * attempt);
      if (options.signal?.aborted) throw error;
    }
  }
}

/** Binds dictation recording to pointerdown (finger-down) rather than waiting for click release. */
export function bindDictationFingerDown(
  button: EventTarget,
  handlers: {
    readonly onStart: () => void;
    readonly onStop: () => void;
    readonly onCancel?: () => void;
  }
): () => void {
  let active = false;
  const onDown = (): void => {
    if (active) return;
    active = true;
    handlers.onStart();
  };
  const onUp = (): void => {
    if (!active) return;
    active = false;
    handlers.onStop();
  };
  const onCancel = (): void => {
    if (!active) return;
    active = false;
    (handlers.onCancel ?? handlers.onStop)();
  };
  button.addEventListener('pointerdown', onDown);
  button.addEventListener('pointerup', onUp);
  button.addEventListener('pointercancel', onCancel);
  return () => {
    button.removeEventListener('pointerdown', onDown);
    button.removeEventListener('pointerup', onUp);
    button.removeEventListener('pointercancel', onCancel);
  };
}
