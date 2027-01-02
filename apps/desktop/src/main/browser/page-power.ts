import type { WebContents } from 'electron';

import type { BrowserSessionRegistry } from './session-registry';
import { BACKGROUND_PAGE_IDLE_MS, backgroundPageIdle, FINISHED_TURN_PAGE_IDLE_MS } from './tab-policy';

export interface ScrollPosition {
  x: number;
  y: number;
}

export type RestPreservationReason = 'audio' | 'webrtc' | 'pip' | null;

type PowerGuest = Pick<
  WebContents,
  'isDestroyed' | 'isOffscreen' | 'setBackgroundThrottling' | 'startPainting' | 'stopPainting' | 'invalidate'
> & {
  isCurrentlyAudible?(): boolean;
};

export function createBrowserPagePower<T extends PowerGuest>(host: {
  isDisplayed(guest: T): boolean;
  /** Skip throttling/painting updates while a page is tearing down. */
  isTearingDown?(guest: T): boolean;
  /** Active audio playback prevents resting a hidden view. Defaults to `guest.isCurrentlyAudible?.()`. */
  hasActiveAudio?(guest: T): boolean;
  /** Active WebRTC or media capture call prevents resting a hidden view. */
  hasActiveMediaCall?(guest: T): boolean;
  /** Active Picture-in-Picture prevents resting a hidden view. */
  isInPictureInPicture?(guest: T): boolean;
  /** Snapshot scroll coordinates right before resting a hidden view. */
  captureScrollPosition?(guest: T): ScrollPosition | null | Promise<ScrollPosition | null>;
  /** Restore previously captured scroll coordinates when waking a rested view. */
  restoreScrollPosition?(guest: T, position: ScrollPosition): void | Promise<void>;
  /** Optional lifecycle hooks fired when a hidden view enters or leaves rest. */
  onRest?(guest: T): void;
  onWake?(guest: T): void;
}) {
  const driving = new Map<T, number>();
  const running = new WeakMap<T, boolean>();
  const stoppedAt = new WeakMap<T, number>();
  const savedScroll = new WeakMap<T, ScrollPosition>();

  const isActive = (guest: T) => host.isDisplayed(guest) || (driving.get(guest) ?? 0) > 0;

  function preservationReason(guest: T): RestPreservationReason {
    try {
      if (guest.isDestroyed()) return null;
      const audible = host.hasActiveAudio ? host.hasActiveAudio(guest) : Boolean(guest.isCurrentlyAudible?.());
      if (audible) return 'audio';
      if (host.hasActiveMediaCall?.(guest)) return 'webrtc';
      if (host.isInPictureInPicture?.(guest)) return 'pip';
    } catch {
      /* teardown race */
    }
    return null;
  }

  function snapshotScrollForRest(guest: T): void {
    if (!host.captureScrollPosition) return;
    try {
      const captured = host.captureScrollPosition(guest);
      if (captured && typeof (captured as Promise<ScrollPosition | null>).then === 'function') {
        void (captured as Promise<ScrollPosition | null>)
          .then((pos) => {
            if (pos && !guest.isDestroyed() && running.get(guest) === false) {
              savedScroll.set(guest, { x: pos.x, y: pos.y });
            }
          })
          .catch(() => undefined);
      } else if (captured) {
        savedScroll.set(guest, { x: (captured as ScrollPosition).x, y: (captured as ScrollPosition).y });
      }
    } catch {
      /* scroll capture failed during teardown */
    }
  }

  function restoreScrollOnWake(guest: T): void {
    const position = savedScroll.get(guest);
    if (!position || !host.restoreScrollPosition) return;
    savedScroll.delete(guest);
    try {
      void Promise.resolve(host.restoreScrollPosition(guest, position)).catch(() => undefined);
    } catch {
      /* scroll restore failed during teardown */
    }
  }

  /** Bring the page's throttling and painting in line with whether anything
   *  displays, drives, or preserves media on it. Idempotent. Skips teardown races cleanly. */
  function refresh(guest: T): void {
    if (guest.isDestroyed() || host.isTearingDown?.(guest)) return;
    const run = isActive(guest) || preservationReason(guest) !== null;
    const previous = running.get(guest);
    if (previous === run) return;
    running.set(guest, run);
    if (!run) {
      stoppedAt.set(guest, Date.now());
      snapshotScrollForRest(guest);
    }
    try {
      guest.setBackgroundThrottling(!run);
      if (guest.isOffscreen()) {
        if (run) {
          guest.startPainting();
          guest.invalidate();
        } else {
          guest.stopPainting();
        }
      }
      if (!run) {
        host.onRest?.(guest);
      } else if (previous === false) {
        restoreScrollOnWake(guest);
        host.onWake?.(guest);
      }
    } catch {
      // Teardown can destroy the guest mid-refresh.
    }
  }

  return {
    refresh,
    isActive,
    /** Whether the hidden view is currently rested/throttled. */
    isResting: (guest: T) => running.get(guest) === false,
    /** Active audio, WebRTC/media call, or PiP keeping a hidden view awake, or null. */
    preservationReason,
    /** Last scroll position captured before resting this view, if any. */
    savedScrollPosition: (guest: T) => savedScroll.get(guest),
    /** Whether an agent command is driving the page, shown or not. */
    isDriven: (guest: T) => (driving.get(guest) ?? 0) > 0,
    /** A new page counts as used now; it settles once nothing uses it. */
    track(guest: T): void {
      stoppedAt.set(guest, Date.now());
      refresh(guest);
    },
    /** When the page was last displayed or driven (now while it still is). */
    lastActiveAt(guest: T): number {
      return isActive(guest) || preservationReason(guest) !== null ? Date.now() : (stoppedAt.get(guest) ?? 0);
    },
    /** Run the page unthrottled until the returned release is called. */
    drive(guest: T): () => void {
      driving.set(guest, (driving.get(guest) ?? 0) + 1);
      refresh(guest);
      let released = false;
      return () => {
        if (released) return;
        released = true;
        const remaining = (driving.get(guest) ?? 1) - 1;
        if (remaining > 0) driving.set(guest, remaining);
        else driving.delete(guest);
        refresh(guest);
      };
    },
  };
}

