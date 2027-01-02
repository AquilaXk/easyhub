// Optional loopback dev/preview page proxy for paired authenticated phones.
// Disabled completely (zero behavioral change) when PAGE_HOST is unset/empty.
// Fail-closed validation: accepts ONLY a single loopback host:port
// (127.0.0.1, localhost, or [::1] with explicit port), rejecting non-loopback
// hosts, wildcards, multi-host specs, EasyHub's own ports, and cross-user servers.
import { readFileSync } from 'node:fs';
import { request as httpRequest } from 'node:http';

import { isRoutingId } from './ids.mjs';
import { browserSocketOriginAllowed, clientIp, endText, rejectUnauthorizedText, requestUrl } from './relay-http.mjs';
import { pairingCookieHeaders, requestCookieToken } from './static-http.mjs';

const PROXY_TIMEOUT_MS = 30_000;
const LOOPBACK_IPV4 = '127.0.0.1';
const LOOPBACK_IPV6 = '::1';
const DEFAULT_RELAY_PORT = 9800;

/** Headers that must never be forwarded from the relay hop to the loopback server. */
const STRIP_REQUEST_HEADERS = new Set([
  'host',
  'authorization',
  'cookie',
  'connection',
  'keep-alive',
  'proxy-authenticate',
  'proxy-authorization',
  'te',
  'trailer',
  'transfer-encoding',
  'upgrade',
]);

/** Hop-by-hop headers stripped from upstream HTTP responses. */
const STRIP_RESPONSE_HEADERS = new Set([
  'connection',
  'keep-alive',
  'proxy-authenticate',
  'proxy-authorization',
  'te',
  'trailer',
  'transfer-encoding',
  'upgrade',
]);

export class PageHostConfigError extends Error {
  constructor(message) {
    super(message);
    this.name = 'PageHostConfigError';
  }
}

function parsePortList(raw) {
  const ports = new Set();
  if (!raw) return ports;
  if (raw instanceof Set || Array.isArray(raw)) {
    for (const item of raw) {
      const n = Number(item);
      if (Number.isInteger(n) && n >= 1 && n <= 65535) ports.add(n);
    }
    return ports;
  }
  for (const part of String(raw).split(',')) {
    const trimmed = part.trim();
    if (!trimmed) continue;
    if (!/^[1-9]\d{0,4}$/.test(trimmed)) continue;
    const n = Number(trimmed);
    if (n >= 1 && n <= 65535) ports.add(n);
  }
  return ports;
}

/** Collect EasyHub's own listening ports and configured blocked ports. */
export function collectBlockedPageHostPorts(options = {}) {
  const blocked = new Set();
  const add = (value) => {
    const n = Number(value);
    if (Number.isInteger(n) && n >= 1 && n <= 65535) blocked.add(n);
  };
  const env = options.env || {};
  add(options.relayPort ?? (env.PORT ? Number(env.PORT) : DEFAULT_RELAY_PORT));
  add(options.daemonPort ?? env.EASYHUB_DAEMON_PORT ?? env.EASYHUB_CORE_PORT);
  add(options.desktopPort ?? env.EASYHUB_DESKTOP_PORT ?? env.EASYHUB_UI_PORT);
  for (const port of parsePortList(options.blockedPorts)) blocked.add(port);
  for (const port of parsePortList(env.PAGE_HOST_BLOCKED_PORTS)) blocked.add(port);
  return blocked;
}

/**
 * Strictly parse and validate `PAGE_HOST`.
 * - Returns `null` when unset or empty (proxy disabled, zero behavioral change).
 * - Throws `PageHostConfigError` (fail-closed) for any non-loopback host,
 *   wildcard, multi-host list, URL scheme/path/userinfo, missing/invalid port,
 *   or blocked EasyHub port.
 */
