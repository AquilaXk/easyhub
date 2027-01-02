//! Per-feed event pump from process output to scoped feed and terminal relay lane.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use easyhub_core_api::domain::common::EventSource;
use easyhub_core_api::domain::process::ProcessEvent;
use easyhub_rt::TaskClass;
use serde_json::Value;
use serde_json::json;

use super::Entry;
use super::ORDER_DEADLINE;
use super::ProcessFeeds;
use super::publisher::exited_params;
use crate::service::relay_buffer::RelayBuffer;
use crate::service::relay_buffer::RelayFrame;
use crate::service::terminal::terminal_json;
use crate::terminal::PumpPoint;

impl ProcessFeeds {
    pub(super) fn start_pump(self: Arc<Self>, entry: Arc<Entry>) {
        easyhub_rt::spawn("process-feed", TaskClass::Work, async move {
            self.pump(&entry).await;
        });
    }

    /// Waits while a hold keeps back what the pump has next: output ending at `end` (a relay flush's ends where the pump has taken), or
    /// (`None`) the exit or the end.
    async fn unheld(entry: &Entry, end: Option<u64>) {
        let passes = |holds: &Vec<u64>| holds.iter().all(|held| end.is_some_and(|end| end <= *held));
        let mut held = entry.hold.subscribe();
        if passes(&held.borrow_and_update()) {
            return;
        }
        #[cfg(test)]
        entry.stopped.send_modify(|stops| *stops += 1);
        let _ = held.wait_for(passes).await;
    }

