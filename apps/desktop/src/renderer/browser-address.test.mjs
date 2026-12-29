import assert from 'node:assert/strict';
import test from 'node:test';

import { normalizeAddressInput } from './browser-address.ts';

test('bare localhost and IPv4/IPv6 addresses default to http:// instead of https://', () => {
  assert.equal(normalizeAddressInput('localhost'), 'http://localhost');
  assert.equal(normalizeAddressInput('localhost:3000'), 'http://localhost:3000');
  assert.equal(
    normalizeAddressInput('localhost:5173/dashboard?tab=1#top'),
    'http://localhost:5173/dashboard?tab=1#top'
  );
  assert.equal(normalizeAddressInput('127.0.0.1'), 'http://127.0.0.1');
  assert.equal(normalizeAddressInput('127.0.0.1:8080/api'), 'http://127.0.0.1:8080/api');
  assert.equal(normalizeAddressInput('192.168.1.42:9000'), 'http://192.168.1.42:9000');
  assert.equal(normalizeAddressInput('[::1]'), 'http://[::1]');
  assert.equal(normalizeAddressInput('[::1]:3000/app'), 'http://[::1]:3000/app');
  assert.equal(normalizeAddressInput('[2001:db8::1]:8080'), 'http://[2001:db8::1]:8080');
});

test('explicit schemes pass through, public domains default to https://, and non-hosts search', () => {
  assert.equal(normalizeAddressInput('https://localhost:3000'), 'https://localhost:3000');
  assert.equal(normalizeAddressInput('http://example.com'), 'http://example.com');
  assert.equal(normalizeAddressInput('example.com'), 'https://example.com');
  assert.equal(normalizeAddressInput('sub.example.com:8443/path'), 'https://sub.example.com:8443/path');
  // Out-of-range IPv4 octets are treated as search queries, not valid IPv4.
  assert.match(normalizeAddressInput('999.999.999.999'), /^https:\/\/www\.google\.com\/search\?q=/);
  assert.match(normalizeAddressInput('hello world'), /^https:\/\/www\.google\.com\/search\?q=hello%20world$/);
  assert.equal(normalizeAddressInput('   '), '');
});
