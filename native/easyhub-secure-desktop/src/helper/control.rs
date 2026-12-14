//! Authenticated connection control state, grant gating, live key refresh, and input dispatch.

use std::time::Instant;

use crate::protocol::{InputEvent, Message};
use crate::security::{CONTROLLER_KEY_BYTES, GrantBook, InstallState, SasPolicy, encode_nonce, generate_challenge, sas_policy};
use crate::{inject, log};

fn release_while_inactive<S: inject::InputSink>(injector: &mut inject::Injector<S>, event: InputEvent) {
    match event {
        InputEvent::PointerButton { button, down: false, .. } => {
            injector.release_button(button);
        }
        InputEvent::Key { down: false, vk, scan, extended } => {
            injector.release_key(vk, scan, extended);
        }
        _ => {}
    }
}

/// One authenticated connection's control state.
pub(super) struct Control {
    /// `control { active }` as last sent: capture runs, and grants are
    /// solicited, only while true.
    pub(super) active: bool,
    pub(super) grants: GrantBook,
    keys: Vec<[u8; CONTROLLER_KEY_BYTES]>,
    /// A grant was live at the last check, so its lapse is noticed once.
    granted: bool,
    /// The enrolled key that signed the live grant: each grant is bound to the
    /// key that signed it. `None` when no grant is live.
    pub(super) granted_key: Option<[u8; CONTROLLER_KEY_BYTES]>,
    /// `grant_required` was reported since control was last authorized.
    refusal_reported: bool,
    /// The thread is attached to the current input desktop.
    pub(super) desktop_available: bool,
    /// The install state could not be read/parsed, so the key set cannot be
    /// trusted: authorization is suspended (fail closed) until a good read.
    pub(super) suspended: bool,
}

impl Control {
    pub(super) fn new(connection_nonce: Vec<u8>, keys: Vec<[u8; CONTROLLER_KEY_BYTES]>) -> Self {
        Control {
            active: false,
            grants: GrantBook::new(connection_nonce),
            keys,
            granted: false,
            granted_key: None,
            refusal_reported: false,
            desktop_available: true,
            suspended: false,
        }
    }

    /// New input and `sas` may act at `now`: control is active, the desktop
    /// is attached, a grant is live, and authorization is not suspended.
    pub(super) fn authorized(&self, now: Instant) -> bool {
        self.active && self.desktop_available && !self.suspended && self.grants.live(now)
    }
}

/// Checks a grant signature: `(enrolled key, payload, signature)`.
pub(super) type Verify<'a> = &'a dyn Fn(&[u8; CONTROLLER_KEY_BYTES], &[u8], &[u8]) -> bool;

/// What the caller must do after a control message.
pub(super) enum Effect {
    None,
    /// An authorized `sas`: ask the service for Ctrl+Alt+Del.
    Sas,
}

pub(super) fn apply_control<S: inject::InputSink>(
    injector: &mut inject::Injector<S>,
    control: &mut Control,
    message: Message,
    now: Instant,
    verify: Verify<'_>,
    replies: &mut Vec<Message>,
) -> Effect {
    settle_lapse(injector, control, now, replies);
    suspend_if_desktop_lost(injector, control, replies);
    let effect = dispatch_control(injector, control, message, now, verify, replies);
    suspend_if_desktop_lost(injector, control, replies);
    effect
}

/// Reads the committed install state: production reads the protected state
/// file; tests substitute an in-memory one they can change between dispatches.
pub(super) type ReadState<'a> = &'a mut dyn FnMut() -> std::io::Result<Vec<u8>>;

/// Mutable state threaded through [`dispatch_refreshed`].
pub(super) struct RefreshContext<'a, S: inject::InputSink> {
    pub(super) injector: &'a mut inject::Injector<S>,
    pub(super) control: &'a mut Control,
    pub(super) last: &'a mut Option<Vec<u8>>,
    pub(super) read_state: ReadState<'a>,
}

pub(super) fn dispatch_refreshed<S: inject::InputSink>(
    ctx: RefreshContext<'_, S>,
    message: Message,
    now: Instant,
    verify: Verify<'_>,
    replies: &mut Vec<Message>,
) -> Effect {
    apply_refresh(ctx.injector, ctx.control, ctx.last, (ctx.read_state)(), replies);
    apply_control(ctx.injector, ctx.control, message, now, verify, replies)
}

