import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { createServer } from 'node:http';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test, { after } from 'node:test';

import WebSocket, { WebSocketServer } from 'ws';

import { createPageHostProxy, PageHostConfigError, parsePageHost, startRelay } from '../server.mjs';

const tempDirs = [];
const tempDir = (prefix) => {
  const dir = mkdtempSync(join(tmpdir(), prefix));
  tempDirs.push(dir);
  return dir;
};
after(() => {
  for (const dir of tempDirs) rmSync(dir, { recursive: true, force: true });
});

test('unset or empty PAGE_HOST disables the proxy completely (zero behavioral change)', () => {
  for (const raw of [undefined, null, '', '   ']) {
    assert.equal(parsePageHost(raw), null);
    assert.equal(createPageHostProxy(raw), null);
  }
});

const TEST_OWNER_DEVICE_ID = '01234567-89ab-cdef-0123-456789abcdef';

test('parsePageHost accepts single loopback host:port forms only when valid ownerDeviceId is provided', () => {
  const v4 = parsePageHost('127.0.0.1:5173', { relayPort: 9800, ownerDeviceId: TEST_OWNER_DEVICE_ID });
  assert.equal(v4.connectHost, '127.0.0.1');
  assert.equal(v4.port, 5173);
  assert.equal(v4.hostHeader, '127.0.0.1:5173');
  assert.equal(v4.ownerDeviceId, TEST_OWNER_DEVICE_ID);

  const local = parsePageHost('LOCALHOST:3000', { relayPort: 9800, ownerDeviceId: TEST_OWNER_DEVICE_ID });
  assert.equal(local.connectHost, '127.0.0.1');
  assert.equal(local.port, 3000);
  assert.equal(local.hostHeader, 'localhost:3000');

  const v6 = parsePageHost('[::1]:8080', {
    relayPort: 9800,
    env: { PAGE_HOST_OWNER_DEVICE_ID: TEST_OWNER_DEVICE_ID },
  });
  assert.equal(v6.connectHost, '::1');
  assert.equal(v6.port, 8080);
  assert.equal(v6.hostHeader, '[::1]:8080');
});

test('parsePageHost and startRelay fail-closed when PAGE_HOST is set without a valid ownerDeviceId', async () => {
  for (const ownerDeviceId of [undefined, '', '   ', 'not-a-routing-id!', 'short', 'ZZZZZZZZ']) {
    assert.throws(
      () => parsePageHost('127.0.0.1:5173', { relayPort: 9800, ownerDeviceId }),
      PageHostConfigError,
      `must reject missing/invalid ownerDeviceId: ${String(ownerDeviceId)}`
    );
  }
  await assert.rejects(
    () =>
      startRelay({
        port: 0,
        dataDir: tempDir('relay-no-owner-'),
        pageHost: '127.0.0.1:5173',
      }),
    PageHostConfigError
  );
});

test('parsePageHost fail-closed rejects non-loopback SSRF, wildcards, multi-host, schemes, and invalid ports', () => {
  const invalidSpecs = [
    '192.168.1.10:5173',
    '10.0.0.1:8080',
    '169.254.169.254:80',
    'evil.example:5173',
    '127.0.0.1.evil.example:5173',
    'localhost.localdomain:5173',
    '127.0.0.2:5173',
    '0.0.0.0:5173',
    '[::]:5173',
    '[::ffff:127.0.0.1]:5173',
    '[fe80::1]:5173',
    '*:5173',
    '127.0.0.1:5173,127.0.0.1:5174',
    'localhost:3000 localhost:3001',
    'localhost:3000;localhost:3001',
    'http://127.0.0.1:5173',
    'https://localhost:5173',
    '127.0.0.1:5173/admin',
    'user@127.0.0.1:5173',
    '127.0.0.1:5173?foo=bar',
    '127.0.0.1',
    'localhost',
    '[::1]',
    '127.0.0.1:0',
    '127.0.0.1:65536',
    '127.0.0.1:080',
    '127.0.0.1:-1',
    '127.0.0.1:abc',
  ];
  for (const spec of invalidSpecs) {
    assert.throws(() => parsePageHost(spec, { relayPort: 9800 }), PageHostConfigError, `must reject ${spec}`);
  }
});

test('parsePageHost fail-closed rejects EasyHub own ports (relay, daemon, desktop UI, custom blocklist)', () => {
  assert.throws(() => parsePageHost('127.0.0.1:9800', { relayPort: 9800 }), /blocked/);
  assert.throws(() => parsePageHost('127.0.0.1:4100', { relayPort: 9800, daemonPort: 4100 }), /blocked/);
  assert.throws(() => parsePageHost('localhost:4200', { relayPort: 9800, desktopPort: 4200 }), /blocked/);
  assert.throws(() => parsePageHost('[::1]:4300', { relayPort: 9800, blockedPorts: [4300, 4301] }), /blocked/);
  assert.throws(
    () =>
      parsePageHost('127.0.0.1:4400', {
        relayPort: 9800,
        env: { EASYHUB_DAEMON_PORT: '4400', PAGE_HOST_BLOCKED_PORTS: '4401,4402' },
      }),
    /blocked/
  );
  assert.throws(
    () =>
      parsePageHost('127.0.0.1:4402', {
        relayPort: 9800,
        env: { PAGE_HOST_BLOCKED_PORTS: '4401,4402' },
      }),
    /blocked/
  );
});

