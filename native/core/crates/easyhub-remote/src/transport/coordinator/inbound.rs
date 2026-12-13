//! Inbound control-box and application-record processing for [`super::Coordinator`].

use serde_json::Value;

use super::super::consts::MAX_RECORDS_IN_FLIGHT;
use super::super::control::{Control, pong_json, read_control};
use super::super::frame::{Message, decode_message};
use super::super::receiver::AcceptResult;
use super::super::signal::{CloseReason, Role, parse_signal};
use super::super::split::Assembly;
use super::Coordinator;
use super::state::{Carrier, Direct, DrainInput, Held, Job, RELAY_ID, ReadControl, fragment_bytes, is_control_tag, is_fragment, parse_text};
use super::types::{EndReason, Host, Settle, StreamChannel};
use crate::e2ee::{ControlLane, ControlOpen};

impl<C: StreamChannel, H: Host> Coordinator<C, H> {
    // ---- control inbound ------------------------------------------------------------------------

    fn match_pong(&mut self, key: &str, id: u64, at: u64) {
        // Only a pong for a locally timed ping still outstanding on THIS carrier, consumed once.
        let Some(entry) = self.pings.get(&id).cloned() else { return };
        if entry.0 != key {
            return;
        }
        self.pings.remove(&id);
        if key == self.current_carrier().id() {
            let latest = at as f64 - entry.1 as f64;
            if let Some(monitor) = self.monitor_of(key) {
                monitor.rtt_sample(latest);
            }
        }
        let promotable = self.direct.as_ref().is_some_and(|direct| direct.id() == key && direct.open) && !self.current_direct;
        if promotable {
            self.promote(at);
        }
    }

    pub(super) fn handle_opened(&mut self, key: &str, opened: ControlOpen) {
        if self.closed {
            return;
        }
        let ControlOpen::Fresh { sequence, value } = opened else { return };
        let Ok(value) = serde_json::from_slice::<Value>(&value) else {
            self.forged += 1;
            return;
        };
        let control = match read_control(&value, sequence, false).map_err(|_| ()).and_then(|control| match control {
            Some(Control::Signal(raw)) => parse_signal(&raw, Role::Client).map(|signal| Some(ReadControl::Signal(signal))).map_err(|_| ()),
            Some(Control::Ack(ack)) => Ok(Some(ReadControl::Ack(ack))),
            Some(Control::Repair(repair)) => Ok(Some(ReadControl::Repair(repair))),
            Some(Control::Ping(ping)) => Ok(Some(ReadControl::Ping(ping))),
            None => Ok(None),
        }) {
            Ok(control) => control,
            Err(()) => {
                if is_control_tag(&value) {
                    self.fail(EndReason::ProtocolError);
                } else if let Some(connection) = self.direct.as_ref().map(|direct| direct.connection_id.clone()) {
                    self.close_direct(&connection, CloseReason::ProtocolError, true, None, None);
                }
                return;
            }
        };
        let Some(control) = control else { return };
        let at = self.host.now();
        if let Some(monitor) = self.monitor_of(key) {
            monitor.inbound(at);
        }
        self.host.authenticated();
        match control {
            ReadControl::Ack(ack) => self.handle_ack(&ack, at),
            ReadControl::Repair(repair) => {
                if self.sender.repair(&repair) > 0 {
                    self.wake();
                }
            }
            ReadControl::Ping(ping) => self.handle_ping(key, ping.message().clone(), at),
            ReadControl::Signal(signal) => {
                if key == RELAY_ID {
                    self.handle_signal(signal);
                }
            }
        }
    }

    fn handle_ack(&mut self, ack: &super::super::control::Authenticated<super::super::control::Ack>, at: u64) {
        let Ok(released) = self.sender.acknowledge(ack, at) else {
            self.fail(EndReason::ProtocolError);
            return;
        };
        if released > 0 {
            self.current_monitor().ack_advanced(at);
            let through = self.sender.stats().acked_through;
            self.call_ids.retain(|sequence, _| *sequence > through);
            self.relay_writers.retain(|sequence, _| *sequence > through);
        }
        self.note_outstanding(at);
        self.wake();
    }

    fn handle_ping(&mut self, key: &str, message: super::super::control::Ping, at: u64) {
        if message.pong {
            self.match_pong(key, message.id, at);
            return;
        }
        let carrier = if key == RELAY_ID {
            Some(Carrier::Relay)
        } else {
            self.direct.as_ref().filter(|direct| direct.id() == key).map(|direct| Carrier::Direct(direct.connection_id.clone()))
        };
        if let Some(carrier) = carrier {
            let pong = parse_text(&pong_json(message.id));
            self.send_control(&pong, &carrier);
        }
        if let Some(sent) = message.sent {
            self.receiver.probe(sent, at);
        }
    }

    fn open_control(&mut self, key: &str, box_bytes: &[u8]) {
        // An honest client has far fewer control boxes in flight than records; a flood beyond the
        // reorder span is dropped (acks are cumulative, pings repeat, repairs are re-requested).
        let lane =
            if key == RELAY_ID { Some(ControlLane::Relay) } else { self.direct.as_ref().filter(|direct| direct.id() == key).map(|direct| direct.lane.clone()) };
        let Some(lane) = lane.filter(|_| self.pending_opens < MAX_RECORDS_IN_FLIGHT) else {
            self.forged += 1;
            return;
        };
        self.pending_opens += 1;
        let result = self.channel.open_control(box_bytes, &lane);
        self.jobs.push_back(Job::ControlOpened { key: key.to_owned(), result });
    }

