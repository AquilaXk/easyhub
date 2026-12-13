//! The desktop side of one transport session (`main/remote-transport/coordinator.ts`): the stream
//! cores (sender, receiver, assembler), the relay carrier that is always there and at most one
//! direct peer connection, promoted only after a fresh ping/pong on it and demoted only on a stall
//! or a hard failure.
//!
//! The coordinator is a state machine: it owns no clock, socket or task. Every continuation Node
//! reaches through a promise (a seal, an open, an ICE lookup, an offer, a delivery, a relay write)
//! is a `Job`, run first-in first-out by `settle`, so the order of every effect is the order Node
//! produced (`tests/it/transport_coordinator.rs` replays the recorded effects). A host operation
//! that completes later answers through the `complete_*` methods; one that is done at once says
//! so (`Settle::Now`) and its continuation is queued exactly where Node's microtask would be.

mod direct;
mod inbound;
mod outbound;
mod state;
mod types;

pub use types::{
    Diagnostics, EndReason, Ended, Host, LocalOffer, MediaAdapter, PathReason, PeerChannel, PeerInit, SealFault, SendError, SendOptions, SendResult, Sent,
    Settle, StreamChannel, WriteGate,
};

use std::collections::{BTreeMap, HashMap, VecDeque};

use serde_json::{Value, json};

use super::consts::{BUFFER_HIGH_BYTES, CONTROL_RESERVE_BYTES, PING_MS};
use super::control::{ack_json, ping_json, repair_json};
use super::frame::{encode_control, encode_record};
use super::path::{PathMonitor, RttEstimate};
use super::receiver::Receiver;
use super::sender::Sender;
use super::signal::CloseReason;
use super::split::{AssemblyPool, MessageAssembler};
use crate::e2ee::ControlLane;
use state::{Carrier, Direct, DrainInput, Held, Job, OfferRef, Outgoing, RELAY_ID, parse_text};

pub struct Coordinator<C: StreamChannel, H: Host> {
    session_id: String,
    channel: C,
    host: H,
    media: Option<Box<dyn MediaAdapter + Send>>,
    label: String,
    sender: Sender,
    receiver: Receiver,
    assembler: MessageAssembler,
    relay_monitor: PathMonitor,
    jobs: VecDeque<Job>,
    closed: bool,
    ended: Option<Ended>,
    current_direct: bool,
    direct: Option<Direct>,
    generation: u64,
    next_attempt_at: u64,
    /// Direct attempts in a row that closed without opening.
    direct_failures: u32,
    /// When the latest direct attempt started.
    attempt_started_at: u64,
    direct_unfit: bool,
    suspended: bool,
    /// Records wait for the session's first offer to be on the relay. The phone asks for nothing
    /// before record 1, so every reply is a round trip behind the offer and the host candidates
    /// gathered with it, in each first-in first-out queue between here and the phone. Only while
    /// making the offer is local work: set when the ICE set is in hand at the open, cleared as
    /// soon as the set has to be asked for.
    offer_first: bool,
    reason: Option<PathReason>,
    turn_allocations: u64,
    fragment_id: u64,
    relay_in_flight: usize,
    /// Relay writes the host has not settled, per lane (indexed by `PeerChannel`), oldest first,
    /// with their meters.
    relay_pending: [VecDeque<(usize, Option<u64>)>; 2],
    bytes_sent: u64,
    bytes_received: u64,
    direct_bytes_sent: u64,
    direct_bytes_received: u64,
    direct_carried: bool,
    malformed: u64,
    forged: u64,
    pending_opens: u64,
    ping_id: u64,
    pings: HashMap<u64, (String, u64)>,
    last_ping_at: HashMap<String, u64>,
    queue: VecDeque<Outgoing>,
    last_offer: Option<OfferRef>,
    previous_offer: Option<OfferRef>,
    call_ids: BTreeMap<u64, u64>,
    relay_writers: BTreeMap<u64, u64>,
    arrived_on: BTreeMap<u64, String>,
    held: Option<Held>,
    assembling_bytes: usize,
    woken: bool,
    pumping: bool,
    draining: bool,
    drain_again: bool,
    next_ticket: u64,
}

