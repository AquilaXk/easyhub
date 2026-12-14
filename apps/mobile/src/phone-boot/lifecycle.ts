import {
  beginRemoteConnectionTimeline,
  REMOTE_WAKE_EVENT,
  setRemoteConnectionPhase,
  setRemoteConnectionState,
} from '../../../desktop/src/renderer/remote-connection-state.ts';
import type { ConnectionTimeline } from '../../../desktop/src/renderer/remote-connection-timeline.ts';
import type { RemoteShimContext } from '../../../desktop/src/renderer/remote-shim-state.ts';
import {
  NATIVE_BACKGROUND_EVENT,
  NATIVE_FOREGROUND_EVENT,
  NATIVE_NETWORK_CHANGE_EVENT,
} from '../../../desktop/src/shared/native-app.ts';
import type { PhoneClient } from '../phone-client.ts';
import { WAKE_TRAFFIC_PROOF_MS } from '../relay-session.ts';
import { BACKGROUND_GRACE_MS, type ForegroundGate, isInstalledAppSurface, type PhoneEnv } from './helpers.ts';

export interface PageLifecycleDeps {
  readonly ctx: RemoteShimContext;
  readonly env: PhoneEnv;
  readonly gate: ForegroundGate;
  readonly note: (event: (timeline: ConnectionTimeline) => void) => void;
  readonly getPhone: () => PhoneClient | undefined;
  readonly getDialLink: () => PhoneClient['link'] | undefined;
  readonly currentLink: () => PhoneClient['link'] | undefined;
  readonly isCredentialed: () => boolean;
  readonly isVersionRefused: () => boolean;
  readonly start: () => Promise<PhoneClient>;
  readonly sendLinkChanged: () => void;
}

export interface PageLifecycle {
  readonly isBackground: () => boolean;
  readonly isPresent: () => boolean;
  readonly redialInFront: () => boolean;
  readonly isResyncAfterProbe: () => boolean;
  readonly clearResyncAfterProbe: () => void;
  readonly onConnected: () => void;
  readonly onSocketClosed: () => void;
  readonly resetForPairing: () => void;
  readonly probe: () => void;
  readonly trackPendingSend: (over: AbortSignal, isCurrentGeneration: () => boolean) => void;
}

