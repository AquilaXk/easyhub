import { RELAY_BINARY_HEADER_BYTES } from '../relay-binary-frame.mjs';

// Matches the desktop leg's budget (apps/desktop/src/main/remote-relay.ts): the media lane is disabled there, so gallery originals ride the RPC fallback as single frames.
export const MAX_FRAME_BYTES = 64 * 1024 * 1024;
// ws destroys the connection (1009) on an oversize frame, so this sits above MAX_FRAME_BYTES and the policy check answers first.
export const MAX_WS_PAYLOAD_BYTES = MAX_FRAME_BYTES + 4 * 1024 * 1024;
// Upper clamp for the configured capacity. A configured number may only ever
// LOWER what a leg said about itself: capacity is a fact about the receiver, so
// configuration that can raise it is just a version-skew outage with a knob.
export const MAX_UPLINK_CAPACITY_BYTES = MAX_WS_PAYLOAD_BYTES;
// One NUL escapes to `\u0000`: six bytes for one.
const JSON_ESCAPE_WORST_CASE = 6;
// Floor capacity that every receiver in this protocol takes.
export const UNDECLARED_CAPACITY_BYTES = 64 * 1024;
// Smallest capacity that holds the relay's own `relay-capabilities` and `client-open` frames.
const MIN_UPLINK_CAPACITY_BYTES = 1024;

// Every phone leg is routed by a randomUUID(), so envelope overhead is the same
// for all of them. This stand-in exists only to publish that overhead as a
// number, without naming a live client.
const CANONICAL_CLIENT_ID = '00000000-0000-4000-8000-000000000000';

/** A whole number within [MIN_UPLINK_CAPACITY_BYTES, MAX_UPLINK_CAPACITY_BYTES]; `fallback` for anything non-finite or not positive. */
export function boundedCapacity(value, fallback) {
  const number = Number(value);
  if (!Number.isFinite(number)) return fallback;
  const whole = Math.floor(number);
  if (whole <= 0) return fallback;
  return Math.min(Math.max(whole, MIN_UPLINK_CAPACITY_BYTES), MAX_UPLINK_CAPACITY_BYTES);
}

/** Capacity of one desktop leg: the declared value clamped by configuration, the floor when nothing was declared. */
export function uplinkCapacityFor(declared, configured = MAX_UPLINK_CAPACITY_BYTES) {
  const ceiling = boundedCapacity(configured, MAX_UPLINK_CAPACITY_BYTES);
  const leg = boundedCapacity(declared, UNDECLARED_CAPACITY_BYTES);
  return Math.min(ceiling, leg);
}

/** Largest phone message this leg carries per wire form; the JSON ceiling assumes worst-case escaping. */
export function uplinkCeilings({
  capacity = UNDECLARED_CAPACITY_BYTES,
  clientId = '',
  textFrames = false,
  policy = MAX_FRAME_BYTES,
}) {
  const binaryBase = RELAY_BINARY_HEADER_BYTES + Buffer.byteLength(String(clientId));
  const jsonBase = Buffer.byteLength(JSON.stringify({ type: 'frame', clientId, data: '' }));
  const binary = Math.max(0, Math.min(policy, capacity - binaryBase));
  return {
    binary,
    text: textFrames
      ? binary
      : Math.max(0, Math.min(policy, Math.floor((capacity - jsonBase) / JSON_ESCAPE_WORST_CASE))),
  };
}

/** The relay-capabilities frame for one desktop connection. `textFrames` is set only when the relay carries phone text in the binary envelope on this leg. */
export function relayCapabilities(leg, maxFrameBytes, nativePushPlatforms = [], webPush = false, ice = false) {
  const acknowledged = leg.textFrames === true;
  const ceilings = uplinkCeilings({
    capacity: leg.capacity,
    clientId: CANONICAL_CLIENT_ID,
    textFrames: acknowledged,
    policy: maxFrameBytes,
  });
  return {
    type: 'relay-capabilities',
    binaryFrames: 1,
    maxFrameBytes,
    ...(acknowledged ? { textFrames: 1 } : {}),
    uplinkCapacityBytes: leg.capacity,
    uplinkBinaryCeilingBytes: ceilings.binary,
    uplinkTextCeilingBytes: ceilings.text,
    // Present only when this relay holds APNs/FCM credentials: a desktop
    // advertises native push to its phones only if the relay can deliver it.
    ...(nativePushPlatforms.length > 0 ? { nativePush: 1, nativePushPlatforms: [...nativePushPlatforms] } : {}),
    // Present when this relay owns the Web Push sender identity: the desktop
    // then delivers browser push through `webpush-send` (lib/web-push-legs.mjs)
    // instead of posting to the push service itself.
    ...(webPush ? { webPush: 1 } : {}),
    // Present when this relay can issue TURN credentials (lib/ice-legs.mjs):
    // the desktop asks only a relay that says so.
    ...(ice ? { ice: 1 } : {}),
  };
}

/** Receiver state of one desktop connection, owned by that socket and discarded with it. */
export function newUplinkLeg(capacityCeiling) {
  return {
    capacityCeiling,
    // Until THIS connection declares: the floor. Never what an earlier
    // connection said, never what an earlier failure suggested.
    capacity: uplinkCapacityFor(undefined, capacityCeiling),
    textFrames: false,
    // The capabilities frame last published on this socket, so a declaration
    // that moves the numbers is answered and one that changes nothing is not.
    published: '',
  };
}

/** Take this connection's declaration: normalised once, written to the state of
 *  the socket that made it. */
export function declareUplinkLeg(leg, declared, textFrames) {
  leg.capacity = uplinkCapacityFor(declared, leg.capacityCeiling);
  leg.textFrames = textFrames === true;
}
