import type { TransportSink, TransportWriter } from '../../../../packages/protocol-client/src/index.ts';
import type { RemoteTransportPeer } from '../../../desktop/src/renderer/remote-transport-peer.ts';
import type { RelayE2EEPairingMaterial } from '../../../desktop/src/shared/remote-e2ee.ts';
import {
  RELAY_PAYLOAD_TOO_LARGE_CODE,
  relayPayloadTooLargeMessage,
} from '../../../desktop/src/shared/remote-payload-limit.ts';
import type { RelayConnectorDeps, RelaySocket } from '../relay-connector.ts';
import type { RelaySession } from '../relay-session.ts';

/** A socket whose desktop leg went away while the relay kept it: the relay re-challenges it when the desktop returns, so the
 *  next open takes it over instead of dialing again. Frames that arrive meanwhile (the new challenge) wait in `inbox`. */
export interface ParkedSocket {
  readonly ws: RelaySocket;
  readonly inbox: unknown[];
  /** True when the relay parked this socket on `desktop-gone` (PC offline); false when parked on a replacement challenge. */
  readonly offline?: boolean;
}

/** What the connector's sessions share: the transport peer and session that own the socket now, and the parked socket, if any. */
export interface ConnectorState {
  active: RemoteTransportPeer | null;
  current: RelaySession | null;
  parked: ParkedSocket | null;
}

export interface RelaySessionInit {
  readonly state: ConnectorState;
  readonly deps: RelayConnectorDeps;
  readonly ws: RelaySocket;
  readonly pairing: RelayE2EEPairingMaterial;
  /** The parked socket this session takes over; its queued frames are replayed first. */
  readonly reuse: ParkedSocket | null;
  readonly sink: TransportSink;
  /** Settle the open: the writer once the desktop's `e2ee-ready` is authenticated, an error if the socket ends first. */
  readonly resolve: (writer: TransportWriter) => void;
  readonly reject: (error: Error) => void;
}

/** Challenges a joining socket may answer again after its first one: each is one desktop leg replaced mid-handshake. */
export const MAX_HANDSHAKE_RESTARTS = 2;
/** Socket opening and waiting for the E2EE handshake must finish within these; an offline-parked socket waits on the relay's hold. */
export const OPEN_DEADLINE_MS = 12_000;
export const HANDSHAKE_DEADLINE_MS = 10_000;
export const CLOSE_PROTOCOL_ERROR = 1002;
export const CLOSE_HANDSHAKE_TIMEOUT = 4408;
export const CLOSE_NORMAL = 1000;
/** The logical end of a session whose desktop leg went away while the relay kept the socket. */
export const CLOSE_DESKTOP_LEG_GONE = 1012;
/** This page ended a socket for a reason of its own (keepalive, wake probe, failed view sync, a broken frame); the reason says which. */
export const CLOSE_PHONE_ENDED = 4000;

/** What a close frame may say. The frame is cleartext to the relay, and a caller's reason can carry feed ids or exception text
 *  (`feed gap on <feed>`, `reducer failed on <feed>: <error>`, `transport failed: <error>`): only its category leaves this page. */
const CLOSE_CATEGORIES: readonly string[] = [
  'background',
  'aborted',
  'frame failed',
  'transport failed',
  'keepalive timed out',
  'wake probe unanswered',
  'wake dial restarted',
  'wake recycle',
  'network changed',
  'view sync failed',
  'relay connection timed out',
  'relay handshake timed out',
  'feed gap',
  'reducer failed',
  'invalid json',
  'frame is not an object',
  'bad notification',
  'response to unknown request',
  'bad error body',
  'core silent',
  'feed restore failed',
  'feed restore refused',
  'handshake failed',
  'encryption downgrade',
  'version refused',
  'attempt failed',
  'connect timed out',
  'abandoned',
  'client closed',
];

export const closeCategory = (reason: string): string =>
  CLOSE_CATEGORIES.find((c) => reason === c || reason.startsWith(`${c} `) || reason.startsWith(`${c}:`)) ?? 'other';

/** Keepalive: the relay answers a cleartext `{"ping":1}` with `{"pong":1}`; a socket silent this long is probed, and one
 *  whose probe stays unanswered is recycled. */