export function createPageLifecycle(deps: PageLifecycleDeps): PageLifecycle {
  const { ctx, env, gate, note, getPhone, getDialLink, currentLink, isCredentialed, isVersionRefused, start } = deps;
  let graceTimer: ReturnType<typeof setTimeout> | undefined;
  let suspendWhenIdle = false;
  const pendingSends = new Set<AbortSignal>();
  let background = false;
  // A page that was away, or whose connection ended, resyncs on its next wake, and only once the relay
  // has answered that wake's probe (a leg that does not answer is replaced by a connection that syncs on its own).
  let resyncOnWake = false;
  let resyncAfterProbe = false;
  let frozen = false;
  let wasFrozen = false;
  let wasHidden = false;

  const clearBackgroundWait = (): void => {
    clearTimeout(graceTimer);
    graceTimer = undefined;
    suspendWhenIdle = false;
  };

  const suspend = (): void => {
    clearBackgroundWait();
    if (!env.suspendApplies() || ctx.backgroundSuspended) return;
    setRemoteConnectionPhase('background');
    ctx.backgroundSuspended = true;
    resyncOnWake = true;
    setRemoteConnectionState('connecting');
    note((t) => t.released());
    currentLink()?.suspend();
    deps.sendLinkChanged();
  };

  const armBackgroundGrace = (): void => {
    if (graceTimer !== undefined) return;
    graceTimer = setTimeout(() => {
      graceTimer = undefined;
      if (suspendWhenIdle || gate.hidden()) suspend();
    }, BACKGROUND_GRACE_MS);
  };

  const enterBackground = (immediate: boolean): void => {
    wasHidden = true;
    currentLink()?.hidden();
    resyncOnWake = true;
    note((t) => t.away('background'));
    if (!env.suspendApplies() || ctx.backgroundSuspended) return;
    if (!background) {
      background = true;
      getPhone()?.screen?.refresh();
    }
    if (immediate || isInstalledAppSurface()) {
      if (pendingSends.size === 0) {
        suspend();
        return;
      }
      suspendWhenIdle = true;
      armBackgroundGrace();
      return;
    }
    armBackgroundGrace();
  };

  const suspendImmediately = (): void => enterBackground(true);
  const beginBackgroundGrace = (): void => enterBackground(false);

  const probe = (): void => {
    if (isVersionRefused() || gate.hidden() || frozen || ctx.backgroundSuspended) return;
    getPhone()?.link.probe();
  };

  const recycleForNetworkChange = (): void => {
    if (isVersionRefused() || gate.hidden() || frozen || ctx.backgroundSuspended) return;
    resyncOnWake = true;
    if (isCredentialed()) note((t) => t.begin('redial', 'network changed'));
    const phone = getPhone();
    if (!phone) {
      getDialLink()?.wake({ force: true, recycle: 'network changed' });
      gate.release();
      void start().catch(() => undefined);
      return;
    }
    phone.link.wake({ force: true, recycle: 'network changed' });
  };

  const wake = (event?: Event): void => {
    if (isVersionRefused()) return;
    if (event?.type === 'resume') frozen = false;
    if (event?.type !== NATIVE_FOREGROUND_EVENT && gate.hidden()) {
      beginBackgroundGrace();
      return;
    }
    // The network coming back is not a return to front: a suspension that waits for a pending send still follows it.
    if (suspendWhenIdle && event?.type === 'online') return;
    if (frozen) return;
    const wasAway = background || ctx.backgroundSuspended || wasFrozen || wasHidden;
    const phone = getPhone();
    if (event?.type === 'focus' && !wasAway) {
      if (!phone?.link.silentFor(WAKE_TRAFFIC_PROOF_MS)) return;
      const probing = phone.link.probe();
      if (!probing) resyncOnWake = true;
      else if (resyncOnWake) {
        resyncOnWake = false;
        resyncAfterProbe = true;
      }
      return;
    }
    clearBackgroundWait();
    // Recycle straight away only if the socket was actually suspended or the page was frozen; otherwise probe.
    const recycle = wasFrozen || ctx.backgroundSuspended ? 'wake recycle' : undefined;
    wasFrozen = false;
    wasHidden = false;
    if (background) {
      background = false;
      phone?.screen?.refresh();
    }
    if (ctx.backgroundSuspended) beginRemoteConnectionTimeline('wake');
    ctx.backgroundSuspended = false;
    deps.sendLinkChanged();
    const force = event?.type === 'online' || event?.type === REMOTE_WAKE_EVENT;
    if (isCredentialed()) {
      if (wasAway) note((t) => t.begin('return'));
      else if (force && !ctx.connectionReady)
        note((t) => t.begin('redial', event?.type === REMOTE_WAKE_EVENT ? 'manual retry' : 'online'));
    }
    const wakeOptions = recycle ? { force, recycle } : { force };
    if (!phone) {
      // Before the first connection the redial wait (up to 60 s) and a suspension are the link's: a wake releases both.
      getDialLink()?.wake(wakeOptions);
      gate.release();
      void start().catch(() => undefined);
      return;
    }
    const probing = phone.link.wake(wakeOptions);
    if (!probing) resyncOnWake = true;
    else if (resyncOnWake || force) {
      resyncOnWake = false;
      resyncAfterProbe = true;
    }
  };

  document.addEventListener('freeze', () => {
    frozen = true;
    wasFrozen = true;
    resyncOnWake = true;
    note((t) => t.away('frozen'));
    deps.sendLinkChanged();
  });
  document.addEventListener('visibilitychange', wake);
  document.addEventListener('visibilitychange', deps.sendLinkChanged);
  document.addEventListener('resume', wake);
  document.addEventListener('resume', deps.sendLinkChanged);
  window.addEventListener('online', wake);
  window.addEventListener('focus', wake);
  window.addEventListener('pageshow', wake);
  window.addEventListener('pagehide', suspendImmediately);
  window.addEventListener(NATIVE_BACKGROUND_EVENT, suspendImmediately);
  window.addEventListener(NATIVE_FOREGROUND_EVENT, wake);
  window.addEventListener(NATIVE_NETWORK_CHANGE_EVENT, recycleForNetworkChange);
  // Tapping the disconnect overlay runs the same recovery a wake does.
  window.addEventListener(REMOTE_WAKE_EVENT, wake);

  const isPresent = (): boolean => !gate.hidden() && !frozen && !ctx.backgroundSuspended;

  return {
    isBackground: () => background,
    isPresent,
    redialInFront: () => isPresent() && isCredentialed() && !isVersionRefused(),
    isResyncAfterProbe: () => resyncAfterProbe,
    clearResyncAfterProbe: () => {
      resyncAfterProbe = false;
    },
    onConnected: () => {
      // A new leg is unknown to the PC until the screen reporter tells it; each connection states its visibility once.
      background = gate.hidden();
      resyncOnWake = false;
    },
    onSocketClosed: () => {
      resyncOnWake = true;
      resyncAfterProbe = false;
    },
    resetForPairing: () => {
      clearBackgroundWait();
      pendingSends.clear();
    },
    probe,
    trackPendingSend: (over, isCurrentGeneration) => {
      if (over.aborted || !isCurrentGeneration() || pendingSends.has(over)) return;
      pendingSends.add(over);
      over.addEventListener(
        'abort',
        () => {
          if (!pendingSends.delete(over)) return;
          if (suspendWhenIdle && pendingSends.size === 0) suspend();
        },
        { once: true }
      );
    },
  };
}
