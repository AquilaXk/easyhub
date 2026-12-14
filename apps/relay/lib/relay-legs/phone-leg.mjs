import { randomUUID } from 'node:crypto';
import { encodeRelayBinaryFrame } from '../relay-binary-frame.mjs';
import {
  guarded,
  MAX_FRAME_BYTES,
  MAX_INFLIGHT_BYTES,
  noteIngressDelivery,
  rejectOversizeFrame,
  releaseIngressLeg,
  releaseLeg,
  sendUplink,
  signalPhoneDesktopGone,
  signalPhoneOversize,
  trackLegIngress,
  UNDECLARED_CAPACITY_BYTES,
  uplinkCeilings,
} from '../relay-transport.mjs';
import { announcePhone, awaitDesktopTurn, endHandshakeWatch } from './handshake.mjs';

function createLegPathReader(entry, clientId, maxFrameBytes) {
  let ceilingKey = '';
  let ceilings = uplinkCeilings({
    capacity: UNDECLARED_CAPACITY_BYTES,
    clientId,
    policy: maxFrameBytes,
  });
  return () => {
    const desktop = entry.socket || null;
    const leg = desktop?.uplinkLeg || null;
    const capacity = leg ? leg.capacity : UNDECLARED_CAPACITY_BYTES;
    const textFrames = leg?.textFrames === true;
    const key = `${capacity}:${textFrames}`;
    if (key !== ceilingKey) {
      ceilingKey = key;
      ceilings = uplinkCeilings({ capacity, clientId, textFrames, policy: maxFrameBytes });
    }
    return { desktop, textFrames, binary: ceilings.binary, text: ceilings.text };
  };
}

/** Phone -> desktop, telling the phone when there is no desktop leg to carry
 *  the frame (a refusal for any other reason has its own handling). */
function uplink(socket, desktop, payload) {
  if (sendUplink(socket, desktop, payload)) return;
  if (!desktop || desktop.readyState !== desktop.OPEN) signalPhoneDesktopGone(socket, true);
}

// One frame from a phone: a liveness probe is answered here, everything else
// rides up the desktop leg inside the routing envelope.
function handlePhoneFrame(socket, clientId, legPath, raw, isBinary, onPhoneTurn) {
  const announced = noteIngressDelivery(socket);
  socket.isAlive = true;
  const path = legPath();
  const limit = isBinary ? path.binary : path.text;
  if (rejectOversizeFrame(socket, raw, limit, announced)) return;
  if (isBinary) {
    onPhoneTurn();
    uplink(socket, path.desktop, encodeRelayBinaryFrame({ clientId, data: raw }));
    return;
  }
  const text = raw.toString();
  // Phone liveness probe: answered at the relay — reaching this hop is the
  // question being asked (a dead desktop closes this leg outright).
  if (text.startsWith('{"ping"')) {
    try {
      socket.send('{"pong":1}');
    } catch {
      /* surfaced as close */
    }
    return;
  }
  onPhoneTurn();
  const envelope = path.textFrames
    ? encodeRelayBinaryFrame({ clientId, data: raw, text: true })
    : JSON.stringify({ type: 'frame', clientId, data: text });
  uplink(socket, path.desktop, envelope);
}

export function runClientLeg(entry, sendJson, socket, browserClientId = null, options = {}) {
  const {
    maxFrameBytes = MAX_FRAME_BYTES,
    inflightCeiling = MAX_INFLIGHT_BYTES,
    ingress,
    rawSocket = null,
    deviceId = entry.deviceId || '',
    liveDesktops = null,
    defaultHandshakeTiming = null,
  } = options;
  const clientId = randomUUID();
  socket.browserClientId = browserClientId;
  socket.inflightCeiling = inflightCeiling;
  socket.sweepTarget = `role=phone device=${String(deviceId).slice(0, 8)} client=${clientId.slice(0, 8)}`;
  const legPath = createLegPathReader(entry, clientId, maxFrameBytes);
  socket.oversizeLimitFor = (binary) => {
    const path = legPath();
    return binary ? path.binary : path.text;
  };
  socket.oversizeSignal = (bytes, limit) => signalPhoneOversize(socket, bytes, limit);
  trackLegIngress(socket, rawSocket, { ...ingress, limit: maxFrameBytes });
  entry.clients.set(clientId, socket);
  socket.attached = true;
  const legOpenedAt = Date.now();
  announcePhone(entry, sendJson, clientId, socket, defaultHandshakeTiming);
  // The phone's first frame after a challenge is its hello; the desktop owes
  // the answer from then on.
  const onPhoneTurn = () => {
    if (socket.handshakeTurn === 'hello') awaitDesktopTurn(entry, socket, 'ready', defaultHandshakeTiming);
  };
  socket.isAlive = true;
  socket.on('pong', () => {
    socket.isAlive = true;
  });
  socket.on('error', () => {
    /* surfaced as close */
  });
  socket.on(
    'message',
    guarded('phone frame', (raw, isBinary) => handlePhoneFrame(socket, clientId, legPath, raw, isBinary, onPhoneTurn))
  );
  socket.on('close', (code, reason) => {
    socket.attached = false;
    endHandshakeWatch(socket);
    releaseLeg(socket);
    releaseIngressLeg(socket);
    entry.clients.delete(clientId);
    // The PC logs who hung up, so its own log explains a phone that keeps reconnecting.
    sendJson(entry.socket, {
      type: 'client-close',
      clientId,
      code,
      reason: [...String(reason || '')].slice(0, 60).join(''),
    });
    if (!entry.socket && entry.clients.size === 0 && liveDesktops?.get(deviceId) === entry) {
      if (entry.offlineTimer) clearTimeout(entry.offlineTimer);
      entry.offlineTimer = null;
      liveDesktops.delete(deviceId);
    }
    console.log(
      `[relay] phone leg closed device=${String(deviceId).slice(0, 8)}` +
        ` client=${clientId.slice(0, 8)}` +
        ` code=${code} reason=${String(reason || '').slice(0, 60)}` +
        ` lived=${Date.now() - legOpenedAt}ms`
    );
  });
}
