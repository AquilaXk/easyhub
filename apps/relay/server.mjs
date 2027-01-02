#!/usr/bin/env node
// EasyHub remote relay for the installable web app.
//
// Topology: the desktop keeps ONE outbound WebSocket to this relay (so no
// port-forwarding/NAT work on the user side), phones connect here with the
// pairing token, and the relay forwards frames between them verbatim. The
// phone-side wire protocol is implemented by the renderer's remote shim.
//
// Envelope protocol on the desktop leg (JSON, one object per message):
//   relay -> desktop: { type: 'client-open',  clientId }
//                     { type: 'client-close', clientId }
//                     { type: 'frame', clientId, data }   // phone RPC frame
//   desktop -> relay: { type: 'frame', clientId, data }   // RPC response
//                     { type: 'broadcast', data }         // state/term push
//                     { type: 'set-client-token', token } // phone auth token
//
// Auth: desktops self-register on first connect (trust-on-first-use device
// id + secret, hashes persisted under DATA_DIR); phones present the client
// token the desktop registered. Payloads are relayed without inspection.
import { dirname, join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

import { WebSocketServer } from 'ws';

import { DeviceStore } from './lib/device-store.mjs';
import { createFeedbackService } from './lib/feedback.mjs';
import { createIceService } from './lib/ice-legs.mjs';
import { createNativePush } from './lib/native-push.mjs';
import { createPageHostProxy } from './lib/page-host-proxy.mjs';
import { createPresenceLimiter, PairCodes } from './lib/pair-codes.mjs';
import { RateLimiter } from './lib/rate-limit.mjs';
import { MAX_HOOK_PENDING_PER_DEVICE } from './lib/relay-hook.mjs';
import { MAX_PHONE_CONNECTIONS_PER_MINUTE, PHONE_CONNECT_RATE_WINDOW_MS } from './lib/relay-http.mjs';
import { DESKTOP_HANDSHAKE_STALL_MS, DESKTOP_LIVENESS_PROBE_MS, OFFLINE_GRACE_MS } from './lib/relay-legs.mjs';
import {
  boundedCapacity,
  INGRESS_FREE_WINDOW_BYTES,
  INGRESS_RESERVATION_BYTES,
  MAX_FRAME_BYTES,
  MAX_INFLIGHT_BYTES,
  MAX_INGRESS_BYTES,
  MAX_UPLINK_CAPACITY_BYTES,
  MAX_WS_PAYLOAD_BYTES,
} from './lib/relay-transport.mjs';
import { createRendererReadiness } from './lib/renderer-readiness.mjs';
import { createRendererCatalog } from './lib/renderer-releases.mjs';
import { createListener, guardedHttpHandler } from './lib/server/http-router.mjs';
import { finishRelayStart, sweepLegs } from './lib/server/lifecycle.mjs';
import { guardUpgrades, sendJson } from './lib/server/upgrades.mjs';
import { turnConfigFromEnv } from './lib/turn-credentials.mjs';
import { createWebPushRegistry, createWebPushSender, loadOrCreateVapidKeys } from './lib/web-push.mjs';
import { webPushSubscriptionsFrame } from './lib/web-push-legs.mjs';

export { DeviceStore, readDeviceCredentials, registrableDeviceId } from './lib/device-store.mjs';
export {
  collectBlockedPageHostPorts,
  createPageHostProxy,
  PageHostConfigError,
  parsePageHost,
} from './lib/page-host-proxy.mjs';
export { MAX_RATE_KEYS, RateLimiter } from './lib/rate-limit.mjs';
export { decodeHookResponseBody, HOOK_SECURITY_HEADERS, MAX_HOOK_RESPONSE_BODY_BYTES } from './lib/relay-hook.mjs';
export {
  browserSocketOriginAllowed,
  MAX_PHONE_CLIENTS_PER_DEVICE,
  MAX_PHONE_CONNECTIONS_PER_MINUTE,
  phoneClientCapacityAvailable,
} from './lib/relay-http.mjs';
export { mediaResponseHeaders } from './lib/relay-media-proxy.mjs';
export {
  CLAIM_TTL_MS,
  MAX_PENDING_CLAIMS,
  MAX_PENDING_CLAIMS_PER_DEVICE,
  MAX_PENDING_CLAIMS_PER_SOURCE,
} from './lib/relay-pairing.mjs';
export { PUBLIC_APP_ASSETS, parseDeviceRoute } from './lib/relay-static-gate.mjs';
export {
  admitFrame,
  admitIngress,
  INGRESS_RESERVATION_BYTES,
  MAX_FRAME_BYTES,
  MAX_INFLIGHT_BYTES,
  MAX_INGRESS_BYTES,
  MAX_UPLINK_CAPACITY_BYTES,
  MAX_WS_PAYLOAD_BYTES,
  relayInflightBytes,
  relayIngressStats,
  resetRelayIngressStats,
  routedClientId,
  sendToPhone,
  UNDECLARED_CAPACITY_BYTES,
  uplinkCapacityFor,
  uplinkCeilings,
} from './lib/relay-transport.mjs';
export { sweepLegs };

const HOOK_RATE_LIMIT = 120;
const HOOK_RATE_WINDOW_MS = 60_000;
const REGISTER_RATE_LIMIT = 5;
const REGISTER_RATE_WINDOW_MS = 10 * 60_000;
const UNAUTHORIZED_RATE_LIMIT = 60;
const UNAUTHORIZED_RATE_WINDOW_MS = 60_000;
const NATIVE_PUSH_RATE_LIMIT = 120;
const NATIVE_PUSH_RATE_WINDOW_MS = 60_000;
const WEB_PUSH_RATE_LIMIT = 240;
const WEB_PUSH_RATE_WINDOW_MS = 60_000;
// Register / unregister per browser credential: a browser states its
// subscription once per launch per PC, so this only bounds a misbehaving one.
const WEB_PUSH_MUTATION_LIMIT = 20;
const WEB_PUSH_MUTATION_WINDOW_MS = 60_000;

/** TURN credential issuance (lib/ice-legs.mjs), or null when the deploy has not
 *  provisioned coturn or its settings are unusable. A bad TURN setting must not
 *  take the relay down: desktops simply see no `ice` capability. */
function createRelayIce(turnEnv) {
  try {
    return createIceService(turnConfigFromEnv(turnEnv));
  } catch (error) {
    console.error('[relay] TURN credential issuance disabled:', error?.message || error);
    return null;
  }
}

/** Relay-owned Web Push (lib/web-push.mjs), or null when no identity could be
 *  loaded or minted: desktops then keep their legacy direct send. */
function createRelayWebPush(relay, dataDir, fetchImpl) {
  const keys = loadOrCreateVapidKeys(resolve(dataDir));
  if (!keys) return null;
  const registry = createWebPushRegistry({ dataDir: resolve(dataDir) });
  registry.retainCapable((deviceId) => relay.store.isKnown(deviceId));
  return {
    publicKey: keys.publicKey,
    registry,
    sender: createWebPushSender({ keys, ...(fetchImpl ? { fetchImpl } : {}) }),
    limiter: new RateLimiter(WEB_PUSH_RATE_LIMIT, WEB_PUSH_RATE_WINDOW_MS),
    mutationLimiter: new RateLimiter(WEB_PUSH_MUTATION_LIMIT, WEB_PUSH_MUTATION_WINDOW_MS),
    /** Tell a live PC its current set after it changed. */
    publish(deviceId) {
      const entry = relay.liveDesktops.get(deviceId);
      if (entry?.socket) sendJson(entry.socket, webPushSubscriptionsFrame(this, relay.store, deviceId));
    },
  };
}

// Configuration enters the relay HERE, and is normalised HERE, once. Every
// later reader takes this number, so no path can reach the raw option and no
// figure this relay publishes can differ from the one it enforces.
function createRelayState({
  dataDir,
  rendererDir,
  rendererReleasesDir,
  maxHookPending,
  maxFrameBytes,
  maxInflightBytes,
  uplinkCapacityBytes,
  maxIngressBytes,
  ingressReservationBytes,
  ingressWindowBytes,
  maxPayloadBytes,
}) {
  return {
    store: new DeviceStore(resolve(dataDir)),
    // deviceId -> { socket, clients: Map<clientId, phoneSocket> }
    liveDesktops: new Map(),
    // hook deviceId -> { socket, pending: Map<requestId, {response, timer}> }
    liveHooks: new Map(),
    // claimId -> pending approval for a container that has no credential yet.
    claims: new Map(),
    // 6-digit pairing codes and the one-time tickets they mint (memory only).
    pairCodes: new PairCodes(),
    presenceLimiter: createPresenceLimiter(),
    // Abuse guards for the unauthenticated surfaces: public webhook ingress,
    // trust-on-first-use device registration, and pairing-token probing.
    hookLimiter: new RateLimiter(HOOK_RATE_LIMIT, HOOK_RATE_WINDOW_MS),
    registerLimiter: new RateLimiter(REGISTER_RATE_LIMIT, REGISTER_RATE_WINDOW_MS),
    unauthorizedLimiter: new RateLimiter(UNAUTHORIZED_RATE_LIMIT, UNAUTHORIZED_RATE_WINDOW_MS),
    phoneConnectLimiter: new RateLimiter(MAX_PHONE_CONNECTIONS_PER_MINUTE, PHONE_CONNECT_RATE_WINDOW_MS),
    // deviceId -> "PC offline" sockets still waiting for their close to finish.
    offlineClosing: new Map(),
    // Native push is sent per device; tokens are bound to the device and
    // paired client that registered them (lib/native-push-legs.mjs).
    nativeLimiter: new RateLimiter(NATIVE_PUSH_RATE_LIMIT, NATIVE_PUSH_RATE_WINDOW_MS),
    nativeBindings: new Map(),
    nativePush: null,
    webPush: null,
    ice: null,
    pageHost: null,
    boundPort: 0,
    // Per-device renderer releases (see lib/renderer-releases.mjs). With no
    // registry in rendererReleasesDir this is the single rendererDir.
    renderer: createRendererCatalog({ rendererDir, releasesDir: rendererReleasesDir }),
    rendererReadiness: createRendererReadiness(rendererDir, { releasesDir: rendererReleasesDir }),
    maxHookPending,
    maxFrameBytes,
    maxInflightBytes,
    uplinkCapacityCeiling: boundedCapacity(uplinkCapacityBytes, MAX_UPLINK_CAPACITY_BYTES),
    // Receive-side budget shared by every authenticated leg on this relay.
    legIngress: {
      ceiling: maxIngressBytes,
      reservation: ingressReservationBytes,
      window: ingressWindowBytes,
      transport: maxPayloadBytes,
    },
    wss: null,
  };
}

export async function startRelay({
  port = 9800,
  dataDir = './data',
  rendererDir = '',
  // Side-by-side renderer releases (registry + one tree per release). Empty =
  // a single-renderer relay serving rendererDir to everyone.
  rendererReleasesDir = '',
  // TLS termination stays in-process (no reverse proxy in the data path):
  // point these at fullchain.pem / privkey.pem to serve https+wss directly.
  tlsCert = '',
  tlsKey = '',
  // Forwarding policy knobs. Production runs the defaults; they exist so the
  // ceilings can be exercised without moving 64 MiB through a test.
  maxFrameBytes = MAX_FRAME_BYTES,
  maxHookPending = MAX_HOOK_PENDING_PER_DEVICE,
  // Memory ceilings, outbound and inbound. Production runs the defaults; they
  // are options so both gates can be driven at a size that fits in a test
  // instead of moving hundreds of megabytes through one.
  maxInflightBytes = MAX_INFLIGHT_BYTES,
  maxIngressBytes = MAX_INGRESS_BYTES,
  ingressReservationBytes = INGRESS_RESERVATION_BYTES,
  ingressWindowBytes = INGRESS_FREE_WINDOW_BYTES,
  // Transport ceiling of this relay's own receiver, and the one the desktop leg
  // applies to what the relay sends it. Both are policy the meter compares
  // against, so both are options.
  maxPayloadBytes = MAX_WS_PAYLOAD_BYTES,
  // An upper CLAMP on what a desktop leg is taken to accept — never a value
  // that can raise a leg above what it declared about itself.
  uplinkCapacityBytes = MAX_UPLINK_CAPACITY_BYTES,
  // How long a desktop leg may owe a joining phone its handshake turn before
  // the relay closes the leg so the PC redials (lib/relay-legs.mjs).
  handshakeStallMs = DESKTOP_HANDSHAKE_STALL_MS,
  livenessProbeMs = DESKTOP_LIVENESS_PROBE_MS,
  offlineGraceMs = OFFLINE_GRACE_MS,
  // Feedback mail. The environment is explicit (never process.env by default)
  // so only the CLI entry below turns real SMTP on. `feedbackSender` and
  // `feedbackOptions` (now/setTimer/clearTimer/limits) are test injection.
  feedbackEnv = {},
  feedbackSender = null,
  feedbackOptions = {},
  // Native push credentials (APNS_*, FCM_SERVICE_ACCOUNT_JSON). Explicit like
  // feedbackEnv; `nativePush` injects a delivery service in tests.
  nativePushEnv = {},
  nativePush = null,
  // Test injection for the push service the relay posts Web Push to.
  webPushFetch = null,
  // TURN_AUTH_SECRET / TURN_HOST / TURN_PORT / TURN_TLS_PORT. Explicit like the
  // other environments: only the CLI entry hands over the real one.
  turnEnv = {},
  // Optional loopback dev/preview page proxy (PAGE_HOST). Empty/unset = disabled
  // with zero behavioral change.
  pageHost = '',
  pageHostOptions = {},
} = {}) {
  // Validate PAGE_HOST fail-closed before binding any sockets or starting services.
  let boundPort = port;
  const pageHostProxy = createPageHostProxy(pageHost, {
    relayPort: port,
    ...pageHostOptions,
    getBoundRelayPort: () => boundPort,
  });
  const feedback = await createFeedbackService({
    dataDir: resolve(dataDir),
    env: feedbackEnv,
    sender: feedbackSender,
    ...feedbackOptions,
  });
  const relay = createRelayState({
    dataDir,
    rendererDir,
    rendererReleasesDir,
    maxHookPending,
    maxFrameBytes,
    maxInflightBytes,
    uplinkCapacityBytes,
    maxIngressBytes,
    ingressReservationBytes,
    ingressWindowBytes,
    maxPayloadBytes,
  });
  relay.feedback = feedback;
  relay.handshakeStallMs = handshakeStallMs;
  relay.livenessProbeMs = livenessProbeMs;
  relay.offlineGraceMs = offlineGraceMs;
  relay.nativePush = nativePush ?? createNativePush({ env: nativePushEnv });
  relay.webPush = createRelayWebPush(relay, dataDir, webPushFetch);
  relay.ice = createRelayIce(turnEnv);
  relay.pageHost = pageHostProxy;
  const server = createListener(guardedHttpHandler(relay), tlsCert, tlsKey);
  relay.wss = new WebSocketServer({
    noServer: true,
    maxPayload: maxPayloadBytes,
    perMessageDeflate: false,
  });
  guardUpgrades(server, relay);

  return finishRelayStart({
    server,
    wss: relay.wss,
    store: relay.store,
    liveDesktops: relay.liveDesktops,
    liveHooks: relay.liveHooks,
    feedback,
    port,
    onBound: (actualPort) => {
      boundPort = actualPort;
      relay.boundPort = actualPort;
    },
  });
}

const invokedDirectly = Boolean(process.argv[1]) && import.meta.url === pathToFileURL(process.argv[1]).href;
if (invokedDirectly) {
  const port = Number(process.env.PORT || 9800);
  const dataDir = process.env.DATA_DIR || './data';
  const rendererDir = process.env.RENDERER_DIR || '';
  // Default beside RENDERER_DIR so an already installed unit file needs no edit.
  const rendererReleasesDir =
    process.env.RENDERER_RELEASES_DIR || (rendererDir ? join(dirname(resolve(rendererDir)), 'renderer-releases') : '');
  const tlsCert = process.env.TLS_CERT || '';
  const tlsKey = process.env.TLS_KEY || '';
  const pageHost = process.env.PAGE_HOST || '';
  startRelay({
    port,
    dataDir,
    rendererDir,
    rendererReleasesDir,
    tlsCert,
    tlsKey,
    feedbackEnv: process.env,
    nativePushEnv: process.env,
    turnEnv: process.env,
    pageHost,
    pageHostOptions: { env: process.env, relayPort: port },
  })
    .then((relay) => {
      const scheme = tlsCert && tlsKey ? 'https' : 'http';
      console.log(`[relay] ${scheme} listening on :${relay.port} (renderer: ${rendererDir || 'none'})`);
    })
    .catch((error) => {
      console.error('[relay] failed to start:', error.message);
      process.exit(1);
    });
}
