import { MAX_FRAME_BYTES, MAX_WS_PAYLOAD_BYTES } from './capacity.mjs';
import { applyLegFlow } from './flow.mjs';

export const INGRESS_RESERVATION_BYTES = MAX_WS_PAYLOAD_BYTES;
export const MAX_INGRESS_BYTES = 2 * INGRESS_RESERVATION_BYTES;
export const INGRESS_FREE_WINDOW_BYTES = 256 * 1024;
// The meter reads WebSocket framing rather than counting raw bytes, so it needs
// the header window: 2 bytes of prefix, up to 8 more for an extended length,
// and a 4-byte mask key on every client -> server frame.
const WS_MAX_HEADER_BYTES = 14;
// How much of a refused frame's payload is read to name the client it belongs
// to: the binary routing header, or the head of a JSON envelope. Bounded on
// purpose — the id has to be readable without ever holding the payload.
export const OVERSIZE_ID_SCAN_BYTES = 512;
const MAX_ANNOUNCED_QUEUE = 256;
// A holder that stops making progress pins box memory for a peer that went
// quiet mid-frame; a parked leg cannot answer a ping while it is not read.
// Both are bounded on the heartbeat sweep.
export const INGRESS_STALL_TIMEOUT_MS = 30_000;
export const INGRESS_WAIT_TIMEOUT_MS = 60_000;

let ingressReservedBytes = 0;
let ingressPeakBytes = 0;
let ingressDeferrals = 0;
// FIFO: the leg that has waited longest takes the next reservation, so a busy
// box cannot starve one conversation indefinitely.
const ingressWaiting = new Set();

export function relayIngressStats() {
  return {
    reserved: ingressReservedBytes,
    peak: ingressPeakBytes,
    waiting: ingressWaiting.size,
    deferrals: ingressDeferrals,
  };
}

export function resetRelayIngressStats() {
  ingressPeakBytes = ingressReservedBytes;
  ingressDeferrals = 0;
}

/**
 * Ingress decision for ONE leg, taken while its message is still arriving.
 * `'read'` keeps reading, `'reserve'` charges this leg's worst case to the box
 * pool, `'wait'` parks the leg until the pool has room for it.
 */
export function admitIngress({
  pending = 0,
  holding = false,
  window = INGRESS_FREE_WINDOW_BYTES,
  reservation = INGRESS_RESERVATION_BYTES,
  reserved = 0,
  ceiling = MAX_INGRESS_BYTES,
}) {
  if (holding || pending <= window) return 'read';
  return reserved + reservation > ceiling ? 'wait' : 'reserve';
}

function frameHeaderLength(header) {
  const marker = header[1] & 0x7f;
  let extendedLengthBytes = 0;
  if (marker === 126) extendedLengthBytes = 2;
  else if (marker === 127) extendedLengthBytes = 8;
  const maskBytes = (header[1] & 0x80) === 0x80 ? 4 : 0;
  return 2 + extendedLengthBytes + maskBytes;
}

function decodeFrameHeader(header, maskBuf) {
  const marker = header[1] & 0x7f;
  let length = marker;
  let cursor = 2;
  if (marker === 126) {
    length = header.readUInt16BE(2);
    cursor = 4;
  } else if (marker === 127) {
    length = Number(header.readBigUInt64BE(2));
    cursor = 10;
  }
  const masked = (header[1] & 0x80) === 0x80;
  if (masked) {
    maskBuf[0] = header[cursor];
    maskBuf[1] = header[cursor + 1];
    maskBuf[2] = header[cursor + 2];
    maskBuf[3] = header[cursor + 3];
  }
  return {
    opcode: header[0] & 0x0f,
    fin: (header[0] & 0x80) === 0x80,
    length,
    masked,
  };
}

function captureIngressHead(state, chunk, offset, take) {
  if (state.headLength >= OVERSIZE_ID_SCAN_BYTES) return;
  const wanted = Math.min(take, OVERSIZE_ID_SCAN_BYTES - state.headLength);
  const masked = state.masked;
  const maskBuf = state.maskBuf;
  for (let index = 0; index < wanted; index += 1) {
    const byte = chunk[offset + index];
    state.head[state.headLength] = masked ? byte ^ maskBuf[(state.payloadSeen + index) & 3] : byte;
    state.headLength += 1;
  }
}

function flushIngressRefusal(socket, frameEnded = false) {
  const state = socket.ingress;
  if (!state.refusalDue) return;
  if (!frameEnded && state.headLength < OVERSIZE_ID_SCAN_BYTES) return;
  state.refusalDue = false;
  const head = state.headLength > 0 ? state.head.subarray(0, state.headLength) : null;
  // Quote the ceiling this leg would enforce for a message of THIS wire form,
  // so every refusal a client sees names the same number it can keep.
  const limit = socket.oversizeLimitFor ? socket.oversizeLimitFor(state.messageBinary) : state.limit;
  socket.oversizeSignal?.(state.refusalBytes, limit, head, state.messageBinary);
}

