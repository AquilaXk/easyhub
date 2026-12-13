// SHA-256 (FIPS 180-4) in plain JS, for where Web Crypto's `crypto.subtle`
// is missing: it only exists in secure contexts, and the phone may reach the
// app over plain http.

const K = new Uint32Array([
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
  0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
  0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
  0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
  0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
  0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
  0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
  0xc67178f2,
]);

const utf8Encoder = new TextEncoder();
const HEX_LUT = Array.from({ length: 256 }, (_, byte) => byte.toString(16).padStart(2, '0'));

const rotr = (value: number, bits: number) => (value >>> bits) | (value << (32 - bits));

function compressBlock(block: Uint8Array, offset: number, hash: Uint32Array, w: Uint32Array): void {
  for (let index = 0; index < 16; index += 1) {
    const p = offset + (index << 2);
    w[index] = ((block[p] << 24) | (block[p + 1] << 16) | (block[p + 2] << 8) | block[p + 3]) >>> 0;
  }
  for (let index = 16; index < 64; index += 1) {
    const w15 = w[index - 15];
    const w2 = w[index - 2];
    const s0 = rotr(w15, 7) ^ rotr(w15, 18) ^ (w15 >>> 3);
    const s1 = rotr(w2, 17) ^ rotr(w2, 19) ^ (w2 >>> 10);
    w[index] = (w[index - 16] + s0 + w[index - 7] + s1) >>> 0;
  }
  let a = hash[0];
  let b = hash[1];
  let c = hash[2];
  let d = hash[3];
  let e = hash[4];
  let f = hash[5];
  let g = hash[6];
  let h = hash[7];
  for (let index = 0; index < 64; index += 1) {
    const t1 = (h + (rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25)) + ((e & f) ^ (~e & g)) + K[index] + w[index]) >>> 0;
    const t2 = ((rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22)) + ((a & b) ^ (a & c) ^ (b & c))) >>> 0;
    h = g;
    g = f;
    f = e;
    e = (d + t1) >>> 0;
    d = c;
    c = b;
    b = a;
    a = (t1 + t2) >>> 0;
  }
  hash[0] += a;
  hash[1] += b;
  hash[2] += c;
  hash[3] += d;
  hash[4] += e;
  hash[5] += f;
  hash[6] += g;
  hash[7] += h;
}

/** The SHA-256 digest of `bytes`, as 32 bytes. */
export function sha256Bytes(bytes: Uint8Array): Uint8Array {
  const hash = new Uint32Array([
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
  ]);
  const w = new Uint32Array(64);
  const len = bytes.length;
  const fullEnd = len - (len & 63);
  for (let offset = 0; offset < fullEnd; offset += 64) {
    compressBlock(bytes, offset, hash, w);
  }
  const rem = len - fullEnd;
  const tailLen = rem >= 56 ? 128 : 64;
  const tail = new Uint8Array(tailLen);
  if (rem > 0) tail.set(bytes.subarray(fullEnd, len), 0);
  tail[rem] = 0x80;
  // Bit length = len * 8: high word is floor(len / 2^29), low word is (len << 3) >>> 0.
  const bitHi = Math.floor(len / 0x20000000);
  const bitLo = (len << 3) >>> 0;
  tail[tailLen - 8] = (bitHi >>> 24) & 0xff;
  tail[tailLen - 7] = (bitHi >>> 16) & 0xff;
  tail[tailLen - 6] = (bitHi >>> 8) & 0xff;
  tail[tailLen - 5] = bitHi & 0xff;
  tail[tailLen - 4] = (bitLo >>> 24) & 0xff;
  tail[tailLen - 3] = (bitLo >>> 16) & 0xff;
  tail[tailLen - 2] = (bitLo >>> 8) & 0xff;
  tail[tailLen - 1] = bitLo & 0xff;
  compressBlock(tail, 0, hash, w);
  if (tailLen === 128) compressBlock(tail, 64, hash, w);

  const out = new Uint8Array(32);
  for (let index = 0; index < 8; index += 1) {
    const word = hash[index];
    const p = index << 2;
    out[p] = (word >>> 24) & 0xff;
    out[p + 1] = (word >>> 16) & 0xff;
    out[p + 2] = (word >>> 8) & 0xff;
    out[p + 3] = word & 0xff;
  }
  return out;
}

function hex(bytes: Uint8Array): string {
  let out = '';
  for (let index = 0; index < bytes.length; index += 1) out += HEX_LUT[bytes[index]];
  return out;
}

/** SHA-256 of a string's UTF-8 bytes, as hex: Web Crypto when the context
 *  has it, else the plain-JS digest above. Never rejects — a Web Crypto
 *  failure falls back too, so a digest started and not yet awaited can never
 *  surface as an unhandled rejection. */
export function sha256Hex(value: string): Promise<string> {
  const bytes = utf8Encoder.encode(value);
  const subtle = globalThis.crypto?.subtle;
  if (!subtle) return Promise.resolve(hex(sha256Bytes(bytes)));
  return subtle.digest('SHA-256', bytes).then(
    (digest) => hex(new Uint8Array(digest)),
    () => hex(sha256Bytes(bytes))
  );
}