/** Unload every idle session that holds nothing. Only host-side facts are
 *  read, so a hung renderer cannot hold the pass up. */
export function reclaimIdleUserSessions<T extends PowerGuest>(host: {
  sessions: BrowserSessionRegistry;
  power: Pick<ReturnType<typeof createBrowserPagePower<T>>, 'isActive' | 'lastActiveAt'>;
  isBackgroundBusy(sessionId: string, name: string): boolean;
  /** The page of `sessionId` holds what a reload loses: unfinished work
   *  (host-state's `holdsUnfinishedWork`) or audible/WebRTC/PiP media. */
  holdsPage(guest: T, sessionId: string): boolean;
  /** Optional explicit check for active audio, WebRTC/media calls, or PiP. */
  hasPreservedMedia?(guest: T, sessionId: string): boolean;
  /** The session has a download in progress. */
  downloading(sessionId: string): boolean;
  unload(sessionId: string): void;
  now?: number;
}): void {
  const { sessions, power, now = Date.now() } = host;
  for (const sessionId of sessions.sessionIds()) {
    const background = [...sessions.backgroundPages(sessionId)].filter(([, page]) => !page.guest.isDestroyed());
    const pages = [...sessions.visibleGuests(sessionId), ...background.map(([, page]) => page.guest)] as unknown as T[];
    if (!pages.length) continue;
    // A turn that ended moments ago is usually continued by the next message.
    const finishedAt = sessions.turnFinishedAt(sessionId);
    if (finishedAt !== undefined && !backgroundPageIdle(finishedAt, now, FINISHED_TURN_PAGE_IDLE_MS)) continue;
    if (background.some(([name]) => host.isBackgroundBusy(sessionId, name))) continue;
    if (background.some(([, page]) => page.opener && !page.opener.isDestroyed())) continue;
    if (host.downloading(sessionId)) continue;
    const idleMs = sessions.turnLive(sessionId) ? BACKGROUND_PAGE_IDLE_MS : FINISHED_TURN_PAGE_IDLE_MS;
    if (
      pages.some(
        (guest) =>
          power.isActive(guest) ||
          host.holdsPage(guest, sessionId) ||
          Boolean(guest.isCurrentlyAudible?.()) ||
          Boolean(host.hasPreservedMedia?.(guest, sessionId)) ||
          !backgroundPageIdle(power.lastActiveAt(guest), now, idleMs)
      )
    ) {
      continue;
    }
    host.unload(sessionId);
  }
}
