//! The session helper (`easyhub-secure-desktop helper <shutdown-token>`).
//!
//! Launched by the service as SYSTEM in the active console session, it owns the
//! app-facing named pipe, captures the current input desktop, and injects the
//! input the app requests.
//!
//! The loop is single-threaded because GDI capture and `SendInput` both act on
//! the thread's attached desktop. No pipe operation blocks it on its peer (see
//! [`ServerPipe`]), and accept and every sleep also wake on the service's stop
//! event.
//!
//! Frames stream only while the app has sent `control { active: true }`. New
//! input and `sas` also need a live control grant: a challenge this helper
//! issued on this connection, signed by an enrolled phone key
//! ([`crate::security::GrantBook`]). The pipe admits every process of the
//! installing user and SYSTEM input is not subject to UIPI, so without a grant
//! only an in-place release of a button or key this connection still holds is
//! applied. Held input is released on every transition, including a grant's
//! lapse. Neither the secret nor frame pixels are logged.

mod control;
mod desktop_watch;
mod handshake;
#[cfg(test)]
mod tests;

use std::time::{Duration, Instant};

use self::control::{Control, Effect, RefreshContext, apply_refresh, dispatch_refreshed, request_sas, tick};
use self::desktop_watch::{DesktopWatch, send_capture};
use self::handshake::{Handshake, HandshakeStep};
use crate::ipc::{Accept, SendError, ServerPipe};
use crate::protocol::{self, Decoded, Message};
use crate::security::{InstallState, is_shutdown_token};
use crate::shutdown::HelperEnd;
use crate::winutil::client_user_sid;
use crate::{capture, desktop, inject, ipc, log, paths};

/// Target capture cadence while active. The WebRTC transport drives real pacing;
/// this bounds CPU on the secure desktop where GDI is the only option.
const CAPTURE_INTERVAL: Duration = Duration::from_millis(66);
const IDLE_SLEEP: Duration = Duration::from_millis(50);
const ACTIVE_SLEEP: Duration = Duration::from_millis(8);

const HANDSHAKE_DEADLINE: Duration = Duration::from_secs(10);

/// The **total** time one frame may take, in either direction: inbound from its
/// first byte until it is dispatched, outbound from being queued until its write
/// completes (backpressure through the small outbound pipe buffer, not delivery).
/// It is not an inactivity timer, so trickling bytes cannot extend it.
pub(crate) const FRAME_DEADLINE: Duration = Duration::from_secs(10);

/// How long the service waits for this helper to acknowledge a stop before force-killing it.
pub const SHUTDOWN_DEADLINE: Duration = FRAME_DEADLINE;

/// Per-iteration read size. Matches the pipe's buffer so a full buffer drains
/// in one read.
const READ_CHUNK: usize = 1 << 16;

pub(super) const REATTACH_INTERVAL: Duration = CAPTURE_INTERVAL;

/// The shutdown token of `helper <shutdown-token>`: exactly one argument, a
/// well-formed token. Anything else (including the retired
/// `<token> <service-pid>` form) is refused.
fn parse_helper_args(args: &[String]) -> Option<&str> {
    match args {
        [token] if is_shutdown_token(token) => Some(token),
        _ => None,
    }
}

/// Entry point for `helper <shutdown-token>`. Returns an exit code.
///
/// The token names the service's per-launch events and parent section; the
/// parent watch's handle was duplicated into this process by the service
/// before it was resumed ([`crate::shutdown`]). Once the channel is open the
/// parent watch is armed: the helper confirms that and serves nothing until
/// the service has disarmed the kill-on-close bootstrap job it was created in.
/// Every return after the channel is open acknowledges — by then no injector
/// is alive, so everything the helper held has been released (see
/// `Injector`'s `Drop`).
pub fn run(args: &[String]) -> i32 {
    let shutdown = match parse_helper_args(args) {
        Some(token) => match HelperEnd::open(token) {
            Ok(shutdown) => shutdown,
            Err(error) => {
                log::event("helper", &format!("shutdown channel unavailable: {error}"));
                return 2;
            }
        },
        None => {
            log::event("helper", "missing or malformed shutdown token");
            return 2;
        }
    };
    let code = if shutdown.confirm_parent_watch() {
        serve(&shutdown)
    } else {
        log::event(
            "helper",
            if shutdown.service_gone() { "service exited before releasing the bootstrap" } else { "stop requested before the bootstrap was released" },
        );
        0
    };
    shutdown.acknowledge();
    log::event("helper", &format!("exiting ({code}); all held input released"));
    code
}

