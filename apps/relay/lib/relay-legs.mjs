// Desktop and phone WebSocket legs: envelope routing, claim/revoke control
// frames, media-proxy frames, and per-leg oversize/ingress policy.
import { nativePushPlatforms } from './native-push-legs.mjs';
import { decodeRelayBinaryFrame } from './relay-binary-frame.mjs';
import { DESKTOP_HANDSHAKE_STALLED_CLOSE, DESKTOP_OFFLINE_CLOSE } from './relay-close-codes.mjs';
import { DESKTOP_FRAME_HANDLERS } from './relay-legs/desktop-handlers.mjs';
import {
  announcePhone,
  deliverToPhone,
  isTransportFrame,
  markDesktopHeard,
  noteDesktopTurn,
  OFFLINE_GRACE_MS,
  scheduleOfflineGrace,
} from './relay-legs/handshake.mjs';
import { runClientLeg as runClientLegImpl } from './relay-legs/phone-leg.mjs';
import { failMediaPending, forwardMediaFrame } from './relay-media-proxy.mjs';
import {
  guarded,
  MAX_FRAME_BYTES,
  noteIngressDelivery,
  rejectOversizeFrame,
  relayCapabilities,
  releaseIngressLeg,
  releaseLeg,
  releasePhoneUplink,
  signalDesktopOversize,
  signalPhoneDesktopGone,
  trackLegIngress,
} from './relay-transport.mjs';
import { webPushSubscriptionsFrame } from './web-push-legs.mjs';

/** Both ends give the encrypted handshake 10s (the phone's HANDSHAKE_DEADLINE_MS
 *  once connected or challenged, and the desktop's E2EE_HANDSHAKE_TIMEOUT_MS). A
 *  missed turn costs the desktop at most DESKTOP_HANDSHAKE_STALL_MS +
 *  DESKTOP_LIVENESS_PROBE_MS = 6s of that budget before its leg is closed; the
 *  remaining 4s leave room for an immediate redial even for older phones that
 *  keep the 10s timer across desktop-gone. */
export const DESKTOP_HANDSHAKE_STALL_MS = 4_000;
/** How long a desktop leg that went silent during a missed turn gets to answer
 *  a ping before it is judged dead. */
export const DESKTOP_LIVENESS_PROBE_MS = 2_000;
const DEFAULT_HANDSHAKE_TIMING = Object.freeze({
  stallMs: DESKTOP_HANDSHAKE_STALL_MS,
  probeMs: DESKTOP_LIVENESS_PROBE_MS,
});

export function runClientLeg(entry, sendJson, socket, browserClientId = null, options = {}) {
  return runClientLegImpl(entry, sendJson, socket, browserClientId, {
    defaultHandshakeTiming: DEFAULT_HANDSHAKE_TIMING,
    ...options,
  });
}

export {
  DESKTOP_HANDSHAKE_STALLED_CLOSE,
  DESKTOP_OFFLINE_CLOSE,
  isTransportFrame,
  OFFLINE_GRACE_MS,
  scheduleOfflineGrace,
};

function releaseDesktopLeg(liveDesktops, deviceId, entry, socket, nativeBindings, offlineGraceMs = OFFLINE_GRACE_MS) {
  releaseLeg(socket);
  releaseIngressLeg(socket);
  if (liveDesktops.get(deviceId)?.socket !== socket) return;
  failMediaPending(entry);
  // Parked phones keep answering their own pings, so without a word from here
  // they look connected while every call goes nowhere. Release any stale uplink
  // accounting tied to the closed desktop socket so phones resume cleanly once
  // the desktop returns.
  for (const phone of entry.clients.values()) {
    releasePhoneUplink(phone);
    signalPhoneDesktopGone(phone);
  }
  // Keep browser legs parked at the relay during transient desktop/VPS
  // outages. New RPCs cannot reach a closed desktop socket, but the next
  // desktop leg rekeys and resumes all existing clients in place.
  scheduleOfflineGrace(liveDesktops, deviceId, entry, { socket, nativeBindings, offlineGraceMs });
}

function createCapabilityPublisher(socket, sendJson, maxFrameBytes, { nativePush, webPush, ice }) {
  return () => {
    const leg = socket.uplinkLeg;
    const frame = relayCapabilities(
      leg,
      maxFrameBytes,
      nativePushPlatforms({ nativePush }),
      Boolean(webPush),
      Boolean(ice)
    );
    const encoded = JSON.stringify(frame);
    if (encoded === leg.published) return;
    leg.published = encoded;
    sendJson(socket, frame);
  };
}

