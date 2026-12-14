// The relay web app's connection to the PC, on `phone-client`. Credentials and registration run before the dial, the
// protocol client carries everything after it, and the connection indicator (`data-easyhub-remote-connection` / `-phase`, read by the
// banner and the gates) is driven from the client's status.
import type { ProtocolClient, SessionFold } from '../../../packages/protocol-client/src/index.ts';
import { earlyUiT } from '../../desktop/src/renderer/early-ui-i18n.ts';
import {
  markRemoteDesktopOffline,
  REMOTE_CONNECTION_READY_EVENT,
  remoteConnectionInterruptedError,
  reportRemoteConnectionIssue,
  setRemoteConnectionPhase,
  setRemoteConnectionState,
  setRemoteRedialAt,
} from '../../desktop/src/renderer/remote-connection-state.ts';
import { type ConnectionTimeline, connectionTimeline } from '../../desktop/src/renderer/remote-connection-timeline.ts';
import { revokeMediaKey } from '../../desktop/src/renderer/remote-media-lane.ts';
import { isPcTransportPinned, pinPcTransport } from '../../desktop/src/renderer/remote-saved-pcs.ts';
import {
  REMOTE_SECURE_CHANNEL_READY_EVENT,
  type RemoteShimContext,
} from '../../desktop/src/renderer/remote-shim-state.ts';
import { readRelayPayloadRejection } from '../../desktop/src/shared/remote-payload-limit.ts';
import {
  applyReadyHello,
  BACKGROUND_GRACE_MS,
  closeLabel,
  createForegroundGate,
  createWakeVerifier,
  type PhoneBoot,
  type PhoneEnv,
  registerClient,
} from './phone-boot/helpers.ts';
import { createPageLifecycle } from './phone-boot/lifecycle.ts';
import { peerFlagsOf } from './phone-capabilities.ts';
import { connectPhone, type PhoneClient } from './phone-client.ts';
import { createLaneFeeds, type LaneFeeds } from './phone-lanes.ts';
import { type PhoneConnection, terminalOfClose } from './phone-status.ts';
import { createViewManager, type ViewManager } from './phone-view.ts';

export { BACKGROUND_GRACE_MS, type PhoneBoot, type PhoneEnv };

