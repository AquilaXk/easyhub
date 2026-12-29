import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import { DeviceStore } from './device-store.mjs';
import { CLIENT_TOUCH_REFRESH_MS } from './device-store-auth.mjs';
import { RELAY_RESTART_CLOSE } from './relay-close-codes.mjs';
import { serveStatic } from './relay-static-gate.mjs';
import {
  INGRESS_FREE_WINDOW_BYTES,
  noteIngressDelivery,
  relayIngressStats,
  releaseIngressLeg,
  releasePhoneUplink,
  resetRelayIngressStats,
  sendUplink,
  trackLegIngress,
} from './relay-transport.mjs';
import { inspectRenderer, MAX_ASSETS } from './renderer-readiness.mjs';
import { guardedHttpHandler } from './server/http-router.mjs';
import {
  RECONNECT_JITTER_MAX_MS,
  RECONNECT_JITTER_MIN_MS,
  reconnectJitterMs,
  restartCloseReason,
} from './server/lifecycle.mjs';
import { recordingResponse } from './test-recording-response.mjs';

const SHELL_VERSION = 'a'.repeat(64);

function makeRendererTree(assetCount) {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-readiness-cap-'));
  mkdirSync(join(dir, 'assets'), { recursive: true });
  const declared = [];
  // index.html, boot.js, manifest.webmanifest, sw.js = 4 base files.
  const extraCount = Math.max(0, assetCount - 4);
  for (let i = 0; i < extraCount; i += 1) {
    const name = `assets/chunk-${i}.js`;
    writeFileSync(join(dir, name), `export const n = ${i};`);
    declared.push(name);
  }
  writeFileSync(join(dir, 'boot.js'), 'window.__boot = 1;');
  writeFileSync(join(dir, 'sw.js'), '// sw');
  writeFileSync(join(dir, 'manifest.webmanifest'), JSON.stringify({ name: 'EasyHub', start_url: '/' }));
  writeFileSync(
    join(dir, 'index.html'),
    `<!doctype html><head><meta name="easyhub-shell-version" content="${SHELL_VERSION}">` +
      `<meta name="easyhub-shell-assets" content="${declared.join(',')}"></head><body><script>window.__boot = 1;</script></body>`
  );
  return dir;
}

test('renderer readiness supports up to 256 assets and rejects 257', () => {
  assert.equal(MAX_ASSETS, 256);
  const okDir = makeRendererTree(256);
  const overDir = makeRendererTree(257);
  try {
    const ready = inspectRenderer(okDir);
    assert.equal(ready.status, 'ready');
    assert.equal(ready.assets, 256);
    assert.throws(() => inspectRenderer(overDir), /renderer asset list exceeds limit/);
  } finally {
    rmSync(okDir, { recursive: true, force: true });
    rmSync(overDir, { recursive: true, force: true });
  }
});