test('startRelay rejects invalid PAGE_HOST fail-closed on startup', async () => {
  await assert.rejects(
    () =>
      startRelay({
        port: 0,
        dataDir: tempDir('relay-bad-page-host-'),
        pageHost: '169.254.169.254:80',
      }),
    PageHostConfigError
  );
});

test('relay without PAGE_HOST preserves default behavior with zero change', async (t) => {
  const relay = await startRelay({ port: 0, dataDir: tempDir('relay-no-page-host-') });
  t.after(() => relay.close());

  const health = await fetch(`http://127.0.0.1:${relay.port}/healthz`);
  assert.equal(health.status, 200);

  // Unknown WebSocket path is still immediately destroyed when PAGE_HOST is unset.
  const ws = new WebSocket(`ws://127.0.0.1:${relay.port}/vite-hmr`);
  await new Promise((resolve) => ws.once('error', resolve));
});

test('PAGE_HOST proxies HTTP and Vite HMR WebSocket (subprotocol, pings, reconnect) for paired phones and rejects cross-user/unauth', async (t) => {
  // Start a loopback dev server with HTTP + Vite HMR WebSocket support.
  const seenHttp = [];
  const seenWs = [];
  const upstream = createServer((req, res) => {
    seenHttp.push({
      url: req.url,
      host: req.headers.host,
      authorization: req.headers.authorization,
      cookie: req.headers.cookie,
    });
    res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
    res.end(`<!doctype html><title>Dev Preview</title><p>${req.url}</p>`);
  });
  const upstreamWss = new WebSocketServer({
    noServer: true,
    handleProtocols: (protocols) => (protocols.has('vite-hmr') ? 'vite-hmr' : false),
  });
  upstream.on('upgrade', (req, socket, head) => {
    seenWs.push({
      url: req.url,
      protocol: req.headers['sec-websocket-protocol'],
      cookie: req.headers.cookie,
    });
    upstreamWss.handleUpgrade(req, socket, head, (ws) => {
      ws.send(JSON.stringify({ type: 'connected' }));
      ws.on('message', (data) => {
        const msg = JSON.parse(String(data));
        if (msg.type === 'ping') {
          ws.send(JSON.stringify({ type: 'pong', seq: msg.seq }));
        }
      });
    });
  });
  await new Promise((resolve) => upstream.listen(0, '127.0.0.1', resolve));
  const upstreamPort = upstream.address().port;
  t.after(() => {
    for (const c of upstreamWss.clients) c.terminate();
    upstreamWss.close();
    upstream.closeAllConnections?.();
    upstream.close();
  });

  let allowPortOwner = true;
  const ownerDeviceId = randomUUID();
  const otherDeviceId = randomUUID();
  const relay = await startRelay({
    port: 0,
    dataDir: tempDir('relay-page-host-'),
    pageHost: `127.0.0.1:${upstreamPort}`,
    pageHostOptions: {
      ownerDeviceId,
      verifyPortOwner: () => (allowPortOwner ? { allowed: true } : { allowed: false, reason: 'other uid' }),
    },
  });
  t.after(() => relay.close());

  // Pair two devices: owner and another user's device.
  assert.equal(relay.store.authenticate(ownerDeviceId, 'owner-secret-0123456789'), true);
  assert.equal(relay.store.authenticate(otherDeviceId, 'other-secret-0123456789'), true);
  const ownerToken = relay.store.registerClient(ownerDeviceId, randomUUID(), { name: 'Owner Phone' }).token;
  const otherToken = relay.store.registerClient(otherDeviceId, randomUUID(), { name: 'Other Phone' }).token;
  // Legacy desktop set-client-token (unpaired, no phone clientId) must NEVER grant PAGE_HOST access.
  const legacyDesktopToken = 'legacy-desktop-only-token-0123456789';
  relay.store.setClientToken(ownerDeviceId, legacyDesktopToken);

  // 1. Unauthenticated HTTP is rejected with 401.
  const unauth = await fetch(`http://127.0.0.1:${relay.port}/page/app`);
  assert.equal(unauth.status, 401);

  // 1b. Bare legacy desktop token (no paired phone clientId) is rejected with 401 on HTTP and WS.
  const legacyHttp = await fetch(
    `http://127.0.0.1:${relay.port}/page/app?token=${encodeURIComponent(legacyDesktopToken)}`
  );
  assert.equal(legacyHttp.status, 401);
  const legacyWs = new WebSocket(
    `ws://127.0.0.1:${relay.port}/?relay_token=${encodeURIComponent(legacyDesktopToken)}`,
    ['vite-hmr']
  );
  await new Promise((resolve) =>
    legacyWs.once('unexpected-response', (_req, res) => {
      assert.equal(res.statusCode, 401);
      resolve();
    })
  );

  // 2. Cross-user device token is rejected with 403.
  const crossDevice = await fetch(`http://127.0.0.1:${relay.port}/page/app?token=${encodeURIComponent(otherToken)}`);
  assert.equal(crossDevice.status, 403);

  // 3. Cross-user OS listener ownership failure is rejected with 403.
  allowPortOwner = false;
  const crossUid = await fetch(`http://127.0.0.1:${relay.port}/page/app?token=${encodeURIComponent(ownerToken)}`);
  assert.equal(crossUid.status, 403);
  allowPortOwner = true;

  // 4. Authenticated owner HTTP succeeds, strips relay token/credentials, and sets pairing cookie.
  const ok = await fetch(
    `http://127.0.0.1:${relay.port}/page/index.html?token=${encodeURIComponent(ownerToken)}&view=mobile`,
    { headers: { Authorization: `Bearer ${ownerToken}` } }
  );
  assert.equal(ok.status, 200);
  assert.equal(ok.headers.get('x-content-type-options'), 'nosniff');
  const html = await ok.text();
  assert.match(html, /Dev Preview/);
  assert.equal(seenHttp.length, 1);
  assert.equal(seenHttp[0].host, `127.0.0.1:${upstreamPort}`);
  assert.equal(seenHttp[0].authorization, undefined, 'relay auth must not leak to loopback server');
  assert.equal(seenHttp[0].cookie, undefined, 'relay cookie must not leak to loopback server');
  // Because Authorization Bearer authenticated first, query params are preserved cleanly.
  assert.ok(seenHttp[0].url.startsWith('/index.html'));

  // Extract pairing cookie by authenticating via query token alone (without Bearer).
  const queryAuth = await fetch(`http://127.0.0.1:${relay.port}/page/?token=${encodeURIComponent(ownerToken)}`);
  assert.equal(queryAuth.status, 200);
  const setCookie = queryAuth.headers.get('set-cookie') || '';
  assert.match(setCookie, /easyhub_token=/);
  const cookieHeader = setCookie.split(';')[0];
  assert.equal(seenHttp[1].url, '/', 'relay query token stripped when authenticating via ?token=');

  // 5. WebSocket upgrade: unauthenticated rejected, cross-origin & empty-origin rejected, paired Vite HMR succeeds!
  for (const origin of ['https://evil.example', '']) {
    const badOriginWs = new WebSocket(`ws://127.0.0.1:${relay.port}/?token=vite-local`, ['vite-hmr'], {
      headers: { Cookie: cookieHeader, Origin: origin },
    });
    await new Promise((resolve) =>
      badOriginWs.once('unexpected-response', (_req, res) => {
        assert.equal(res.statusCode, 403);
        resolve();
      })
    );
  }

  const connectHmr = () =>
    new Promise((resolve, reject) => {
      const messages = [];
      const waiters = [];
      const ws = new WebSocket(`ws://127.0.0.1:${relay.port}/?token=vite-hmr-secret`, ['vite-hmr'], {
        headers: {
          Cookie: cookieHeader,
          Origin: `http://127.0.0.1:${relay.port}`,
        },
      });
      ws.on('message', (data) => {
        const parsed = JSON.parse(String(data));
        if (waiters.length > 0) waiters.shift()(parsed);
        else messages.push(parsed);
      });
      const nextMessage = () =>
        messages.length > 0 ? Promise.resolve(messages.shift()) : new Promise((r) => waiters.push(r));
      ws.once('open', () => resolve({ ws, nextMessage }));
      ws.once('error', reject);
    });

  // First HMR connection: subprotocol preserved, Vite HMR messages + WS ping/pong pass through.
  const { ws: hmr1, nextMessage: next1 } = await connectHmr();
  assert.equal(hmr1.protocol, 'vite-hmr');
  assert.deepEqual(await next1(), { type: 'connected' });
  assert.equal(seenWs[0].url, '/?token=vite-hmr-secret', 'Vite HMR ?token preserved when relay authed via cookie');
  assert.equal(seenWs[0].protocol, 'vite-hmr');
  assert.equal(seenWs[0].cookie, undefined, 'relay cookie stripped from upstream WS upgrade');

  // Verify Vite HMR JSON ping/pong AND raw WebSocket control ping/pong frames both survive!
  hmr1.send(JSON.stringify({ type: 'ping', seq: 1 }));
  assert.deepEqual(await next1(), { type: 'pong', seq: 1 });

  const wsPong = new Promise((resolve) => hmr1.once('pong', (buf) => resolve(buf.toString())));
  hmr1.ping('hmr-keepalive');
  assert.equal(await wsPong, 'hmr-keepalive');

  // Simulate upstream closing (dev server restart) and client reconnecting cleanly.
  const closed = new Promise((resolve) => hmr1.once('close', resolve));
  for (const client of upstreamWss.clients) client.close(1001, 'restarting');
  await closed;

  const { ws: hmr2, nextMessage: next2 } = await connectHmr();
  assert.equal(hmr2.protocol, 'vite-hmr');
  assert.deepEqual(await next2(), { type: 'connected' });
  const hmr2Closed = new Promise((resolve) => hmr2.once('close', resolve));
  hmr2.close();
  await hmr2Closed;
});
