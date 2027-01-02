import { ladderDelay, type ProtocolClient, type SessionFold } from '../../../../packages/protocol-client/src/index.ts';
import { earlyUiT } from '../../../desktop/src/renderer/early-ui-i18n.ts';
import {
  reportRemoteConnectionIssue,
  setRemoteRedialAt,
} from '../../../desktop/src/renderer/remote-connection-state.ts';
import type { ConnectionTimeline } from '../../../desktop/src/renderer/remote-connection-timeline.ts';
import { setRemoteHostName, setRemoteHostOpenAccess } from '../../../desktop/src/renderer/remote-host-access-state.ts';
import { publishMediaKey } from '../../../desktop/src/renderer/remote-media-lane.ts';
import { currentDeviceId, savePcName } from '../../../desktop/src/renderer/remote-saved-pcs.ts';
import type { SendLink } from '../../../desktop/src/renderer/remote-shim-call-watch.ts';
import type { RemoteShimContext } from '../../../desktop/src/renderer/remote-shim-state.ts';
import { nativeAppInfo } from '../../../desktop/src/shared/native-app.ts';
import type { connectPhone, PhoneClient } from '../phone-client.ts';
import type { LaneFeeds } from '../phone-lanes.ts';
import type { VersionRefusal } from '../phone-status.ts';
import type { ViewManager } from '../phone-view.ts';
import type { CloseInfo, RelaySocket } from '../relay-connector.ts';
import { closeCategory } from '../relay-session.ts';
import type { MediaRouteConfig } from '../phone-media-stream.ts';

/** A plain browser tab keeps its socket across a quick tab switch; installed apps and native background events suspend at
 *  once, or, while a send is pending, when that send ends: within this bound either way. */
export const BACKGROUND_GRACE_MS = 30_000;

const REGISTRATION_REFUSED = new Set([401, 403, 409]);

export function isInstalledAppSurface(): boolean {
  if (nativeAppInfo()) return true;
  if (typeof window !== 'undefined' && window.matchMedia?.('(display-mode: standalone)').matches === true) return true;
  return typeof navigator !== 'undefined' && (navigator as Navigator & { standalone?: boolean }).standalone === true;
}

export interface PhoneEnv {
  readonly version: string;
  readonly build?: string;
  createSocket(url: string): RelaySocket;
  /** Installed app with a credential: only then is a hidden page released from the relay (a plain tab keeps its socket). */
  suspendApplies(): boolean;
  /** The sessions whose visualize panel the page shows. */
  visualizePanels(): readonly string[];
  readonly webrtc?: Parameters<typeof connectPhone>[0]['webrtc'];
  readonly random?: () => number;
  readonly now?: () => number;
  /** Times the connection's waits; the page's own recorder (a phone's, else none) when absent. */
  readonly timeline?: ConnectionTimeline;
  /** Recover from a core initialize refusal without touching the saved pairing. */
  updateRequired(reason: VersionRefusal): void;
}

export interface PhoneBoot {
  /** Dials (once): credentials, registration, the client. Resolves when the client is up and its view is being attached. */
  start(): Promise<PhoneClient>;
  client(): ProtocolClient<SessionFold> | undefined;
  /** Called with the client that is up and with every client that replaces it (a re-pairing dials a new one); returns the unsubscribe. */
  onClient(listener: (client: ProtocolClient<SessionFold>) => void): () => void;
  onPairingReset(listener: () => void): () => void;
  resetPairing(): void;
  /** Resolves when the connection that is up has attached the app feed and the open threads. */
  synced(): Promise<void>;
  /** Resolves when the connection that is up has attached the app feed (the conversation list needs no more). */
  appSynced(): Promise<void>;
  setVisibleSessions(threadIds: readonly string[]): Promise<boolean>;
  /** The page or the shown threads changed. */
  refreshScreen(): void;
  useLanes(lanes: Iterable<string>): void;
  declareLane(lane: string, feedIds: readonly string[]): void;
  readonly link: PhoneClient['link'] | undefined;
  /** The wake probe: what an overdue or silent call asks of the connection. */
  wakeProbe(): void;
  /** Nothing has arrived since `since` and no probe is out. */
  silentSince(since: number): boolean;
  /** What a send made now waits for its answer over: the page in front (visible, not frozen, not suspended) and this pairing's
   *  link ready. A pairing change, the end of this pairing's client, or a refusal of this app's version ends it. */
  sendLink(): SendLink;
}

export interface ForegroundGate {
  hidden(): boolean;
  release(): void;
  pause(ms: number): Promise<void>;
  untilForeground(assertCurrent: () => void): Promise<void>;
}