fn accept_grant(control: &mut Control, challenge: &str, epoch: u64, signature: &str, now: Instant, verify: Verify<'_>, replies: &mut Vec<Message>) {
    if control.suspended {
        replies.push(Message::error("grant_key_missing", "control is suspended; the install state is unreadable"));
        return;
    }
    if control.keys.is_empty() {
        replies.push(Message::error("grant_key_missing", "no phone key is enrolled"));
        return;
    }
    let keys = &control.keys;
    let mut signer: Option<[u8; CONTROLLER_KEY_BYTES]> = None;
    let verdict = control.grants.accept(now, challenge, epoch, signature, |payload, signature| {
        signer = keys.iter().find(|key| verify(key, payload, signature)).copied();
        signer.is_some()
    });
    match verdict {
        Ok(()) => {
            if !control.granted || control.granted_key != signer {
                log::event("helper", "control grant accepted");
            }
            control.granted = true;
            control.granted_key = signer;
            control.refusal_reported = false;
        }
        Err(refusal) => {
            log::event("helper", &format!("control grant refused: {}", refusal.code()));
            replies.push(Message::error(refusal.code(), "control grant refused"));
        }
    }
}

fn dispatch_control<S: inject::InputSink>(
    injector: &mut inject::Injector<S>,
    control: &mut Control,
    message: Message,
    now: Instant,
    verify: Verify<'_>,
    replies: &mut Vec<Message>,
) -> Effect {
    match message {
        Message::Control { active: on } => {
            if control.active && !on {
                injector.release_all();
                control.grants.revoke();
                control.granted = false;
                control.granted_key = None;
            }
            if on && !control.active {
                // Activation is what makes the first challenge due at once.
                control.grants.restart_cadence();
                if control.keys.is_empty() {
                    replies.push(Message::error("grant_key_missing", "no phone key is enrolled; pair a phone or enroll its key"));
                }
            }
            control.active = on;
            control.refusal_reported = false;
            log::event("helper", if on { "remote control active" } else { "remote control idle" });
        }
        Message::VideoRun { epoch } => {
            if control.grants.set_epoch(epoch) {
                injector.release_all();
                control.grants.revoke();
                control.granted_key = None;
                if std::mem::take(&mut control.granted) {
                    replies.push(Message::error("grant_expired", "a new video run ended the control grant; held input released"));
                }
            }
        }
        Message::Grant { challenge, epoch, signature } => accept_grant(control, &challenge, epoch, &signature, now, verify, replies),
        Message::Input { event } => {
            if control.authorized(now) {
                inject_event(injector, event);
            } else {
                let release = matches!(event, InputEvent::PointerButton { down: false, .. } | InputEvent::Key { down: false, .. });
                release_while_inactive(injector, event);
                if control.active && control.desktop_available && !release && !control.refusal_reported {
                    control.refusal_reported = true;
                    replies.push(Message::error("grant_required", "input needs a live control grant"));
                }
            }
        }
        Message::Sas => {
            if !control.authorized(now) {
                replies.push(Message::error("grant_required", "Ctrl+Alt+Del needs active control and a live grant"));
            } else {
                // Requests made before the service handles one coalesce: the
                // SAS event is auto-reset, and setting a set event has no effect.
                return Effect::Sas;
            }
        }
        // A second hello, or a server-only message echoed back, is ignored.
        _ => {}
    }
    Effect::None
}

/// What a fresh read of the state file means for the live key set.
pub(super) enum KeyRefresh {
    /// Byte-identical to the last successful load: nothing to do.
    Unchanged,
    /// A new, parseable state: its key set, and the bytes to remember.
    Loaded { keys: Vec<[u8; CONTROLLER_KEY_BYTES]>, bytes: Vec<u8> },
    /// Unreadable or unparseable: fail closed (suspend authorization).
    Suspend,
}

pub(super) fn decide_refresh(read: std::io::Result<Vec<u8>>, last: &Option<Vec<u8>>) -> KeyRefresh {
    let bytes = match read {
        Ok(bytes) => bytes,
        Err(_) => return KeyRefresh::Suspend,
    };
    if last.as_deref() == Some(bytes.as_slice()) {
        return KeyRefresh::Unchanged;
    }
    match std::str::from_utf8(&bytes).ok().and_then(|text| InstallState::from_json(text).ok()) {
        Some(state) => KeyRefresh::Loaded { keys: state.controller_keys_bytes(), bytes },
        None => KeyRefresh::Suspend,
    }
}

/// Apply a fresh read to the live connection: a changed set is installed
/// ([`apply_key_set`]), a failure suspends authorization. `last` advances only
/// on a successful load.
pub(super) fn apply_refresh<S: inject::InputSink>(
    injector: &mut inject::Injector<S>,
    control: &mut Control,
    last: &mut Option<Vec<u8>>,
    read: std::io::Result<Vec<u8>>,
    replies: &mut Vec<Message>,
) {
    match decide_refresh(read, last) {
        // Identical to the last good load: still valid, so an outage ends.
        KeyRefresh::Unchanged => resume_authorization(control),
        KeyRefresh::Loaded { keys, bytes } => {
            *last = Some(bytes);
            resume_authorization(control);
            apply_key_set(injector, control, keys, replies);
        }
        KeyRefresh::Suspend => suspend_authorization(injector, control, replies),
    }
}

