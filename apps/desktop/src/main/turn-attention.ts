// Taskbar attention: when the active turn finishes while the
// window is unfocused, flash the taskbar button (Windows/Linux urgency hint)
// or bounce the dock (macOS). Focusing the window clears the signal.
import type { SessionSnapshot } from '../shared/contract';

interface TurnAttentionHooks {
  isFocused(): boolean;
  flashFrame(flag: boolean): void;
  bounceDock?(): unknown;
  cancelBounce?(bounceId: number): void;
  /** This PC's taskbar-flash switch, quiet hours and the session's
   *  conversation mute (notification-decision.ts allowsTaskbarFlash). */
  allows(sessionId: string): boolean;
}

export interface TurnAttention {
  onSnapshot(snapshot: SessionSnapshot): void;
  onFocus(): void;
}

export function turnInProgress(snapshot: SessionSnapshot): boolean {
  if (!snapshot || typeof snapshot !== 'object') return false;
  const state = snapshot as { busy?: unknown; commandBusy?: unknown };
  return Boolean(state.busy || state.commandBusy);
}

export function createTurnAttention(hooks: TurnAttentionHooks): TurnAttention {
  let wasBusy = false;
  let lastSessionId = '';
  let signaled = false;
  let dockBounceId: number | null = null;
  return {
    onSnapshot(snapshot) {
      const sessionId = String(snapshot?.sessionId ?? '');
      const busy = turnInProgress(snapshot);
      const sameSession = !lastSessionId || !sessionId || sessionId === lastSessionId;
      const finished = wasBusy && !busy && sameSession;
      wasBusy = busy;
      lastSessionId = sessionId;
      if (!finished) return;
      let focused = true;
      try {
        focused = hooks.isFocused();
      } catch {
        return;
      }
      if (focused || !hooks.allows(sessionId)) return;
      signaled = true;
      try {
        hooks.flashFrame(true);
      } catch {
        /* window is going away */
      }
      try {
        const bounceResult = hooks.bounceDock?.();
        if (typeof bounceResult === 'number' && Number.isFinite(bounceResult)) {
          dockBounceId = bounceResult;
        }
      } catch {
        /* dock unavailable */
      }
    },
    onFocus() {
      if (!signaled) return;
      signaled = false;
      const bounceId = dockBounceId;
      dockBounceId = null;
      try {
        hooks.flashFrame(false);
      } catch {
        /* window is going away */
      }
      if (bounceId !== null) {
        try {
          hooks.cancelBounce?.(bounceId);
        } catch {
          /* dock unavailable */
        }
      }
    },
  };
}