// One frame from the desktop. Bookkeeping first: a message that is not acted
// on still has to give its ingress reservation back.
function handleDesktopFrame(leg, liveDesktops, maxFrameBytes, raw, isBinary) {
  const { socket, entry, deviceId } = leg;
  const announced = noteIngressDelivery(socket);
  markDesktopHeard(socket);
  if (leg.revoked) return;
  if (liveDesktops.get(deviceId)?.socket !== socket) return;
  socket.isAlive = true;
  // Oversize is answered ON this leg and the leg stays open: cutting it here
  // reaches every attached phone as a relay outage over one bad frame.
  if (rejectOversizeFrame(socket, raw, maxFrameBytes, announced, isBinary)) return;
  if (isBinary) {
    const frame = decodeRelayBinaryFrame(raw);
    if (!frame) return;
    const phone = entry.clients.get(frame.clientId);
    // Admission is per phone leg, so a congested phone slows nothing but
    // itself — this desktop socket is never paused for one consumer.
    if (!phone) return;
    noteDesktopTurn(phone);
    deliverToPhone(phone, frame.data, frame.droppable);
    return;
  }
  let message;
  try {
    message = JSON.parse(raw.toString());
  } catch {
    return;
  }
  const handler = DESKTOP_FRAME_HANDLERS.get(message.type);
  if (handler) {
    handler(leg, message);
    return;
  }
  // Media proxy frames: head, body chunks, then end. The relay only
  // forwards them; the desktop owns status, headers and byte windows so
  // both remote surfaces cache and seek by identical rules.
  if (typeof message.type === 'string' && message.type.startsWith('media-')) {
    forwardMediaFrame(entry, message);
  }
}

function listenDesktopFrames(leg, liveDesktops, maxFrameBytes) {
  const { socket, entry, deviceId, pairCodes, offlineGraceMs, legOpenedAt } = leg;
  socket.on(
    'message',
    guarded('desktop frame', (raw, isBinary) => handleDesktopFrame(leg, liveDesktops, maxFrameBytes, raw, isBinary))
  );
  socket.on('close', (code, reason) => {
    // A closed live leg's code dies with it; a superseded leg must not clear
    // the code its replacement just requested.
    const current = liveDesktops.get(deviceId);
    const live = current?.socket === socket;
    const superseded = Boolean(current?.socket && current.socket !== socket);
    const phones = live ? entry.clients.size : 0;
    console.log(
      `[relay] desktop leg closed device=${String(deviceId).slice(0, 8)}` +
        ` code=${code ?? 1006} reason=${String(reason || '').slice(0, 60)}` +
        ` lived=${Date.now() - legOpenedAt}ms phones=${phones} superseded=${superseded}`
    );
    if (live) pairCodes?.clear(deviceId);
    releaseDesktopLeg(liveDesktops, deviceId, entry, socket, leg.nativeBindings, offlineGraceMs);
  });
}

export function runDesktopLeg(context, deviceId, socket) {
  const {
    store,
    sendJson,
    attachDesktop,
    liveDesktops,
    claims,
    pairCodes = null,
    maxFrameBytes = MAX_FRAME_BYTES,
    ingress,
    rawSocket = null,
    nativePush = null,
    nativeBindings = null,
    nativeLimiter = null,
    webPush = null,
    ice = null,
    handshakeStallMs = DESKTOP_HANDSHAKE_STALL_MS,
    livenessProbeMs = DESKTOP_LIVENESS_PROBE_MS,
    offlineGraceMs = OFFLINE_GRACE_MS,
  } = context;
  const entry = attachDesktop(deviceId, socket);
  entry.deviceId = deviceId;
  entry.handshake = { stallMs: handshakeStallMs, probeMs: livenessProbeMs };
  const legOpenedAt = Date.now();
  socket.sweepTarget = `role=desktop device=${String(deviceId).slice(0, 8)}`;
  socket.isAlive = true;
  socket.heardAt = 0;
  console.log(
    `[relay] desktop leg opened device=${String(deviceId).slice(0, 8)}` +
      ` superseded=${Boolean(entry.supersededPrevious)} phones=${entry.clients.size}`
  );
  socket.on('pong', () => {
    socket.isAlive = true;
    markDesktopHeard(socket);
  });
  socket.on('error', () => {
    /* surfaced as close */
  });
  socket.oversizeSignal = (bytes, limit, raw, binary) => signalDesktopOversize(socket, bytes, limit, raw, binary);
  trackLegIngress(socket, rawSocket, { ...ingress, limit: maxFrameBytes });
  const publishCapabilities = createCapabilityPublisher(socket, sendJson, maxFrameBytes, {
    nativePush,
    webPush,
    ice,
  });
  publishCapabilities();
  if (webPush) sendJson(socket, webPushSubscriptionsFrame(webPush, store, deviceId));
  const leg = {
    socket,
    entry,
    deviceId,
    store,
    sendJson,
    claims,
    pairCodes,
    publishCapabilities,
    nativePush,
    nativeBindings,
    nativeLimiter,
    webPush,
    ice,
    offlineGraceMs,
    legOpenedAt,
    revoked: false,
  };
  // Existing browser legs survive a transient desktop redial. Replaying
  // client-open makes the replacement desktop build fresh E2EE channels for
  // those same sockets without waiting for backgrounded tabs to reconnect.
  for (const [clientId, phone] of entry.clients) {
    announcePhone(entry, sendJson, clientId, phone);
  }
  listenDesktopFrames(leg, liveDesktops, maxFrameBytes);
}
