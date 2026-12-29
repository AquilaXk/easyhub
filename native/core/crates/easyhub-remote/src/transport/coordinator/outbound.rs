//! Outbound admission, write-gating, encryption pumping, and cancellation for [`super::Coordinator`].

use super::super::consts::MAX_APPLICATION_MESSAGE_BYTES;
use super::super::sender::Admission;
use super::super::split::split_payload;
use super::Coordinator;
use super::state::{Job, Outgoing, call_id_of, record_wire_bytes};
use super::types::{EndReason, Host, SealFault, SendError, SendOptions, Sent, StreamChannel};

/// Whether an application payload is an interactive control frame (approvals, Stop/interrupt,
/// typing/input) that should preempt queued unstarted bulk/media transfers.
pub(crate) fn is_priority_control_payload(payload: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(payload) else {
        return false;
    };
    let Some(method) = value.get("method").and_then(serde_json::Value::as_str) else {
        return false;
    };
    matches!(
        method,
        "thread/approval/answer"
            | "serverRequest/respond"
            | "turn/interrupt"
            | "turn/stop"
            | "session/interrupt"
            | "thread/input"
            | "input/typing"
            | "terminal/input"
            | "approval/respond"
    )
}

impl<C: StreamChannel, H: Host> Coordinator<C, H> {
    // ---- application outbound -------------------------------------------------------------------

    pub(super) fn pump_outbound(&mut self) {
        if self.pumping {
            return;
        }
        self.pumping = true;
        self.pump_loop();
    }

    /// The loop up to its next await (the seal), or to its end.
    fn pump_loop(&mut self) {
        loop {
            if self.closed || self.queue.is_empty() {
                self.pumping = false;
                return;
            }
            let (stream, buffered_needed) = {
                let item = &self.queue[0];
                (item.stream.clone(), item.stream.is_some())
            };
            let buffered = if buffered_needed {
                let carrier = self.current_carrier();
                self.buffered_of(&carrier)
            } else {
                0
            };
            let admission = Admission { stream: stream.as_deref(), buffered_amount: buffered };
            if !self.sender.can_admit(&admission) {
                // Dropping happens here, BEFORE sealing, never after.
                let droppable = {
                    let item = &self.queue[0];
                    item.index == 0 && item.sealed.is_empty() && (item.droppable || item.stream.is_some())
                };
                if droppable {
                    if let Some(item) = self.queue.pop_front() {
                        self.host.send_settled(item.ticket, Ok(None));
                    }
                    continue;
                }
                self.pumping = false;
                return;
            }
            if self.queue[0].gate.is_some() {
                if self.write_gated(&admission) {
                    continue;
                }
                self.pumping = false;
                return;
            }
            let piece = {
                let item = &self.queue[0];
                item.pieces[item.index].clone()
            };
            let result = self.channel.encrypt_binary(&piece);
            self.jobs.push_back(Job::Encrypted(result));
            return;
        }
    }

    fn write_gated(&mut self, admission: &Admission<'_>) -> bool {
        let first = self.queue[0].sealed.is_empty();
        let Self { queue, channel, sender, .. } = self;
        let item = &mut queue[0];
        let gate = item.gate.clone().expect("a gated message");
        let (mut fault, mut pushed) = (None, None);
        let allowed = (gate.0)(&mut || {
            if first {
                for piece in &item.pieces {
                    match channel.encrypt_binary(piece) {
                        Ok(box_bytes) => item.sealed.push(box_bytes),
                        Err(error) => {
                            fault = Some(error);
                            return;
                        }
                    }
                }
            }
            let box_bytes = std::mem::take(&mut item.sealed[item.index]);
            let length = box_bytes.len();
            pushed = Some(sender.push(box_bytes, admission).map(|sequence| (sequence, length)));
        });
        match (allowed, fault, pushed) {
            (false, _, _) if first => {
                if let Some(item) = self.queue.pop_front() {
                    self.host.send_settled(item.ticket, Ok(None));
                }
                true
            }
            (false, _, _) => {
                self.fail(EndReason::Revoked);
                false
            }
            (true, Some(SealFault::Oversize), _) if self.queue[0].sealed.is_empty() => {
                if let Some(item) = self.queue.pop_front() {
                    self.host.send_settled(item.ticket, Err(SendError::Range));
                }
                true
            }
            (true, None, Some(Ok((sequence, length)))) => {
                self.entered(sequence, length);
                true
            }
            _ => {
                self.fail(EndReason::SealFailed);
                false
            }
        }
    }