impl<C: StreamChannel, H: Host> Coordinator<C, H> {
    pub fn new(session_id: &str, channel: C, mut host: H, pool: AssemblyPool) -> Self {
        let now = host.now();
        let offer_first = host.peer_host_attached() && host.ice_in_hand();
        let session: String = session_id.chars().take(8).collect();
        Self {
            session_id: session_id.to_owned(),
            channel,
            host,
            media: None,
            label: format!("[easyhub-remote-transport] session={session}"),
            sender: Sender::new(),
            receiver: Receiver::new(),
            assembler: MessageAssembler::new(pool),
            relay_monitor: PathMonitor::new(now),
            jobs: VecDeque::new(),
            closed: false,
            ended: None,
            current_direct: false,
            direct: None,
            generation: 0,
            next_attempt_at: now,
            direct_failures: 0,
            attempt_started_at: now,
            direct_unfit: false,
            suspended: false,
            offer_first,
            reason: None,
            turn_allocations: 0,
            fragment_id: 0,
            relay_in_flight: 0,
            relay_pending: [VecDeque::new(), VecDeque::new()],
            bytes_sent: 0,
            bytes_received: 0,
            direct_bytes_sent: 0,
            direct_bytes_received: 0,
            direct_carried: false,
            malformed: 0,
            forged: 0,
            pending_opens: 0,
            ping_id: 0,
            pings: HashMap::new(),
            last_ping_at: HashMap::new(),
            queue: VecDeque::new(),
            last_offer: None,
            previous_offer: None,
            call_ids: BTreeMap::new(),
            relay_writers: BTreeMap::new(),
            arrived_on: BTreeMap::new(),
            held: None,
            assembling_bytes: 0,
            woken: false,
            pumping: false,
            draining: false,
            drain_again: false,
            next_ticket: 0,
        }
    }

    pub fn set_media(&mut self, media: Box<dyn MediaAdapter + Send>) {
        self.media = Some(media);
    }

    pub fn host(&self) -> &H {
        &self.host
    }

    pub fn host_mut(&mut self) -> &mut H {
        &mut self.host
    }