export function bootPhone(ctx: RemoteShimContext, env: PhoneEnv): PhoneBoot {
  const random = env.random ?? Math.random;
  // The connection's one fault boundary toward whichever recorder it is given: nothing a recorder does reaches the connection.
  const note = (event: (timeline: ConnectionTimeline) => void): void => {
    try {
      const timeline = env.timeline ?? connectionTimeline();
      if (timeline) event(timeline);
    } catch {
      /* the timing is lost, the connection is not */
    }
  };
  let phone: PhoneClient | undefined;
  // The link of a first connection still being dialed: the page lifecycle reaches it before `phone` exists.
  let dialLink: PhoneClient['link'] | undefined;
  const currentLink = (): PhoneClient['link'] | undefined => phone?.link ?? dialLink;
  let starting: Promise<PhoneClient> | undefined;
  let view: ViewManager | undefined;
  let lanes: LaneFeeds | undefined;
  let pendingLanes: Iterable<string> = [];
  const declaredLanes = new Map<string, readonly string[]>();
  const clientListeners = new Set<(client: ProtocolClient<SessionFold>) => void>();
  const pairingResetListeners = new Set<() => void>();
  let pairingGeneration = 0;
  // The pairing whose credential exists with the page in front: no wait is timed before it, so the user's approval never is.
  let credentialedGeneration = -1;
  const credentialed = (): boolean => credentialedGeneration === pairingGeneration;
  // The threads the page itself asked for (`setVisibleSessions`), kept across client replacement and apart from what storage restored.
  let explicitSelection: readonly string[] = [];
  let dial: AbortController | undefined;
  let versionRefused = false;
  const gate = createForegroundGate(() => ctx.backgroundSuspended);
  // Told whenever what a send's answer needs changes (`sendLink`): the page's visibility, freezing and suspension, the link, the
  // pairing, a refused version.
  const sendLinkListeners = new Set<() => void>();
  const sendLinkChanged = (): void => {
    for (const listener of [...sendLinkListeners]) listener();
  };

  let gapGeneration: number | undefined;
  // A relay pong permits the check; only the core's answer can establish that the feeds need no recovery.
  const { wakeView, checking: feedCheckUnderWay } = createWakeVerifier(
    () => view,
    () => lanes,
    () => {
      gapGeneration = pairingGeneration;
      // A missed feed is not repaired by reattaching only the app and thread feeds. Replace the leg so every wanted feed
      // is reattached once, with its own cursor, and no late attach can replace the recovered subscription.
      phone?.link.retire();
    },
    () => note((t) => t.synced())
  );

  const clearMedia = (): void => {
    if (ctx.mediaSid) revokeMediaKey(ctx.mediaSid);
    ctx.mediaSid = null;
  };

  let lifecycle!: ReturnType<typeof createPageLifecycle>;

  const onConnection = (next: PhoneConnection): void => {
    switch (next.state) {
      case 'connecting':
      case 'reconnecting':
        // No connection is ready, and until a host's challenge says otherwise there is no host to read capabilities from.
        ctx.connectionReady = false;
        ctx.peerBrowserWebrtc = 0;
        ctx.peerBrowserFit = null;
        setRemoteConnectionState(next.state);
        return;
      case 'connected':
        note((t) => t.initialized());
        lifecycle.onConnected();
        ctx.connectionReady = true;
        // Connection history is recorded at once, so a first connection that dies before its first sync completes still
        // makes its replacement a reconnection; the notice is told after that replacement syncs (onSynced).
        ctx.pendingReconnectNotification = ctx.everConnected;
        ctx.everConnected = true;
        setRemoteConnectionPhase('sync');
        setRemoteConnectionState('syncing');
        if (!ctx.everPaired) {
          ctx.everPaired = true;
          try {
            localStorage.setItem(ctx.pairingKeys.paired, '1');
          } catch {
            /* no storage */
          }
        }
        if (!ctx.approvalVerificationInFlight) document.getElementById('easyhub-remote-pairing')?.remove();
        window.dispatchEvent(new Event(REMOTE_SECURE_CHANNEL_READY_EVENT));
        return;
      case 'pairing-lost':
        ctx.connectionReady = false;
        note((t) => t.end('pairing lost'));
        ctx.resetApprovalAndAsk(earlyUiT('Your PC disconnected this device.'));
        return;
      case 'update-required':
        ctx.connectionReady = false;
        versionRefused = true;
        note((t) => t.end('update required'));
        sendLinkChanged();
        env.updateRequired(next.reason);
        return;
      case 'closed':
        ctx.connectionReady = false;
        note((t) => t.end('closed'));
    }
  };

  const onSynced = (): void => {
    note((t) => t.synced());
    ctx.restoredVisibleSessionIds = [];
    setRemoteConnectionState('connected');
    window.dispatchEvent(new Event(REMOTE_CONNECTION_READY_EVENT));
    phone?.screen?.synced();
    if (gapGeneration === pairingGeneration) {
      gapGeneration = undefined;
      window.dispatchEvent(new Event('easyhub:remote-state-gap'));
    }
    // Terminal panes can hold PTY ids from the connection that died: told only after the replacement settled.
    if (ctx.pendingReconnectNotification) {
      ctx.pendingReconnectNotification = false;
      window.dispatchEvent(new Event('easyhub:remote-reconnected'));
    }
  };

  const run = async (): Promise<PhoneClient> => {
    const generation = pairingGeneration;
    const assertCurrent = (): void => {
      if (generation !== pairingGeneration) throw remoteConnectionInterruptedError();
    };
    const controller = new AbortController();
    dial = controller;
    const held = Boolean(ctx.token && ctx.e2eePairing);
    await ctx.waitForCredential();
    assertCurrent();
    await gate.untilForeground(assertCurrent);
    credentialedGeneration = generation;
    note((t) => t.begin(held && ctx.everPaired && !ctx.approvalVerificationInFlight ? 'cold' : 'pairing'));
    await registerClient(ctx, gate, random, assertCurrent);
    assertCurrent();
    // A registration that finished after the background grace opens no socket until the page is back.
    await gate.untilForeground(assertCurrent);
    setRemoteConnectionPhase('websocket');
    const connected = await connectPhone({
      deviceId: ctx.deviceId,
      version: env.version,
      ...(env.build ? { build: env.build } : {}),
      pairing: () => {
        if (!ctx.e2eePairing) throw remoteConnectionInterruptedError();
        return ctx.e2eePairing;
      },
      socketUrl: () => ctx.wsUrl(),
      // Called only when the connector parked no socket to take over: the open that is starting is a new dial. One that
      // cannot make its socket has none to report a close: it ends here, and its error goes on as it was.
      createSocket: (url) => {
        if (generation === pairingGeneration) note((t) => t.created());
        try {
          return env.createSocket(url);
        } catch (error) {
          if (generation === pairingGeneration) note((t) => t.closed('open failed', lifecycle.redialInFront()));
          throw error;
        }
      },
      visible: () => !gate.hidden(),
      linked: (link) => {
        if (generation === pairingGeneration) dialLink = link;
      },
      ...(env.webrtc ? { webrtc: env.webrtc } : {}),
      minimumMode: () => (isPcTransportPinned(ctx.deviceId) ? 'transport' : 'legacy'),
      transportNegotiated: (enabled) => {
        if (enabled) pinPcTransport(ctx.deviceId);
      },
      ...(env.now ? { now: env.now } : {}),
      random,
      signal: controller.signal,
      onConnection: (state) => {
        if (generation === pairingGeneration) onConnection(state);
      },
      onClose: (code, reason, info) => {
        if (generation !== pairingGeneration) return;
        clearMedia();
        lifecycle.onSocketClosed();
        ctx.limits.resetLearnedCaps();
        if (info.remote && !phone?.link.suspended) reportRemoteConnectionIssue('websocket-closed', undefined, code);
        note((t) =>
          t.closed(closeLabel(code, reason, info), lifecycle.redialInFront() && !terminalOfClose(code, reason))
        );
      },
      dialing: () => {
        setRemoteRedialAt(null);
        setRemoteConnectionPhase('websocket');
        if (generation === pairingGeneration) note((t) => t.dialing());
      },
      redialIn: (ms) => {
        if (generation === pairingGeneration) setRemoteRedialAt(Date.now() + ms);
      },
      encrypting: () => {
        setRemoteConnectionPhase('encryption');
        if (generation === pairingGeneration) note((t) => t.encrypting());
      },
      unresponsive: () => reportRemoteConnectionIssue('heartbeat-timeout'),
      probeAnswered: () => {
        if (generation !== pairingGeneration) return;
        // A later probe (a silent or overdue call's) answered while the check runs is no end of the wait.
        note((t) => t.probeAnswered(lifecycle.isResyncAfterProbe() || feedCheckUnderWay()));
        if (!lifecycle.isResyncAfterProbe()) return;
        lifecycle.clearResyncAfterProbe();
        wakeView();
      },
      desktopOffline: () => {
        if (generation === pairingGeneration) markRemoteDesktopOffline();
      },
      resyncHint: (word) => {
        if (generation !== pairingGeneration) return;
        // A `frame-too-large` notice carries the ceiling the relay enforces: learned, and told to the user.
        const rejected = readRelayPayloadRejection(word, false);
        if (rejected) ctx.limits.applyRelayPayloadRejection(rejected);
        wakeView(true);
      },
      ready: (hello, media) => {
        if (generation !== pairingGeneration) return;
        applyReadyHello(ctx, hello, media);
        note((t) => t.ready());
      },
      screen: {
        active: () => !lifecycle.isBackground(),
        threads: () => ctx.lastScreenSessionIds,
        browserId: () => ctx.browserId,
        visualizePanels: () => env.visualizePanels(),
      },
    });
    if (generation !== pairingGeneration) {
      await connected.client.close();
      assertCurrent();
    }
    phone = connected;
    dialLink = undefined;
    const applyFlags = (): void => void Object.assign(ctx, peerFlagsOf(connected.client.server.capabilities));
    applyFlags();
    connected.client.on((event) => {
      if (event.type === 'status' && event.status.state === 'ready') applyFlags();
    });
    connected.client.on((event) => {
      if (event.type === 'status') sendLinkChanged();
    });
    sendLinkChanged();
    view = createViewManager(connected.client, {
      restored: ctx.restoredVisibleSessionIds,
      // What the last visit left is only restored; the page's own selection survives the replacement of its client (a re-pairing).
      wanted: explicitSelection,
      onSynced,
      syncing: () => setRemoteConnectionState('syncing'),
      error: (error) => {
        reportRemoteConnectionIssue('sync-failed', error);
        console.warn('[easyhub-remote] view synchronization failed; retrying', error);
      },
      recycle: () => connected.link.retire(),
      probe: () => lifecycle.probe(),
      silentSince: (since) => connected.link.silentSince(since),
    });
    lanes = createLaneFeeds(connected.client, {
      redraw: () => {
        if (generation === pairingGeneration) window.dispatchEvent(new Event('easyhub:remote-terminal-gap'));
      },
      retire: () => connected.link.retire(),
    });
    for (const [lane, feeds] of declaredLanes) lanes.declare(lane, feeds);
    lanes.use(pendingLanes);
    // Each client the page dials (a re-pairing makes a new one in the same page) is handed to whoever reads its events.
    for (const listener of [...clientListeners]) listener(connected.client);
    return connected;
  };

  const start = (): Promise<PhoneClient> => {
    // A page the OS put in the background holds no connection until it is back.
    if (!starting && ctx.backgroundSuspended) return Promise.reject(remoteConnectionInterruptedError());
    if (!starting) {
      const attempt = run();
      starting = attempt;
      void attempt.catch(() => {
        if (starting === attempt && !versionRefused) starting = undefined;
      });
    }
    return starting;
  };

  lifecycle = createPageLifecycle({
    ctx,
    env,
    gate,
    note,
    getPhone: () => phone,
    getDialLink: () => dialLink,
    currentLink,
    isCredentialed: credentialed,
    isVersionRefused: () => versionRefused,
    start,
    sendLinkChanged,
  });

  const resetPairing = (): void => {
    pairingGeneration++;
    lifecycle.resetForPairing();
    note((t) => t.end('pairing reset'));
    clearMedia();
    dial?.abort();
    dialLink = undefined;
    gate.release();
    starting = undefined;
    view?.stop();
    view = undefined;
    lanes?.stop();
    lanes = undefined;
    const retired = phone;
    phone = undefined;
    for (const listener of pairingResetListeners) listener();
    sendLinkChanged();
    void retired?.client.close();
  };

  const readyView = async (): Promise<ViewManager> => {
    await start();
    if (!view) throw remoteConnectionInterruptedError();
    return view;
  };

  return {
    start,
    wakeProbe: () => lifecycle.probe(),
    silentSince: (since: number): boolean => phone?.link.silentSince(since) ?? false,
    sendLink: () => {
      const generation = pairingGeneration;
      return {
        present: lifecycle.isPresent,
        live: () => lifecycle.isPresent() && generation === pairingGeneration && phone?.client.status.state === 'ready',
        ended: () => generation !== pairingGeneration || versionRefused || phone?.client.status.state === 'closed',
        onChange: (listener) => {
          sendLinkListeners.add(listener);
          return () => void sendLinkListeners.delete(listener);
        },
        pending: (over) => lifecycle.trackPendingSend(over, () => generation === pairingGeneration),
      };
    },
    client: () => phone?.client,
    onClient: (listener) => {
      clientListeners.add(listener);
      if (phone) listener(phone.client);
      return () => void clientListeners.delete(listener);
    },
    onPairingReset: (listener) => {
      pairingResetListeners.add(listener);
      return () => void pairingResetListeners.delete(listener);
    },
    resetPairing,
    synced: async () => {
      await (await readyView()).synced();
    },
    appSynced: async () => {
      await (await readyView()).appSynced();
    },
    setVisibleSessions: async (threadIds) => {
      explicitSelection = [...threadIds];
      return (await readyView()).set(threadIds);
    },
    refreshScreen: () => phone?.screen?.refresh(),
    useLanes: (set) => {
      pendingLanes = [...set];
      lanes?.use(pendingLanes);
    },
    declareLane: (lane, feedIds) => {
      declaredLanes.set(lane, feedIds);
      lanes?.declare(lane, feedIds);
    },
    get link() {
      return currentLink();
    },
  };
}
