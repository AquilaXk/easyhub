//! Direct WebRTC peer lifecycle, promotion/demotion, signaling, and health checks for [`super::Coordinator`].

use serde_json::{Value, json};

use super::super::consts::{NEGOTIATION_TIMEOUT_MS, carrier_fits};
use super::super::path::{PathMonitor, RttEstimate};
use super::super::signal::{CloseReason, Role, Signal, SignalRef, parse_signal};
use super::Coordinator;
use super::state::{Carrier, Direct, EndedAttempt, Job, OfferRef, RELAY_ID, RelayTally, Steps, Tally, js_number, retry_window, selected_at_open, stall_name};
use super::types::{Host, LocalOffer, PathReason, PeerInit, Settle, StreamChannel, path_reason_of};
use crate::e2ee::ControlLane;
use crate::webrtc::config::{Candidate, CandidatePair, CandidatePath, CandidateType, RelayProtocol};
use crate::webrtc::signal::{Fingerprint, candidate_json, ice_servers_json, parse_ice_servers};

impl<C: StreamChannel, H: Host> Coordinator<C, H> {
    // ---- path changes ---------------------------------------------------------------------------

    /// The live attempt reached a step now.
    pub(super) fn reached(&mut self, step: impl FnOnce(&mut Steps) -> &mut Option<u64>) {
        let at = self.host.now();
        if let Some(direct) = self.direct.as_mut() {
            step(&mut direct.steps).get_or_insert(at.saturating_sub(direct.started_at));
        }
    }

    /// ICE selected a pair and DTLS completed on it.
    pub fn peer_connected(&mut self, connection_id: &str) {
        if self.live(connection_id) {
            self.reached(|steps| &mut steps.connected);
        }
    }

    pub(super) fn promote(&mut self, at: u64) {
        self.reached(|steps| &mut steps.promoted);
        let Some(direct) = self.direct.as_ref() else { return };
        let lane = direct.lane.clone();
        let _ = self.channel.activate_control_lane(&lane);
        let Some(direct) = self.direct.as_mut() else { return };
        self.current_direct = true;
        // RFC 9000 §9.4: a new path starts from fresh RTT and progress state.
        direct.monitor.reset(at);
        let (relayed, generation, key) = (direct.relayed, direct.generation, direct.id());
        self.clear_pings(&key);
        self.reason = Some(PathReason::ChannelOpen);
        let line = format!("{} path={} reason=channel-open generation={generation}", self.label, if relayed { "turn" } else { "direct" });
        self.host.log(&line);
        // What the relay still holds unacknowledged goes again on the direct path; its relay copies arrive as duplicates the
        // receiver drops. A TURN path runs through the same host as the relay: a copy there buys nothing.
        if !relayed {
            self.sender.carrier_failed(RELAY_ID, at, 0.0);
        }
        self.receiver.carrier_changed(at);
        self.flush_ack(at);
        self.wake();
    }

    fn demote(&mut self, connection_id: &str, at: u64, why: PathReason, detail: Option<&str>) {
        if !(self.current_direct && self.direct.as_ref().is_some_and(|direct| direct.connection_id == connection_id)) {
            return;
        }
        self.current_direct = false;
        let key = format!("direct:{connection_id}");
        // Held for one PTO of the surviving carrier, or until the resume ack.
        let hold = self.relay_monitor.pto_ms();
        self.sender.carrier_failed(&key, at, hold);
        self.relay_monitor.reset(at);
        self.clear_pings(RELAY_ID);
        self.reason = Some(why);
        let tail = detail.filter(|detail| !detail.is_empty()).map(|detail| format!(" detail={detail}")).unwrap_or_default();
        let line = format!("{} path=relay reason={}{tail}", self.label, why.wire_name());
        self.host.log(&line);
        self.receiver.carrier_changed(at);
        self.flush_ack(at);
        self.note_outstanding(at);
        self.wake();
    }

    fn signal_ref(&self, direct: &Direct) -> SignalRef {
        SignalRef { session_id: self.session_id.clone(), connection_id: direct.connection_id.clone(), generation: direct.generation }
    }

    fn signal_value(&self, direct: &Direct, tail: Value) -> Value {
        let at = self.signal_ref(direct);
        let mut out = json!({ "v": 1, "sessionId": at.session_id, "connectionId": at.connection_id, "generation": at.generation });
        if let (Some(out), Value::Object(tail)) = (out.as_object_mut(), tail) {
            out.extend(tail);
        }
        out
    }

