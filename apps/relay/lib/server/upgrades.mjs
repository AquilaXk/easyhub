import { CLIENT_TOUCH_REFRESH_MS } from '../device-store-auth.mjs';
import { readDeviceCredentials } from '../device-store.mjs';
import { DESKTOP_OFFLINE_CLOSE } from '../relay-close-codes.mjs';
import { runHookLeg } from '../relay-hook.mjs';
import {
  authenticateLeg,
  browserSocketOriginAllowed,
  clientIp,
  desktopLegOpen,
  phoneClientCapacityAvailable,
  requestUrl,
} from '../relay-http.mjs';
import { runClientLeg, runDesktopLeg, scheduleOfflineGrace } from '../relay-legs.mjs';
import { failMediaPending } from '../relay-media-proxy.mjs';
import { newUplinkLeg, releaseLeg, releasePhoneUplink } from '../relay-transport.mjs';

// An upgrade answered only with a close code is a socket until the peer
// acknowledges the close; one that never does is cut after this grace instead
// of holding its slot.
const ANSWERED_CLOSE_GRACE_MS = 5_000;

export function sendJson(socket, payload) {
  if (socket && socket.readyState === socket.OPEN) {
    try {
      socket.send(JSON.stringify(payload));
    } catch {
      /* peer vanished */
    }
  }
}

function createDesktopEntry(deviceId, socket = null) {
  // `mediaLane` starts false on purpose: an older desktop never announces
  // it, and the media route must degrade on the FIRST request instead of
  // waiting out a first-frame timeout per tile.
  // No capacity and no envelope support live here: they are properties of
  // the CONNECTION (`socket.uplinkLeg`), so a phone always reads the state
  // of the leg its next frame will actually be handed to.
  return {
    deviceId,
    socket,
    supersededPrevious: false,
    clients: new Map(),
    media: new Map(),
    mediaLane: false,
    offlineTimer: null,
  };
}

function attachDesktop(relay, deviceId, socket) {
  const { liveDesktops } = relay;
  socket.uplinkLeg = newUplinkLeg(relay.uplinkCapacityCeiling);
  const previous = liveDesktops.get(deviceId);
  if (previous) {
    if (previous.offlineTimer) clearTimeout(previous.offlineTimer);
    previous.offlineTimer = null;
    const superseded = Boolean(previous.socket && previous.socket.readyState === previous.socket.OPEN);
    if (previous.socket) {
      releaseLeg(previous.socket);
      try {
        previous.socket.close(4000, 'superseded');
      } catch {
        /* already gone */
      }
    }
    // Release any stale uplink backlog or read pause tied to the superseded
    // desktop socket so surviving phone legs are immediately ready on the new leg.
    for (const phone of previous.clients.values()) releasePhoneUplink(phone);
    failMediaPending(previous);
    // A desktop/VPS redial is a transport event, not a browser-session
    // event. Keep phone sockets attached and re-announce them to the new
    // desktop leg; its E2EE challenge rekeys each existing connection.
    previous.deviceId = deviceId;
    previous.socket = socket;
    previous.supersededPrevious = superseded;
    previous.media = new Map();
    previous.mediaLane = false;
    return previous;
  }
  const entry = createDesktopEntry(deviceId, socket);
  liveDesktops.set(deviceId, entry);
  return entry;
}

function rejectUpgrade(rawSocket, status = 401, reason = 'Unauthorized') {
  rawSocket.write(`HTTP/1.1 ${status} ${reason}\r\nConnection: close\r\n\r\n`);
  rawSocket.destroy();
}

function rejectLeg(rawSocket, status) {
  rejectUpgrade(rawSocket, status, status === 429 ? 'Too Many Requests' : 'Unauthorized');
}

/** The device id a desktop or hook leg authenticated as, or null once the
 *  upgrade has been rejected. */
