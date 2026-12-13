import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import test from 'node:test';
import { sha256Bytes, sha256Hex } from './sha256';

test('sha256Bytes matches node:crypto across padding and block boundaries', () => {
  const lengths = [0, 1, 3, 55, 56, 57, 63, 64, 65, 119, 120, 127, 128, 129, 1000, 4096];
  for (const length of lengths) {
    const input = new Uint8Array(length);
    for (let i = 0; i < length; i += 1) input[i] = (i * 73 + 17) & 0xff;
    const expected = new Uint8Array(createHash('sha256').update(input).digest());
    assert.deepEqual(sha256Bytes(input), expected, `len=${length}`);
  }
});

test('sha256Hex matches node:crypto for ASCII and multi-byte UTF-8', async () => {
  for (const text of ['', 'abc', 'a'.repeat(56), '한글 🚀 SHA-256 test']) {
    const expected = createHash('sha256').update(text, 'utf8').digest('hex');
    assert.equal(await sha256Hex(text), expected);
  }
});
