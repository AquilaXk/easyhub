import { dropNativeBindings } from '../native-push-legs.mjs';
import { DESKTOP_HANDSHAKE_STALLED_CLOSE, DESKTOP_OFFLINE_CLOSE } from '../relay-close-codes.mjs';
import { sendToPhone, signalPhoneDesktopGone } from '../relay-transport.mjs';

export function closeQuietly(socket, code, reason) {
  try {
    socket.close(code, reason);
  } catch {
    /* already gone */
  }
}

/** How long phones stay parked at the relay while their PC is offline before
 *  being closed 4002 and the entry dropped. */
export const OFFLINE_GRACE_MS = 45_000;

// Direct-transport carrier messages (docs/remote-transport.md §3) start with
// `MXT\x01`, in clear, ahead of the encrypted box: the relay recognises them by
// those four bytes and decrypts nothing. They are binary relay frames only, so
// a text `frame` can never be one.
const TRANSPORT_MAGIC = Buffer.from([0x4d, 0x58, 0x54, 0x01]);

/** Whether `data` is a transport carrier message. */
export function isTransportFrame(data) {
  return (
    typeof data !== 'string' && data.length >= TRANSPORT_MAGIC.length && TRANSPORT_MAGIC.equals(data.subarray(0, 4))
  );
}

export function deliverToPhone(phone, data, droppable) {
  return sendToPhone(phone, data, droppable && !isTransportFrame(data));
}

/** A phone the relay still routes a handshake for: open, attached, and not
 *  being rejected or closed. */
export function phoneLive(phone) {
  return phone.attached !== false && !phone.closing && phone.readyState === phone.OPEN;
}

/** Anything the desktop leg says — a frame for any phone, a control frame or
 *  a pong — proves the shared leg is read and answered. */
export function markDesktopHeard(socket) {
  socket.heardAt = performance.now();
}

export function endHandshakeWatch(phone) {
  clearTimeout(phone.handshakeTimer);
  phone.handshakeTimer = null;
  phone.handshakeTurn = null;
}

export function awaitDesktopTurn(entry, phone, turn, defaultTiming) {
  clearTimeout(phone.handshakeTimer);
  phone.handshakeTimer = null;
  if (!phoneLive(phone)) {
    phone.handshakeTurn = null;
    return;
  }
  phone.handshakeTurn = turn;
  const { stallMs, probeMs } = entry.handshake ?? defaultTiming;
  const desktop = entry.socket;
  const stillOwed = () => phone.handshakeTurn === turn && entry.socket === desktop && phoneLive(phone);
  // After `ms`, a turn still owed is let go when the leg spoke since `since`;
  // otherwise `silent` runs.
  const check = (ms, since, heard, silent) => {
    phone.handshakeTimer = setTimeout(() => {
      phone.handshakeTimer = null;
      if (!stillOwed()) return;
      if ((desktop.heardAt ?? 0) > since) {
        console.log(`[relay] slow phone handshake turn=${turn}; ${heard}, leaving the leg up`);
        endHandshakeWatch(phone);
        return;
      }
      silent();
    }, ms);
    phone.handshakeTimer.unref?.();
  };
  check(stallMs, performance.now(), 'desktop leg is live', () => {
    const probedAt = performance.now();
    try {
      desktop.ping();
    } catch {
      /* surfaced as close */
    }
    check(probeMs, probedAt, 'desktop leg answered its probe', () => {
      console.log(`[relay] desktop leg missed a phone handshake turn=${turn} and its probe; closing it`);
      closeQuietly(desktop, DESKTOP_HANDSHAKE_STALLED_CLOSE, 'desktop leg unresponsive');
    });
  });
}

/** The desktop routed a frame to this phone: its turn is taken. */
export function noteDesktopTurn(phone) {
  if (phone.handshakeTurn === 'challenge') {
    clearTimeout(phone.handshakeTimer);
    phone.handshakeTimer = null;
    phone.handshakeTurn = 'hello';
  } else if (phone.handshakeTurn === 'ready') {
    endHandshakeWatch(phone);
  }
}

// `browserClientId` is the per-browser credential the relay authenticated when
// the leg upgraded. The desktop keys per-client trust on it; a phone cannot
// choose it. Omitted when absent so older desktops see the envelope they know.
export function clientOpenEnvelope(clientId, browserClientId) {
  return typeof browserClientId === 'string' && browserClientId
    ? { type: 'client-open', clientId, browserClientId }
    : { type: 'client-open', clientId };
}

/** Announce a phone to the current desktop leg and start owing it a challenge.
 *  A phone being rejected or closed, or whose PC is currently offline, is not
 *  announced until a live desktop leg is attached. */
export function announcePhone(entry, sendJson, clientId, phone, defaultTiming) {
  if (!phoneLive(phone)) return;
  if (!entry.socket || entry.socket.readyState !== entry.socket.OPEN) {
    signalPhoneDesktopGone(phone);
    return;
  }
  sendJson(entry.socket, clientOpenEnvelope(clientId, phone.browserClientId));
  awaitDesktopTurn(entry, phone, 'challenge', defaultTiming);
}

export function scheduleOfflineGrace(
  liveDesktops,
  deviceId,
  entry,
  { socket = null, nativeBindings = null, offlineGraceMs = OFFLINE_GRACE_MS } = {}
) {
  if (entry.offlineTimer) clearTimeout(entry.offlineTimer);
  entry.offlineTimer = setTimeout(() => {
    entry.offlineTimer = null;
    const current = liveDesktops.get(deviceId);
    if (current !== entry || current.socket !== socket) return;
    for (const phone of entry.clients.values()) closeQuietly(phone, DESKTOP_OFFLINE_CLOSE, 'desktop offline');
    liveDesktops.delete(deviceId);
    if (nativeBindings) dropNativeBindings(nativeBindings, deviceId);
  }, offlineGraceMs);
  entry.offlineTimer.unref?.();
}