test('relay web access routes preserve query strings, cookies, security headers, and trailing slashes', () => {
  const dir = makeRendererTree(6);
  const deviceId = 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee';
  try {
    const store = {
      isKnown: (id) => id === deviceId,
      deviceIdForClientToken: (tok) => (tok === 'valid-token-123456' ? deviceId : null),
      deviceVersion: () => ({ appVersion: '', rendererRelease: '' }),
    };
    const limiter = { allow: () => true };

    // Redirect on /d/<id>?token=... preserves query string.
    const redirectRes = recordingResponse();
    serveStatic(
      dir,
      store,
      limiter,
      { method: 'GET', url: `/d/${deviceId}?token=valid-token-123456`, headers: {}, socket: {} },
      redirectRes
    );
    assert.equal(redirectRes.recorded[0].status, 301);
    assert.equal(redirectRes.recorded[0].headers.Location, `/d/${deviceId}/?token=valid-token-123456`);

    // Device route with valid query token persists BOTH pairing and device cookies + security headers.
    const pageRes = recordingResponse();
    serveStatic(
      dir,
      store,
      limiter,
      { method: 'HEAD', url: `/d/${deviceId}/?token=valid-token-123456`, headers: {}, socket: {} },
      pageRes
    );
    assert.equal(pageRes.recorded[0].status, 200);
    const setCookies = pageRes.recorded[0].headers['Set-Cookie'];
    assert.ok(
      Array.isArray(setCookies) && setCookies.some((c) => c.startsWith('easyhub_token=')),
      'sets pairing cookie'
    );
    assert.ok(
      Array.isArray(setCookies) && setCookies.some((c) => c.startsWith('easyhub_device=')),
      'sets device cookie'
    );
    assert.equal(pageRes.recorded[0].headers['X-Content-Type-Options'], 'nosniff');
    assert.equal(pageRes.recorded[0].headers['X-Frame-Options'], 'DENY');

    // Unavailable catalog still serves device-scoped manifest/sw from fallback rendererDir and sets full security headers on unavailable shell.
    const catalog = {
      rendererDir: dir,
      dirFor: () => null,
      legacyFor: () => null,
    };
    const manifestRes = recordingResponse();
    serveStatic(
      catalog,
      store,
      limiter,
      { method: 'GET', url: `/d/${deviceId}/manifest.webmanifest`, headers: {}, socket: {} },
      manifestRes
    );
    assert.equal(manifestRes.recorded[0].status, 200);

    const unavailableRes = recordingResponse();
    serveStatic(
      catalog,
      store,
      limiter,
      { method: 'GET', url: `/d/${deviceId}/`, headers: {}, socket: {} },
      unavailableRes
    );
    assert.equal(unavailableRes.recorded[0].status, 200);
    assert.equal(unavailableRes.recorded[0].headers['X-Frame-Options'], 'DENY');
    assert.equal(unavailableRes.recorded[0].headers['Referrer-Policy'], 'no-referrer');

    // Trailing slash on /connect/ and /app/ resolves cleanly instead of 401.
    const handler = guardedHttpHandler({
      store,
      liveDesktops: new Map(),
      liveHooks: new Map(),
      claims: new Map(),
      pairCodes: null,
      hookLimiter: limiter,
      unauthorizedLimiter: limiter,
      maxHookPending: 10,
      renderer: dir,
      rendererReadiness: () => ({ statusCode: 200, body: { status: 'ready' } }),
    });
    const connectSlash = recordingResponse();
    handler({ method: 'GET', url: '/connect/', headers: {}, socket: {} }, connectSlash);
    assert.equal(connectSlash.recorded[0].status, 200);
    const appSlash = recordingResponse();
    handler({ method: 'GET', url: '/app/', headers: {}, socket: {} }, appSlash);
    assert.equal(appSlash.recorded[0].status, 200);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

function wsFrame(payloadBytes, { fin = true, opcode = 0x2 } = {}) {
  const first = (fin ? 0x80 : 0x00) | opcode;
  let header;
  if (payloadBytes < 126) {
    header = Buffer.from([first, payloadBytes]);
  } else if (payloadBytes <= 0xffff) {
    header = Buffer.alloc(4);
    header[0] = first;
    header[1] = 126;
    header.writeUInt16BE(payloadBytes, 2);
  } else {
    header = Buffer.alloc(10);
    header[0] = first;
    header[1] = 127;
    header.writeBigUInt64BE(BigInt(payloadBytes), 2);
  }
  return Buffer.concat([header, Buffer.alloc(payloadBytes)]);
}

test('ingress preserves held-frame reservation when an earlier small frame delivers while a large frame is buffered', () => {
  resetRelayIngressStats();
  const rawSocket = new EventEmitter();
  const socket = { OPEN: 1, readyState: 1, pause() {}, resume() {} };
  const reservation = 1024 * 1024;
  trackLegIngress(socket, rawSocket, {
    window: INGRESS_FREE_WINDOW_BYTES,
    reservation,
    ceiling: 2 * reservation,
    limit: reservation,
    transport: reservation,
  });
  try {
    // One TCP chunk carrying a small completed frame + the header/partial payload of a large frame (> window).
    const small = wsFrame(128);
    const largePartial = wsFrame(INGRESS_FREE_WINDOW_BYTES + 4096).subarray(0, 64);
    rawSocket.emit('data', Buffer.concat([small, largePartial]));
    assert.equal(socket.ingress.holding, true);
    assert.equal(relayIngressStats().reserved, reservation);

    // Delivering the first (small) frame MUST NOT drop the reservation held for the in-flight large frame.
    noteIngressDelivery(socket);
    assert.equal(socket.ingress.holding, true);
    assert.equal(relayIngressStats().reserved, reservation);

    // Finish the large frame and deliver it -> reservation is now released cleanly.
    const restLen = INGRESS_FREE_WINDOW_BYTES + 4096 + 10 - 64;
    rawSocket.emit('data', Buffer.alloc(restLen));
    noteIngressDelivery(socket);
    assert.equal(socket.ingress.holding, false);
    assert.equal(relayIngressStats().reserved, 0);
  } finally {
    releaseIngressLeg(socket);
  }
});

test('releasePhoneUplink clears stale uplink backlog and resumes reads on PC supersession', () => {
  let paused = false;
  let flushCallback = null;
  const oldDesktop = {
    OPEN: 1,
    readyState: 1,
    send(_payload, cb) {
      flushCallback = cb;
    },
  };
  const phone = {
    OPEN: 1,
    readyState: 1,
    pause() {
      paused = true;
    },
    resume() {
      paused = false;
    },
    close() {},
  };
  // Send > 2 MiB to pause phone uplink on the old desktop socket.
  assert.equal(sendUplink(phone, oldDesktop, Buffer.alloc(3 * 1024 * 1024)), true);
  assert.equal(paused, true);
  assert.ok(phone.uplinkBytes > 2 * 1024 * 1024);

  // PC supersedes -> releasePhoneUplink resumes reads and clears backlog immediately.
  releasePhoneUplink(phone);
  assert.equal(paused, false);
  assert.equal(phone.uplinkBytes, 0);

  // Stale flush callback from the superseded desktop must not underflow or affect new sends.
  const newDesktop = { OPEN: 1, readyState: 1, send(_p, _cb) {} };
  assert.equal(sendUplink(phone, newDesktop, Buffer.alloc(1024)), true);
  assert.equal(phone.uplinkBytes, 1024);
  flushCallback?.();
  assert.equal(phone.uplinkBytes, 1024);
  releasePhoneUplink(phone);
});

test('touchClient coalesces redundant writes within refresh window and reconnect jitter stays bounded', () => {
  const dir = mkdtempSync(join(tmpdir(), 'easyhub-touch-store-'));
  try {
    const store = new DeviceStore(dir);
    const deviceId = 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee';
    assert.equal(store.authenticate(deviceId, 'secret-value-1234567890'), true);
    const reg = store.registerClient(deviceId, 'cccccccc', { name: 'Phone', platform: 'iOS', browser: 'Safari' });
    assert.ok(reg);
    let scheduled = 0;
    const origSchedule = store.scheduleSave.bind(store);
    store.scheduleSave = () => {
      scheduled += 1;
      origSchedule();
    };
    const baseTime = store.devices.get(deviceId).clients.cccccccc.lastSeenAt;
    // Within refresh window with unchanged profile: no disk rewrite scheduled.
    assert.equal(
      store.touchClient(
        deviceId,
        'cccccccc',
        { name: 'Phone' },
        { now: baseTime + 1_000, minIntervalMs: CLIENT_TOUCH_REFRESH_MS }
      ),
      true
    );
    assert.equal(scheduled, 0);
    // Changed profile schedules save immediately.
    assert.equal(
      store.touchClient(
        deviceId,
        'cccccccc',
        { name: 'Phone 2' },
        { now: baseTime + 2_000, minIntervalMs: CLIENT_TOUCH_REFRESH_MS }
      ),
      true
    );
    assert.equal(scheduled, 1);
    // Past refresh window schedules save.
    assert.equal(
      store.touchClient(
        deviceId,
        'cccccccc',
        {},
        { now: baseTime + CLIENT_TOUCH_REFRESH_MS + 5_000, minIntervalMs: CLIENT_TOUCH_REFRESH_MS }
      ),
      true
    );
    assert.equal(scheduled, 2);
    if (store.saveTimer) clearTimeout(store.saveTimer);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }

  assert.equal(RELAY_RESTART_CLOSE, 1012);
  assert.equal(
    reconnectJitterMs(() => 0),
    RECONNECT_JITTER_MIN_MS
  );
  assert.equal(
    reconnectJitterMs(() => 1),
    RECONNECT_JITTER_MAX_MS
  );
  const mid = reconnectJitterMs(() => 0.5);
  assert.ok(mid >= RECONNECT_JITTER_MIN_MS && mid <= RECONNECT_JITTER_MAX_MS);
  assert.match(
    restartCloseReason(() => 0.25),
    /^relay restarting; jitter=\d+ms$/
  );
});
