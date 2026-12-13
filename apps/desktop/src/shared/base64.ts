// Canonical Uint8Array <-> base64 / base64url codec for desktop and mobile TS.
// Uses Node Buffer (zero-copy view) when available, Uint8Array.prototype.toBase64
// on modern engines, and a 6-bit LUT fallback for older WebViews.

const B64_BYTES = new Uint8Array(64);
const B64URL_BYTES = new Uint8Array(64);
{
  const std = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
  const url = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_';
  for (let i = 0; i < 64; i += 1) {
    B64_BYTES[i] = std.charCodeAt(i);
    B64URL_BYTES[i] = url.charCodeAt(i);
  }
}

const PAD_BYTE = 0x3d; // '='
const asciiDecoder = new TextDecoder('ascii');

type Uint8ArrayBase64Capable = Uint8Array & {
  toBase64?(options?: { alphabet?: 'base64' | 'base64url'; omitPadding?: boolean }): string;
};

type BufferCtor = {
  from(buffer: ArrayBufferLike, byteOffset: number, byteLength: number): { toString(encoding: string): string };
  from(value: string, encoding: string): Uint8Array;
};

const NODE_BUFFER: BufferCtor | null =
  typeof (globalThis as { Buffer?: unknown }).Buffer === 'function' &&
  typeof (globalThis as { Buffer: { from?: unknown } }).Buffer.from === 'function'
    ? (globalThis as unknown as { Buffer: BufferCtor }).Buffer
    : null;

const HAS_UINT8_TO_BASE64 =
  typeof (Uint8Array.prototype as Uint8ArrayBase64Capable).toBase64 === 'function';

/** Pure-JS 6-bit LUT encoder (exported for direct testing of the fallback path). */
export function encodeBase64Lut(bytes: Uint8Array, urlSafe: boolean): string {
  const len = bytes.length;
  if (len === 0) return '';
  const table = urlSafe ? B64URL_BYTES : B64_BYTES;
  const rem = len % 3;
  const fullEnd = len - rem;
  const outLen = urlSafe ? Math.ceil((len * 4) / 3) : Math.ceil(len / 3) * 4;
  const out = new Uint8Array(outLen);
  let di = 0;
  for (let si = 0; si < fullEnd; si += 3) {
    const n = (bytes[si] << 16) | (bytes[si + 1] << 8) | bytes[si + 2];
    out[di] = table[(n >>> 18) & 63];
    out[di + 1] = table[(n >>> 12) & 63];
    out[di + 2] = table[(n >>> 6) & 63];
    out[di + 3] = table[n & 63];
    di += 4;
  }
  if (rem === 1) {
    const n = bytes[fullEnd];
    out[di] = table[n >>> 2];
    out[di + 1] = table[(n & 3) << 4];
    if (!urlSafe) {
      out[di + 2] = PAD_BYTE;
      out[di + 3] = PAD_BYTE;
    }
  } else if (rem === 2) {
    const n = (bytes[fullEnd] << 8) | bytes[fullEnd + 1];
    out[di] = table[n >>> 10];
    out[di + 1] = table[(n >>> 4) & 63];
    out[di + 2] = table[(n & 15) << 2];
    if (!urlSafe) {
      out[di + 3] = PAD_BYTE;
    }
  }
  return asciiDecoder.decode(out);
}

/** Encodes `bytes` as standard padded RFC 4648 base64. */
export function bytesToBase64(bytes: Uint8Array): string {
  if (bytes.byteLength === 0) return '';
  if (NODE_BUFFER) {
    return NODE_BUFFER.from(bytes.buffer, bytes.byteOffset, bytes.byteLength).toString('base64');
  }
  if (HAS_UINT8_TO_BASE64) {
    return (bytes as Uint8ArrayBase64Capable).toBase64!();
  }
  return encodeBase64Lut(bytes, false);
}

/** Encodes `bytes` as unpadded RFC 4648 base64url. */
export function bytesToBase64Url(bytes: Uint8Array): string {
  if (bytes.byteLength === 0) return '';
  if (NODE_BUFFER) {
    return NODE_BUFFER.from(bytes.buffer, bytes.byteOffset, bytes.byteLength).toString('base64url');
  }
  if (HAS_UINT8_TO_BASE64) {
    return (bytes as Uint8ArrayBase64Capable).toBase64!({ alphabet: 'base64url', omitPadding: true });
  }
  return encodeBase64Lut(bytes, true);
}

/** Decodes standard base64 into a standalone `Uint8Array<ArrayBuffer>`.
 *  Rejects invalid characters or malformed padding. */
export function base64ToBytes(value: string): Uint8Array<ArrayBuffer> {
  if (NODE_BUFFER) {
    // Strip ASCII whitespace as `atob` does, then validate strictly because Buffer.from ignores bad chars.
    const clean = value.replace(/[\t\n\f\r ]+/gu, '');
    if (clean.length % 4 === 1 || !/^[A-Za-z0-9+/]*={0,2}$/u.test(clean)) {
      throw new Error('Invalid base64 value.');
    }
    const eqIndex = clean.indexOf('=');
    if (eqIndex !== -1 && (clean.length % 4 !== 0 || eqIndex < clean.length - 2)) {
      throw new Error('Invalid base64 value.');
    }
    const buf = NODE_BUFFER.from(clean, 'base64');
    const out = new Uint8Array(buf.byteLength);
    out.set(buf);
    return out;
  }
  const binary = atob(value);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) bytes[index] = binary.charCodeAt(index);
  return bytes;
}

/** Decodes non-empty unpadded base64url into a standalone `Uint8Array<ArrayBuffer>`.
 *  Rejects empty strings, padding, or non-base64url characters. */
export function base64UrlToBytes(value: string): Uint8Array<ArrayBuffer> {
  if (!/^[A-Za-z0-9_-]+$/u.test(value) || value.length % 4 === 1) {
    throw new Error('Invalid base64url value.');
  }
  if (NODE_BUFFER) {
    const buf = NODE_BUFFER.from(value, 'base64url');
    const out = new Uint8Array(buf.byteLength);
    out.set(buf);
    return out;
  }
  const padded = value.replaceAll('-', '+').replaceAll('_', '/') + '='.repeat((4 - (value.length % 4)) % 4);
  const binary = atob(padded);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) bytes[index] = binary.charCodeAt(index);
  return bytes;
}
