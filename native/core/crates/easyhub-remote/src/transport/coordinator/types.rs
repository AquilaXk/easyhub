//! Public host/channel/media contracts, result types, and diagnostics for [`super::Coordinator`].

use serde_json::{Value, json};

use super::super::signal::CloseReason;
use crate::e2ee::{ControlLane, ControlOpen};
use crate::webrtc::config::{Candidate, IceServer};
use crate::webrtc::signal::Fingerprint;

type WriteGateCallback = dyn Fn(&mut dyn FnMut()) -> bool + Send + Sync;

// ---- what the host provides -------------------------------------------------------------------

/// The result of a host operation: done now, or reported later through a `complete_*` method.
pub enum Settle<T> {
    Now(T),
    Later,
}

/// The lanes of a carrier: a direct carrier's data channels, or the relay's two write queues.
/// `App` carries record kinds 1 and 2, `Control` kind 3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerChannel {
    App,
    Control,
}

impl PeerChannel {
    pub const fn name(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Control => "control",
        }
    }
}

/// What a new direct peer is created with.
#[derive(Clone, Debug, PartialEq)]
pub struct PeerInit {
    pub session_id: String,
    pub connection_id: String,
    pub ice_servers: Vec<IceServer>,
}

/// The offering side's local description and its own `a=fingerprint` set.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalOffer {
    pub sdp: String,
    pub fingerprints: Vec<Fingerprint>,
}

/// Why a stream sealing refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SealFault {
    /// The plaintext exceeds one record; refused before a sequence is assigned.
    Oversize,
    Broken,
}

/// The E2EE channel operations the stream needs.
pub trait StreamChannel {
    fn encrypt_binary(&mut self, plaintext: &str) -> Result<Vec<u8>, SealFault>;
    /// The plaintext of one application box (a JSON document).
    #[allow(
        clippy::result_unit_err,
        reason = "This existing boundary intentionally returns an opaque refusal; the coordinator supplies the stable end reason without exposing a new public error type"
    )]
    fn decrypt_json(&mut self, box_bytes: &[u8]) -> Result<Vec<u8>, ()>;
    #[allow(
        clippy::result_unit_err,
        reason = "This existing boundary intentionally returns an opaque refusal; the coordinator supplies the stable end reason without exposing a new public error type"
    )]
    fn seal_control(&mut self, message: &Value, lane: &ControlLane) -> Result<Vec<u8>, ()>;
    #[allow(
        clippy::result_unit_err,
        reason = "This existing boundary intentionally returns an opaque refusal; the coordinator supplies the stable end reason without exposing a new public error type"
    )]
    fn open_control(&mut self, raw: &[u8], lane: &ControlLane) -> Result<ControlOpen, ()>;
    #[allow(
        clippy::result_unit_err,
        reason = "This existing boundary intentionally returns an opaque refusal; the coordinator supplies the stable end reason without exposing a new public error type"
    )]
    fn register_control_lane(&mut self, lane: &ControlLane) -> Result<(), ()>;
    #[allow(
        clippy::result_unit_err,
        reason = "This existing boundary intentionally returns an opaque refusal; the coordinator supplies the stable end reason without exposing a new public error type"
    )]
    fn activate_control_lane(&mut self, lane: &ControlLane) -> Result<(), ()>;
    #[allow(
        clippy::result_unit_err,
        reason = "This existing boundary intentionally returns an opaque refusal; the coordinator supplies the stable end reason without exposing a new public error type"
    )]
    fn retire_control_lane(&mut self, lane: &ControlLane) -> Result<(), ()>;
}