/// Accept and serve clients one at a time until stop is requested or the pipe
/// fails.
fn serve(shutdown: &HelperEnd) -> i32 {
    let state = match load_state() {
        Ok(state) => state,
        Err(error) => {
            log::event("helper", &format!("state unavailable: {error}"));
            return 2;
        }
    };
    let sddl = match crate::security::pipe_sddl(&state.user_sid) {
        Some(sddl) => sddl,
        None => {
            log::event("helper", "install state has an invalid user SID");
            return 2;
        }
    };

    log::event("helper", "started");
    // One server instance, reused across client reconnects. First-instance
    // creation refuses a squatter that already owns the name.
    let mut server = match ServerPipe::create(&state.pipe_name, &sddl, true, FRAME_DEADLINE) {
        Ok(server) => server,
        Err(error) => {
            log::event("helper", &format!("pipe create failed: {error}"));
            return 2;
        }
    };

    loop {
        match server.accept(&shutdown.stop_handles()) {
            Ok(Accept::Connected) => {}
            Ok(Accept::Stopped) => {
                log::event("helper", if shutdown.service_gone() { "service exited while idle" } else { "stop requested while idle" });
                return 0;
            }
            Err(error) => {
                log::event("helper", &format!("accept failed ({error}); exiting"));
                return 1;
            }
        }
        let pid = ipc::client_pid(server.handle()).unwrap_or(0);
        log::event("helper", &format!("client connected pid={pid}"));
        serve_client(&mut server, &state, shutdown);
        server.disconnect();
        log::event("helper", "client disconnected");
        if shutdown.stop_requested() {
            log::event("helper", if shutdown.service_gone() { "service exited" } else { "stop requested" });
            return 0;
        }
    }
}

fn verify_client(server: &ServerPipe, state: &InstallState) -> Result<(), String> {
    let serviced = session_id();
    match ipc::client_session_id(server.handle()) {
        Some(session) if session == serviced => {}
        Some(session) => return Err(format!("client is in session {session}, not the serviced console session {serviced}")),
        None => return Err("cannot determine the client session".into()),
    }
    match client_user_sid(server.handle().get()) {
        Some(sid) if sid.eq_ignore_ascii_case(&state.user_sid) => Ok(()),
        Some(sid) => Err(format!("client user {sid} is not the installing user")),
        None => Err("cannot determine the client user".into()),
    }
}

fn load_state() -> Result<InstallState, String> {
    let text = std::fs::read_to_string(paths::state_file()).map_err(|error| format!("cannot read install state: {error}"))?;
    InstallState::from_json(&text)
}

pub(super) fn session_id() -> u32 {
    desktop::active_console_session()
}