fn resume_authorization(control: &mut Control) {
    if control.suspended {
        control.suspended = false;
        log::event("helper", "install state readable again; authorization resumed");
    }
}

fn suspend_authorization<S: inject::InputSink>(injector: &mut inject::Injector<S>, control: &mut Control, replies: &mut Vec<Message>) {
    if control.suspended {
        return;
    }
    control.suspended = true;
    control.grants.revoke();
    control.granted = false;
    control.granted_key = None;
    injector.release_all();
    log::event("helper", "install state unreadable; authorization suspended (held input released)");
    replies.push(Message::error("grant_key_missing", "the install state is unreadable; control is suspended until it recovers"));
}

pub(super) fn apply_key_set<S: inject::InputSink>(
    injector: &mut inject::Injector<S>,
    control: &mut Control,
    keys: Vec<[u8; CONTROLLER_KEY_BYTES]>,
    replies: &mut Vec<Message>,
) {
    control.keys = keys;
    if let Some(signer) = control.granted_key {
        if !control.keys.contains(&signer) {
            control.grants.revoke();
            control.granted = false;
            control.granted_key = None;
            injector.release_all();
            replies.push(Message::error("grant_key_missing", "the controlling phone's key was revoked; held input released"));
        }
    }
}

/// A grant that was live and has expired by `now` releases everything held
/// and is reported once (`grant_expired`). Run before every message is
/// dispatched and on every loop pass.
fn settle_lapse<S: inject::InputSink>(injector: &mut inject::Injector<S>, control: &mut Control, now: Instant, replies: &mut Vec<Message>) {
    if control.granted && !control.grants.live(now) {
        control.granted = false;
        control.granted_key = None;
        injector.release_all();
        replies.push(Message::error("grant_expired", "the control grant lapsed; held input released"));
    }
}

fn suspend_if_desktop_lost<S: inject::InputSink>(injector: &mut inject::Injector<S>, control: &mut Control, replies: &mut Vec<Message>) {
    let Some(reason) = injector.take_desktop_lost() else {
        return;
    };
    if !control.desktop_available {
        return;
    }
    control.desktop_available = false;
    injector.release_all();
    // The releases met the same missing desktop; that is this outage too.
    let _ = injector.take_desktop_lost();
    log::event("helper", &format!("input desktop lost while injecting: {reason}; suspended"));
    replies.push(Message::error("desktop_unavailable", reason));
}

pub(super) fn tick<S: inject::InputSink>(injector: &mut inject::Injector<S>, control: &mut Control, now: Instant, replies: &mut Vec<Message>) {
    settle_lapse(injector, control, now, replies);
    suspend_if_desktop_lost(injector, control, replies);
    if control.active && !control.suspended && !control.keys.is_empty() && control.grants.needs_challenge(now) {
        let challenge = generate_challenge();
        replies.push(Message::GrantChallenge { nonce: encode_nonce(control.grants.connection_nonce()), challenge: encode_nonce(&challenge) });
        control.grants.issue(now, challenge);
    }
    if injector.take_failure() {
        replies.push(Message::error("input_failed", "SendInput inserted no events after a desktop resync"));
    }
}

pub(super) fn request_sas<S: inject::InputSink>(
    injector: &mut inject::Injector<S>,
    control: &mut Control,
    policy: impl FnOnce() -> Result<Option<u32>, String>,
    raise: impl FnOnce(),
    replies: &mut Vec<Message>,
) {
    if let Ok(SasPolicy::DisabledByPolicy) = policy().map(sas_policy) {
        replies.push(Message::error("sas_disabled_by_policy", "the SoftwareSASGeneration policy does not allow services to send Ctrl+Alt+Del"));
        return;
    }
    injector.release_all();
    suspend_if_desktop_lost(injector, control, replies);
    if !control.desktop_available {
        return;
    }
    raise();
    log::event("helper", "Ctrl+Alt+Del requested");
}

fn inject_event<S: inject::InputSink>(injector: &mut inject::Injector<S>, event: InputEvent) {
    match event {
        InputEvent::PointerMove { x, y } => injector.pointer_move(x, y),
        InputEvent::PointerButton { button, down, x, y } => injector.pointer_button(button, down, x, y),
        InputEvent::PointerWheel { x, y, dx, dy } => injector.pointer_wheel(x, y, dx, dy),
        InputEvent::Key { down, vk, scan, extended } => injector.key(down, vk, scan, extended),
        InputEvent::Text { text } => injector.text(&text),
    }
}