function authenticatedLegDevice(relay, request, rawSocket) {
  const { store, registerLimiter, unauthorizedLimiter } = relay;
  const { deviceId, secret } = readDeviceCredentials(request);
  const denied = authenticateLeg(store, registerLimiter, unauthorizedLimiter, request, deviceId, secret);
  if (!denied) return deviceId;
  rejectLeg(rawSocket, denied);
  return null;
}

function closeAnswered(socket, code, reason) {
  socket.sweepTarget = 'role=closing';
  const terminate = () => {
    try {
      socket.terminate();
    } catch {
      /* already gone */
    }
  };
  socket.on('error', terminate);
  const grace = setTimeout(terminate, ANSWERED_CLOSE_GRACE_MS);
  grace.unref?.();
  socket.once('close', () => clearTimeout(grace));
  try {
    socket.close(code, reason);
  } catch {
    terminate();
  }
}

// "PC offline" answers are bounded per device like live phone legs. The slot
// is held until the raw socket closes, which every outcome ends in: an
// acknowledged close, a cut after the grace, or a failed upgrade.
function closeOfflinePhone(relay, deviceId, request, rawSocket, head, refuse) {
  const closing = relay.offlineClosing;
  const outstanding = closing.get(deviceId) || 0;
  if (!phoneClientCapacityAvailable(outstanding)) {
    refuse(429, 'Too Many Requests', 'offline-capacity');
    return;
  }
  console.log(`[relay] phone upgrade refused cause=desktop-offline device=${String(deviceId).slice(0, 8)}`);
  closing.set(deviceId, outstanding + 1);
  rawSocket.once('close', () => {
    const left = closing.get(deviceId) - 1;
    if (left > 0) closing.set(deviceId, left);
    else closing.delete(deviceId);
  });
  relay.wss.handleUpgrade(request, rawSocket, head, (socket) =>
    closeAnswered(socket, DESKTOP_OFFLINE_CLOSE, 'desktop offline')
  );
}

// Close code 4005 tells the phone to drop its stored pairing and show the QR scanner.
function closeUnpairedPhone(relay, request, rawSocket, head) {
  if (!relay.unauthorizedLimiter.allow(clientIp(request))) {
    rejectUpgrade(rawSocket, 429, 'Too Many Requests');
    return;
  }
  relay.wss.handleUpgrade(request, rawSocket, head, (socket) => closeAnswered(socket, 4005, 'pairing rescan required'));
}

function upgradeDesktopLeg(relay, request, rawSocket, head) {
  const deviceId = authenticatedLegDevice(relay, request, rawSocket);
  if (deviceId === null) return;
  relay.wss.handleUpgrade(request, rawSocket, head, (socket) =>
    runDesktopLeg(
      {
        store: relay.store,
        sendJson,
        attachDesktop: (id, desktopSocket) => attachDesktop(relay, id, desktopSocket),
        liveDesktops: relay.liveDesktops,
        claims: relay.claims,
        pairCodes: relay.pairCodes,
        nativePush: relay.nativePush?.platforms.length ? relay.nativePush : null,
        nativeBindings: relay.nativeBindings,
        nativeLimiter: relay.nativeLimiter,
        webPush: relay.webPush,
        ice: relay.ice,
        maxFrameBytes: relay.maxFrameBytes,
        ingress: relay.legIngress,
        handshakeStallMs: relay.handshakeStallMs,
        livenessProbeMs: relay.livenessProbeMs,
        offlineGraceMs: relay.offlineGraceMs,
        rawSocket,
      },
      deviceId,
      socket
    )
  );
}