export function parsePageHost(raw, options = {}) {
  if (raw === undefined || raw === null) return null;
  const text = String(raw).trim();
  if (text === '') return null;

  // Reject schemes, paths, queries, fragments, userinfo, whitespace, wildcards, multi-host lists.
  if (/[\s,;/*?#@\\]/.test(text) || text.includes('://')) {
    throw new PageHostConfigError('PAGE_HOST must be a single loopback host:port (127.0.0.1, localhost, or [::1]).');
  }

  let hostRaw;
  let portRaw;
  if (text.startsWith('[')) {
    const match = /^\[([^\]]+)\]:([1-9]\d{0,4})$/.exec(text);
    if (!match) {
      throw new PageHostConfigError('PAGE_HOST IPv6 loopback must be formatted as [::1]:<port>.');
    }
    hostRaw = match[1].toLowerCase();
    portRaw = match[2];
    if (hostRaw !== LOOPBACK_IPV6) {
      throw new PageHostConfigError('PAGE_HOST only allows loopback addresses (127.0.0.1, localhost, or [::1]).');
    }
  } else {
    const match = /^([^:]+):([1-9]\d{0,4})$/.exec(text);
    if (!match) {
      throw new PageHostConfigError('PAGE_HOST must be a single loopback host:port with an explicit port.');
    }
    hostRaw = match[1].toLowerCase();
    portRaw = match[2];
    if (hostRaw !== LOOPBACK_IPV4 && hostRaw !== 'localhost') {
      throw new PageHostConfigError('PAGE_HOST only allows loopback addresses (127.0.0.1, localhost, or [::1]).');
    }
  }

  const port = Number(portRaw);
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw new PageHostConfigError('PAGE_HOST port must be an integer between 1 and 65535.');
  }

  const blockedPorts = collectBlockedPageHostPorts(options);
  if (blockedPorts.has(port)) {
    throw new PageHostConfigError(`PAGE_HOST port ${port} is blocked (EasyHub internal or reserved port).`);
  }

  const isIpv6 = hostRaw === LOOPBACK_IPV6;
  const connectHost = isIpv6 ? LOOPBACK_IPV6 : LOOPBACK_IPV4;
  const hostHeader = isIpv6 ? `[${LOOPBACK_IPV6}]:${port}` : `${hostRaw}:${port}`;
  const ownerDeviceId = String(options.ownerDeviceId ?? options.env?.PAGE_HOST_OWNER_DEVICE_ID ?? '').trim();
  if (!isRoutingId(ownerDeviceId)) {
    throw new PageHostConfigError(
      'PAGE_HOST requires a valid PAGE_HOST_OWNER_DEVICE_ID (ownerDeviceId) routing identifier.'
    );
  }

  return Object.freeze({
    raw: text,
    host: hostRaw,
    connectHost,
    port,
    hostHeader,
    blockedPorts,
    ownerDeviceId,
  });
}

/**
 * Best-effort OS listener UID verification on Linux via `/proc/net/tcp{,6}`.
 * Returns `{ allowed: true }` when the listener matches current UID or when
 * `/proc/net/tcp` is unavailable on non-Linux hosts; returns `{ allowed: false }`
 * (fail-closed) whenever a listening socket on `target.port` is found under a
 * different OS UID.
 */
export function defaultVerifyPortOwner(target) {
  if (process.platform !== 'linux' || typeof process.getuid !== 'function') {
    return { allowed: true };
  }
  const currentUid = process.getuid();
  const hexPort = target.port.toString(16).toUpperCase().padStart(4, '0');
  const tables = target.connectHost === LOOPBACK_IPV6 ? ['/proc/net/tcp6'] : ['/proc/net/tcp', '/proc/net/tcp6'];
  for (const path of tables) {
    let content;
    try {
      content = readFileSync(path, 'utf8');
    } catch {
      continue;
    }
    const lines = content.split('\n').slice(1);
    for (const line of lines) {
      const cols = line.trim().split(/\s+/);
      if (cols.length < 8) continue;
      const localAddr = cols[1] || '';
      const state = cols[3] || '';
      const uid = Number(cols[7]);
      // 0A = TCP_LISTEN
      if (state !== '0A') continue;
      const portPart = localAddr.split(':')[1]?.toUpperCase();
      if (portPart !== hexPort) continue;
      if (Number.isInteger(uid) && uid !== currentUid) {
        return { allowed: false, reason: 'cross-user loopback server rejected' };
      }
    }
  }
  return { allowed: true };
}

function extractBearerToken(request) {
  const auth = typeof request?.headers?.authorization === 'string' ? request.headers.authorization : '';
  const match = /^Bearer\s+(\S+)$/i.exec(auth.trim());
  return match ? match[1] : '';
}

function pairedPhoneDeviceId(store, token) {
  if (!token) return null;
  const access = typeof store?.clientAccessForToken === 'function' ? store.clientAccessForToken(token) : null;
  if (!access?.clientId || !access?.deviceId) return null;
  return access.deviceId;
}

/**
 * Authenticate a paired phone request for the PAGE_HOST proxy.
 * Strictly requires a paired phone client session (`clientAccessForToken` with a non-empty `clientId`),
 * rejecting unauthenticated TOFU desktop tokens (`set-client-token`) that have no paired phone client.
 * Checks cookie, Bearer header, `relay_token` query param, and `token` query param
 * so Vite's own `?token=<hmr>` query parameter never collides with the relay cookie.
 */
function authenticatePageRequest(store, request, url) {
  const cookieToken = requestCookieToken(request);
  if (cookieToken) {
    const deviceId = pairedPhoneDeviceId(store, cookieToken);
    if (deviceId) return { deviceId, persistQueryToken: '', stripTokenParam: false };
  }
  const bearerToken = extractBearerToken(request);
  if (bearerToken) {
    const deviceId = pairedPhoneDeviceId(store, bearerToken);
    if (deviceId) return { deviceId, persistQueryToken: '', stripTokenParam: false };
  }
  const relayToken = url.searchParams.get('relay_token') || '';
  if (relayToken) {
    const deviceId = pairedPhoneDeviceId(store, relayToken);
    if (deviceId) return { deviceId, persistQueryToken: relayToken, stripTokenParam: false };
  }
  const queryToken = url.searchParams.get('token') || '';
  if (queryToken) {
    const deviceId = pairedPhoneDeviceId(store, queryToken);
    if (deviceId) return { deviceId, persistQueryToken: queryToken, stripTokenParam: true };
  }
  return null;
}

/** Normalize the upstream path, stripping `/page` prefix and relay-only tokens. */
function buildUpstreamPath(url, stripTokenParam) {
  let pathname = url.pathname || '/';
  if (pathname === '/page') pathname = '/';
  else if (pathname.startsWith('/page/')) pathname = pathname.slice('/page'.length) || '/';

  const params = new URLSearchParams(url.searchParams);
  params.delete('relay_token');
  if (stripTokenParam) params.delete('token');
  const qs = params.toString();
  return qs ? `${pathname}?${qs}` : pathname;
}

function rejectRawUpgrade(rawSocket, status, reason) {
  try {
    rawSocket.write(`HTTP/1.1 ${status} ${reason}\r\nConnection: close\r\n\r\n`);
  } catch {
    /* already closed */
  }
  try {
    rawSocket.destroy();
  } catch {
    /* already closed */
  }
}

function safeAsciiHeader(value) {
  const text = String(value ?? '');
  return /^[\x20-\x7e]{0,4096}$/.test(text) ? text : '';
}

/**
 * Create the optional PAGE_HOST loopback HTTP + WebSocket proxy.
 * Returns `null` when `rawPageHost` is unset or empty.
 */
export function createPageHostProxy(rawPageHost, options = {}) {
  const target = parsePageHost(rawPageHost, options);
  if (!target) return null;

  const verifyPortOwner = options.verifyPortOwner ?? defaultVerifyPortOwner;
  const getBoundRelayPort = options.getBoundRelayPort ?? (() => 0);

  function authorizeTarget(auth) {
    const boundPort = Number(getBoundRelayPort() || 0);
    if (boundPort > 0 && target.port === boundPort) {
      return { ok: false, status: 403, message: 'Forbidden: relay listening port is blocked.' };
    }
    if (!target.ownerDeviceId || auth.deviceId !== target.ownerDeviceId) {
      return { ok: false, status: 403, message: 'Forbidden: cross-user page host access denied.' };
    }
    let ownerCheck;
    try {
      ownerCheck = verifyPortOwner(target);
    } catch {
      return { ok: false, status: 403, message: 'Forbidden: unable to verify loopback server owner.' };
    }
    if (ownerCheck?.allowed !== true) {
      return { ok: false, status: 403, message: 'Forbidden: cross-user loopback server rejected.' };
    }
    return { ok: true };
  }

  function handleHttp(store, unauthorizedLimiter, request, response) {
    const url = requestUrl(request);
    if (!url) {
      response.writeHead(400).end();
      return;
    }
    const auth = authenticatePageRequest(store, request, url);
    if (!auth) {
      rejectUnauthorizedText(unauthorizedLimiter, request, response);
      return;
    }
    const targetAuth = authorizeTarget(auth);
    if (!targetAuth.ok) {
      endText(response, targetAuth.status, targetAuth.message);
      return;
    }

    const upstreamPath = buildUpstreamPath(url, auth.stripTokenParam);
    const headers = {};
    for (const [key, value] of Object.entries(request.headers || {})) {
      const lower = key.toLowerCase();
      if (STRIP_REQUEST_HEADERS.has(lower) || value === undefined) continue;
      headers[lower] = value;
    }
    headers.host = target.hostHeader;
    headers['x-forwarded-proto'] = request.socket?.encrypted ? 'https' : 'http';
    if (typeof request.headers?.host === 'string') {
      headers['x-forwarded-host'] = request.headers.host;
    }

    const upstreamReq = httpRequest(
      {
        hostname: target.connectHost,
        port: target.port,
        method: request.method || 'GET',
        path: upstreamPath,
        headers,
        timeout: PROXY_TIMEOUT_MS,
      },
      (upstreamRes) => {
        const outHeaders = {};
        for (const [key, value] of Object.entries(upstreamRes.headers || {})) {
          const lower = key.toLowerCase();
          if (STRIP_RESPONSE_HEADERS.has(lower) || value === undefined) continue;
          outHeaders[key] = value;
        }
        if (!('x-content-type-options' in outHeaders) && !('X-Content-Type-Options' in outHeaders)) {
          outHeaders['X-Content-Type-Options'] = 'nosniff';
        }
        if (auth.persistQueryToken) {
          const cookieHeaders = pairingCookieHeaders(auth.persistQueryToken, request);
          const existingSetCookie = outHeaders['set-cookie'];
          const extra = Array.isArray(cookieHeaders['Set-Cookie'])
            ? cookieHeaders['Set-Cookie']
            : cookieHeaders['Set-Cookie']
              ? [cookieHeaders['Set-Cookie']]
              : [];
          if (extra.length > 0) {
            outHeaders['Set-Cookie'] = existingSetCookie
              ? [...(Array.isArray(existingSetCookie) ? existingSetCookie : [existingSetCookie]), ...extra]
              : extra;
            delete outHeaders['set-cookie'];
          }
        }
        try {
          response.writeHead(upstreamRes.statusCode || 502, outHeaders);
          upstreamRes.pipe(response);
        } catch {
          upstreamRes.destroy();
        }
      }
    );

    upstreamReq.on('timeout', () => {
      upstreamReq.destroy(new Error('upstream timeout'));
    });
    upstreamReq.on('error', () => {
      if (response.headersSent) {
        try {
          response.end();
        } catch {
          /* client vanished */
        }
        return;
      }
      endText(response, 502, 'Bad gateway: loopback page host unreachable.');
    });
    response.on('close', () => {
      if (!upstreamReq.destroyed) upstreamReq.destroy();
    });
    request.on('error', () => {
      if (!upstreamReq.destroyed) upstreamReq.destroy();
    });

    if (request.method === 'GET' || request.method === 'HEAD') {
      upstreamReq.end();
    } else {
      request.pipe(upstreamReq);
    }
  }

  function handleUpgrade(store, unauthorizedLimiter, request, url, rawSocket, head) {
    // Enforce same-origin browser WebSocket check whenever an Origin header is present (including empty string).
    if (request.headers?.origin !== undefined && !browserSocketOriginAllowed(request)) {
      rejectRawUpgrade(rawSocket, 403, 'Forbidden');
      return;
    }
    const auth = authenticatePageRequest(store, request, url);
    if (!auth) {
      if (!unauthorizedLimiter.allow(clientIp(request))) {
        rejectRawUpgrade(rawSocket, 429, 'Too Many Requests');
      } else {
        rejectRawUpgrade(rawSocket, 401, 'Unauthorized');
      }
      return;
    }
    const targetAuth = authorizeTarget(auth);
    if (!targetAuth.ok) {
      rejectRawUpgrade(rawSocket, targetAuth.status, 'Forbidden');
      return;
    }

    const upstreamPath = buildUpstreamPath(url, auth.stripTokenParam);
    const upgradeHeaders = {
      host: target.hostHeader,
      connection: 'Upgrade',
      upgrade: 'websocket',
    };
    // Preserve WebSocket handshake & Vite HMR subprotocol headers verbatim.
    for (const key of ['sec-websocket-key', 'sec-websocket-version', 'sec-websocket-protocol']) {
      const value = safeAsciiHeader(request.headers?.[key]);
      if (value) upgradeHeaders[key] = value;
    }

    const upstreamReq = httpRequest({
      hostname: target.connectHost,
      port: target.port,
      method: 'GET',
      path: upstreamPath,
      headers: upgradeHeaders,
      timeout: PROXY_TIMEOUT_MS,
    });

    let settled = false;
    const cleanup = (proxySocket) => {
      if (proxySocket && !proxySocket.destroyed) proxySocket.destroy();
      if (!rawSocket.destroyed) rawSocket.destroy();
    };

    upstreamReq.on('upgrade', (proxyRes, proxySocket, proxyHead) => {
      settled = true;
      const lines = ['HTTP/1.1 101 Switching Protocols'];
      for (const key of ['upgrade', 'connection', 'sec-websocket-accept', 'sec-websocket-protocol']) {
        const value = proxyRes.headers?.[key];
        if (typeof value === 'string' && safeAsciiHeader(value)) {
          lines.push(`${key}: ${value}`);
        }
      }
      lines.push('', '');
      try {
        rawSocket.write(lines.join('\r\n'));
        if (proxyHead && proxyHead.length > 0) rawSocket.write(proxyHead);
        if (head && head.length > 0) proxySocket.write(head);
      } catch {
        cleanup(proxySocket);
        return;
      }

      proxySocket.setNoDelay?.(true);
      rawSocket.setNoDelay?.(true);
      proxySocket.pipe(rawSocket);
      rawSocket.pipe(proxySocket);

      proxySocket.on('error', () => cleanup(proxySocket));
      rawSocket.on('error', () => cleanup(proxySocket));
      proxySocket.on('close', () => cleanup(proxySocket));
      rawSocket.on('close', () => cleanup(proxySocket));
    });

    upstreamReq.on('response', (proxyRes) => {
      if (settled) return;
      settled = true;
      const status = proxyRes.statusCode || 502;
      rejectRawUpgrade(rawSocket, status, proxyRes.statusMessage || 'Bad Gateway');
      proxyRes.resume();
    });

    upstreamReq.on('timeout', () => {
      if (settled) return;
      settled = true;
      upstreamReq.destroy();
      rejectRawUpgrade(rawSocket, 504, 'Gateway Timeout');
    });

    upstreamReq.on('error', () => {
      if (settled) return;
      settled = true;
      rejectRawUpgrade(rawSocket, 502, 'Bad Gateway');
    });

    rawSocket.on('error', () => {
      if (!upstreamReq.destroyed) upstreamReq.destroy();
    });
    rawSocket.on('close', () => {
      if (!settled && !upstreamReq.destroyed) upstreamReq.destroy();
    });

    upstreamReq.end();
  }

  return {
    target,
    handleHttp,
    handleUpgrade,
  };
}
