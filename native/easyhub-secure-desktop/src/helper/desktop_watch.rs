//! Input-desktop attachment tracking, lock-state announcements, and GDI capture dispatch.

use std::time::Instant;

use super::control::Control;
use super::{REATTACH_INTERVAL, session_id};
use crate::ipc::ServerPipe;
use crate::protocol::{self, FrameHeader, Message};
use crate::winutil::{OwnedDesktop, now_ms};
use crate::{capture, desktop, inject, log};

/// The thread's attachment to the input desktop, with the lock state reported alongside it.
pub(super) struct DesktopWatch {
    _attached: OwnedDesktop,
    pub(super) name: String,
    locked: Option<bool>,
    pub(super) launch_session: u32,
    next_reattach: Instant,
    reattach_failures: u32,
}

impl DesktopWatch {
    pub(super) fn attach() -> windows::core::Result<Self> {
        let (attached, name) = desktop::attach_to_input_desktop()?;
        let launch_session = session_id();
        Ok(DesktopWatch {
            _attached: attached,
            name,
            locked: desktop::session_locked(launch_session),
            launch_session,
            next_reattach: Instant::now(),
            reattach_failures: 0,
        })
    }

    fn announce(&self, server: &mut ServerPipe) {
        server.queue(protocol::encode_control(&Message::DesktopChanged { desktop: self.name.clone(), session: session_id(), locked: self.locked }));
    }

    /// Follows the input desktop across UAC / lock transitions, releasing held input before
    /// re-attaching. While it cannot be attached, capture and injection stop and attaching is
    /// retried once per [`REATTACH_INTERVAL`].
    pub(super) fn follow_input(
        &mut self,
        injector: &mut inject::Injector,
        capturer: &mut capture::ScreenCapturer,
        control: &mut Control,
        server: &mut ServerPipe,
        now: Instant,
    ) {
        let input_name = desktop::input_desktop_name();
        let current = control.desktop_available && input_name.as_deref() == Some(self.name.as_str());
        if current || now < self.next_reattach {
            return;
        }
        // Cached GDI handles belong to the previously attached desktop; drop them before re-attaching.
        capturer.invalidate();
        injector.release_all();
        let _ = injector.take_desktop_lost();
        match desktop::attach_to_input_desktop() {
            Ok((owned, name)) => {
                self._attached = owned;
                let changed_name = name != self.name || !control.desktop_available;
                self.name = name;
                control.desktop_available = true;
                if self.reattach_failures > 0 {
                    log::event("helper", &format!("input desktop attached again after {} failed attempts", self.reattach_failures));
                    self.reattach_failures = 0;
                }
                if changed_name {
                    self.announce(server);
                    log::event("helper", &format!("desktop changed to {}", self.name));
                }
            }
            Err(error) => {
                if control.desktop_available {
                    control.desktop_available = false;
                    server.queue(protocol::encode_control(&Message::error("desktop_unavailable", error.to_string())));
                }
                if self.reattach_failures == 0 {
                    log::event("helper", &format!("input desktop unavailable: {error}; retrying"));
                }
                self.reattach_failures = self.reattach_failures.saturating_add(1);
                self.next_reattach = now + REATTACH_INTERVAL;
            }
        }
    }

    /// The WTS lock state tells the lock screen apart from UAC, which share the Winlogon desktop.
    pub(super) fn refresh_lock(&mut self, server: &mut ServerPipe) {
        let current = desktop::session_locked(self.launch_session);
        if current != self.locked {
            self.locked = current;
            self.announce(server);
        }
    }
}

pub(super) fn send_capture(server: &mut ServerPipe, capturer: &mut capture::ScreenCapturer, seq: &mut u64, desktop_name: &str) {
    match capturer.capture() {
        Ok(frame) => {
            *seq += 1;
            let header = FrameHeader {
                seq: *seq,
                width: frame.width,
                height: frame.height,
                stride: frame.stride,
                format: "bgra".to_string(),
                timestamp_ms: now_ms(),
                origin_x: frame.origin_x,
                origin_y: frame.origin_y,
                desktop: desktop_name.to_string(),
                dirty: Vec::new(),
            };
            server.queue(protocol::encode_video(&header, frame.pixels));
        }
        Err(error) => server.queue(protocol::encode_control(&Message::error("capture_failed", format!("{error} on {desktop_name}")))),
    }
}