/// Everything the coordinator asks of its surroundings.
pub trait Host {
    fn now(&mut self) -> u64;
    fn log(&mut self, line: &str);
    /// 128 random bits as base64url: unguessable, 22 chars, within the signal token limit.
    fn mint_connection_id(&mut self) -> String;
    /// Writes one MXT message as one binary relay frame on the non-droppable path; `Now(ok)` once
    /// the socket took it (`ok` false: the leg is gone). Each lane is written in the order it was
    /// handed; a `Control` message goes out ahead of `App` messages still waiting, so signalling
    /// never queues behind the app backlog.
    fn relay_send(&mut self, channel: PeerChannel, message: &[u8]) -> Settle<bool>;
    /// The relay socket took `bytes` of a payload that asked to be metered.
    fn relay_meter(&mut self, token: u64, bytes: usize);
    /// One complete application message from the client, in stream order.
    fn deliver(&mut self, payload: &[u8], bytes: usize) -> Settle<()>;
    /// The coordinator ended the session itself; not called for `close()`.
    fn ended(&mut self, ended: &Ended);
    /// Authenticated inbound arrived (a record opened, a control box opened).
    fn authenticated(&mut self);
    /// An authenticated `close{reason:'suspended'}` arrived: the leg is in the background.
    fn suspended(&mut self);
    /// The ICE/TURN set for a new peer.
    /// connection_id names the attempt the set is for; a host that answers later reports it back.
    fn resolve_ice(&mut self, connection_id: &str) -> Settle<Result<Value, ()>>;
    /// Whether the ICE set is in hand: `resolve_ice` would answer `Now`, asking nothing of the network.
    fn ice_in_hand(&mut self) -> bool;
    /// Whether a peer host is attached; absent, the session stays on the relay.
    fn peer_host_attached(&mut self) -> bool;
    /// Creates the offering peer of one session. `Err`: the host cannot run one now.
    #[allow(
        clippy::result_unit_err,
        reason = "This existing boundary intentionally returns an opaque refusal; the coordinator supplies the stable end reason without exposing a new public error type"
    )]
    fn peer_create(&mut self, init: &PeerInit) -> Result<(), ()>;
    fn peer_offer(&mut self, connection_id: &str) -> Settle<Result<LocalOffer, ()>>;
    fn peer_answer(&mut self, connection_id: &str, sdp: &str, fingerprints: &[Fingerprint]) -> Settle<Result<(), ()>>;
    fn peer_candidate(&mut self, connection_id: &str, candidate: &Option<Candidate>) -> Settle<Result<(), ()>>;
    /// Queues one carrier message; false: refused, nothing queued.
    fn peer_send(&mut self, connection_id: &str, channel: PeerChannel, message: &[u8]) -> bool;
    /// The connection's aggregate load over both channels.
    fn peer_buffered(&mut self, connection_id: &str) -> usize;
    fn peer_close(&mut self, connection_id: &str, reason: CloseReason);
    /// A `send` that was queued is settled.
    fn send_settled(&mut self, ticket: u64, result: SendResult);
}

/// A media adapter riding the session (`remote-transport/media.ts`).
pub trait MediaAdapter {
    /// One authenticated application payload: true when it was a media message (consumed).
    fn receive(&mut self, payload: &Value) -> bool;
    /// Admission may have opened: an ack advance, a carrier drain or change.
    fn writable(&mut self);
    fn close(&mut self);
}

// ---- results ---------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndReason {
    SessionEnded,
    Revoked,
    RecordExpiry,
    AssemblyStalled,
    ProtocolError,
    SealFailed,
}

impl EndReason {
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::SessionEnded => "session-ended",
            Self::Revoked => "revoked",
            Self::RecordExpiry => "record-expiry",
            Self::AssemblyStalled => "assembly-stalled",
            Self::ProtocolError => "protocol-error",
            Self::SealFailed => "seal-failed",
        }
    }
}

/// The session's end: calls whose answers were sealed but never acked, or never sealed. The client
/// fails them as ambiguous (never replayed into a new session).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ended {
    pub reason: EndReason,
    pub ambiguous_call_ids: Vec<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendError {
    /// The session ended; nothing more will be sealed.
    Ended(EndReason),
    /// Refused before sealing: the message exceeds the relay's frame ceiling.
    Oversize(usize),
    /// The channel refused the plaintext's size before sealing (a RangeError).
    Range,
    Other(String),
}