function takeIngressReservation(socket) {
  const state = socket.ingress;
  if (!state || state.holding) return;
  state.holding = true;
  state.progressAt = Date.now();
  ingressReservedBytes += state.reservation;
  if (ingressReservedBytes > ingressPeakBytes) ingressPeakBytes = ingressReservedBytes;
}

function parkForIngress(socket) {
  const state = socket.ingress;
  if (!state || state.waiting) return;
  state.waiting = true;
  state.waitingSince = Date.now();
  ingressDeferrals += 1;
  ingressWaiting.add(socket);
  socket.legPausedIngress = true;
  applyLegFlow(socket);
}

function evaluateLegIngress(socket) {
  const state = socket.ingress;
  if (!state || socket.readyState !== socket.OPEN) return;
  const decision = admitIngress({
    pending: state.pending,
    holding: state.holding,
    window: state.window,
    reservation: state.reservation,
    reserved: ingressReservedBytes,
    ceiling: state.ceiling,
  });
  if (decision === 'read') {
    state.progressAt = Date.now();
    return;
  }
  if (decision === 'reserve') {
    takeIngressReservation(socket);
    return;
  }
  parkForIngress(socket);
}

/** A frame header is complete: commit what it declares. */
function startIngressFrame(socket) {
  const state = socket.ingress;
  const { opcode, fin, length, masked } = decodeFrameHeader(state.header, state.maskBuf);
  state.masked = masked;
  state.control = opcode >= 0x8;
  state.fin = fin;
  state.payloadRemaining = length;
  state.payloadSeen = 0;
  state.headerBytes = 0;
  state.headerNeeded = 2;
  // Control frames are answered by ws itself and never become a message: they
  // hold no memory, so they are charged nothing.
  if (state.control) return;
  if (opcode !== 0x0) {
    // A new message starts here; a continuation adds to the one in progress.
    state.pending = 0;
    state.currentReserved = false;
    state.announced = false;
    state.headLength = 0;
    state.refusalDue = false;
    // Which wire form this message arrived in decides which ceiling applies to
    // it, and a continuation inherits the one its first frame set.
    state.messageBinary = opcode === 0x2;
  }
  state.pending += length;
  if (state.pending > state.window) state.currentReserved = true;
  // ws destroys the socket (1009) past its own ceiling, so a message over `transport` is refused at declaration, continuations included; anything smaller is refused on delivery.
  if (!state.announced && state.pending > state.transport) {
    state.announced = true;
    state.refusalDue = true;
    // This frame's declared bytes plus every fragment already declared for the
    // same message: what the sender committed to before the transport gave up.
    state.refusalBytes = state.pending;
  }
  evaluateLegIngress(socket);
  // A fragmented message already has its head captured, so its refusal can go
  // out now instead of waiting for payload that ws will never accept.
  flushIngressRefusal(socket);
}

function finishIngressFrame(socket) {
  const state = socket.ingress;
  state.masked = false;
  if (state.control) return;
  flushIngressRefusal(socket, true);
  if (!state.fin) return;
  let slot;
  if (state.announcedCount === MAX_ANNOUNCED_QUEUE) {
    slot = state.announcedHead;
    const droppedWord = slot >>> 5;
    const droppedBit = 1 << (slot & 31);
    if ((state.reservedBits[droppedWord] & droppedBit) !== 0) {
      state.reservedQueued = Math.max(0, state.reservedQueued - 1);
      state.reservedBits[droppedWord] &= ~droppedBit;
    }
    state.announcedHead = (state.announcedHead + 1) & (MAX_ANNOUNCED_QUEUE - 1);
  } else {
    slot = (state.announcedHead + state.announcedCount) & (MAX_ANNOUNCED_QUEUE - 1);
    state.announcedCount += 1;
  }
  const word = slot >>> 5;
  const bit = 1 << (slot & 31);
  if (state.announced) state.announcedBits[word] |= bit;
  else state.announcedBits[word] &= ~bit;
  if (state.currentReserved) {
    state.reservedBits[word] |= bit;
    state.reservedQueued += 1;
  } else {
    state.reservedBits[word] &= ~bit;
  }
  state.announced = false;
  state.currentReserved = false;
  // The bytes stop being in flight here; the reservation goes back on delivery.
  state.pending = 0;
}

function consumeIngressBytes(socket, chunk) {
  const state = socket.ingress;
  let offset = 0;
  while (offset < chunk.length) {
    if (state.payloadRemaining > 0) {
      const take = Math.min(state.payloadRemaining, chunk.length - offset);
      if (!state.control && (!state.fin || state.refusalDue)) {
        captureIngressHead(state, chunk, offset, take);
      }
      state.payloadSeen += take;
      state.payloadRemaining -= take;
      offset += take;
      state.progressAt = Date.now();
      flushIngressRefusal(socket);
      if (state.payloadRemaining === 0) finishIngressFrame(socket);
      continue;
    }
    const take = Math.min(state.headerNeeded - state.headerBytes, chunk.length - offset);
    chunk.copy(state.header, state.headerBytes, offset, offset + take);
    state.headerBytes += take;
    offset += take;
    if (state.headerBytes === 2) state.headerNeeded = frameHeaderLength(state.header);
    if (state.headerBytes < state.headerNeeded) continue;
    startIngressFrame(socket);
    if (state.payloadRemaining === 0) finishIngressFrame(socket);
  }
}