function upgradePhoneLeg(relay, request, url, rawSocket, head) {
  const { store, liveDesktops, phoneConnectLimiter, wss } = relay;
  if (!browserSocketOriginAllowed(request)) {
    rejectUpgrade(rawSocket, 403, 'Forbidden');
    return;
  }
  const token = url.searchParams.get('token') || '';
  const access = store.clientAccessForToken(token);
  if (!access?.clientId) {
    closeUnpairedPhone(relay, request, rawSocket, head);
    return;
  }
  const deviceId = access.deviceId;
  const entry = liveDesktops.get(deviceId);
  // Paired phones only: a refusal here is otherwise invisible in the journal,
  // and it is exactly what a phone stuck on its disconnect overlay looks like.
  const refuse = (status, reason, cause) => {
    console.log(`[relay] phone upgrade refused status=${status} cause=${cause} device=${String(deviceId).slice(0, 8)}`);
    rejectUpgrade(rawSocket, status, reason);
  };
  const holdOffline = url.searchParams.get('hold') === '1';
  // Every upgrade this relay completes is charged, the "PC offline" answer
  // included: it costs a handshake and a socket like any other.
  if (!phoneConnectLimiter.allow(deviceId)) {
    refuse(429, 'Too Many Requests', 'rate-limit');
    return;
  }
  if (!holdOffline && !desktopLegOpen(entry)) {
    closeOfflinePhone(relay, deviceId, request, rawSocket, head, refuse);
    return;
  }
  if (!phoneClientCapacityAvailable(entry?.clients.size || 0)) {
    refuse(429, 'Too Many Requests', 'client-capacity');
    return;
  }
  store.touchClient(deviceId, access.clientId, {}, { minIntervalMs: CLIENT_TOUCH_REFRESH_MS });
  wss.handleUpgrade(request, rawSocket, head, (socket) => {
    let target = liveDesktops.get(deviceId);
    if (!holdOffline && !desktopLegOpen(target)) {
      closeAnswered(socket, DESKTOP_OFFLINE_CLOSE, 'desktop offline');
      return;
    }
    if (!target) {
      target = createDesktopEntry(deviceId);
      liveDesktops.set(deviceId, target);
      scheduleOfflineGrace(liveDesktops, deviceId, target, {
        socket: null,
        offlineGraceMs: relay.offlineGraceMs,
      });
    }
    runClientLeg(target, sendJson, socket, access.clientId, {
      deviceId,
      liveDesktops,
      maxFrameBytes: relay.maxFrameBytes,
      inflightCeiling: relay.maxInflightBytes,
      ingress: relay.legIngress,
      rawSocket,
    });
  });
}

// Channel-worker webhook tunnel: same trust-on-first-use device model as the
// desktop leg (worker mints its own id/secret pair).
function upgradeHookLeg(relay, request, rawSocket, head) {
  const deviceId = authenticatedLegDevice(relay, request, rawSocket);
  if (deviceId === null) return;
  relay.wss.handleUpgrade(request, rawSocket, head, (socket) =>
    runHookLeg(relay.liveHooks, deviceId, socket, { ingress: relay.legIngress, rawSocket })
  );
}

function handleUpgrade(relay, request, rawSocket, head) {
  const url = requestUrl(request);
  if (!url) {
    rawSocket.destroy();
    return;
  }
  if (url.pathname === '/desktop') {
    upgradeDesktopLeg(relay, request, rawSocket, head);
    return;
  }
  if (url.pathname === '/ws') {
    upgradePhoneLeg(relay, request, url, rawSocket, head);
    return;
  }
  if (url.pathname === '/hookleg') {
    upgradeHookLeg(relay, request, rawSocket, head);
    return;
  }
  if (relay.pageHost) {
    relay.pageHost.handleUpgrade(relay.store, relay.unauthorizedLimiter, request, url, rawSocket, head);
    return;
  }
  rawSocket.destroy();
}

// The upgrade listener runs outside any request scope, so a throw here is an
// uncaught exception for the whole fleet: answer with a dead socket instead.
export function guardUpgrades(server, relay) {
  server.on('upgrade', (request, rawSocket, head) => {
    try {
      handleUpgrade(relay, request, rawSocket, head);
    } catch (error) {
      console.error('[relay] websocket upgrade failed:', error?.message || error);
      try {
        rawSocket.destroy();
      } catch {
        /* already gone */
      }
    }
  });
}