    pub(super) async fn pump(&self, entry: &Arc<Entry>) {
        let handle = &entry.handle;
        // `taken` counts from the output offset of the first event, so it is the feed's own offset (the tab's `emitted`) even when the
        // ring has dropped the start.
        // From the oldest event the ring holds, found and subscribed in one step: an eviction in between cannot end the pump. A terminal's
        // feed reads its own process's output, a process's feed the process its handle names.
        let subscribed = match &entry.terminal {
            Some(of) => {
                let events = of.output.subscribe_oldest();
                let start = events.start();
                Ok((events, start))
            }
            None => self.manager.subscribe_oldest(handle),
        };
        let Ok((mut events, mut taken)) = subscribed else {
            return self.finish(entry);
        };
        entry.published.send_replace(taken);
        let terminal = entry.terminal.as_ref().map(|of| terminal_json(&of.id));
        let named = |mut params: Value| {
            if let Some(terminal) = &terminal {
                params["terminal"] = terminal.clone();
            }
            params
        };
        // The relay feed's framing (Node's relay lane), timed on the runtime's clock.
        let mut relay = RelayBuffer::default();
        // Each delta names where its bytes start in the process's output, as a relay frame does: a client sees the output a pump
        // the ring overtook lost as a gap in the offsets.
        let output_params = |bytes: &[u8], offset: u64| named(json!({ "processHandle": handle, "bytesB64": STANDARD.encode(bytes), "outputOffset": offset }));
        let mut relay_start = taken;
        let mut relay_end = taken;
        let stream = entry.publisher.feed.position().epoch;
        let relay_out = |frames: Vec<RelayFrame>, start: &mut u64| {
            if entry.relay {
                for frame in frames {
                    let mut params = named(json!({
                        "processHandle": handle, "bytesB64": STANDARD.encode(&frame.bytes),
                        "outputStream": stream, "outputOffset": *start,
                    }));
                    *start += frame.bytes.len() as u64;
                    // A frame Node cut inside a surrogate pair: the lone units at its edges (see `RelayFrame`).
                    if let Some(lead) = frame.lead {
                        params["leadUnit"] = json!(lead);
                    }
                    if let Some(tail) = frame.tail {
                        params["tailUnit"] = json!(tail);
                        // A split non-BMP character occupies four bytes at the cut; its low unit leads the next frame.
                        *start += 4;
                    }
                    self.lane.publish("process/outputDelta", params, json!({}));
                }
            }
        };
        loop {
            let next = match relay.due() {
                Some(due) => tokio::select! {
                    biased;
                    event = events.next() => Some(event),
                    () = tokio::time::sleep_until(due) => None,
                },
                None => Some(events.next().await),
            };
            // A pump the ring overtook (its clients held it past the process's end) goes on from the oldest event left: its offsets
            // follow the feed's, so what the clients see skips the output it lost instead of mislabelling what follows.
            if let Some(Some(ProcessEvent::Output { bytes, .. })) = &next {
                taken = events.taken() - bytes.len() as u64;
            }
            let end = match &next {
                Some(Some(ProcessEvent::Output { bytes, .. })) => Some(taken + bytes.len() as u64),
                _ => None,
            };
            // A relay flush sends only output the pump has taken already.
            Self::unheld(entry, if next.is_none() { Some(taken) } else { end }).await;
            // No hold keeps this output back any more: a change that waits for the pump to reach it (a shell's end before its exit
            // line) goes before it enters the relay buffer.
            let published = match (end, entry.taken.get()) {
                (Some(_), Some(tell)) => tell(PumpPoint::Reaching(taken)),
                _ => None,
            };
            if let Some(published) = published {
                #[cfg(test)]
                entry.ordered.send_modify(|waits| *waits += 1);
                // The change this output follows (a shell's end, before its exit line) reaches the clients first: the same order a
                // client got from Node. Bounded like a reply's wait for its events (a section worker that is stuck downstream).
                let _ = tokio::time::timeout(ORDER_DEADLINE, published).await;
            }
            let Some(event) = next else {
                relay_out(relay.flush(tokio::time::Instant::now()), &mut relay_start);
                continue;
            };
            match event {
                Some(ProcessEvent::Output { bytes, .. }) => {
                    let params = output_params(&bytes, taken);
                    if let Some(screen) = &entry.screen {
                        // Append directly into the shared replay buffer without copying or decoding
                        // the full buffer; snapshot text is built only when a subscriber snapshots.
                        let cursor = {
                            let mut guard = screen.lock().unwrap_or_else(|e| e.into_inner());
                            guard.buffer.append_utf8_lossy(&bytes);
                            guard.buffer.cursor()
                        };
                        entry.publisher.publish_screen("process/outputDelta", params, Arc::clone(screen), cursor, false);
                    } else {
                        entry.publisher.publish("process/outputDelta", params, json!({}));
                    }
                    // Node's relay lane takes output into its buffer only while a phone reads the terminal lane
                    // (remote-relay-push-lanes.ts:98-101): output from before the first reader never reaches it, and with no reader
                    // nothing is buffered. What already waits goes out when due, to whoever reads then.
                    if entry.relay && self.lane.feed.subscribers() > 0 {
                        let now = tokio::time::Instant::now();
                        if relay_end != taken {
                            // An interval without readers is not part of the buffered byte range.
                            relay_out(relay.flush(now), &mut relay_start);
                            relay_start = taken;
                        }
                        relay_end = taken + bytes.len() as u64;
                        relay_out(relay.push(&bytes, now), &mut relay_start);
                    }
                    taken += bytes.len() as u64;
                    entry.published.send_replace(taken);
                    // The changes this chunk's markers caused go now, and reach the clients before the relay buffer sends the chunk's
                    // text (Node broadcast them before its 16 ms flush); bounded as the wait above.
                    if let Some(published) = entry.taken.get().and_then(|tell| tell(PumpPoint::Taken(taken))) {
                        let _ = tokio::time::timeout(ORDER_DEADLINE, published).await;
                    }
                }
                Some(ProcessEvent::Exited { exit, .. }) => {
                    let params = named(exited_params(handle, &exit));
                    if let Some(screen) = &entry.screen {
                        let cursor = screen.lock().unwrap_or_else(|e| e.into_inner()).buffer.cursor();
                        entry.publisher.publish_screen("process/exited", params, Arc::clone(screen), cursor, true);
                    } else {
                        entry.publisher.publish("process/exited", params, json!({ "exited": true }));
                    }
                    // Node's relay lane sends what waits when its 16 ms are up, exit or not; the tab's exit on the lane follows it.
                    if let Some(due) = relay.due() {
                        tokio::time::sleep_until(due).await;
                        relay_out(relay.flush(tokio::time::Instant::now()), &mut relay_start);
                    }
                    if entry.relay {
                        let mut params = named(exited_params(handle, &exit));
                        params["outputStream"] = json!(stream);
                        self.lane.publish("process/exited", params, json!({}));
                    }
                    break;
                }
                None => break,
            }
        }
        self.finish(entry);
    }

    /// The pump of `entry` ended. It is queued for eviction only while it is still the handle's feed: a feed [`Self::close`] retired
    /// is queued already, and the handle's feed now may be a new tab's, which this pump must not retire (Node's exit handler captured
    /// its own terminal entry, terminal-manager.ts `spawnTerminal`).
    fn finish(&self, entry: &Arc<Entry>) {
        entry.finished.store(true, Ordering::Release);
        entry.published.send_replace(u64::MAX);
        // Nothing more is taken: whatever still waits for it goes.
        if let Some(tell) = entry.taken.get() {
            let _ = tell(PumpPoint::Taken(u64::MAX));
        }
        if let Some(hook) = self.on_exit.get() {
            hook(entry.handle.as_str());
        }
        let current = self.entries.lock().unwrap_or_else(|e| e.into_inner()).get(entry.handle.as_str()).is_some_and(|live| Arc::ptr_eq(live, entry));
        self.retire(if current { vec![Arc::clone(entry)] } else { Vec::new() });
    }
}
