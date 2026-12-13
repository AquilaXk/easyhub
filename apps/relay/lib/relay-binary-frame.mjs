import { isRoutingId } from './ids.mjs';

const MAGIC_U32 = 0x4d585201;
const HEADER_BYTES = 6;
/** Envelope overhead is this header plus the client id — a FIXED cost, which is
 *  what lets a routing hop promise "a message of size N still fits". The JSON
 *  envelope cannot make that promise: it escapes the payload it carries. */
export const RELAY_BINARY_HEADER_BYTES = HEADER_BYTES;
const FLAG_DROPPABLE = 1;
// The payload is UTF-8 text that the receiver must hand on as a string. It
// lets a text message ride the envelope that cannot inflate.
const FLAG_TEXT = 2;

function asBufferView(value) {
  if (Buffer.isBuffer(value)) return value;
  if (ArrayBuffer.isView(value)) return Buffer.from(value.buffer, value.byteOffset, value.byteLength);
  if (value instanceof ArrayBuffer) return Buffer.from(value);
  return Buffer.from(value);
}

export function encodeRelayBinaryFrame({ clientId, data, droppable = false, text = false }) {
  const id = Buffer.from(String(clientId || ''), 'utf8');
  const payload = asBufferView(data);
  if (id.length < 1 || id.length > 64) throw new TypeError('clientId is invalid.');
  const frame = Buffer.allocUnsafe(HEADER_BYTES + id.length + payload.length);
  frame.writeUInt32BE(MAGIC_U32, 0);
  frame[4] = (droppable ? FLAG_DROPPABLE : 0) | (text ? FLAG_TEXT : 0);
  frame[5] = id.length;
  id.copy(frame, HEADER_BYTES);
  payload.copy(frame, HEADER_BYTES + id.length);
  return frame;
}

export function decodeRelayBinaryFrame(raw) {
  const frame = asBufferView(raw);
  if (frame.length < HEADER_BYTES + 1 || frame.readUInt32BE(0) !== MAGIC_U32) return null;
  const idLength = frame[5];
  if (idLength < 1 || idLength > 64 || frame.length < HEADER_BYTES + idLength) return null;
  const clientId = frame.subarray(HEADER_BYTES, HEADER_BYTES + idLength).toString('utf8');
  if (!isRoutingId(clientId)) return null;
  return {
    clientId,
    droppable: (frame[4] & FLAG_DROPPABLE) === FLAG_DROPPABLE,
    // Older senders never set this bit, so an old frame decodes exactly as it
    // did before: `text` is false and `data` stays bytes.
    text: (frame[4] & FLAG_TEXT) === FLAG_TEXT,
    data: frame.subarray(HEADER_BYTES + idLength),
  };
}