    pub fn channel(&self) -> &C {
        &self.channel
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    // ---- the job queue --------------------------------------------------------------------------

    /// Runs queued continuations until none is left (a microtask drain).
    pub fn settle(&mut self) {
        while let Some(job) = self.jobs.pop_front() {
            self.run(job);
        }
    }

    fn run(&mut self, job: Job) {
        match job {
            Job::Wake => {
                self.woken = false;
                if self.closed {
                    return;
                }
                self.flush_carrier();
                self.pump_outbound();
                if let Some(media) = self.media.as_mut() {
                    media.writable();
                }
            }
            Job::RelayDone { bytes, ok, meter } => {
                if ok {
                    // Diagnostics only: none runs once the session is closed.
                    if !self.closed
                        && let Some(token) = meter
                    {
                        self.host.relay_meter(token, bytes);
                    }
                }
                self.relay_in_flight = self.relay_in_flight.saturating_sub(bytes);
                self.wake();
            }
            Job::ControlSealed { carrier, result } => match result {
                Ok(box_bytes) => {
                    if self.closed || !self.carrier_usable(&carrier) {
                        return;
                    }
                    if let Ok(message) = encode_control(&box_bytes) {
                        self.write(&carrier, PeerChannel::Control, message, None);
                    }
                }
                Err(()) => self.fail(EndReason::SealFailed),
            },
            Job::ControlOpened { key, result } => {
                self.pending_opens = self.pending_opens.saturating_sub(1);
                match result {
                    Ok(opened) => self.handle_opened(&key, opened),
                    Err(()) => self.forged += 1,
                }
            }
            Job::Encrypted(result) => self.on_encrypted(result),
            Job::Decrypted { sequence, bytes, result } => self.drain_run(DrainInput::Decrypted { sequence, bytes, result }),
            Job::Delivered => self.jobs.push_back(Job::Assembled(!self.closed)),
            Job::Assembled(keep_going) => self.drain_run(DrainInput::Assembled(keep_going)),
            Job::IceResolved { connection_id, result } => self.on_ice(&connection_id, result),
            Job::OfferReady { connection_id, result } => self.on_offer(&connection_id, result),
            Job::AnswerFailed { connection_id } => {
                if self.live(&connection_id) {
                    self.close_direct(&connection_id, CloseReason::ChannelFailed, true, None, None);
                }
            }
            Job::OfferOut => self.release_records(),
        }
    }

    fn release_records(&mut self) {
        self.offer_first = false;
        self.wake();
    }

    // ---- completions of operations the host reported `Later` -----------------------------------

    /// The relay socket took (or lost) the oldest write on `channel`'s lane the host reported `Later`.
    pub fn complete_relay_send(&mut self, channel: PeerChannel, ok: bool) {
        if let Some((bytes, meter)) = self.relay_pending[channel as usize].pop_front() {
            self.jobs.push_back(Job::RelayDone { bytes, ok, meter });
        }
    }

    pub fn complete_deliver(&mut self) {
        self.jobs.push_back(Job::Delivered);
    }

    pub fn complete_ice(&mut self, connection_id: &str, result: Result<Value, ()>) {
        self.jobs.push_back(Job::IceResolved { connection_id: connection_id.to_owned(), result });
    }

    pub fn complete_offer(&mut self, connection_id: &str, result: Result<LocalOffer, ()>) {
        self.jobs.push_back(Job::OfferReady { connection_id: connection_id.to_owned(), result });
    }

    pub fn complete_answer(&mut self, connection_id: &str, result: Result<(), ()>) {
        if result.is_err() {
            self.jobs.push_back(Job::AnswerFailed { connection_id: connection_id.to_owned() });
        }
    }

    // ---- carriers -------------------------------------------------------------------------------

    fn current_carrier(&self) -> Carrier {
        match (&self.direct, self.current_direct) {
            (Some(direct), true) => Carrier::Direct(direct.connection_id.clone()),
            _ => Carrier::Relay,
        }
    }

    fn live(&self, connection_id: &str) -> bool {
        !self.closed && self.direct.as_ref().is_some_and(|direct| direct.connection_id == connection_id)
    }

    fn carrier_usable(&self, carrier: &Carrier) -> bool {
        match carrier {
            Carrier::Relay => true,
            Carrier::Direct(connection) => self.direct.as_ref().is_some_and(|direct| &direct.connection_id == connection && direct.peer),
        }
    }

    fn lane_of(&self, carrier: &Carrier) -> ControlLane {
        match carrier {
            Carrier::Relay => ControlLane::Relay,
            Carrier::Direct(_) => self.direct.as_ref().map_or(ControlLane::Relay, |direct| direct.lane.clone()),
        }
    }

    fn retire_lane(&mut self, lane: &ControlLane) {
        // Never registered when the peer failed before its lane was.
        let _ = self.channel.retire_control_lane(lane);
    }

    fn buffered_of(&mut self, carrier: &Carrier) -> usize {
        match carrier {
            Carrier::Relay => self.relay_in_flight,
            Carrier::Direct(connection) => {
                if self.direct.as_ref().is_some_and(|direct| &direct.connection_id == connection && direct.peer) {
                    self.host.peer_buffered(connection)
                } else {
                    0
                }
            }
        }
    }

    fn monitor_of(&mut self, key: &str) -> Option<&mut PathMonitor> {
        if key == RELAY_ID {
            return Some(&mut self.relay_monitor);
        }
        self.direct.as_mut().filter(|direct| direct.id() == key).map(|direct| &mut direct.monitor)
    }

    fn current_monitor(&mut self) -> &mut PathMonitor {
        if self.current_direct
            && let Some(direct) = self.direct.as_mut()
        {
            return &mut direct.monitor;
        }
        &mut self.relay_monitor
    }

    fn note_outstanding(&mut self, at: u64) {
        let outstanding = self.sender.stats().outstanding_bytes;
        self.current_monitor().outstanding(outstanding, at);
    }

    fn wake(&mut self) {
        if self.woken || self.closed {
            return;
        }
        self.woken = true;
        self.jobs.push_back(Job::Wake);
    }

    fn write_relay(&mut self, channel: PeerChannel, message: Vec<u8>, meter: Option<u64>) {
        let bytes = message.len();
        self.relay_in_flight += bytes;
        self.bytes_sent += bytes as u64;
        // A failed write means the relay leg is gone; the registry ends every session on it.
        match self.host.relay_send(channel, &message) {
            Settle::Now(ok) => self.jobs.push_back(Job::RelayDone { bytes, ok, meter }),
            Settle::Later => self.relay_pending[channel as usize].push_back((bytes, meter)),
        }
    }

    /// False: the direct peer refused it (nothing queued).
    fn write(&mut self, carrier: &Carrier, channel: PeerChannel, message: Vec<u8>, meter: Option<u64>) -> bool {
        match carrier {
            Carrier::Relay => {
                self.write_relay(channel, message, meter);
                true
            }
            Carrier::Direct(connection) => {
                let Some(direct) = self.direct.as_ref().filter(|direct| &direct.connection_id == connection && direct.peer) else { return false };
                let (relayed, generation) = (direct.relayed, direct.generation);
                if !self.host.peer_send(connection, channel, &message) {
                    return false;
                }
                self.bytes_sent += message.len() as u64;
                self.direct_bytes_sent += message.len() as u64;
                if channel == PeerChannel::App && !self.direct_carried {
                    self.direct_carried = true;
                    let line = format!("{} carrying path={} generation={generation}", self.label, if relayed { "turn" } else { "direct" });
                    self.host.log(&line);
                }
                true
            }
        }
    }

    /// Hands every due record to the current carrier, within its room. On a direct carrier app
    /// records take at most HIGH − CONTROL_RESERVE of the connection's aggregate load, so control
    /// boxes always find room; a record that does not fit whole waits for a drain.
    fn flush_carrier(&mut self) {
        if self.closed || self.offer_first {
            return;
        }
        let at = self.host.now();
        let carrier = self.current_carrier();
        let key = carrier.id();
        let limit = if carrier == Carrier::Relay { BUFFER_HIGH_BYTES } else { BUFFER_HIGH_BYTES - CONTROL_RESERVE_BYTES };
        let budget = limit as f64 - self.buffered_of(&carrier) as f64;
        for record in self.sender.due(at, budget) {
            let Ok(messages) = encode_record(&record.box_bytes) else { break };
            if carrier != Carrier::Relay {
                let bytes: usize = messages.iter().map(Vec::len).sum();
                if self.buffered_of(&carrier) + bytes > limit {
                    break;
                }
            }
            let mut sent = true;
            let meter = self.relay_writers.get(&record.sequence).copied();
            for message in messages {
                if !self.write(&carrier, PeerChannel::App, message, meter) {
                    sent = false;
                    break;
                }
            }
            if !sent {
                break;
            }
            self.sender.mark_sent(record.sequence, &key, at);
        }
    }

    fn send_control(&mut self, message: &Value, carrier: &Carrier) {
        if self.closed || (*carrier != Carrier::Relay && !self.carrier_present(carrier)) {
            return;
        }
        let lane = self.lane_of(carrier);
        let result = self.channel.seal_control(message, &lane);
        self.jobs.push_back(Job::ControlSealed { carrier: carrier.clone(), result });
    }

    fn carrier_present(&self, carrier: &Carrier) -> bool {
        match carrier {
            Carrier::Relay => true,
            Carrier::Direct(connection) => self.direct.as_ref().is_some_and(|direct| &direct.connection_id == connection),
        }
    }

    fn flush_ack(&mut self, at: u64) {
        if self.closed {
            return;
        }
        let Some(due) = self.receiver.ack_due(at) else { return };
        self.receiver.ack_sent(due.through);
        let message = parse_text(&ack_json(due.through, &due.ranges));
        let carrier = self.current_carrier();
        self.send_control(&message, &carrier);
    }

    fn clear_pings(&mut self, key: &str) {
        self.pings.retain(|_, entry| entry.0 != key);
    }

    /// Every ping carries `sent`, so the receiver can find a lost final record.
    fn ping(&mut self, carrier: &Carrier, at: u64) {
        let key = carrier.id();
        let Some(idle) = self.monitor_of(&key).map(|monitor| monitor.idle_timeout_ms()) else { return };
        let horizon = at as f64 - idle;
        self.pings.retain(|_, entry| !(entry.0 == key && (entry.1 as f64) < horizon));
        self.ping_id = if self.ping_id >= 9_007_199_254_740_991 { 1 } else { self.ping_id + 1 };
        self.pings.insert(self.ping_id, (key.clone(), at));
        self.last_ping_at.insert(key.clone(), at);
        let buffered = self.buffered_of(carrier);
        let sent = self.sender.probe_through(&key, buffered);
        let message = parse_text(&ping_json(self.ping_id, Some(sent)));
        self.send_control(&message, carrier);
    }

    // ---- lifecycle ------------------------------------------------------------------------------

    /// Timers: delayed acks, loss recovery, probes, keep-alive, path health.
    pub fn tick(&mut self) {
        if self.closed {
            return;
        }
        let at = self.host.now();
        if self.sender.expired(at) {
            self.fail(EndReason::RecordExpiry);
            return;
        }
        if self.assembler.stalled(at) {
            self.fail(EndReason::AssemblyStalled);
            return;
        }
        self.check_direct_health(at);
        let in_flight = self.relay_in_flight;
        self.relay_monitor.buffered(in_flight, at);
        self.maybe_start_peer(at);
        if self.held.is_some() {
            self.drain_inbound();
        }
        let idle = self.current_monitor().idle_timeout_ms();
        self.receiver.sweep(at, idle);
        let repairs = {
            let monitor: &dyn RttEstimate = if self.current_direct
                && let Some(direct) = self.direct.as_ref()
            {
                &direct.monitor
            } else {
                &self.relay_monitor
            };
            self.receiver.repair_due(at, monitor)
        };
        if !repairs.is_empty() {
            let message = parse_text(&repair_json(&repairs));
            let carrier = self.current_carrier();
            self.send_control(&message, &carrier);
        }
        self.flush_ack(at);
        let pto = self.current_monitor().pto_ms();
        if self.sender.probe_due(at, pto) {
            let carrier = self.current_carrier();
            self.ping(&carrier, at);
        }
        let mut carriers = vec![Carrier::Relay];
        if let Some(direct) = self.direct.as_ref().filter(|direct| direct.open) {
            carriers.push(Carrier::Direct(direct.connection_id.clone()));
        }
        for carrier in carriers {
            let last = self.last_ping_at.get(&carrier.id()).copied();
            if last.is_none_or(|last| at - last >= PING_MS) {
                self.ping(&carrier, at);
            }
        }
        self.flush_carrier();
        self.pump_outbound();
    }

    /// Ends the session from outside (client removed, revoked, replaced).
    pub fn close(&mut self, reason: EndReason) -> Ended {
        self.close_inner(reason)
    }

    fn close_inner(&mut self, end_reason: EndReason) -> Ended {
        if let Some(ended) = &self.ended {
            return ended.clone();
        }
        self.closed = true;
        let state = self.direct.take();
        self.current_direct = false;
        if let Some(state) = &state {
            self.retire_lane(&state.lane);
            if state.peer {
                let reason = if end_reason == EndReason::Revoked { CloseReason::Revoked } else { CloseReason::SessionEnded };
                self.host.peer_close(&state.connection_id, reason);
            }
        }
        self.assembler.close();
        self.held = None;
        let acked = self.sender.stats().acked_through;
        let mut ambiguous: Vec<u64> = self.call_ids.iter().filter(|(sequence, _)| **sequence > acked).map(|(_, id)| *id).collect();
        for item in &self.queue {
            if let Some(id) = item.call_id {
                ambiguous.push(id);
            }
        }
        self.call_ids.clear();
        self.relay_writers.clear();
        let ended = Ended { reason: end_reason, ambiguous_call_ids: ambiguous };
        self.ended = Some(ended.clone());
        for item in std::mem::take(&mut self.queue) {
            self.host.send_settled(item.ticket, Err(SendError::Ended(end_reason)));
        }
        // Every media pump stops; nothing more is sent.
        if let Some(media) = self.media.as_mut() {
            media.close();
        }
        let line = format!(
            "{} ended reason={} ambiguous-calls={} tx={} rx={} direct-tx={} direct-rx={}",
            self.label,
            end_reason.wire_name(),
            ended.ambiguous_call_ids.len(),
            self.bytes_sent,
            self.bytes_received,
            self.direct_bytes_sent,
            self.direct_bytes_received
        );
        self.host.log(&line);
        ended
    }

    fn fail(&mut self, end_reason: EndReason) {
        if self.closed {
            return;
        }
        let ended = self.close_inner(end_reason);
        self.host.ended(&ended);
    }

    pub fn diagnostics(&self) -> Diagnostics {
        let stats = self.sender.stats();
        let receiver = self.receiver.stats();
        let path = match (&self.direct, self.current_direct) {
            (Some(direct), true) => {
                if direct.relayed {
                    "turn"
                } else {
                    "direct"
                }
            }
            _ => "relay",
        };
        Diagnostics {
            path,
            reason: self.reason,
            bytes_sent: self.bytes_sent,
            bytes_received: self.bytes_received,
            direct_bytes_sent: self.direct_bytes_sent,
            direct_bytes_received: self.direct_bytes_received,
            queue_depth: self.queue.len(),
            outstanding_bytes: stats.outstanding_bytes,
            retransmits: stats.retransmits,
            receiver: json!({
                "deliveredThrough": receiver.delivered_through,
                "bufferedRecords": receiver.buffered_records,
                "bufferedBytes": receiver.buffered_bytes,
                "headBytes": receiver.head_bytes,
                "futureBytes": receiver.future_bytes,
                "duplicates": receiver.duplicates,
                "discarded": receiver.discarded,
                "evicted": receiver.evicted,
            }),
            turn_allocations: self.turn_allocations,
            malformed: self.malformed,
            forged: self.forged,
            retained_offers: usize::from(self.last_offer.is_some()) + usize::from(self.previous_offer.is_some()),
        }
    }
}