    /// Withdraws a send that is still queued (a media message whose authority ended before it was committed): nothing of it was
    /// sealed, so it leaves the queue and settles as dropped (`Ok(None)`), and its ticket is released. Capacity may have returned
    /// and the message been sealed just before this runs: then it is found settled, nothing happens, and a control message (`end`,
    /// `error`) goes out; the guarantee is only that no media bytes are committed after the end. A send already settled is
    /// not found and nothing happens. One that has a record in the stream (or sealed for it) cannot be finished or dropped without a
    /// hole in the sequence: the session ends instead.
    pub fn cancel_send(&mut self, ticket: u64) {
        let Some(at) = self.queue.iter().position(|item| item.ticket == ticket) else { return };
        let item = &self.queue[at];
        if item.index == 0 && item.sealed.is_empty() {
            if let Some(item) = self.queue.remove(at) {
                self.host.send_settled(item.ticket, Ok(None));
            }
        } else {
            self.fail(EndReason::Revoked);
        }
    }

    /// The phone's permission to view ended (an unpair): a live-view message at the head whose first record already entered cannot
    /// be finished, and the phone cannot reassemble half of it, so it is abandoned and the session ends (`revoked`). Its unsent
    /// records were sealed on this session's own channel, which ends with it. The gate is asked, so a call while the write is still
    /// allowed changes nothing.
    pub fn view_revoked(&mut self) {
        let Some(gate) = self.queue.front().filter(|item| !self.closed && !item.sealed.is_empty()).and_then(|item| item.gate.clone()) else {
            return;
        };
        if !(gate.0)(&mut || {}) {
            self.fail(EndReason::Revoked);
        }
    }

    /// The head message's next record is in the stream as `sequence`.
    fn entered(&mut self, sequence: u64, box_len: usize) {
        let Some(item) = self.queue.front_mut() else { return };
        if let Some(token) = item.meter {
            self.relay_writers.insert(sequence, token);
        }
        item.wire_bytes += record_wire_bytes(box_len);
        item.index += 1;
        if item.index == item.pieces.len()
            && let Some(item) = self.queue.pop_front()
        {
            if let Some(call_id) = item.call_id {
                self.call_ids.insert(sequence, call_id);
            }
            self.host.send_settled(item.ticket, Ok(Some(item.wire_bytes)));
        }
        let at = self.host.now();
        self.note_outstanding(at);
        self.flush_carrier();
    }

    pub(super) fn on_encrypted(&mut self, result: Result<Vec<u8>, SealFault>) {
        let box_bytes = match result {
            Ok(box_bytes) => box_bytes,
            Err(fault) => {
                if self.closed {
                    self.pumping = false;
                    return;
                }
                // A size refusal runs before the sequence is assigned: nothing was consumed.
                // Anything else broke the stream.
                if fault == SealFault::Oversize && self.queue.front().is_some_and(|item| item.index == 0) {
                    if let Some(item) = self.queue.pop_front() {
                        self.host.send_settled(item.ticket, Err(SendError::Range));
                    }
                    self.pump_loop();
                    return;
                }
                self.pumping = false;
                self.fail(EndReason::SealFailed);
                return;
            }
        };
        if self.closed {
            self.pumping = false;
            return;
        }
        let stream = self.queue.front().and_then(|item| item.stream.clone());
        let admission = Admission { stream: stream.as_deref(), buffered_amount: 0 };
        let sequence = match self.sender.push(box_bytes.clone(), &admission) {
            Ok(sequence) => sequence,
            Err(_) => {
                self.pumping = false;
                self.fail(EndReason::SealFailed);
                return;
            }
        };
        if self.queue.is_empty() {
            self.pumping = false;
            return;
        }
        self.entered(sequence, box_bytes.len());
        self.pump_loop();
    }