/// `Ok(Some(wire bytes))` once every record is in the sender; `Ok(None)` when a droppable message
/// was dropped before sealing.
pub type SendResult = Result<Option<usize>, SendError>;

#[derive(Clone, Debug, Default)]
pub struct SendOptions {
    pub droppable: bool,
    /// A bulk media stream id: the message is admitted against the stream's credit.
    pub stream: Option<String>,
    /// Asks the host for `relay_meter` with the bytes of each relay message of this payload.
    pub meter: Option<u64>,
    /// A write the phone may be refused at (the live view's, `DeviceRegistry::write_view`): all its records are sealed in one step
    /// under the gate, or none, and the sealed ones enter the stream as the window admits them.
    pub gate: Option<WriteGate>,
}

/// Runs a write (its argument) only while it is allowed, in one step with what ends the permission; false when it refused.
#[derive(Clone)]
pub struct WriteGate(pub std::sync::Arc<WriteGateCallback>);

impl std::fmt::Debug for WriteGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WriteGate")
    }
}

pub enum Sent {
    /// Settled at once.
    Settled(SendResult),
    /// Queued: `Host::send_settled` answers with this ticket.
    Queued(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathReason {
    ChannelOpen,
    FingerprintMismatch,
    MessageSize,
    Stall,
    ChannelFailed,
    IceFailed,
    NegotiationTimeout,
    PeerHostUnavailable,
    Suspended,
    SessionEnded,
}

impl PathReason {
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::ChannelOpen => "channel-open",
            Self::FingerprintMismatch => "fingerprint-mismatch",
            Self::MessageSize => "message-size",
            Self::Stall => "stall",
            Self::ChannelFailed => "channel-failed",
            Self::IceFailed => "ice-failed",
            Self::NegotiationTimeout => "negotiation-timeout",
            Self::PeerHostUnavailable => "peer-host-unavailable",
            Self::Suspended => "suspended",
            Self::SessionEnded => "session-ended",
        }
    }
}

pub(super) fn path_reason_of(reason: CloseReason) -> PathReason {
    match reason {
        CloseReason::FingerprintMismatch => PathReason::FingerprintMismatch,
        CloseReason::IceFailed => PathReason::IceFailed,
        CloseReason::NegotiationTimeout => PathReason::NegotiationTimeout,
        CloseReason::PeerHostUnavailable => PathReason::PeerHostUnavailable,
        CloseReason::Suspended => PathReason::Suspended,
        CloseReason::Stall => PathReason::Stall,
        CloseReason::SessionEnded => PathReason::SessionEnded,
        _ => PathReason::ChannelFailed,
    }
}

/// `RemoteTransportCoordinatorDiagnostics`, never content.
#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostics {
    pub path: &'static str,
    pub reason: Option<PathReason>,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    pub direct_bytes_sent: u64,
    pub direct_bytes_received: u64,
    pub queue_depth: usize,
    pub outstanding_bytes: usize,
    pub retransmits: u64,
    pub receiver: Value,
    pub turn_allocations: u64,
    pub malformed: u64,
    pub forged: u64,
    pub retained_offers: usize,
}

impl Diagnostics {
    pub fn to_json(&self) -> Value {
        json!({
            "path": self.path,
            "reason": self.reason.map(PathReason::wire_name),
            "bytesSent": self.bytes_sent,
            "bytesReceived": self.bytes_received,
            "directBytesSent": self.direct_bytes_sent,
            "directBytesReceived": self.direct_bytes_received,
            "queueDepth": self.queue_depth,
            "outstandingBytes": self.outstanding_bytes,
            "retransmits": self.retransmits,
            "receiver": self.receiver,
            "turnAllocations": self.turn_allocations,
            "malformed": self.malformed,
            "forged": self.forged,
            "retainedOffers": self.retained_offers,
        })
    }
}
