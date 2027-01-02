import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import test from 'node:test';

import {
  decodeHookResponseBody,
  failHookPending,
  handleHookRequest,
  HOOK_SECURITY_HEADERS,
  MAX_HOOK_RESPONSE_BODY_BYTES,
  runHookLeg,
} from './relay-hook.mjs';
import { recordingResponse } from './test-recording-response.mjs';

function assertHookSecurityHeaders(headers) {
  assert.equal(headers['X-Content-Type-Options'], 'nosniff');
  assert.equal(headers['X-Frame-Options'], 'DENY');
  assert.equal(headers['Referrer-Policy'], 'no-referrer');
  assert.equal(headers['Cache-Control'], 'no-store');
  assert.equal(headers['Content-Security-Policy'], "default-src 'none'; frame-ancestors 'none'");
}

test('webhook relay responses enforce strict base64 and byte limits', () => {
  assert.equal(decodeHookResponseBody(Buffer.from('ok').toString('base64')).toString(), 'ok');
  assert.throws(() => decodeHookResponseBody('not base64!'), /invalid hook response body/);
  assert.throws(
    () => decodeHookResponseBody('A'.repeat(Math.ceil(MAX_HOOK_RESPONSE_BODY_BYTES / 3) * 4 + 4)),
    /invalid hook response body/
  );
});

test('hook HTTP answers 400/404/503 without a live agent', () => {
  const response = recordingResponse();
  const { recorded } = response;
  handleHookRequest(new Map(), { allow: () => true }, 64, { url: 'http://[', headers: {}, socket: {} }, response);
  assert.equal(recorded[0].status, 400);

  handleHookRequest(new Map(), { allow: () => true }, 64, { url: '/nope', headers: {}, socket: {} }, response);
  assert.equal(recorded[1].status, 404);
  assert.equal(recorded[1].body, '{"error":"not found"}');

  handleHookRequest(
    new Map(),
    { allow: () => true },
    64,
    { url: '/hook/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee/x', headers: {}, socket: {} },
    response
  );
  assert.equal(recorded[2].status, 503);
  assert.equal(recorded[2].body, '{"error":"agent offline"}');
});

test('a dropped hook leg fails every pending HTTP response', () => {
  const response = recordingResponse();
  const { recorded } = response;
  const timer = setTimeout(() => {}, 60_000);
  timer.unref?.();
  const entry = { pending: new Map([['req', { response, timer }]]) };
  failHookPending(entry);
  assert.equal(entry.pending.size, 0);
  assert.equal(recorded[0].status, 502);
  assert.equal(recorded[0].body, '{"error":"agent disconnected"}');
});

test('hook rate limits destroy the request before a body is read', () => {
  const request = new EventEmitter();
  request.url = '/hook/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee';
  request.headers = {};
  request.socket = { remoteAddress: '203.0.113.8' };
  request.destroy = () => {
    request.destroyed = true;
  };
  const response = recordingResponse();
  const { recorded } = response;
  handleHookRequest(new Map(), { allow: () => false }, 64, request, response);
  assert.equal(recorded[0].status, 429);
  assert.equal(recorded[0].headers['Retry-After'], '60');
  assertHookSecurityHeaders(recorded[0].headers);
  assert.equal(request.destroyed, true);
});

test('all webhook HTTP responses (errors and forwarded agent replies) include standard security headers', () => {
  assertHookSecurityHeaders(HOOK_SECURITY_HEADERS);
  // Error responses carry all security headers.
  const errRes = recordingResponse();
  handleHookRequest(new Map(), { allow: () => true }, 64, { url: '/nope', headers: {}, socket: {} }, errRes);
  assertHookSecurityHeaders(errRes.recorded[0].headers);

  // Forwarded upstream response carries all security headers even if agent sends custom headers.
  const liveHooks = new Map();
  const deviceId = 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee';
  const sentToAgent = [];
  const agentSocket = new EventEmitter();
  agentSocket.OPEN = 1;
  agentSocket.readyState = 1;
  agentSocket.bufferedAmount = 0;
  agentSocket.send = (text) => sentToAgent.push(JSON.parse(text));
  agentSocket.close = () => {};
  runHookLeg(liveHooks, deviceId, agentSocket, {
    ingress: { ceiling: 10_000_000, reservation: 1024, window: 65536, transport: 1024 * 1024 },
  });

  const req = new EventEmitter();
  req.method = 'POST';
  req.url = `/hook/${deviceId}/stripe`;
  req.headers = { 'content-type': 'application/json' };
  req.socket = { remoteAddress: '198.51.100.1' };
  const okRes = recordingResponse();
  handleHookRequest(liveHooks, { allow: () => true }, 64, req, okRes);
  req.emit('data', Buffer.from('{"ok":true}'));
  req.emit('end');
  assert.equal(sentToAgent.length, 1);

  agentSocket.emit(
    'message',
    Buffer.from(
      JSON.stringify({
        type: 'http-response',
        id: sentToAgent[0].id,
        status: 200,
        headers: {
          'content-type': 'application/json',
          'x-frame-options': 'ALLOWALL',
          'cache-control': 'public, max-age=3600',
        },
        body: Buffer.from('{"received":true}').toString('base64'),
      })
    )
  );
  assert.equal(okRes.recorded.length, 1);
  assert.equal(okRes.recorded[0].status, 200);
  assert.equal(okRes.recorded[0].body.toString(), '{"received":true}');
  assertHookSecurityHeaders(okRes.recorded[0].headers);
});
