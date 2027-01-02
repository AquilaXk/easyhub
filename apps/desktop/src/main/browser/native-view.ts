import type { BrowserWindow, WebContents } from 'electron';
import { browserEditingKey } from '../../shared/browser-input-policy';
import { agentInputInFlight } from './agent-input';
import { createFocusSpamGuard, type FocusSpamGuard } from './focus-guard';
import type { ScrollPosition } from './page-power';
import { browserPageView, browserPageWindow } from './page-window';

/** Parked page windows sit here, outside every display. */
const PARK_POSITION = -32_000;

/** The key events among them; only those that edit text count as typing. */
const TYPING_INPUT = new Set<string>(['rawKeyDown', 'keyDown']);

/** Deliberate gestures that take a page over from the agent: presses, keys,
 *  wheel and touchpad/touch scrolling, and touches. */
const TAKEOVER_INPUT = new Set<string>([
  'mouseDown',
  'mouseWheel',
  'rawKeyDown',
  'keyDown',
  'gestureScrollBegin',
  'gestureTapDown',
  'touchStart',
]);

export interface BrowserNativeRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

interface BrowserNativeViewHost {
  shell: BrowserWindow;
  currentGuest(sessionId: string): WebContents | null;
  /** A person pressed, dragged, scrolled or typed on a presented page. */
  humanInput(guest: WebContents, typing: boolean): void;
  /** Optional app-shortcut handoff when a reserved shell chord is pressed inside
   *  an adopted native browser view. */
  onAppShortcut?(input: Electron.Input): boolean;
  /** Optional diagnostic sink when native view permanently falls back to screenshot mode. */
  onFallback?(reason: string): void;
  /** True when active audio, WebRTC/media calls, or PiP must keep a parked view awake. */
  hasPreservedMedia?(guest: WebContents): boolean;
  /** Snapshot scroll coordinates before resting a parked view. */
  captureScrollPosition?(guest: WebContents): ScrollPosition | null | Promise<ScrollPosition | null>;
  /** Restore scroll coordinates after waking a rested view. */
  restoreScrollPosition?(guest: WebContents, position: ScrollPosition): void | Promise<void>;
  /** Optional hooks invoked when a parked native view rests or wakes. */
  onRest?(guest: WebContents): void;
  onWake?(guest: WebContents): void;
  /** Optional focus-spam guard protecting repeated shell focus transitions. */
  focusGuard?: FocusSpamGuard<string>;
}

/** App-level shortcuts that belong to the EasyHub shell (command palette, sidebar,
 *  settings, fullscreen toggle) and must be handed off from an adopted native view. */
export function isAppReservedShortcut(
  input: Pick<Electron.Input, 'type' | 'key' | 'control' | 'meta' | 'shift' | 'alt'>
): boolean {
  if (input.type !== 'keyDown') return false;
  if (input.key === 'F11') return true;
  const mod = Boolean(input.control || input.meta);
  if (!mod || input.alt) return false;
  const key = String(input.key || '').toLowerCase();
  if (input.shift && key === 'p') return true;
  if (!input.shift && (key === 'k' || key === ',' || key === '\\')) return true;
  return false;
}

