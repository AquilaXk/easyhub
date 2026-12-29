// Slow-consumer guards: a phone that stops draining would otherwise buffer
// the whole push stream in relay memory (1GB box, thousands of legs). Pushes
// are recoverable (state resync + terminal repaint) so they drop first.
const SKIP_PUSH_BUFFER_BYTES = 1024 * 1024;
// Per-leg queue budgets. A leg with an EMPTY queue may always take one frame of
// any supported size; these bound accumulation on a leg that is not draining,
// and admission runs before the enqueue so nothing overshoots by a full frame.
const PHONE_QUEUE_LIMIT_BYTES = 8 * 1024 * 1024;
const UPLINK_QUEUE_LIMIT_BYTES = 8 * 1024 * 1024;
// Self-throttle for the phone -> desktop direction: a phone stops being READ
// while its OWN frames are outstanding. The state is per leg, so one slow phone
// never stalls a sibling leg or the shared desktop socket.
const UPLINK_PAUSE_BYTES = 2 * 1024 * 1024;
// The pause lifts on that leg's own flush callback; this is the safety net for
// a callback that never arrives (peer died mid-write).
const LEG_RESUME_TIMEOUT_MS = 10_000;
// Box-level ceiling across every leg: per-leg budgets bound one conversation,
// this bounds the process, so N congested legs cannot add up to the heap.
export const MAX_INFLIGHT_BYTES = 128 * 1024 * 1024;

// Bytes handed to sockets that have not flushed them yet.
let inflightBytes = 0;

export function relayInflightBytes() {
  return inflightBytes;
}

export function frameBytes(data) {
  if (typeof data === 'string') return Buffer.byteLength(data);
  if (data && typeof data.byteLength === 'number') return data.byteLength;
  if (data && typeof data.length === 'number') return data.length;
  return 0;
}

/**
 * Admission decision for one frame on one leg, before anything is enqueued.
 * `'send'` hands it over, `'drop'` skips a recoverable push, `'slow'` cuts a leg
 * that is not draining, `'busy'` cuts one the box can no longer carry.
 */
export function admitFrame({
  queued = 0,
  size = 0,
  budget = PHONE_QUEUE_LIMIT_BYTES,
  droppable = false,
  inflight = 0,
  ceiling = MAX_INFLIGHT_BYTES,
}) {
  if (inflight + size > ceiling) return droppable ? 'drop' : 'busy';
  // An idle leg may always take one frame: the budget bounds ACCUMULATION, not
  // the payload size a supported client is allowed to send.
  if (queued > 0 && queued + size > budget) return droppable ? 'drop' : 'slow';
  return 'send';
}

/** Charge one frame to the socket holding it; the returned release runs when
 *  the frame flushes (ws always calls the callback, including on failure). */
function chargeFrame(socket, size) {
  socket.pendingBytes = (socket.pendingBytes || 0) + size;
  socket.pendingEpoch = socket.pendingEpoch || 0;
  const epoch = socket.pendingEpoch;
  inflightBytes += size;
  let released = false;
  return () => {
    if (released || socket.pendingEpoch !== epoch) return;
    released = true;
    socket.pendingBytes = Math.max(0, socket.pendingBytes - size);
    inflightBytes = Math.max(0, inflightBytes - size);
  };
}

/** A leg that goes away takes its outstanding charge with it: callbacks for
 *  frames it never flushed would otherwise never run. The epoch bump makes the
 *  stale releases no-ops so the counter cannot drift. */
export function releaseLeg(socket) {
  inflightBytes = Math.max(0, inflightBytes - (socket.pendingBytes || 0));
  socket.pendingBytes = 0;
  socket.pendingEpoch = (socket.pendingEpoch || 0) + 1;
}

export function applyLegFlow(socket) {
  const parked = Boolean(socket.legPausedUplink || socket.legPausedIngress);
  if (parked === Boolean(socket.legParked)) return;
  socket.legParked = parked;
  try {
    if (parked) socket.pause();
    else socket.resume();
  } catch {
    socket.legParked = !parked;
  }
}