/** Meter a leg's arriving bytes off the raw socket by reading WebSocket framing: the header declares the payload length, and header, mask and control-frame bytes are not counted. Exact because permessage-deflate is disabled. */
export function trackLegIngress(socket, rawSocket, options = {}) {
  const {
    ceiling = MAX_INGRESS_BYTES,
    reservation = INGRESS_RESERVATION_BYTES,
    window = INGRESS_FREE_WINDOW_BYTES,
    limit = MAX_FRAME_BYTES,
    transport = MAX_WS_PAYLOAD_BYTES,
  } = options;
  const state = {
    // Application bytes committed to the message currently on the wire.
    pending: 0,
    currentReserved: false,
    holding: false,
    waiting: false,
    announced: false,
    // One bit per message that completed on the wire, in delivery order (256-slot circular bitset).
    announcedBits: new Uint32Array(MAX_ANNOUNCED_QUEUE >>> 5),
    // One bit per completed-but-undelivered message that needed a reservation, so an earlier
    // frame's delivery never drops a reservation held for a subsequent queued or in-flight frame.
    reservedBits: new Uint32Array(MAX_ANNOUNCED_QUEUE >>> 5),
    reservedQueued: 0,
    announcedHead: 0,
    announcedCount: 0,
    progressAt: Date.now(),
    waitingSince: 0,
    ceiling,
    reservation,
    window,
    limit,
    transport,
    // WebSocket frame cursor.
    header: Buffer.allocUnsafe(WS_MAX_HEADER_BYTES),
    headerBytes: 0,
    headerNeeded: 2,
    payloadRemaining: 0,
    payloadSeen: 0,
    maskBuf: Buffer.allocUnsafe(4),
    masked: false,
    control: false,
    fin: false,
    messageBinary: false,
    head: Buffer.allocUnsafe(OVERSIZE_ID_SCAN_BYTES),
    headLength: 0,
    refusalDue: false,
    refusalBytes: 0,
  };
  socket.ingress = state;
  if (!rawSocket || typeof rawSocket.prependListener !== 'function') return;
  rawSocket.prependListener('data', (chunk) => {
    if (!Buffer.isBuffer(chunk) || chunk.length === 0) return;
    consumeIngressBytes(socket, chunk);
  });
}

function pumpIngressWaiting() {
  for (const socket of ingressWaiting) {
    const state = socket.ingress;
    if (!state?.waiting || socket.readyState !== socket.OPEN) {
      ingressWaiting.delete(socket);
      if (state) state.waiting = false;
      continue;
    }
    if (ingressReservedBytes + state.reservation > state.ceiling) return;
    ingressWaiting.delete(socket);
    state.waiting = false;
    takeIngressReservation(socket);
    socket.legPausedIngress = false;
    applyLegFlow(socket);
  }
}

/** Give the pool back and wake whoever has waited longest for it. */
function releaseIngressReservation(socket) {
  const state = socket.ingress;
  if (!state?.holding) return;
  state.holding = false;
  ingressReservedBytes = Math.max(0, ingressReservedBytes - state.reservation);
  pumpIngressWaiting();
}

/** Returns whether this message was already refused while arriving; one queued answer per completed message, in delivery order. */
export function noteIngressDelivery(socket) {
  const state = socket.ingress;
  if (!state) return false;
  state.progressAt = Date.now();
  let wasAnnounced = false;
  if (state.announcedCount > 0) {
    const slot = state.announcedHead;
    state.announcedHead = (state.announcedHead + 1) & (MAX_ANNOUNCED_QUEUE - 1);
    state.announcedCount -= 1;
    const word = slot >>> 5;
    const bit = 1 << (slot & 31);
    wasAnnounced = (state.announcedBits[word] & bit) !== 0;
    if ((state.reservedBits[word] & bit) !== 0) {
      state.reservedBits[word] &= ~bit;
      state.reservedQueued = Math.max(0, state.reservedQueued - 1);
    }
  }
  // Preserve the reservation if another completed message still queued for delivery
  // or the next message currently arriving on the wire requires it.
  if (state.reservedQueued === 0 && !state.currentReserved) {
    releaseIngressReservation(socket);
  }
  return wasAnnounced;
}

/** A leg that goes away (or is cut) hands its slice of the pool back, and the
 *  next waiter takes it. */
export function releaseIngressLeg(socket) {
  const state = socket.ingress;
  if (!state) return;
  if (state.waiting) {
    state.waiting = false;
    ingressWaiting.delete(socket);
  }
  state.pending = 0;
  state.currentReserved = false;
  state.reservedQueued = 0;
  state.announcedCount = 0;
  state.announcedHead = 0;
  state.reservedBits.fill(0);
  socket.legPausedIngress = false;
  applyLegFlow(socket);
  releaseIngressReservation(socket);
}