    /// Drops the direct carrier: demotes it first when it carried traffic.
    pub(super) fn close_direct(&mut self, connection_id: &str, close_reason: CloseReason, signal: bool, why: Option<PathReason>, detail: Option<&str>) {
        if let Some(ended) = self.end_direct(connection_id, close_reason, signal, why, detail) {
            self.log_ended(ended);
        }
    }

    /// The attempt's `direct-closed` line, once its next attempt's deadline is final.
    fn log_ended(&mut self, ended: EndedAttempt) {
        let line = format!("{} failures={} next-attempt-ms={}", ended.summary, self.direct_failures, self.next_attempt_at.saturating_sub(ended.at));
        self.host.log(&line);
    }

    /// [`Self::close_direct`] without its line, which the caller writes with [`Self::log_ended`].
    fn end_direct(
        &mut self,
        connection_id: &str,
        close_reason: CloseReason,
        signal: bool,
        why: Option<PathReason>,
        detail: Option<&str>,
    ) -> Option<EndedAttempt> {
        if !self.live(connection_id) {
            return None;
        }
        let at = self.host.now();
        let why = why.unwrap_or_else(|| path_reason_of(close_reason));
        if self.current_direct {
            self.demote(connection_id, at, why, detail);
        } else {
            self.reason = Some(why);
        }
        let state = self.direct.take()?;
        // A path that opened has worked: the next attempt waits one window again.
        self.direct_failures = if state.open { 0 } else { self.direct_failures.saturating_add(1) };
        // A new attempt runs in parallel to the relay, at most one per negotiation window, and a
        // path that keeps failing is tried less and less often. Only a restart the client asks
        // for shortens this deadline, and never below one window.
        self.next_attempt_at = at.max(state.started_at + retry_window(self.direct_failures));
        let tail = detail.filter(|detail| !detail.is_empty()).map(|detail| format!(" detail={detail}")).unwrap_or_default();
        let summary = format!(
            "{} direct-closed reason={}{tail} generation={} opened={} local={} remote={} local-relay={} selected-at-open={} steps-ms={}",
            self.label,
            close_reason.wire_name(),
            state.generation,
            state.open,
            state.local,
            state.remote,
            state.local_relay,
            state.selected_at_open.as_deref().unwrap_or("none"),
            state.steps
        );
        if let Some(offer) = self.last_offer.as_mut().filter(|offer| offer.connection_id == state.connection_id) {
            offer.closed_at = Some(at);
        }
        self.clear_pings(&state.id());
        self.last_ping_at.remove(&state.id());
        self.retire_lane(&state.lane);
        if state.peer {
            self.host.peer_close(&state.connection_id, close_reason);
        }
        if signal {
            let message = self.signal_value(&state, json!({ "t": "close", "reason": close_reason.wire_name() }));
            self.send_control(&message, &Carrier::Relay);
        }
        if self.offer_first {
            self.release_records();
        }
        Some(EndedAttempt { summary, at })
    }

    // ---- peer events ----------------------------------------------------------------------------

    /// A local ICE candidate (`None`: gathering complete), signaled as is. `relay_protocol` is how a relay candidate's
    /// TURN server is reached; it is counted for the close line and never signaled.
    pub fn peer_candidate_event(&mut self, connection_id: &str, candidate: Option<Candidate>, relay_protocol: Option<RelayProtocol>) {
        if !self.live(connection_id) {
            return;
        }
        if let Some(direct) = self.direct.as_mut() {
            direct.local.add(&candidate);
            direct.local_relay.add(relay_protocol);
        }
        if let Some(direct) = self.direct.as_ref() {
            let message = self.signal_value(direct, json!({ "t": "candidate", "candidate": candidate_json(&candidate) }));
            self.send_control(&message, &Carrier::Relay);
        }
    }

