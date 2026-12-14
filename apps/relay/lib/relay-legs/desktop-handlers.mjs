import { requestIceServers } from '../ice-legs.mjs';
import { bindNativeToken, dropNativeBindings, sendNativePush, unbindNativeToken } from '../native-push-legs.mjs';
import { cleanName } from '../pair-codes.mjs';
import { APPROVED_CLAIM_RETAIN_MS, EXPIRED_CLAIM_RETAIN_MS } from '../relay-pairing.mjs';
import { declareUplinkLeg, sendToPhone } from '../relay-transport.mjs';
import { markWebPushReady, sendWebPushFromDesktop } from '../web-push-legs.mjs';
import { closeQuietly, deliverToPhone, endHandshakeWatch, noteDesktopTurn } from './handshake.mjs';

function revokeDevice(leg) {
  const { store, deviceId, socket, entry, sendJson } = leg;
  const removed = store.revoke(deviceId);
  if (!removed) {
    // Unknown device, or the removal could not be persisted. Report the
    // failure and keep the leg: closing it as revoked would tell the user
    // the credential is gone while it still authenticates after a restart.
    sendJson(socket, { type: 'device-revoked', ok: false });
    return;
  }
  dropNativeBindings(leg.nativeBindings, deviceId);
  leg.webPush?.registry.dropClient(deviceId);
  leg.revoked = true;
  for (const phone of entry.clients.values()) closeQuietly(phone, 4003, 'pairing revoked');
  const finish = () => closeQuietly(socket, 4003, 'device revoked');
  try {
    socket.send(JSON.stringify({ type: 'device-revoked', ok: true }), finish);
  } catch {
    finish();
  }
}

function setClientToken({ store, deviceId }, message) {
  if (typeof message.token === 'string' && message.token.length >= 16) store.setClientToken(deviceId, message.token);
}

// The approval itself. Only the desktop the claim named may answer it, and
// only then does a credential exist for that container.
function approveClaim({ store, deviceId, claims }, message) {
  if (typeof message.claimId !== 'string') return;
  const claim = claims?.get(message.claimId);
  if (!claim || claim.deviceId !== deviceId || claim.status !== 'pending') return;
  if (claim.expiresAt <= Date.now()) {
    // Not deleted: a poll must still read `expired`, which only `unknown` differs from.
    claim.status = 'expired';
    claim.expiresAt = Date.now() + EXPIRED_CLAIM_RETAIN_MS;
    return;
  }
  const registered = store.registerClient(deviceId, claim.clientId, claim.profile);
  if (!registered) {
    claim.status = 'denied';
    return;
  }
  claim.token = registered.token;
  claim.sealed = message.sealed ?? null;
  claim.status = 'approved';
  // From here the claim only lives to be re-read by a poller whose answer was lost.
  claim.expiresAt = Date.now() + APPROVED_CLAIM_RETAIN_MS;
}

function denyClaim({ deviceId, claims }, message) {
  if (typeof message.claimId !== 'string') return;
  const claim = claims?.get(message.claimId);
  if (claim && claim.deviceId === deviceId) claim.status = 'denied';
}

function listClients({ store, deviceId, socket, entry, sendJson }, message) {
  if (typeof message.requestId !== 'string') return;
  const online = new Set([...entry.clients.values()].map((phone) => phone.browserClientId).filter(Boolean));
  sendJson(socket, {
    type: 'clients-list',
    requestId: message.requestId,
    clients: store.listClients(deviceId, online),
  });
}

function revokeClient({ store, deviceId, socket, entry, sendJson, nativeBindings, webPush }, message) {
  if (typeof message.requestId !== 'string' || typeof message.clientId !== 'string') return;
  const removed = store.revokeClient(deviceId, message.clientId);
  // Only a credential that is actually gone closes its browser: a failed
  // persist leaves the pairing valid, and closing it as revoked would tell
  // the user something the store did not do.
  if (removed) {
    dropNativeBindings(nativeBindings, deviceId, message.clientId);
    // Only THIS PC's association with that browser goes; its other PCs keep
    // delivering to the same subscription.
    if (webPush?.registry.dropClient(deviceId, message.clientId)) webPush.publish(deviceId);
    for (const phone of entry.clients.values()) {
      if (phone.browserClientId === message.clientId) closeQuietly(phone, 4003, 'pairing revoked');
    }
  }
  sendJson(socket, {
    type: 'client-revoked',
    requestId: message.requestId,
    ok: removed,
  });
}

