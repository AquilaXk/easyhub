import assert from 'node:assert/strict';
import test from 'node:test';

import { resolveMobileRelayOrigin } from '../scripts/relay-origin.mjs';

test('an unset relay origin stays empty', () => {
  assert.equal(resolveMobileRelayOrigin(undefined), '');
  assert.equal(resolveMobileRelayOrigin(null), '');
  assert.equal(resolveMobileRelayOrigin(''), '');
  assert.equal(resolveMobileRelayOrigin('   '), '');
});

test('an https origin is trimmed and normalized to scheme://host[:port]', () => {
  assert.equal(resolveMobileRelayOrigin('  https://Relay.Example.com/  '), 'https://relay.example.com');
  assert.equal(resolveMobileRelayOrigin('https://relay.example.com:443/'), 'https://relay.example.com');
  assert.equal(resolveMobileRelayOrigin('https://relay.example.com:8443'), 'https://relay.example.com:8443');
});

test('plain http is accepted only on loopback development hosts', () => {
  assert.equal(resolveMobileRelayOrigin('http://localhost:8787/'), 'http://localhost:8787');
  assert.equal(resolveMobileRelayOrigin('http://127.0.0.1:8787'), 'http://127.0.0.1:8787');
  assert.equal(resolveMobileRelayOrigin('http://[::1]:8787/'), 'http://[::1]:8787');
  assert.throws(() => resolveMobileRelayOrigin('http://relay.example.com'), /EASYHUB_MOBILE_RELAY_ORIGIN/);
  assert.throws(() => resolveMobileRelayOrigin('ws://relay.example.com'), /EASYHUB_MOBILE_RELAY_ORIGIN/);
  assert.throws(() => resolveMobileRelayOrigin('wss://relay.example.com'), /https:\/\//);
});

test('a malformed origin fails with a message naming the variable', () => {
  for (const bad of [
    'not a url',
    'https://relay.example.com/path',
    'https://relay.example.com/?x=1',
    'https://relay.example.com/#frag',
    'https://user:secret@relay.example.com',
    'ftp://relay.example.com',
  ]) {
    assert.throws(() => resolveMobileRelayOrigin(bad), /EASYHUB_MOBILE_RELAY_ORIGIN/, bad);
  }
});