    /// Both channels are open and the certificate matched the answer's fingerprints.
    /// `max_message_size` is the negotiated SCTP maximum (infinite when unlimited); `pair` the selected candidate pair
    /// (`None`: the stats named none, and the path counts as not relayed).
    pub fn peer_open(&mut self, connection_id: &str, max_message_size: Option<f64>, pair: Option<CandidatePair>) {
        if !self.live(connection_id) || self.direct.as_ref().is_some_and(|direct| direct.open) {
            return;
        }
        let relayed = pair.is_some_and(|pair| pair.path() == CandidatePath::Relay);
        if !carrier_fits(max_message_size) {
            self.direct_unfit = true;
            let detail = js_number(max_message_size);
            self.close_direct(connection_id, CloseReason::ChannelFailed, true, Some(PathReason::MessageSize), Some(&detail));
            return;
        }
        let at = self.host.now();
        self.reached(|steps| &mut steps.open);
        if let Some(direct) = self.direct.as_mut() {
            direct.open = true;
            direct.relayed = relayed;
            // The peer's end as this side's stack classed it: a `prflx` one was learned from the peer's own check.
            let remote = pair.as_ref().map_or("unknown", |pair| match pair.remote_type {
                CandidateType::Host => "host",
                CandidateType::Srflx => "srflx",
                CandidateType::Prflx => "prflx",
                CandidateType::Relay => "relay",
            });
            direct.selected_at_open = Some(format!("{} remote-at-open={remote}", selected_at_open(pair.as_ref())));
        }
        if relayed {
            self.turn_allocations += 1;
            let generation = self.direct.as_ref().map_or(0, |direct| direct.generation);
            let line = format!("{} turn-allocations={} path=turn generation={generation}", self.label, self.turn_allocations);
            self.host.log(&line);
        }
        // Path validation (RFC 9000 §8.2): one ping/pong round trip on it since it became healthy;
        // promotion follows the matched pong.
        let key = format!("direct:{connection_id}");
        if let Some(direct) = self.direct.as_mut() {
            direct.monitor.reset(at);
        }
        self.clear_pings(&key);
        self.ping(&Carrier::Direct(connection_id.to_owned()), at);
    }

    pub fn peer_message(&mut self, connection_id: &str, message: &[u8]) {
        if self.live(connection_id) {
            self.receive(&format!("direct:{connection_id}"), message);
        }
    }

    pub fn peer_drain(&mut self, connection_id: &str) {
        if self.live(connection_id) {
            self.wake();
        }
    }

    /// ICE upgraded an already-open TURN-relayed peer connection to a direct (non-relayed) candidate pair.
    /// Transitions the live path from TURN to direct immediately without dropping the session.
    pub fn peer_pair_upgraded(&mut self, connection_id: &str, pair: CandidatePair) {
        if !self.live(connection_id) || pair.path() == CandidatePath::Relay {
            return;
        }
        let at = self.host.now();
        let generation = {
            let Some(direct) = self.direct.as_mut() else { return };
            if !direct.open || !direct.relayed {
                return;
            }
            direct.relayed = false;
            direct.monitor.reset(at);
            direct.generation
        };
        let selected = selected_at_open(Some(&pair));
        let line = format!("{} path=direct reason=direct-upgrade generation={generation} pair={selected}", self.label);
        self.host.log(&line);
        if self.current_direct {
            self.sender.carrier_failed(RELAY_ID, at, 0.0);
            self.receiver.carrier_changed(at);
            self.flush_ack(at);
            self.wake();
        }
    }

    /// The peer is gone: the channel closed or failed, ICE failed, DTLS or the fingerprint check
    /// failed, or the host is unavailable. Never fired after the coordinator closed it.
    pub fn peer_closed(&mut self, connection_id: &str, reason: CloseReason) {
        self.peer_failed(connection_id, reason, None);
    }

    /// [`Self::peer_closed`] with what the peer said of its failure, for the close line.
    pub fn peer_failed(&mut self, connection_id: &str, reason: CloseReason, detail: Option<&str>) {
        if self.live(connection_id) {
            self.close_direct(connection_id, reason, true, None, detail);
        }
    }

    // ---- starting a peer ------------------------------------------------------------------------

