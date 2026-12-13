import assert from 'node:assert/strict';
import test from 'node:test';
import {
  base64ToBytes,
  base64UrlToBytes,
  bytesToBase64,
  bytesToBase64Url,
  encodeBase64Lut,
} from './base64';

test('bytesToBase64 and encodeBase64Lut match Buffer across boundary lengths and subarrays', () => {
  const allBytes = Uint8Array.from({ length: 256 }, (_, index) => index);
  for (const length of [0, 1, 2, 3, 4, 5, 6, 15, 16, 17, 63, 64, 65, 255, 256]) {
    const slice = allBytes.subarray(0, length);
    const expectedStd = Buffer.from(slice).toString('base64');
    const expectedUrl = Buffer.from(slice).toString('base64url');
    assert.equal(bytesToBase64(slice), expectedStd, `std len=${length}`);
    assert.equal(encodeBase64Lut(slice, false), expectedStd, `lut std len=${length}`);
    assert.equal(bytesToBase64Url(slice), expectedUrl, `url len=${length}`);
    assert.equal(encodeBase64Lut(slice, true), expectedUrl, `lut url len=${length}`);
    assert.deepEqual(base64ToBytes(expectedStd), slice, `decode std len=${length}`);
    if (length > 0) {
      assert.deepEqual(base64UrlToBytes(expectedUrl), slice, `decode url len=${length}`);
    }
  }

  // Non-zero byteOffset subarray must encode only the view window.
  const view = allBytes.subarray(7, 20);
  assert.equal(bytesToBase64(view), Buffer.from(view).toString('base64'));
  assert.equal(bytesToBase64Url(view), Buffer.from(view).toString('base64url'));
  assert.equal(encodeBase64Lut(view, false), Buffer.from(view).toString('base64'));
  assert.equal(encodeBase64Lut(view, true), Buffer.from(view).toString('base64url'));

  // Large payload (> 64 KiB, past the old 0x8000 String.fromCharCode chunk boundary).
  const large = new Uint8Array(100_003);
  for (let i = 0; i < large.length; i += 1) large[i] = (i * 31) & 0xff;
  const expectedLarge = Buffer.from(large).toString('base64');
  assert.equal(bytesToBase64(large), expectedLarge);
  assert.equal(encodeBase64Lut(large, false), expectedLarge);
  assert.deepEqual(base64ToBytes(expectedLarge), large);
});

test('base64ToBytes and base64UrlToBytes reject malformed inputs', () => {
  assert.throws(() => base64UrlToBytes(''));
  assert.throws(() => base64UrlToBytes('abc+def'));
  assert.throws(() => base64UrlToBytes('abcd='));
  assert.throws(() => base64UrlToBytes('a'));
  assert.throws(() => base64ToBytes('!invalid!'));
  assert.throws(() => base64ToBytes('a'));
  assert.throws(() => base64ToBytes('ab=c'));
  assert.deepEqual(base64ToBytes(''), new Uint8Array(0));
  assert.deepEqual(base64ToBytes(' Zm9v\nYmFy '), Uint8Array.from(Buffer.from('foobar')));
});