/// Serve one connected client until it disconnects, a fatal write fails, the
/// framing is violated, a deadline passes, or the console session changes.
fn serve_client(server: &mut ServerPipe, state: &InstallState, shutdown: &HelperEnd) {
    if let Err(reason) = verify_client(server, state) {
        // No error frame to an unverified client: it has not proven it is the
        // installing user, so it gets nothing but a disconnect.
        log::event("helper", &format!("client rejected: {reason}"));
        return;
    }

    // Dropped (releasing anything still held) on every return from here.
    let mut injector = inject::Injector::new();

    // Attach to the current input desktop before the handshake so the first
    // ServerHello already names the right desktop.
    let mut watch = match DesktopWatch::attach() {
        Ok(watch) => watch,
        Err(error) => {
            log::event("helper", &format!("desktop attach failed: {error}"));
            server.queue(protocol::encode_control(&Message::error("desktop_attach_failed", error.to_string())));
            linger(server, shutdown);
            return;
        }
    };

    let mut capturer = capture::ScreenCapturer::new();
    let mut acc = protocol::FrameAccumulator::new();
    let mut buffer = vec![0u8; READ_CHUNK];
    let mut handshake = Handshake::new();
    // Created once the handshake completes (it is bound to its server nonce).
    let mut control: Option<Control> = None;
    let mut replies: Vec<Message> = Vec::new();
    let mut seq: u64 = 0;
    let connected_at = Instant::now();
    let mut next_capture = Instant::now();
    let mut loaded_state: Option<Vec<u8>> = None;
    let mut read_state = || std::fs::read(paths::state_file());
    // Set when the connection ends with an error frame the client should get
    // to read before the disconnect discards it.
    let mut farewell = false;

    'serve: loop {
        if shutdown.stop_requested() {
            log::event("helper", "stop requested; ending client");
            break 'serve;
        }
        // Revoke immediately if the console session changed under us (fast user
        // switch): this helper serves exactly one console session.
        if session_id() != watch.launch_session {
            log::event("helper", "console session changed; ending client");
            break 'serve;
        }

        // Pull whatever bytes are waiting into the accumulator without blocking,
        // so a partial length prefix can never stall capture or monitoring.
        match server.read_available(&mut buffer) {
            None => break 'serve, // peer gone
            Some(0) => {}
            Some(read) => acc.extend(&buffer[..read], Instant::now()),
        }

        // Drain every complete frame the accumulator can produce.
        loop {
            // Each frame is checked against its own first-byte deadline at
            // dispatch time; a late frame drops the client unexecuted.
            match acc.next_frame(Instant::now(), FRAME_DEADLINE) {
                Ok(None) => break,
                Err(reason) => {
                    log::event("helper", &format!("framing error: {reason}"));
                    break 'serve;
                }
                Ok(Some(Decoded::Video(..))) => { /* clients never send video */ }
                Ok(Some(Decoded::Control(message))) => {
                    if let Some(control) = control.as_mut() {
                        let now = Instant::now();
                        let effect = dispatch_refreshed(
                            RefreshContext { injector: &mut injector, control, last: &mut loaded_state, read_state: &mut read_state },
                            message,
                            now,
                            &crate::security::ecdsa_p256_verify,
                            &mut replies,
                        );
                        if matches!(effect, Effect::Sas) {
                            request_sas(&mut injector, control, crate::service::software_sas_generation, || shutdown.request_sas(), &mut replies);
                        }
                    } else {
                        match handshake.advance(server, state, &watch.name, message) {
                            HandshakeStep::Fail => {
                                // A rejection may have queued an error frame.
                                farewell = !server.is_idle();
                                break 'serve;
                            }
                            HandshakeStep::Done => {
                                let nonce = handshake.connection_nonce().unwrap_or_default().to_vec();
                                let mut fresh = Control::new(nonce, state.controller_keys_bytes());
                                // Never start from `serve`'s snapshot: load the
                                // committed set before anything is dispatched.
                                apply_refresh(&mut injector, &mut fresh, &mut loaded_state, read_state(), &mut replies);
                                control = Some(fresh);
                            }
                            HandshakeStep::Continue => {}
                        }
                    }
                }
            }
        }

        if let Some(control) = control.as_mut() {
            apply_refresh(&mut injector, control, &mut loaded_state, read_state(), &mut replies);
            tick(&mut injector, control, Instant::now(), &mut replies);
        }
        for reply in replies.drain(..) {
            server.queue(protocol::encode_control(&reply));
        }

        // Move queued output along. Never blocks; a client that stopped reading
        // fails here once a frame outlives FRAME_DEADLINE.
        match server.pump() {
            Ok(()) => {}
            Err(SendError::TimedOut) => {
                log::event("helper", "write deadline exceeded (client stopped reading); dropping client");
                break 'serve;
            }
            Err(SendError::Closed(reason)) => {
                log::event("helper", &format!("write failed ({reason}); dropping client"));
                break 'serve;
            }
        }

        // Deadlines free the single pipe instance from a stuck or hostile peer.
        if !handshake.is_done() && connected_at.elapsed() > HANDSHAKE_DEADLINE {
            log::event("helper", "handshake deadline exceeded; dropping client");
            break 'serve;
        }
        if acc.frame_overdue(Instant::now(), FRAME_DEADLINE) {
            log::event("helper", "inbound frame deadline exceeded; dropping client");
            break 'serve;
        }

        if let Some(control) = control.as_mut() {
            let now = Instant::now();
            watch.follow_input(&mut injector, &mut capturer, control, server, now);
            if shutdown.session_state_changed() {
                watch.refresh_lock(server);
            }

            // A slow reader gets fewer frames instead of a growing backlog.
            if control.active && control.desktop_available && server.is_idle() && Instant::now() >= next_capture {
                send_capture(server, &mut capturer, &mut seq, &watch.name);
                next_capture = Instant::now() + CAPTURE_INTERVAL;
            }
        }

        // Sleep, but wake at once on a stop request or the service's exit.
        let active = control.as_ref().is_some_and(|control| control.active);
        if shutdown.wait_stop(if active { ACTIVE_SLEEP } else { IDLE_SLEEP }) {
            log::event("helper", "stop requested; ending client");
            break 'serve;
        }
    }

    // Release any still-held pointer buttons / keys on every exit path:
    // disconnect, framing error, deadline, session change, or stop — before
    // lingering, so a slow farewell never delays the release.
    injector.release_all();
    if farewell {
        linger(server, shutdown);
    }
}

/// Give the client a bounded chance to read a final error frame before the
/// disconnect discards unread pipe data: wait until it closes its end, the
/// frame deadline passes, the write fails, or stop is requested.
fn linger(server: &mut ServerPipe, shutdown: &HelperEnd) {
    let deadline = Instant::now() + FRAME_DEADLINE;
    while Instant::now() < deadline && server.peer_connected() {
        if server.pump().is_err() || shutdown.wait_stop(IDLE_SLEEP) {
            return;
        }
    }
}