    fn start_peer(&mut self, at: u64) {
        if !self.host.peer_host_attached() {
            return;
        }
        self.generation += 1;
        let connection_id = self.host.mint_connection_id();
        let Ok(lane) = ControlLane::direct(self.generation, &connection_id) else {
            self.direct = None;
            return;
        };
        self.direct = Some(Direct {
            connection_id: connection_id.clone(),
            lane,
            generation: self.generation,
            peer: false,
            monitor: PathMonitor::new(at),
            started_at: at,
            open: false,
            relayed: false,
            ice_servers: Vec::new(),
            local: Tally::default(),
            remote: Tally::default(),
            local_relay: RelayTally::default(),
            selected_at_open: None,
            steps: Steps::default(),
        });
        self.attempt_started_at = at;
        match self.host.resolve_ice(&connection_id) {
            Settle::Now(result) => self.jobs.push_back(Job::IceResolved { connection_id, result }),
            // The set left the hand since the open (expired, or the machine slept): records do not wait on the network.
            Settle::Later if self.offer_first => self.release_records(),
            Settle::Later => {}
        }
    }

    pub(super) fn on_ice(&mut self, connection_id: &str, result: Result<Value, ()>) {
        let ice_servers = result.ok().and_then(|value| parse_ice_servers(&value).ok()).unwrap_or_default();
        if !self.live(connection_id) {
            return;
        }
        let init = PeerInit { session_id: self.session_id.clone(), connection_id: connection_id.to_owned(), ice_servers };
        if self.host.peer_create(&init).is_err() {
            // No peer host right now: the session stays on the relay and tries again once per
            // negotiation window, so an app that attaches later serves the next offer.
            self.close_direct(connection_id, CloseReason::PeerHostUnavailable, false, None, None);
            return;
        }
        if let Some(direct) = self.direct.as_mut() {
            direct.peer = true;
            direct.ice_servers = init.ice_servers;
        }
        if let Settle::Now(result) = self.host.peer_offer(connection_id) {
            self.jobs.push_back(Job::OfferReady { connection_id: connection_id.to_owned(), result });
        }
    }

    pub(super) fn on_offer(&mut self, connection_id: &str, result: Result<LocalOffer, ()>) {
        let Ok(local) = result else {
            self.close_direct(connection_id, CloseReason::ChannelFailed, false, None, None);
            return;
        };
        if !self.live(connection_id) {
            return;
        }
        let Some(direct) = self.direct.as_ref() else { return };
        let ice_servers = direct.ice_servers.clone();
        // What the client will parse, held to one control box before sealing.
        let candidate = self.signal_value(
            direct,
            json!({
                "t": "offer",
                "sdp": local.sdp,
                "fingerprints": local.fingerprints.iter().map(Fingerprint::to_json).collect::<Vec<_>>(),
                "iceServers": ice_servers_json(&ice_servers),
            }),
        );
        let offer: Signal = match parse_signal(&candidate, Role::Desktop) {
            Ok(offer) => offer,
            Err(_) => {
                self.close_direct(connection_id, CloseReason::ProtocolError, false, Some(PathReason::MessageSize), None);
                return;
            }
        };
        // The new connection's lane, pending until promotion (epoch = this offer's generation);
        // nothing at or below it can come back.
        let lane = direct.lane.clone();
        let generation = direct.generation;
        if self.channel.register_control_lane(&lane).is_err() {
            self.close_direct(connection_id, CloseReason::ChannelFailed, false, None, None);
            return;
        }
        // Only one direct carrier at a time: the previous offer is closed here.
        self.previous_offer = self.last_offer.take();
        self.last_offer = Some(OfferRef { connection_id: connection_id.to_owned(), generation, closed_at: None });
        self.send_control(&offer.to_json(), &Carrier::Relay);
        self.reached(|steps| &mut steps.offer);
        if self.offer_first {
            self.jobs.push_back(Job::OfferOut);
        }
    }

    pub(super) fn maybe_start_peer(&mut self, at: u64) {
        if self.direct.is_none() && self.host.peer_host_attached() && !self.direct_unfit && !self.suspended && at >= self.next_attempt_at {
            self.start_peer(at);
        }
        if self.offer_first && self.direct.is_none() {
            self.release_records();
        }
    }

    // ---- signals --------------------------------------------------------------------------------

    fn names_offer(offer: &Option<OfferRef>, connection_id: &str, generation: u64) -> bool {
        offer.as_ref().is_some_and(|offer| offer.connection_id == connection_id && offer.generation == generation)
    }