    /// Seals one application message (its JSON text, byte for byte) and hands it to the stream.
    pub fn send(&mut self, payload: &str, options: SendOptions) -> Sent {
        self.send_inner(payload, options)
    }

    fn send_inner(&mut self, payload: &str, options: SendOptions) -> Sent {
        if self.closed {
            return Sent::Settled(Err(SendError::Ended(self.ended.as_ref().map_or(EndReason::SessionEnded, |ended| ended.reason))));
        }
        let pieces = match split_payload(payload, self.fragment_id + 1) {
            Ok(pieces) => pieces,
            Err(error) => {
                let bytes = payload.len();
                return Sent::Settled(Err(if bytes > MAX_APPLICATION_MESSAGE_BYTES {
                    SendError::Oversize(bytes)
                } else {
                    SendError::Other(error.to_string())
                }));
            }
        };
        if pieces.len() > 1 {
            self.fragment_id += 1;
        }
        let droppable = options.droppable;
        if droppable && !self.sender.can_admit(&Admission::default()) {
            return Sent::Settled(Ok(None));
        }
        self.next_ticket += 1;
        let ticket = self.next_ticket;
        let priority = options.stream.is_none() && !droppable && is_priority_control_payload(payload);
        let item = Outgoing {
            pieces,
            index: 0,
            stream: options.stream,
            droppable,
            call_id: call_id_of(payload),
            wire_bytes: 0,
            meter: options.meter,
            ticket,
            gate: options.gate,
            sealed: Vec::new(),
        };
        if priority {
            // Place high-priority control frames ahead of queued unstarted bulk/media items without
            // disturbing any in-progress head fragment or earlier non-bulk control frames.
            let insert_at = self
                .queue
                .iter()
                .enumerate()
                .skip(usize::from(self.pumping))
                .find(|(_, queued)| queued.stream.is_some() && queued.index == 0 && queued.sealed.is_empty())
                .map_or(self.queue.len(), |(idx, _)| idx);
            self.queue.insert(insert_at, item);
        } else {
            self.queue.push_back(item);
        }
        self.pump_outbound();
        Sent::Queued(ticket)
    }

    /// Whether a (non-bulk) record would be admitted now.
    pub fn can_admit(&self) -> bool {
        !self.closed && self.sender.can_admit(&Admission::default())
    }

    /// The media adapter's view: whether a media record of `stream` may be sealed now.
    pub fn media_can_admit(&mut self, stream: &str) -> bool {
        if self.closed || !self.queue.is_empty() {
            return false;
        }
        let carrier = self.current_carrier();
        let buffered = self.buffered_of(&carrier);
        self.sender.can_admit(&Admission { stream: Some(stream), buffered_amount: buffered })
    }

    /// The phone broke the media bound: the session ends as for any other protocol violation.
    pub fn media_protocol_error(&mut self) {
        self.fail(EndReason::ProtocolError);
    }

    pub fn next_sequence(&self) -> u64 {
        self.sender.next_sequence()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_approvals_stop_and_typing_as_priority_control_frames() {
        assert!(is_priority_control_payload(r#"{"id":1,"method":"thread/approval/answer","params":{}}"#));
        assert!(is_priority_control_payload(r#"{"id":2,"method":"turn/interrupt","params":{}}"#));
        assert!(is_priority_control_payload(r#"{"id":3,"method":"input/typing","params":{}}"#));
        assert!(!is_priority_control_payload(r#"{"id":4,"method":"blob/read","params":{}}"#));
        assert!(!is_priority_control_payload("not-json"));
    }
}