/** Stop reading from ONE leg until its own frames flush. */
function pauseLeg(socket) {
  if (!socket || socket.legPausedUplink) return;
  socket.legPausedUplink = true;
  applyLegFlow(socket);
  socket.legResumeTimer = setTimeout(() => resumeLeg(socket), LEG_RESUME_TIMEOUT_MS);
  socket.legResumeTimer.unref?.();
}

function resumeLeg(socket) {
  if (!socket?.legPausedUplink) return;
  socket.legPausedUplink = false;
  clearTimeout(socket.legResumeTimer);
  socket.legResumeTimer = null;
  applyLegFlow(socket);
}

function closeLeg(socket, decision) {
  const busy = decision === 'busy';
  try {
    socket.close(busy ? 4009 : 4008, busy ? 'relay busy' : 'slow consumer');
  } catch {
    /* already gone */
  }
}

function hintResync(phone) {
  if (phone.resyncHinted) return;
  phone.resyncHinted = true;
  try {
    phone.send('{"resync":1}');
  } catch {
    /* phone vanished */
  }
}

/** Desktop -> phone, admitted per phone leg. `pressure` 'cut' closes the leg on a box-level refusal; 'defer' (fan-out) keeps a leg with no congestion of its own and hints it to resync. */
export function sendToPhone(phone, data, droppable, pressure = 'cut') {
  if (phone.readyState !== phone.OPEN) return false;
  const queued = phone.bufferedAmount || 0;
  if (droppable && queued > SKIP_PUSH_BUFFER_BYTES) {
    hintResync(phone);
    return false;
  }
  const size = frameBytes(data);
  const decision = admitFrame({
    queued,
    size,
    budget: PHONE_QUEUE_LIMIT_BYTES,
    droppable,
    inflight: inflightBytes,
    ceiling: phone.inflightCeiling || MAX_INFLIGHT_BYTES,
  });
  if (decision === 'drop' || (decision === 'busy' && pressure === 'defer')) {
    hintResync(phone);
    return false;
  }
  if (decision !== 'send') {
    closeLeg(phone, decision);
    return false;
  }
  phone.resyncHinted = false;
  const release = chargeFrame(phone, size);
  try {
    phone.send(data, release);
  } catch {
    release();
  }
  return true;
}

/** Release stale uplink accounting and resume reads on a phone leg whose
 *  target desktop session was superseded or went away. The epoch bump makes
 *  stale flush callbacks from the previous desktop socket no-ops. */
export function releasePhoneUplink(phone) {
  if (!phone) return;
  phone.uplinkEpoch = (phone.uplinkEpoch || 0) + 1;
  phone.uplinkBytes = 0;
  resumeLeg(phone);
}

/** Phone -> desktop: bytes are charged to the desktop socket, the pause applies to the producing phone leg and is lifted by its flush. */
export function sendUplink(phone, desktop, payload) {
  if (!desktop || desktop.readyState !== desktop.OPEN) return false;
  const size = frameBytes(payload);
  const queued = phone.uplinkBytes || 0;
  const decision = admitFrame({
    queued,
    size,
    budget: UPLINK_QUEUE_LIMIT_BYTES,
    inflight: inflightBytes,
    ceiling: phone.inflightCeiling || MAX_INFLIGHT_BYTES,
  });
  if (decision !== 'send') {
    closeLeg(phone, decision);
    return false;
  }
  const uplinkEpoch = phone.uplinkEpoch || 0;
  phone.uplinkBytes = queued + size;
  const release = chargeFrame(desktop, size);
  const settle = () => {
    release();
    if ((phone.uplinkEpoch || 0) !== uplinkEpoch) return;
    phone.uplinkBytes = Math.max(0, (phone.uplinkBytes || 0) - size);
    if ((phone.uplinkBytes || 0) <= UPLINK_PAUSE_BYTES) resumeLeg(phone);
  };
  try {
    desktop.send(payload, settle);
  } catch {
    settle();
    return false;
  }
  if (phone.uplinkBytes > UPLINK_PAUSE_BYTES) pauseLeg(phone);
  return true;
}
