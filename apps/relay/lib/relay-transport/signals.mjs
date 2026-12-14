import { isRoutingId } from '../ids.mjs';
import { decodeRelayBinaryFrame } from '../relay-binary-frame.mjs';
import { frameBytes } from './flow.mjs';
import { OVERSIZE_ID_SCAN_BYTES } from './ingress.mjs';

/** Over `limit` the sender gets a payload error and keeps its leg. `announced`: the ingress meter already answered this message. */
export function rejectOversizeFrame(socket, raw, limit, announced = false, binary = false) {
  const size = frameBytes(raw);
  if (size <= limit) return false;
  // The wire form travels with the refusal: it decides which ROUTER would have
  // carried this frame, and therefore which one gets to name its client.
  if (!announced) socket.oversizeSignal?.(size, limit, raw, binary);
  return true;
}

/** Oversize toward a phone leg. The shim (apps/desktop/src/renderer/remote-shim.ts) accepts only `pong` and `resync` as cleartext keys and closes on any other, so the refusal rides `resync`. */
export function signalPhoneOversize(socket, bytes, limit) {
  try {
    socket.send(
      JSON.stringify({
        resync: 1,
        error: 'frame-too-large',
        bytes,
        limit,
      })
    );
  } catch {
    /* peer vanished */
  }
}

/** At most one desktop-gone notice per phone in this window when it is
 *  triggered by the phone's own frames. */
export const DESKTOP_GONE_NOTICE_INTERVAL_MS = 1_000;

/** Tell a phone its desktop leg is gone with `{"resync":"desktop-gone"}` (the shim drops the socket on any other cleartext key). `throttle` limits a notice provoked by the phone's own frames to one per DESKTOP_GONE_NOTICE_INTERVAL_MS. */
export function signalPhoneDesktopGone(socket, throttle = false) {
  if (socket.readyState !== socket.OPEN) return;
  const now = Date.now();
  if (throttle && now - (socket.desktopGoneAt ?? -Infinity) < DESKTOP_GONE_NOTICE_INTERVAL_MS) return;
  socket.desktopGoneAt = now;
  try {
    socket.send(JSON.stringify({ resync: 'desktop-gone' }));
  } catch {
    /* peer vanished */
  }
}

/** The `clientId` the text router (`handleDesktopFrame` in relay-legs.mjs) would route this frame to, or '' when it would reach nobody. */
export function routedClientId(bytes) {
  if (!Buffer.isBuffer(bytes)) return '';
  let envelope;
  try {
    // The same decoding the routing path does, on the same bytes.
    envelope = JSON.parse(bytes.toString());
  } catch {
    return '';
  }
  if (!envelope || typeof envelope !== 'object' || Array.isArray(envelope)) return '';
  // The router looks a client up by this exact string (`entry.clients.get`), so
  // anything that is not one of the ids it hands out reaches nobody and names
  // nobody: a number, an object, a missing key, an id of another shape.
  const { clientId } = envelope;
  return typeof clientId === 'string' && isRoutingId(clientId) ? clientId : '';
}

/** The client a refused frame would have been routed to by its own wire form's router (binary: `decodeRelayBinaryFrame`, text: `JSON.parse`), or '' when none. */
function oversizeFrameClientId(raw, binary = false) {
  if (!Buffer.isBuffer(raw) || raw.length < 8) return '';
  if (binary) {
    // The routing header is fixed-size and sits at the front, so this is
    // settled by the head of the frame however large the frame is.
    const frame = decodeRelayBinaryFrame(raw.subarray(0, Math.min(raw.length, OVERSIZE_ID_SCAN_BYTES)));
    return frame ? frame.clientId : '';
  }
  return routedClientId(raw);
}

/** Oversize toward the desktop leg, naming the client whose frame was refused when that is readable without the payload. */
export function signalDesktopOversize(socket, bytes, limit, raw, binary) {
  const clientId = oversizeFrameClientId(raw, binary);
  try {
    socket.send(
      JSON.stringify({
        type: 'frame-too-large',
        ...(clientId ? { clientId } : {}),
        bytes,
        limit,
      })
    );
  } catch {
    /* peer vanished */
  }
}

/** Wrap an event callback so one bad frame cannot take the process down: a
 *  throw inside a socket/server listener is an uncaught exception. */
export function guarded(label, callback) {
  return (...args) => {
    try {
      return callback(...args);
    } catch (error) {
      console.error(`[relay] ${label} failed:`, error?.message || error);
      return undefined;
    }
  };
}
