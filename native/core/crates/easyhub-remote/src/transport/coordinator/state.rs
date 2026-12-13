//! Internal carrier, direct-attempt telemetry, job queue, and frame helpers for [`super::Coordinator`].

use serde_json::Value;

use super::super::consts::{CHUNK_BYTES, CHUNK_HEADER_BYTES, NEGOTIATION_TIMEOUT_MS, PREFIX_BYTES};
use super::super::path::PathMonitor;
use super::super::signal::Signal;
use super::super::split::FRAGMENT_TYPE;
use super::types::{LocalOffer, SealFault, WriteGate};
use crate::e2ee::{ControlLane, ControlOpen};
use crate::webrtc::config::{Candidate, CandidatePair, CandidateType, IceServer, RelayProtocol, TransportProtocol};

pub(super) const RELAY_ID: &str = "relay";

/// Longest wait between the starts of direct attempts that keep failing: each failed attempt
/// doubles the negotiation window up to this.
const DIRECT_RETRY_MAX_MS: u64 = 16 * NEGOTIATION_TIMEOUT_MS;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Carrier {
    Relay,
    Direct(String),
}

impl Carrier {
    pub(super) fn id(&self) -> String {
        match self {
            Self::Relay => "relay".to_owned(),
            Self::Direct(connection) => format!("direct:{connection}"),
        }
    }
}

pub(super) struct Direct {
    pub(super) connection_id: String,
    pub(super) lane: ControlLane,
    pub(super) generation: u64,
    pub(super) peer: bool,
    pub(super) monitor: PathMonitor,
    pub(super) started_at: u64,
    pub(super) open: bool,
    pub(super) relayed: bool,
    /// The set this peer was created with, signaled in its offer.
    pub(super) ice_servers: Vec<IceServer>,
    pub(super) local: Tally,
    pub(super) remote: Tally,
    /// This side's relay candidates by the transport their TURN allocation uses.
    pub(super) local_relay: RelayTally,
    /// The pair selected when the path opened; `None` until it opens.
    pub(super) selected_at_open: Option<String>,
    pub(super) steps: Steps,
}

impl Direct {
    pub(super) fn id(&self) -> String {
        format!("direct:{}", self.connection_id)
    }
}

/// When an attempt reached each step, in milliseconds from its start, for its close line: the first step with no time
/// is where an attempt that never carried anything stopped.
#[derive(Default)]
pub(super) struct Steps {
    /// The offer went out on the relay.
    pub(super) offer: Option<u64>,
    /// The client's answer came back.
    pub(super) answer: Option<u64>,
    /// The client's first candidate came: there is an address to check from here.
    pub(super) candidate: Option<u64>,
    /// ICE found a pair and DTLS completed on it.
    pub(super) connected: Option<u64>,
    /// Both channels opened.
    pub(super) open: Option<u64>,
    /// The validation ping came back and the path took the traffic.
    pub(super) promoted: Option<u64>,
}

impl std::fmt::Display for Steps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let steps = [
            ("offer", self.offer),
            ("answer", self.answer),
            ("candidate", self.candidate),
            ("connected", self.connected),
            ("open", self.open),
            ("promoted", self.promoted),
        ];
        for (index, (name, at)) in steps.into_iter().enumerate() {
            if index > 0 {
                f.write_str(",")?;
            }
            match at {
                Some(at) => write!(f, "{name}:{at}")?,
                None => write!(f, "{name}:-")?,
            }
        }
        Ok(())
    }
}

/// One side's candidates of an attempt by type (`typ`, RFC 8839 §5.1), for its close line.
#[derive(Default)]
pub(super) struct Tally {
    host: u32,
    srflx: u32,
    prflx: u32,
    relay: u32,
}

impl Tally {
    pub(super) fn add(&mut self, candidate: &Option<Candidate>) {
        let Some(candidate) = candidate else { return };
        let count = match candidate.candidate.split_ascii_whitespace().skip_while(|word| *word != "typ").nth(1) {
            Some("host") => &mut self.host,
            Some("srflx") => &mut self.srflx,
            Some("prflx") => &mut self.prflx,
            Some("relay") => &mut self.relay,
            _ => return,
        };
        *count += 1;
    }
}

impl std::fmt::Display for Tally {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "host:{},srflx:{},prflx:{},relay:{}", self.host, self.srflx, self.prflx, self.relay)
    }
}

/// This side's relay candidates of an attempt by how their TURN server is reached, for its close line.
#[derive(Default)]
pub(super) struct RelayTally {
    udp: u32,
    tcp: u32,
    tls: u32,
}

impl RelayTally {
    pub(super) fn add(&mut self, relay_protocol: Option<RelayProtocol>) {
        match relay_protocol {
            Some(RelayProtocol::Udp) => self.udp += 1,
            Some(RelayProtocol::Tcp) => self.tcp += 1,
            Some(RelayProtocol::Tls) => self.tls += 1,
            None => {}
        }
    }
}

impl std::fmt::Display for RelayTally {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "udp:{},tcp:{},tls:{}", self.udp, self.tcp, self.tls)
    }
}

const fn relay_protocol_name(relay_protocol: RelayProtocol) -> &'static str {
    match relay_protocol {
        RelayProtocol::Udp => "udp",
        RelayProtocol::Tcp => "tcp",
        RelayProtocol::Tls => "tls",
    }
}