    // ---- application inbound --------------------------------------------------------------------

    /// Offers one opened payload to the assembler and, when whole, to the application. The
    /// result reaches `drain_run` as `Job::Assembled` (Node awaits this).
    fn assemble(&mut self, plaintext: Vec<u8>, record_bytes: usize) {
        let now = self.host.now();
        let result = match self.assembler.accept(&plaintext, now) {
            Ok(result) => result,
            Err(_) => {
                self.fail(EndReason::ProtocolError);
                self.jobs.push_back(Job::Assembled(false));
                return;
            }
        };
        let payload = match result {
            Assembly::Wait => {
                self.held = Some(Held { plaintext, bytes: record_bytes });
                self.jobs.push_back(Job::Assembled(false));
                return;
            }
            Assembly::Partial => None,
            Assembly::Complete(payload) => Some(payload),
        };
        self.held = None;
        let parsed: Value = serde_json::from_slice(&plaintext).unwrap_or(Value::Null);
        let fragment = is_fragment(&parsed);
        if fragment {
            self.assembling_bytes += fragment_bytes(&parsed);
        }
        let Some(payload) = payload else {
            self.jobs.push_back(Job::Assembled(true));
            return;
        };
        let bytes = if fragment { self.assembling_bytes } else { record_bytes };
        self.assembling_bytes = 0;
        let whole: Value = serde_json::from_slice(&payload).unwrap_or(Value::Null);
        let consumed = self.media.as_mut().is_some_and(|media| media.receive(&whole));
        if consumed {
            self.jobs.push_back(Job::Assembled(!self.closed));
            return;
        }
        // The application answers its own failures; the stream goes on.
        if let Settle::Now(()) = self.host.deliver(&payload, bytes) {
            self.jobs.push_back(Job::Delivered);
        }
    }

    pub(super) fn drain_inbound(&mut self) {
        if self.draining {
            self.drain_again = true;
            return;
        }
        self.draining = true;
        self.drain_run(DrainInput::Start);
    }

    pub(super) fn drain_run(&mut self, first: DrainInput) {
        let mut input = first;
        loop {
            match input {
                DrainInput::Start => {
                    self.drain_again = false;
                    input = DrainInput::WhileHead;
                }
                DrainInput::WhileHead => {
                    if self.closed {
                        input = DrainInput::WhileExit;
                        continue;
                    }
                    if let Some(held) = self.held.take() {
                        let Held { plaintext, bytes } = held;
                        self.assemble(plaintext, bytes);
                        return;
                    }
                    let Some((sequence, box_bytes)) = self.receiver.next().map(|(sequence, bytes)| (sequence, bytes.to_vec())) else {
                        input = DrainInput::WhileExit;
                        continue;
                    };
                    let bytes = box_bytes.len();
                    let result = self.channel.decrypt_json(&box_bytes);
                    self.jobs.push_back(Job::Decrypted { sequence, bytes, result });
                    return;
                }
                DrainInput::Decrypted { sequence, bytes, result } => {
                    let plaintext = match result {
                        Err(()) => {
                            if self.closed {
                                self.draining = false;
                                return;
                            }
                            self.receiver.discard(sequence);
                            input = DrainInput::WhileHead;
                            continue;
                        }
                        Ok(plaintext) => plaintext,
                    };
                    if self.closed {
                        self.draining = false;
                        return;
                    }
                    let at = self.host.now();
                    if self.receiver.commit(sequence, at).is_err() {
                        self.draining = false;
                        return;
                    }
                    let key = self.arrived_on.get(&sequence).cloned();
                    self.arrived_on.retain(|seen, _| *seen > sequence);
                    if let Some(key) = key
                        && let Some(monitor) = self.monitor_of(&key)
                    {
                        monitor.inbound(at);
                    }
                    self.host.authenticated();
                    self.assemble(plaintext, bytes);
                    return;
                }
                DrainInput::Assembled(keep_going) => {
                    input = if keep_going { DrainInput::WhileHead } else { DrainInput::WhileExit };
                }
                DrainInput::WhileExit => {
                    if self.drain_again && !self.closed && self.held.is_none() {
                        input = DrainInput::Start;
                        continue;
                    }
                    self.draining = false;
                    let at = self.host.now();
                    self.flush_ack(at);
                    return;
                }
            }
        }
    }

    /// One carrier message as received: `relay`, or `direct:<connectionId>`.
    pub fn receive(&mut self, key: &str, raw: &[u8]) {
        if self.closed || (key != RELAY_ID && self.direct.as_ref().map(Direct::id).as_deref() != Some(key)) {
            return;
        }
        self.bytes_received += raw.len() as u64;
        if key != RELAY_ID {
            self.direct_bytes_received += raw.len() as u64;
        }
        let message = match decode_message(raw) {
            Ok(message) => message,
            Err(_) => {
                // Nothing a conforming client produces; a carrier (the relay) may.
                self.malformed += 1;
                return;
            }
        };
        let record = match message {
            Message::Control { box_bytes } => {
                self.open_control(key, &box_bytes);
                return;
            }
            Message::Record(record) => record,
        };
        let at = self.host.now();
        let result = self.receiver.accept(&record, at);
        if result == AcceptResult::Buffered {
            self.arrived_on.insert(record.sequence(), key.to_owned());
        }
        if result == AcceptResult::Duplicate {
            self.flush_ack(at);
        }
        self.drain_inbound();
    }
}
