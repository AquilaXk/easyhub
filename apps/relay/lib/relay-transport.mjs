// Frame admission, ingress metering, uplink capacity, and oversize signalling.
// Process-wide inflight and ingress counters live in the submodules below;
// per-socket flow flags stay on the socket.
export {
  boundedCapacity,
  declareUplinkLeg,
  MAX_FRAME_BYTES,
  MAX_UPLINK_CAPACITY_BYTES,
  MAX_WS_PAYLOAD_BYTES,
  newUplinkLeg,
  relayCapabilities,
  UNDECLARED_CAPACITY_BYTES,
  uplinkCapacityFor,
  uplinkCeilings,
} from './relay-transport/capacity.mjs';
export {
  admitFrame,
  MAX_INFLIGHT_BYTES,
  relayInflightBytes,
  releaseLeg,
  releasePhoneUplink,
  sendToPhone,
  sendUplink,
} from './relay-transport/flow.mjs';
export {
  admitIngress,
  INGRESS_FREE_WINDOW_BYTES,
  INGRESS_RESERVATION_BYTES,
  INGRESS_STALL_TIMEOUT_MS,
  INGRESS_WAIT_TIMEOUT_MS,
  MAX_INGRESS_BYTES,
  noteIngressDelivery,
  relayIngressStats,
  releaseIngressLeg,
  resetRelayIngressStats,
  trackLegIngress,
} from './relay-transport/ingress.mjs';
export {
  DESKTOP_GONE_NOTICE_INTERVAL_MS,
  guarded,
  rejectOversizeFrame,
  routedClientId,
  signalDesktopOversize,
  signalPhoneDesktopGone,
  signalPhoneOversize,
} from './relay-transport/signals.mjs';