/// The pair selected at open as the close line names it: this side's candidate type and transport and, for a relay
/// candidate, the transport of its TURN allocation. `unknown` is a report that named no pair, or no relay transport.
/// The remote candidate is left out: it does not say how the peer reaches its own TURN server.
pub(super) fn selected_at_open(pair: Option<&CandidatePair>) -> String {
    let Some(pair) = pair else { return "unknown".to_owned() };
    let kind = match pair.local_type {
        CandidateType::Host => "host",
        CandidateType::Srflx => "srflx",
        CandidateType::Prflx => "prflx",
        CandidateType::Relay => "relay",
    };
    let protocol = match pair.protocol {
        Some(TransportProtocol::Udp) => "udp",
        Some(TransportProtocol::Tcp) => "tcp",
        None => "unknown",
    };
    if pair.local_type == CandidateType::Relay {
        format!("{kind}/{protocol}/{}", pair.relay_protocol.map_or("unknown", relay_protocol_name))
    } else {
        format!("{kind}/{protocol}")
    }
}

/// An ended attempt's close line up to its retry fields, and when it ended.
pub(super) struct EndedAttempt {
    pub(super) summary: String,
    pub(super) at: u64,
}

/// The wait from an attempt's start to the next one's after `failures` attempts in a row never
/// opened.
pub(super) fn retry_window(failures: u32) -> u64 {
    (NEGOTIATION_TIMEOUT_MS << failures.saturating_sub(1).min(4)).min(DIRECT_RETRY_MAX_MS)
}

pub(super) struct OfferRef {
    pub(super) connection_id: String,
    pub(super) generation: u64,
    pub(super) closed_at: Option<u64>,
}

pub(super) struct Outgoing {
    pub(super) pieces: Vec<String>,
    pub(super) index: usize,
    pub(super) stream: Option<String>,
    pub(super) droppable: bool,
    pub(super) call_id: Option<u64>,
    pub(super) wire_bytes: usize,
    pub(super) meter: Option<u64>,
    pub(super) ticket: u64,
    pub(super) gate: Option<WriteGate>,
    /// A gated message's records, all sealed once its gate allowed it; they enter the stream as the window admits them.
    pub(super) sealed: Vec<Vec<u8>>,
}

pub(super) struct Held {
    pub(super) plaintext: Vec<u8>,
    pub(super) bytes: usize,
}

pub(super) enum Job {
    Wake,
    RelayDone {
        bytes: usize,
        ok: bool,
        meter: Option<u64>,
    },
    ControlSealed {
        carrier: Carrier,
        result: Result<Vec<u8>, ()>,
    },
    ControlOpened {
        key: String,
        result: Result<ControlOpen, ()>,
    },
    Encrypted(Result<Vec<u8>, SealFault>),
    Decrypted {
        sequence: u64,
        bytes: usize,
        result: Result<Vec<u8>, ()>,
    },
    /// `await deps.deliver(..)` returned; the awaited `assemble` resolves one tick later.
    Delivered,
    Assembled(bool),
    IceResolved {
        connection_id: String,
        result: Result<Value, ()>,
    },
    OfferReady {
        connection_id: String,
        result: Result<LocalOffer, ()>,
    },
    AnswerFailed {
        connection_id: String,
    },
    /// The session's first offer was written to the relay.
    OfferOut,
}

pub(super) enum DrainInput {
    Start,
    WhileHead,
    Decrypted { sequence: u64, bytes: usize, result: Result<Vec<u8>, ()> },
    Assembled(bool),
    WhileExit,
}

pub(super) enum ReadControl {
    Ack(super::super::control::Authenticated<super::super::control::Ack>),
    Repair(super::super::control::Authenticated<super::super::control::Repair>),
    Ping(super::super::control::Authenticated<super::super::control::Ping>),
    Signal(Signal),
}

pub(super) fn call_id_of(payload: &str) -> Option<u64> {
    let value: Value = serde_json::from_str(payload).ok()?;
    let number = value.as_object()?.get("id")?.as_f64()?;
    (number >= 0.0 && number.fract() == 0.0 && number <= 9_007_199_254_740_991.0).then_some(number as u64)
}

/// Wire bytes of one sealed box once framed (`encodeRemoteTransportRecord`).
pub(super) fn record_wire_bytes(box_bytes: usize) -> usize {
    if box_bytes <= CHUNK_BYTES { PREFIX_BYTES + box_bytes } else { box_bytes + box_bytes.div_ceil(CHUNK_BYTES) * CHUNK_HEADER_BYTES }
}

/// Serialized bytes a fragment carries (base64url without padding).
pub(super) fn fragment_bytes(value: &Value) -> usize {
    value.get("data").and_then(Value::as_str).map_or(0, |data| data.encode_utf16().count() * 3 / 4)
}

pub(super) fn is_fragment(value: &Value) -> bool {
    value.get("type").and_then(Value::as_str) == Some(FRAGMENT_TYPE)
}

pub(super) fn is_control_tag(value: &Value) -> bool {
    matches!(value.get("t").and_then(Value::as_str), Some("ack" | "repair" | "ping" | "pong"))
}

/// `String(maxMessageSize)`.
pub(super) fn js_number(value: Option<f64>) -> String {
    match value {
        None => "null".to_owned(),
        Some(n) if n.is_infinite() => if n > 0.0 { "Infinity" } else { "-Infinity" }.to_owned(),
        Some(n) if n.fract() == 0.0 && n.abs() < 1e21 => format!("{}", n as i128),
        Some(n) => n.to_string(),
    }
}

pub(super) fn stall_name(stall: super::super::path::Stall) -> &'static str {
    match stall {
        super::super::path::Stall::Silent => "silent",
        super::super::path::Stall::NoProgress => "no-progress",
    }
}

pub(super) fn parse_text(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}