/** Coordinates waits before the first socket: every wait releases on foreground wake or pairing reset, and never finishes while hidden or suspended. */
export function createForegroundGate(isSuspended: () => boolean): ForegroundGate {
  const holders = new Set<() => void>();
  const hidden = (): boolean => document.visibilityState === 'hidden';
  return {
    hidden,
    release: () => {
      const all = [...holders];
      holders.clear();
      for (const release of all) release();
    },
    pause: (ms: number) =>
      new Promise((done) => {
        const finish = (): void => {
          clearTimeout(timer);
          holders.delete(finish);
          done();
        };
        const timer = setTimeout(() => {
          if (!hidden() && !isSuspended()) finish();
        }, ms);
        holders.add(finish);
      }),
    untilForeground: async (assertCurrent: () => void) => {
      // Rule B: no socket opens while the page is hidden or suspended.
      while (isSuspended() || hidden()) {
        await new Promise<void>((release) => holders.add(release));
        assertCurrent();
      }
    },
  };
}

export async function registerClient(
  ctx: RemoteShimContext,
  gate: ForegroundGate,
  random: () => number,
  assertCurrent: () => void
): Promise<void> {
  for (let attempt = 0; ; attempt++) {
    assertCurrent();
    try {
      await ctx.ensureClientRegistration();
      return;
    } catch (error) {
      assertCurrent();
      const status = (error as { status?: number } | null)?.status;
      reportRemoteConnectionIssue('registration-failed', error, status);
      // This credential was revoked or its slot is gone: only a new approval fixes it. Anything else retries.
      if (status !== undefined && REGISTRATION_REFUSED.has(status)) {
        ctx.resetApprovalAndAsk(earlyUiT('Your PC disconnected this device.'));
        throw error;
      }
      const delay = ladderDelay(attempt, random());
      setRemoteRedialAt(Date.now() + delay);
      await gate.pause(delay);
      setRemoteRedialAt(null);
      assertCurrent();
      await gate.untilForeground(assertCurrent);
    }
  }
}

export function applyReadyHello(
  ctx: RemoteShimContext,
  hello: Readonly<Record<string, unknown>>,
  media?: { sid: string; key: CryptoKey }
): void {
  if (media) {
    ctx.mediaSid = media.sid;
    publishMediaKey(media.sid, media.key, { base: ctx.serverBase || location.origin, token: ctx.currentToken });
  }
  ctx.limits.learnRoutingCaps(hello);
  setRemoteHostOpenAccess(hello.remoteOpenAccess === 1);
  if (typeof hello.hostName === 'string') {
    setRemoteHostName(hello.hostName);
    savePcName(currentDeviceId(), hello.hostName);
  }
}

/** Build the current session's media-stream route config for paced video/image
 *  Range streaming and first-frame preview loading. */
export function mediaStreamRoute(
  ctx: Pick<RemoteShimContext, 'serverBase' | 'mediaSid' | 'currentToken'>,
  supported: boolean,
  enc = 'e2ee1'
): MediaRouteConfig {
  const origin = typeof location !== 'undefined' ? location.origin : '';
  return {
    base: ctx.serverBase || origin,
    token: ctx.currentToken() || null,
    sid: ctx.mediaSid || null,
    supported,
    enc,
  };
}

/** A socket end as the connection timeline names it: the category of a reason this page gave, else the code (a reason can
 *  carry feed ids or error text). */
export function closeLabel(code: number, reason: string, info: CloseInfo): string {
  const category = info.remote ? 'other' : closeCategory(reason);
  return category === 'other' ? `close ${code}` : category;
}

/** Deduplicates wake-triggered feed verification checks and triggers leg recovery when the core cannot confirm feeds.
 *  `checking`: a check is under way (one asked for meanwhile follows it). */
export function createWakeVerifier(
  getView: () => ViewManager | undefined,
  getLanes: () => LaneFeeds | undefined,
  onRecover: () => void,
  onConfirmed: () => void
): { wakeView(hint?: boolean): void; checking(): boolean } {
  let wakeCheck: Promise<void> | undefined;
  let hintedDuringCheck = false;
  const wakeView = (hint = false): void => {
    const waking = getView();
    if (!waking) return;
    if (wakeCheck) {
      hintedDuringCheck ||= hint;
      return;
    }
    let recovering = false;
    const recover = (): void => {
      if (getView() !== waking) return;
      recovering = true;
      onRecover();
    };
    wakeCheck = waking
      .wake(getLanes()?.expected(), () => {
        if (getView() === waking) onConfirmed();
      })
      .then((confirmed) => {
        if (!confirmed) recover();
      }, recover)
      .finally(() => {
        wakeCheck = undefined;
        const again = hintedDuringCheck;
        hintedDuringCheck = false;
        if (again && !recovering) wakeView();
      });
  };
  return { wakeView, checking: () => wakeCheck !== undefined };
}