export function createBrowserNativeViews(host: BrowserNativeViewHost) {
  const { shell } = host;
  const focusGuard = host.focusGuard ?? createFocusSpamGuard<string>();
  /** Each session's shown page and where, in shell content DIPs. */
  const presented = new Map<string, { guest: WebContents; bounds: BrowserNativeRect }>();
  /** Named suspension reasons (fullscreen, approvals, dialogs, drags): while
   *  non-empty, native views stay parked so shell overlays paint unobstructed. */
  const suspensions = new Set<string>();
  /** Hidden native views currently rested (throttled) and their saved scroll coordinates. */
  const rested = new WeakSet<WebContents>();
  const savedScroll = new WeakMap<WebContents, ScrollPosition>();
  /** Permanent fallback to screenshot mode if native view initialization fails. */
  let permanentlyDisabled = false;
  const adopted = (guest: WebContents) => {
    const view = browserPageView(guest);
    return view && !shell.isDestroyed() && shell.contentView.children.includes(view) ? view : null;
  };

  function isMediaPreserved(guest: WebContents): boolean {
    try {
      if (guest.isDestroyed()) return false;
      if (typeof guest.isCurrentlyAudible === 'function' && guest.isCurrentlyAudible()) return true;
      return Boolean(host.hasPreservedMedia?.(guest));
    } catch {
      return false;
    }
  }

  function applyRestState(guest: WebContents): void {
    if (guest.isDestroyed()) return;
    if (isMediaPreserved(guest)) {
      rested.delete(guest);
      try {
        guest.setBackgroundThrottling?.(false);
      } catch {
        /* teardown race */
      }
      return;
    }
    if (!rested.has(guest)) {
      rested.add(guest);
      if (host.captureScrollPosition) {
        try {
          const captured = host.captureScrollPosition(guest);
          if (captured && typeof (captured as Promise<ScrollPosition | null>).then === 'function') {
            void (captured as Promise<ScrollPosition | null>)
              .then((pos) => {
                if (pos && !guest.isDestroyed() && rested.has(guest)) {
                  savedScroll.set(guest, { x: pos.x, y: pos.y });
                }
              })
              .catch(() => undefined);
          } else if (captured) {
            savedScroll.set(guest, { x: (captured as ScrollPosition).x, y: (captured as ScrollPosition).y });
          }
        } catch {
          /* teardown race */
        }
      }
      try {
        guest.setBackgroundThrottling?.(true);
      } catch {
        /* teardown race */
      }
      host.onRest?.(guest);
    }
  }

  function wakeFromRest(guest: WebContents): void {
    if (guest.isDestroyed()) return;
    const wasRested = rested.delete(guest);
    try {
      guest.setBackgroundThrottling?.(false);
    } catch {
      /* teardown race */
    }
    if (!wasRested) return;
    const pos = savedScroll.get(guest);
    if (pos) {
      savedScroll.delete(guest);
      if (host.restoreScrollPosition) {
        try {
          void Promise.resolve(host.restoreScrollPosition(guest, pos)).catch(() => undefined);
        } catch {
          /* teardown race */
        }
      }
    }
    host.onWake?.(guest);
  }

  function focusShellSafely(reason: string): void {
    if (shell.isDestroyed() || shell.webContents.isDestroyed()) return;
    focusGuard.requestFocus(reason, () => {
      if (!shell.isDestroyed() && !shell.webContents.isDestroyed()) shell.webContents.focus();
    });
  }

  function disablePermanently(reason: string): void {
    if (permanentlyDisabled) return;
    permanentlyDisabled = true;
    try {
      parkAll();
    } catch {
      presented.clear();
    }
    host.onFallback?.(reason);
  }

  /** Return a page to its window, off every display. A hidden native window
   *  commits a new renderer (a cross-site navigation) without frames — in the
   *  app it then drew once a second, stalling the agent and the pixel
   *  display. So a page window is never hidden: from creation on it is shown,
   *  unfocusable, far outside the desktop, and as a tool window never listed
   *  in Alt+Tab or the taskbar. */
  function park(guest: WebContents): void {
    const owner = guest.isDestroyed() ? null : browserPageWindow(guest);
    const view = owner && browserPageView(guest);
    if (!owner || !view || owner.isDestroyed()) return;
    try {
      if (adopted(guest)) {
        // Keyboard focus must not stay with a page nobody can see.
        if (guest.isFocused()) focusShellSafely('park-return-focus');
        const { width, height } = view.getBounds();
        shell.contentView.removeChildView(view);
        owner.contentView.addChildView(view);
        owner.setContentSize(width, height);
        view.setBounds({ x: 0, y: 0, width, height });
      }
      const [width, height] = owner.getContentSize();
      owner.setBounds({ x: PARK_POSITION, y: PARK_POSITION, width, height });
      if (!owner.isVisible()) owner.showInactive();
      applyRestState(guest);
    } catch {
      /* owner or view destroyed mid-park */
    }
  }

  /** Adopt a presented page into the shell over the pane, or keep it parked
   *  while the shell itself cannot be seen or an overlay holds suspension
   *  (it returns once cleared). Permanent fallback to screenshot mode if
   *  native view adoption/initialization throws. */
  function place({ guest, bounds }: { guest: WebContents; bounds: BrowserNativeRect }): boolean {
    if (permanentlyDisabled) return false;
    const owner = guest.isDestroyed() ? null : browserPageWindow(guest);
    const view = owner && browserPageView(guest);
    if (!owner || !view || shell.isDestroyed() || owner.isDestroyed()) return false;
    if (!shell.isVisible() || shell.isMinimized() || suspensions.size > 0) {
      park(guest);
      return suspensions.size === 0;
    }
    try {
      if (!adopted(guest)) {
        owner.contentView.removeChildView(view);
        shell.contentView.addChildView(view);
      }
      view.setBounds(bounds);
      // The page's window keeps its page size for display reads and restores.
      const [width, height] = owner.getContentSize();
      if (width !== bounds.width || height !== bounds.height) owner.setContentSize(bounds.width, bounds.height);
      wakeFromRest(guest);
      return true;
    } catch (error) {
      disablePermanently(error instanceof Error ? error.message : String(error));
      return false;
    }
  }

  function parkAll(): void {
    for (const { guest } of presented.values()) park(guest);
    presented.clear();
  }

  // A reloading or crashed shell cannot report its pane geometry any more;
  // its pages must not stay painted over whatever it shows next.
  shell.webContents.on('did-start-navigation', (_event, _url, isInPlace, isMainFrame) => {
    if (isMainFrame && !isInPlace) parkAll();
  });
  shell.webContents.on('render-process-gone', parkAll);
  // An adopted page moves and resizes with the shell. A hidden, minimized, or
  // fullscreen-transitioning shell parks it and re-adopts it cleanly.
  const follow = () => {
    if (permanentlyDisabled) return;
    for (const entry of presented.values()) place(entry);
  };
  for (const event of ['show', 'restore', 'hide', 'minimize', 'enter-full-screen', 'leave-full-screen'] as const) {
    shell.on(event as 'show', follow);
  }
  shell.on('enter-html-full-screen' as 'show', () => {
    suspensions.add('html-fullscreen');
    follow();
  });
  shell.on('leave-html-full-screen' as 'show', () => {
    suspensions.delete('html-fullscreen');
    follow();
  });

  return {
    /** False once native view initialization failed and permanently fell back to screenshot mode. */
    isEnabled(): boolean {
      return !permanentlyDisabled;
    },
    /** Clean handoff to shell overlays (fullscreen, approvals, dialogs, drags):
     *  parks any adopted views while active and re-adopts when resumed. */
    suspend(reason: string): void {
      suspensions.add(reason);
      follow();
    },
    resume(reason: string): void {
      if (!suspensions.delete(reason)) return;
      follow();
    },
    /** Show the session's current page at `rect` (shell CSS pixels), or park
     *  it. Returns whether the page is now presented natively. */
    present(sessionId: string, rect: BrowserNativeRect | null): boolean {
      if (permanentlyDisabled) return false;
      const guest = rect ? host.currentGuest(sessionId) : null;
      const previous = presented.get(sessionId);
      presented.delete(sessionId);
      if (previous && (previous.guest !== guest || !rect)) park(previous.guest);
      if (!rect || !guest || guest.isDestroyed() || guest.isOffscreen() || shell.isDestroyed()) return false;
      if (suspensions.size > 0) return false;
      const zoom = shell.webContents.getZoomFactor();
      const entry = {
        guest,
        bounds: {
          x: Math.round(rect.x * zoom),
          y: Math.round(rect.y * zoom),
          width: Math.max(1, Math.round(rect.width * zoom)),
          height: Math.max(1, Math.round(rect.height * zoom)),
        },
      };
      if (!place(entry)) return false;
      presented.set(sessionId, entry);
      return true;
    },
    /** Park a new page at once (see park), attribute native input on it to the
     *  person using it, and hand off app-level shortcuts cleanly to the shell. */
    watch(guest: WebContents): void {
      const trackedView = browserPageView(guest);
      park(guest);
      guest.once('destroyed', () => {
        rested.delete(guest);
        savedScroll.delete(guest);
        for (const [sessionId, entry] of presented) if (entry.guest === guest) presented.delete(sessionId);
        try {
          if (trackedView && !shell.isDestroyed() && shell.contentView.children.includes(trackedView)) {
            shell.contentView.removeChildView(trackedView);
          }
        } catch {
          /* shell or view already torn down */
        }
      });
      guest.on('before-input-event', (event, input) => {
        if (guest.isDestroyed() || !adopted(guest) || !isAppReservedShortcut(input)) return;
        event.preventDefault();
        if (!host.onAppShortcut?.(input) && !shell.isDestroyed() && !shell.webContents.isDestroyed()) {
          focusShellSafely('app-shortcut');
          shell.webContents.sendInputEvent({
            type: 'keyDown',
            keyCode: input.key,
            modifiers: [
              ...(input.control ? (['control'] as const) : []),
              ...(input.meta ? (['meta'] as const) : []),
              ...(input.shift ? (['shift'] as const) : []),
              ...(input.alt ? (['alt'] as const) : []),
            ],
          });
        }
      });
      guest.on('input-event', (_event, input) => {
        if (guest.isDestroyed() || agentInputInFlight(guest)) return;
        const pressed = input.modifiers?.some((modifier) => modifier.endsWith('buttondown'));
        if (TAKEOVER_INPUT.has(input.type) || (input.type === 'mouseMove' && pressed)) {
          const key = (input as { keyCode?: string }).keyCode;
          const chord = input.modifiers?.some((modifier) => modifier === 'control' || modifier === 'meta')
            ? 'control+'
            : '';
          host.humanInput(guest, TYPING_INPUT.has(input.type) && browserEditingKey(`${chord}${key ?? ''}`));
        }
      });
    },
    isResting(guest: WebContents): boolean {
      return rested.has(guest);
    },
    savedScrollPosition(guest: WebContents): ScrollPosition | undefined {
      return savedScroll.get(guest);
    },
    parkAll,
  };
}