export const KEEPALIVE_TICK_MS = 5_000;
export const SILENCE_BEFORE_PING_MS = 25_000;
export const PONG_DEADLINE_MS = 10_000;
/** A foreground wake probes at once; frames still arriving this long after the probe prove a live leg, earlier ones may be a frozen page's backlog. */
export const WAKE_PROBE_MS = 2_500;
export const WAKE_TRAFFIC_PROOF_MS = 1_000;
export const PING = '{"ping":1}';

export const monotonicNow = (): number => (typeof performance !== 'undefined' ? performance.now() : Date.now());

export const timers = {
  setTimeout: (callback: () => void, ms: number): unknown => setTimeout(callback, ms),
  clearTimeout: (handle: unknown): void => clearTimeout(handle as ReturnType<typeof setTimeout>),
};

const RPC_REQUEST_HEAD = /^\{"id":(0|-?[1-9]\d*|"(?:[^"\\]|\\.)*"),"method":"(?:[^"\\]|\\.)*"(?:,|\})/u;
const RPC_REQUEST_HEAD_ALT = /^\{"method":"(?:[^"\\]|\\.)*","id":(0|-?[1-9]\d*|"(?:[^"\\]|\\.)*")(?:,|\})/u;
const RPC_RESPONSE_HEAD = /^\{"id":(0|-?[1-9]\d*|"(?:[^"\\]|\\.)*"),"(?:result|error)":/u;

export function parseJsonIdToken(token: string): string | number {
  return token.charCodeAt(0) === 34 ? (JSON.parse(token) as string) : Number(token);
}

/** Extracts JSON-RPC request identity without parsing multi-megabyte payloads on the hot path. */
export function requestMetaOf(text: string): { isRequest: boolean; id: unknown } {
  const fast = RPC_REQUEST_HEAD.exec(text);
  if (fast) return { isRequest: true, id: parseJsonIdToken(fast[1]) };
  const alt = RPC_REQUEST_HEAD_ALT.exec(text);
  if (alt) return { isRequest: true, id: parseJsonIdToken(alt[1]) };
  if (text.startsWith('{"method":"') && !text.includes('"id"') && !text.includes('\\u')) {
    return { isRequest: false, id: undefined };
  }
  const request = JSON.parse(text) as { id?: unknown; method?: unknown } | null;
  const isRequest =
    request !== null &&
    (typeof request.id === 'number' || typeof request.id === 'string') &&
    typeof request.method === 'string';
  return { isRequest, id: isRequest ? request.id : undefined };
}

/** Extracts the JSON-RPC response id from a text frame without parsing if it matches the fast path. */
export function extractResponseId(text: string): { found: boolean; id: unknown } {
  const responseMatch = RPC_RESPONSE_HEAD.exec(text);
  if (responseMatch) return { found: true, id: parseJsonIdToken(responseMatch[1]) };
  if (!text.startsWith('{"method":') && (text.includes('"id"') || text.includes('\\u'))) {
    try {
      const answered = JSON.parse(text) as { id?: unknown; method?: unknown } | null;
      if (answered && answered.id !== undefined && answered.method === undefined) {
        return { found: true, id: answered.id };
      }
    } catch {
      // Invalid JSON is forwarded to ProtocolClient, which closes with 1007.
    }
  }
  return { found: false, id: undefined };
}

export function buildPayloadTooLargeErrorFrame(
  requestId: unknown,
  wireBytes: number,
  limit: number
): { message: string; frame: string } {
  const message = relayPayloadTooLargeMessage({
    bytes: wireBytes,
    limit,
    callId: null,
    scope: 'unknown',
  });
  const frame = JSON.stringify({
    id: requestId,
    error: {
      code: -32000,
      message,
      data: {
        reason: 'domainError',
        domain: 'relay',
        code: RELAY_PAYLOAD_TOO_LARGE_CODE,
        message,
        detail: { bytes: wireBytes, limit },
      },
    },
  });
  return { message, frame };
}

/** Closes the parked socket (if any) and forgets it; a code and reason are sent only when given. */
export function closeParked(state: ConnectorState, code?: number, reason?: string): void {
  const parked = state.parked;
  if (!parked) return;
  state.parked = null;
  try {
    if (code === undefined) parked.ws.close();
    else parked.ws.close(code, reason);
  } catch {
    // already gone
  }
}