// Capability announcement, sent before the leg does anything else. It is
// ONE bit per lane, not a version number: the relay never branches on a
// desktop version, it only answers "this host serves media" or not.
function declareLanes({ socket, entry, publishCapabilities }, message) {
  entry.mediaLane = message.media === true;
  // Pairing v2 (6-digit codes, direct browser connect). Declared per leg like
  // every other lane: an older desktop never says it, so it stays false.
  entry.pairV2 = message.pairV2 === 1;
  declareUplinkLeg(socket.uplinkLeg, message.maxPayloadBytes, message.textFrames === 1);
  // Answer the declaration on the connection it was made on: the leg now
  // knows which envelope its text will actually travel in, and the ceilings
  // that go with it.
  publishCapabilities();
}

// The desktop's build, reported once per leg. It only selects which renderer
// release the relay serves this device's phones; an old desktop never sends it.
function reportVersion({ store, deviceId }, message) {
  store.recordDesktopVersion(deviceId, message);
}

// The main PC publishes its current 6-digit code (only while Settings →
// Connection is open) and withdraws it when that screen closes. The code is
// never logged; the answer says only whether the relay accepted it.
function requestPairCode({ pairCodes, deviceId, socket, sendJson }, message) {
  if (!pairCodes) return;
  const result = pairCodes.issue(deviceId, message.lease, message.name);
  const lease = typeof message.lease === 'string' ? message.lease.slice(0, 64) : '';
  sendJson(
    socket,
    result.status === 'ok'
      ? { type: 'pair-code-issued', lease, ok: true, code: result.code, expiresInMs: result.ttlMs }
      : { type: 'pair-code-issued', lease, ok: false }
  );
}

// The desktop's own name for itself, shown in the PC switcher of the remote
// UI. A label only; it is never an identifier.
function reportName({ entry }, message) {
  entry.hostName = cleanName(message.name);
}

function clearPairCode({ pairCodes, deviceId }) {
  pairCodes?.clear(deviceId);
}

function forwardFrame({ entry }, message) {
  if (typeof message.data !== 'string') return;
  const phone = entry.clients.get(String(message.clientId || ''));
  if (!phone) return;
  noteDesktopTurn(phone);
  deliverToPhone(phone, message.data, message.droppable === true);
}

function closeClient({ entry }, message) {
  const phone = entry.clients.get(String(message.clientId || ''));
  if (!phone) return;
  // The PC answered this phone — with a rejection. Its handshake is over the
  // moment the rejection starts, whether or not the phone ever acknowledges
  // the close: nothing here may hold the PC to a turn for it.
  phone.closing = true;
  endHandshakeWatch(phone);
  closeQuietly(phone, 4004, String(message.reason || 'desktop rejected client').slice(0, 120));
}

function broadcastFrame({ entry }, message) {
  if (typeof message.data !== 'string') return;
  // A full snapshot (phone join, resync answer) IS the recovery frame:
  // dropping it for a busy leg would leave nothing to recover with.
  const droppable = message.critical !== true;
  for (const phone of entry.clients.values()) {
    sendToPhone(phone, message.data, droppable, 'defer');
  }
}

// Desktop-leg control frames by message.type. Each handler validates its own
// shape; a malformed frame of a known type is ignored like an unknown one.
export const DESKTOP_FRAME_HANDLERS = new Map([
  ['revoke-device', revokeDevice],
  ['set-client-token', setClientToken],
  ['claim-approve', approveClaim],
  ['claim-deny', denyClaim],
  ['list-clients', listClients],
  ['revoke-client', revokeClient],
  ['desktop-lanes', declareLanes],
  ['desktop-version', reportVersion],
  ['pair-code-request', requestPairCode],
  ['pair-code-clear', clearPairCode],
  ['desktop-name', reportName],
  ['native-push-bind', bindNativeToken],
  ['native-push-unbind', unbindNativeToken],
  ['native-push', sendNativePush],
  ['webpush-send', sendWebPushFromDesktop],
  ['webpush-ready', markWebPushReady],
  ['ice-servers-request', requestIceServers],
  ['frame', forwardFrame],
  ['close-client', closeClient],
  ['broadcast', broadcastFrame],
]);