    /// Which retained offer a client close names: the newest offer (live or closed), or the one
    /// before it while its close is younger than one negotiation window. Returns 1 for the newest,
    /// 2 for the previous, 0 for none.
    fn retained_offer(&mut self, connection_id: &str, generation: u64, at: u64) -> u8 {
        if self.previous_offer.as_ref().is_some_and(|previous| previous.closed_at.is_some_and(|closed| at.saturating_sub(closed) >= NEGOTIATION_TIMEOUT_MS)) {
            self.previous_offer = None;
        }
        if Self::names_offer(&self.last_offer, connection_id, generation) {
            1
        } else if Self::names_offer(&self.previous_offer, connection_id, generation) {
            2
        } else {
            0
        }
    }

    pub(super) fn handle_signal(&mut self, signal: Signal) {
        if signal.at().session_id != self.session_id {
            return;
        }
        let at_ref = signal.at().clone();
        let matches = self.direct.as_ref().is_some_and(|direct| direct.connection_id == at_ref.connection_id && direct.generation == at_ref.generation);
        match signal {
            Signal::Answer { sdp, fingerprints, .. } => {
                if matches {
                    self.reached(|steps| &mut steps.answer);
                }
                if matches && self.direct.as_ref().is_some_and(|direct| direct.peer) {
                    match self.host.peer_answer(&at_ref.connection_id, &sdp, &fingerprints) {
                        Settle::Now(Err(())) => self.jobs.push_back(Job::AnswerFailed { connection_id: at_ref.connection_id.clone() }),
                        Settle::Now(Ok(())) | Settle::Later => {}
                    }
                }
            }
            Signal::Candidate { candidate, .. } => {
                if matches && let Some(direct) = self.direct.as_mut() {
                    direct.remote.add(&candidate);
                }
                if matches && candidate.is_some() {
                    self.reached(|steps| &mut steps.candidate);
                }
                if matches && self.direct.as_ref().is_some_and(|direct| direct.peer) {
                    let _ = self.host.peer_candidate(&at_ref.connection_id, &candidate);
                }
            }
            Signal::Close { reason, .. } => {
                let at = self.host.now();
                let named = self.retained_offer(&at_ref.connection_id, at_ref.generation, at);
                if reason == CloseReason::Suspended && named != 0 {
                    self.host.suspended();
                }
                if reason == CloseReason::Restart {
                    if named != 1 {
                        return;
                    }
                    self.suspended = false;
                    let ended = if matches {
                        self.end_direct(&at_ref.connection_id, CloseReason::Superseded, false, Some(PathReason::ChannelFailed), Some("restart"))
                    } else {
                        None
                    };
                    // The client's network may have changed: failures before it say nothing of
                    // the path now.
                    self.direct_failures = 0;
                    self.next_attempt_at = self.next_attempt_at.min(self.attempt_started_at + NEGOTIATION_TIMEOUT_MS);
                    if let Some(ended) = ended {
                        self.log_ended(ended);
                    }
                    self.maybe_start_peer(at);
                    return;
                }
                if !matches {
                    return;
                }
                if reason == CloseReason::Suspended {
                    self.suspended = true;
                }
                self.close_direct(&at_ref.connection_id, reason, false, None, None);
            }
            Signal::Offer { .. } => {}
        }
    }

    pub(super) fn check_direct_health(&mut self, at: u64) {
        let Some((connection, started_at, open)) = self.direct.as_ref().map(|direct| (direct.connection_id.clone(), direct.started_at, direct.open)) else {
            return;
        };
        if !open {
            if at - started_at >= NEGOTIATION_TIMEOUT_MS {
                self.close_direct(&connection, CloseReason::NegotiationTimeout, true, None, None);
            }
        } else if self.current_direct {
            let carrier = Carrier::Direct(connection.clone());
            let buffered = self.buffered_of(&carrier);
            let outstanding = self.sender.stats().outstanding_bytes;
            let stall = self.direct.as_mut().and_then(|direct| {
                direct.monitor.buffered(buffered, at);
                direct.monitor.stalled(at, outstanding)
            });
            if let Some(stall) = stall {
                self.close_direct(&connection, CloseReason::Stall, true, None, Some(stall_name(stall)));
            }
        } else if self.direct.as_mut().is_some_and(|direct| direct.monitor.stalled(at, 0).is_some()) {
            self.close_direct(&connection, CloseReason::Stall, true, None, Some("silent"));
        }
    }
}
