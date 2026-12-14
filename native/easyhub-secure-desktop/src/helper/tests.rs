use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, MOUSEEVENTF_LEFTUP};

use super::control::{KeyRefresh, apply_control, apply_key_set, decide_refresh};
use super::*;
use crate::protocol::{InputEvent, PROTOCOL_VERSION};
use crate::security::{CONTROLLER_KEY_BYTES, client_auth_tag, decode_nonce, encode_nonce, generate_nonce, generate_secret, secret_matches, server_auth_tag};

fn state() -> InstallState {
    InstallState::new("0.1.0", "S-1-5-21-1-2-3-1001", r"\\.\pipe\test", 0)
}

/// Decode every control frame the fake client received from the helper.
fn replies(wire: &[u8]) -> Vec<Message> {
    let mut cursor = std::io::Cursor::new(wire);
    let mut out = Vec::new();
    while (cursor.position() as usize) < wire.len() {
        match protocol::read_frame(&mut cursor).unwrap() {
            Decoded::Control(message) => out.push(message),
            other => panic!("unexpected frame {other:?}"),
        }
    }
    out
}

/// Run the opening exchange and return the helper's server nonce + MAC.
fn open(handshake: &mut Handshake, st: &InstallState, client_nonce: &str) -> (String, String) {
    let mut wire = Vec::new();
    let step = handshake.advance(&mut wire, st, "Default", Message::ClientHello { protocol: PROTOCOL_VERSION, client_nonce: client_nonce.into() });
    assert!(matches!(step, HandshakeStep::Continue));
    match replies(&wire).pop() {
        Some(Message::ServerAuth { server_nonce, mac, .. }) => (server_nonce, mac),
        other => panic!("expected server-auth, got {other:?}"),
    }
}

#[test]
fn honest_client_authenticates_and_never_sees_the_secret() {
    let st = state();
    let mut hs = Handshake::new();
    let client_nonce_b64 = generate_nonce();
    let client_nonce = decode_nonce(&client_nonce_b64).unwrap();
    let (server_nonce_b64, server_mac) = open(&mut hs, &st, &client_nonce_b64);
    let server_nonce = decode_nonce(&server_nonce_b64).unwrap();
    // The server proved knowledge of the secret first.
    assert!(secret_matches(&server_auth_tag(&st.secret, &client_nonce, &server_nonce), &server_mac));
    let mut wire = Vec::new();
    let step = hs.advance(&mut wire, &st, "Default", Message::ClientAuth { mac: client_auth_tag(&st.secret, &server_nonce, &client_nonce) });
    assert!(matches!(step, HandshakeStep::Done));
    assert!(hs.is_done());
    assert!(matches!(replies(&wire).pop(), Some(Message::ServerHello { .. })));
    // Nothing the helper wrote contains the secret.
    let all = format!("{server_nonce_b64}{server_mac}{}", String::from_utf8_lossy(&wire));
    assert!(!all.contains(&st.secret));
}

#[test]
fn fake_client_without_the_secret_is_rejected() {
    let st = state();
    let mut hs = Handshake::new();
    let client_nonce_b64 = generate_nonce();
    let client_nonce = decode_nonce(&client_nonce_b64).unwrap();
    let (server_nonce_b64, _) = open(&mut hs, &st, &client_nonce_b64);
    let server_nonce = decode_nonce(&server_nonce_b64).unwrap();
    let guess = generate_secret();
    let mut wire = Vec::new();
    let step = hs.advance(&mut wire, &st, "Default", Message::ClientAuth { mac: client_auth_tag(&guess, &server_nonce, &client_nonce) });
    assert!(matches!(step, HandshakeStep::Fail));
    assert!(!hs.is_done());
    assert!(!replies(&wire).iter().any(|m| matches!(m, Message::ServerHello { .. })));
}

#[test]
fn a_replayed_client_mac_fails_on_a_new_connection() {
    let st = state();
    // Record a legitimate exchange.
    let mut first = Handshake::new();
    let client_nonce_b64 = generate_nonce();
    let client_nonce = decode_nonce(&client_nonce_b64).unwrap();
    let (sn1, _) = open(&mut first, &st, &client_nonce_b64);
    let recorded = client_auth_tag(&st.secret, &decode_nonce(&sn1).unwrap(), &client_nonce);

    // Replay the same client-hello and the recorded MAC on a new connection:
    // the helper picks a fresh server nonce, so the old MAC no longer verifies.
    let mut second = Handshake::new();
    let (sn2, _) = open(&mut second, &st, &client_nonce_b64);
    assert_ne!(sn1, sn2, "every connection gets a fresh server nonce");
    let mut wire = Vec::new();
    let step = second.advance(&mut wire, &st, "Default", Message::ClientAuth { mac: recorded });
    assert!(matches!(step, HandshakeStep::Fail));

    // Reflecting the server's own MAC back as the client's proof also fails.
    let mut third = Handshake::new();
    let (_, server_mac) = open(&mut third, &st, &client_nonce_b64);
    let step = third.advance(&mut Vec::new(), &st, "Default", Message::ClientAuth { mac: server_mac });
    assert!(matches!(step, HandshakeStep::Fail));
}

/// Records synthesized input instead of calling `SendInput`.
#[derive(Clone, Default)]
struct Recorder(Rc<RefCell<Vec<INPUT>>>);

impl inject::InputSink for Recorder {
    fn send(&mut self, inputs: &[INPUT]) -> usize {
        self.0.borrow_mut().extend_from_slice(inputs);
        inputs.len()
    }

    fn resync(&mut self) -> Result<(), String> {
        Ok(())
    }
}

/// Records what it inserts; while `blocked` it inserts nothing, and a
/// resync then attaches unless `desktop_gone`.
#[derive(Clone, Default)]
struct Gate {
    blocked: Rc<RefCell<bool>>,
    desktop_gone: Rc<RefCell<bool>>,
    inserted: Rc<RefCell<Vec<INPUT>>>,
    sends: Rc<RefCell<usize>>,
}

impl inject::InputSink for Gate {
    fn send(&mut self, inputs: &[INPUT]) -> usize {
        *self.sends.borrow_mut() += 1;
        if *self.blocked.borrow() {
            return 0;
        }
        self.inserted.borrow_mut().extend_from_slice(inputs);
        inputs.len()
    }

    fn resync(&mut self) -> Result<(), String> {
        if *self.desktop_gone.borrow() { Err("no input desktop".into()) } else { Ok(()) }
    }
}

/// Whether `input` is a key-up.
fn is_key_up(input: &INPUT) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT_KEYBOARD, KEYEVENTF_KEYUP};
    input.r#type == INPUT_KEYBOARD && unsafe { input.Anonymous.ki.dwFlags }.contains(KEYEVENTF_KEYUP)
}

/// Feed one message to a [`Gate`]-backed injector.
fn feed_gate(injector: &mut inject::Injector<Gate>, control: &mut Control, message: Message, now: Instant) -> Vec<Message> {
    let mut replies = Vec::new();
    apply_control(injector, control, message, now, &fake_verify, &mut replies);
    replies
}

/// The challenge of the single `grant-challenge` among `replies`.
fn issued_challenge(replies: &[Message]) -> String {
    let issued: Vec<_> = replies
        .iter()
        .filter_map(|reply| match reply {
            Message::GrantChallenge { challenge, .. } => Some(challenge.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(issued.len(), 1, "{replies:?}");
    issued[0].clone()
}

fn input(event: InputEvent) -> Message {
    Message::Input { event }
}

const KEY: [u8; CONTROLLER_KEY_BYTES] = [4; CONTROLLER_KEY_BYTES];
const GOOD_SIGNATURE: [u8; crate::security::GRANT_SIGNATURE_BYTES] = [1; crate::security::GRANT_SIGNATURE_BYTES];
/// A second paired phone's key, and the signature only it produces.
const KEY2: [u8; CONTROLLER_KEY_BYTES] = {
    let mut key = [4u8; CONTROLLER_KEY_BYTES];
    key[1] = 9;
    key
};
const GOOD_SIGNATURE2: [u8; crate::security::GRANT_SIGNATURE_BYTES] = [2; crate::security::GRANT_SIGNATURE_BYTES];

/// Accepts `GOOD_SIGNATURE` under `KEY` or `GOOD_SIGNATURE2` under `KEY2`,
/// so a grant is bound to whichever enrolled key signed it.
fn fake_verify(key: &[u8; CONTROLLER_KEY_BYTES], _payload: &[u8], signature: &[u8]) -> bool {
    (key == &KEY && signature == GOOD_SIGNATURE) || (key == &KEY2 && signature == GOOD_SIGNATURE2)
}

/// Feed one message with the fake verifier; returns the effect and replies.
fn feed(injector: &mut inject::Injector<Recorder>, control: &mut Control, message: Message, now: Instant) -> (Effect, Vec<Message>) {
    let mut replies = Vec::new();
    let effect = apply_control(injector, control, message, now, &fake_verify, &mut replies);
    (effect, replies)
}

fn codes(replies: &[Message]) -> Vec<String> {
    replies
        .iter()
        .filter_map(|m| match m {
            Message::Error { code, .. } => Some(code.clone()),
            _ => None,
        })
        .collect()
}

/// Active control on video run 1, with a challenge issued at `now`.
fn active_control(now: Instant) -> (Control, String) {
    active_control_keys(now, vec![KEY])
}

/// Like [`active_control`] but with an explicit enrolled key set.
fn active_control_keys(now: Instant, keys: Vec<[u8; CONTROLLER_KEY_BYTES]>) -> (Control, String) {
    let mut control = Control::new(vec![0x33; 16], keys);
    control.active = true;
    control.grants.set_epoch(1);
    let mut replies = Vec::new();
    tick(&mut inject::Injector::with_sink(Recorder::default()), &mut control, now, &mut replies);
    let challenge = match replies.as_slice() {
        [Message::GrantChallenge { challenge, nonce }] => {
            assert_eq!(nonce, &encode_nonce(&[0x33; 16]), "the challenge names the connection nonce");
            challenge.clone()
        }
        other => panic!("expected one grant-challenge, got {other:?}"),
    };
    (control, challenge)
}

fn grant(challenge: &str, epoch: u64, signature: &[u8]) -> Message {
    Message::Grant { challenge: challenge.into(), epoch, signature: encode_nonce(signature) }
}

#[test]
fn active_control_without_a_grant_injects_nothing_and_says_so_once() {
    let t0 = Instant::now();
    let sink = Recorder::default();
    let mut injector = inject::Injector::with_sink(sink.clone());
    let (mut control, _) = active_control(t0);
    let (_, replies) = feed(&mut injector, &mut control, input(InputEvent::PointerMove { x: 1, y: 1 }), t0);
    assert_eq!(codes(&replies), ["grant_required"]);
    let (_, replies) = feed(&mut injector, &mut control, input(InputEvent::Text { text: "y".into() }), t0);
    assert!(replies.is_empty(), "reported once per lapse");
    let (effect, replies) = feed(&mut injector, &mut control, Message::Sas, t0);
    assert!(matches!(effect, Effect::None));
    assert_eq!(codes(&replies), ["grant_required"]);
    assert!(sink.0.borrow().is_empty());
}

#[test]
fn a_valid_grant_authorizes_input_and_sas_until_it_lapses() {
    let t0 = Instant::now();
    let sink = Recorder::default();
    let mut injector = inject::Injector::with_sink(sink.clone());
    let (mut control, challenge) = active_control(t0);
    let (_, replies) = feed(&mut injector, &mut control, grant(&challenge, 1, &GOOD_SIGNATURE), t0);
    assert!(replies.is_empty(), "{replies:?}");
    feed(&mut injector, &mut control, input(InputEvent::Key { down: true, vk: 0x11, scan: 0x1d, extended: false }), t0);
    assert_eq!(sink.0.borrow().len(), 1, "the key went in");
    let (effect, _) = feed(&mut injector, &mut control, Message::Sas, t0);
    assert!(matches!(effect, Effect::Sas));
    let (effect, _) = feed(&mut injector, &mut control, Message::Sas, t0);
    assert!(matches!(effect, Effect::Sas), "repeats coalesce in the auto-reset SAS event, not here");

    // The grant lapses: held input is released and the lapse reported.
    sink.0.borrow_mut().clear();
    let lapse = t0 + crate::security::GRANT_LIFETIME;
    let mut replies = Vec::new();
    tick(&mut injector, &mut control, lapse, &mut replies);
    assert!(codes(&replies).contains(&"grant_expired".to_string()));
    assert_eq!(sink.0.borrow().len(), 1, "the held Ctrl was released");
    sink.0.borrow_mut().clear();
    feed(&mut injector, &mut control, input(InputEvent::PointerMove { x: 1, y: 1 }), lapse);
    assert!(sink.0.borrow().is_empty());
}

#[test]
fn challenges_keep_their_cadence_through_grants_and_restart_on_activation() {
    let t0 = Instant::now();
    let mut injector = inject::Injector::with_sink(Recorder::default());
    let (mut control, challenge) = active_control(t0);
    let challenges_at = |control: &mut Control, injector: &mut inject::Injector<Recorder>, at| {
        let mut replies = Vec::new();
        tick(injector, control, at, &mut replies);
        replies.iter().filter(|reply| matches!(reply, Message::GrantChallenge { .. })).count()
    };
    let answered = t0 + Duration::from_millis(150);
    let (_, replies) = feed(&mut injector, &mut control, grant(&challenge, 1, &GOOD_SIGNATURE), answered);
    assert!(replies.is_empty(), "{replies:?}");
    assert_eq!(challenges_at(&mut control, &mut injector, answered), 0, "a grant does not prompt a new challenge");
    let refresh = t0 + crate::security::GRANT_REFRESH;
    assert_eq!(challenges_at(&mut control, &mut injector, refresh - Duration::from_millis(1)), 0);
    assert_eq!(challenges_at(&mut control, &mut injector, refresh), 1, "due one refresh after the last");

    // A new video run (the UAC prompt appearing) makes the next one due at once.
    let switched = refresh + Duration::from_millis(50);
    assert_eq!(challenges_at(&mut control, &mut injector, switched), 0, "mid-cadence");
    feed(&mut injector, &mut control, Message::VideoRun { epoch: 2 }, switched);
    assert_eq!(challenges_at(&mut control, &mut injector, switched), 1, "no wait for the next refresh");

    // Deactivating and reactivating control makes the next one due at once.
    let later = refresh + Duration::from_millis(100);
    feed(&mut injector, &mut control, Message::Control { active: false }, later);
    feed(&mut injector, &mut control, Message::Control { active: true }, later);
    assert_eq!(challenges_at(&mut control, &mut injector, later), 1);
}

#[test]
fn forged_stale_or_foreign_run_grants_are_refused() {
    let t0 = Instant::now();
    let mut injector = inject::Injector::with_sink(Recorder::default());
    let (mut control, challenge) = active_control(t0);
    let (_, replies) = feed(&mut injector, &mut control, grant(&challenge, 1, &[2; 64]), t0);
    assert_eq!(codes(&replies), ["grant_bad_signature"]);
    let (_, replies) = feed(&mut injector, &mut control, grant(&challenge, 1, &GOOD_SIGNATURE), t0);
    assert_eq!(codes(&replies), ["grant_unknown_challenge"], "one shot");

    let (mut control, challenge) = active_control(t0);
    let (_, replies) = feed(&mut injector, &mut control, grant(&challenge, 2, &GOOD_SIGNATURE), t0);
    assert_eq!(codes(&replies), ["grant_wrong_video_run"]);

    // A grant for the current run goes live; declaring a new run ends it.
    let (mut control, challenge) = active_control(t0);
    feed(&mut injector, &mut control, grant(&challenge, 1, &GOOD_SIGNATURE), t0);
    assert!(control.authorized(t0));
    feed(&mut injector, &mut control, Message::VideoRun { epoch: 2 }, t0);
    assert!(!control.authorized(t0));

    // Deactivating revokes the grant and every open challenge.
    let (mut control, challenge) = active_control(t0);
    feed(&mut injector, &mut control, Message::Control { active: false }, t0);
    feed(&mut injector, &mut control, Message::Control { active: true }, t0);
    let (_, replies) = feed(&mut injector, &mut control, grant(&challenge, 1, &GOOD_SIGNATURE), t0);
    assert_eq!(codes(&replies), ["grant_unknown_challenge"]);
}

#[test]
fn without_an_enrolled_key_control_is_never_granted() {
    let t0 = Instant::now();
    let mut injector = inject::Injector::with_sink(Recorder::default());
    let mut control = Control::new(vec![0x33; 16], Vec::new());
    let (_, replies) = feed(&mut injector, &mut control, Message::Control { active: true }, t0);
    assert_eq!(codes(&replies), ["grant_key_missing"]);
    let mut replies = Vec::new();
    tick(&mut injector, &mut control, t0, &mut replies);
    assert!(replies.is_empty(), "no challenge is solicited without a key");
    let (_, replies) = feed(&mut injector, &mut control, grant("AAAAAAAAAAAAAAAAAAAAAA==", 1, &GOOD_SIGNATURE), t0);
    assert_eq!(codes(&replies), ["grant_key_missing"]);
}

#[test]
fn a_grant_verifies_against_any_enrolled_key_and_binds_to_the_signer() {
    let t0 = Instant::now();
    let mut injector = inject::Injector::with_sink(Recorder::default());
    // Two phones enrolled; the grant is signed only by the second one.
    let (mut control, challenge) = active_control_keys(t0, vec![KEY, KEY2]);
    let (_, replies) = feed(&mut injector, &mut control, grant(&challenge, 1, &GOOD_SIGNATURE2), t0);
    assert!(codes(&replies).is_empty(), "the second enrolled key's grant is accepted");
    assert!(control.authorized(t0), "control is live under that grant");
    assert_eq!(control.granted_key, Some(KEY2), "the live grant is bound to the key that signed it");
}

#[test]
fn a_committed_revoke_ends_control_on_a_live_connection_without_a_restart() {
    let t0 = Instant::now();
    let mut injector = inject::Injector::with_sink(Recorder::default());
    // KEY is enrolled and holds a live grant.
    let (mut control, challenge) = active_control_keys(t0, vec![KEY]);
    let (_, replies) = feed(&mut injector, &mut control, grant(&challenge, 1, &GOOD_SIGNATURE), t0);
    assert!(codes(&replies).is_empty());
    assert!(control.authorized(t0), "control is live under KEY");
    // The phone is unpaired: the committed set no longer has KEY. Without
    // the refresh the snapshot would keep KEY and control would survive.
    let mut after = Vec::new();
    apply_key_set(&mut injector, &mut control, Vec::new(), &mut after);
    assert!(!control.authorized(t0), "control ends at once");
    assert_eq!(control.granted_key, None);
    assert!(codes(&after).iter().any(|code| code == "grant_key_missing"));
    // A further input is refused — no live grant.
    let (_, refused) = feed(&mut injector, &mut control, input(InputEvent::Key { down: true, vk: 0x41, scan: 0, extended: false }), t0);
    assert!(codes(&refused).iter().any(|code| code == "grant_required"));
}

/// Serialize an install state whose enrolled keys are `fills` (each a
/// 65-byte uncompressed point filled with that byte), for the delivery tests.
fn state_bytes_with(fills: &[u8]) -> Vec<u8> {
    use base64::Engine as _;
    let mut state = state();
    // A fixed secret, so equal key sets serialize to equal bytes.
    state.secret = base64::engine::general_purpose::STANDARD.encode([5u8; crate::security::SECRET_BYTES]);
    for &fill in fills {
        let mut point = [4u8; CONTROLLER_KEY_BYTES];
        point[1] = fill;
        state.enroll_key(&base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(point)).unwrap();
    }
    state.to_json().into_bytes()
}

#[test]
fn decide_refresh_fails_closed_on_unparseable_state() {
    assert!(matches!(decide_refresh(Ok(b"{\"schema\":".to_vec()), &None), KeyRefresh::Suspend));
    assert!(matches!(decide_refresh(Ok(vec![0xff, 0xfe]), &None), KeyRefresh::Suspend));
    let good = state_bytes_with(&[4]);
    assert!(matches!(decide_refresh(Err(std::io::Error::other("locked")), &Some(good)), KeyRefresh::Suspend));
}

#[test]
fn a_content_change_is_delivered_even_when_the_timestamp_is_unchanged() {
    // decide_refresh compares bytes, not mtime: a timestamp-preserving
    // replace that revokes a key is still seen. (The byte in KEY2 is 9.)
    let with_both = state_bytes_with(&[4, 9]);
    let only_first = state_bytes_with(&[4]);
    // First load from no prior state.
    let KeyRefresh::Loaded { keys, bytes } = decide_refresh(Ok(with_both.clone()), &None) else {
        panic!("first read should load");
    };
    assert_eq!(keys.len(), 2);
    // A different content (same mtime, in reality) is loaded, not skipped.
    assert!(matches!(decide_refresh(Ok(only_first.clone()), &Some(bytes.clone())), KeyRefresh::Loaded { .. }));
    // Identical bytes are Unchanged (no reparse).
    assert!(matches!(decide_refresh(Ok(with_both.clone()), &Some(with_both)), KeyRefresh::Unchanged));
    // Now prove delivery revokes a live grant: enroll KEY2, grant under it,
    // then deliver a state that drops KEY2.
    let t0 = Instant::now();
    let mut injector = inject::Injector::with_sink(Recorder::default());
    let (mut control, challenge) = active_control_keys(t0, vec![KEY, KEY2]);
    let (_, ok) = feed(&mut injector, &mut control, grant(&challenge, 1, &GOOD_SIGNATURE2), t0);
    assert!(codes(&ok).is_empty() && control.authorized(t0));
    let mut last = Some(with_both_key2());
    let mut replies = Vec::new();
    apply_refresh(&mut injector, &mut control, &mut last, Ok(state_bytes_with(&[4])), &mut replies);
    assert!(!control.authorized(t0), "KEY2 revoked → its live grant ends");
    assert!(codes(&replies).iter().any(|c| c == "grant_key_missing"));
}

/// The `with_both` bytes KEY+KEY2 as the "last loaded" for the delivery test.
fn with_both_key2() -> Vec<u8> {
    state_bytes_with(&[4, 9])
}

#[test]
fn an_unreadable_state_suspends_then_a_good_read_resumes() {
    let t0 = Instant::now();
    let mut injector = inject::Injector::with_sink(Recorder::default());
    let (mut control, challenge) = active_control_keys(t0, vec![KEY]);
    let (_, ok) = feed(&mut injector, &mut control, grant(&challenge, 1, &GOOD_SIGNATURE), t0);
    assert!(codes(&ok).is_empty() && control.authorized(t0));
    let mut last = Some(state_bytes_with(&[4]));
    // A read error (fail closed): the live grant ends, input is refused,
    // and `last` is not advanced so the next retry still runs.
    let mut replies = Vec::new();
    apply_refresh(&mut injector, &mut control, &mut last, Err(std::io::Error::other("boom")), &mut replies);
    assert!(control.suspended && !control.authorized(t0));
    assert!(codes(&replies).iter().any(|c| c == "grant_key_missing"));
    let (_, refused) = feed(&mut injector, &mut control, input(InputEvent::Key { down: true, vk: 0x41, scan: 0, extended: false }), t0);
    assert!(codes(&refused).iter().any(|c| c == "grant_required"));
    assert_eq!(last, Some(state_bytes_with(&[4])), "a failed read never advances the seen bytes");
    // A good read resumes authorization; a fresh grant is then accepted.
    apply_refresh(&mut injector, &mut control, &mut last, Ok(state_bytes_with(&[4])), &mut Vec::new());
    assert!(!control.suspended, "resumed");
    let t1 = t0 + crate::security::GRANT_REFRESH;
    let mut issued = Vec::new();
    tick(&mut injector, &mut control, t1, &mut issued);
    let challenge2 = issued_challenge(&issued);
    let (_, accepted) = feed(&mut injector, &mut control, grant(&challenge2, 1, &GOOD_SIGNATURE), t1);
    assert!(codes(&accepted).is_empty() && control.authorized(t1), "control works again");
}

fn batch_with_commit_between(
    injector: &mut inject::Injector<Recorder>,
    control: &mut Control,
    last: &mut Option<Vec<u8>>,
    disk: &RefCell<Vec<u8>>,
    frames: [Message; 2],
    commit: Vec<u8>,
    now: Instant,
) -> Vec<(Effect, Vec<Message>)> {
    let mut wire = Vec::new();
    for frame in &frames {
        wire.extend(protocol::encode_control(frame));
    }
    let mut acc = protocol::FrameAccumulator::new();
    acc.extend(&wire, now);
    let mut read = || -> std::io::Result<Vec<u8>> { Ok(disk.borrow().clone()) };
    let mut commit = Some(commit);
    let mut out = Vec::new();
    while let Some(decoded) = acc.next_frame(now, FRAME_DEADLINE).unwrap() {
        let Decoded::Control(message) = decoded else { panic!("expected a control frame") };
        let mut replies = Vec::new();
        let effect = dispatch_refreshed(RefreshContext { injector, control, last, read_state: &mut read }, message, now, &fake_verify, &mut replies);
        out.push((effect, replies));
        if let Some(bytes) = commit.take() {
            *disk.borrow_mut() = bytes;
        }
    }
    assert_eq!(out.len(), 2, "both frames came from the one read");
    out
}

/// Active control holding a live grant signed by KEY, with KEY and KEY2
/// committed on the in-memory "disk" and already loaded.
fn granted_by_key(t0: Instant, sink: Recorder) -> (inject::Injector<Recorder>, Control, Option<Vec<u8>>, RefCell<Vec<u8>>) {
    let mut injector = inject::Injector::with_sink(sink);
    let (mut control, challenge) = active_control_keys(t0, vec![KEY, KEY2]);
    let disk = RefCell::new(state_bytes_with(&[4, 9]));
    let mut last = None;
    let mut read = || -> std::io::Result<Vec<u8>> { Ok(disk.borrow().clone()) };
    let mut replies = Vec::new();
    dispatch_refreshed(
        RefreshContext { injector: &mut injector, control: &mut control, last: &mut last, read_state: &mut read },
        grant(&challenge, 1, &GOOD_SIGNATURE),
        t0,
        &fake_verify,
        &mut replies,
    );
    assert!(codes(&replies).is_empty() && control.authorized(t0), "{replies:?}");
    assert_eq!(control.granted_key, Some(KEY));
    (injector, control, last, disk)
}

#[test]
fn a_revoke_committed_mid_batch_refuses_the_next_input_in_the_same_read() {
    let t0 = Instant::now();
    let sink = Recorder::default();
    let (mut injector, mut control, mut last, disk) = granted_by_key(t0, sink.clone());
    let press = |vk| input(InputEvent::Key { down: true, vk, scan: 0, extended: false });
    // KEY is revoked (KEY2 stays) between the two frames' dispatches.
    let out = batch_with_commit_between(&mut injector, &mut control, &mut last, &disk, [press(0x41), press(0x42)], state_bytes_with(&[9]), t0);
    assert!(codes(&out[0].1).is_empty(), "the first frame ran under the live grant");
    // The second frame: the revoke is seen before it acts → refused.
    assert!(codes(&out[1].1).iter().any(|code| code == "grant_key_missing"), "{:?}", out[1].1);
    assert!(codes(&out[1].1).iter().any(|code| code == "grant_required"), "{:?}", out[1].1);
    assert!(!control.authorized(t0) && control.granted_key.is_none());
    // Over the whole batch: exactly one press reached the desktop (the
    // first frame's), followed only by its release when the grant ended;
    // the second press never did.
    let sent = sink.0.borrow().clone();
    let presses = sent.iter().filter(|event| !is_key_up(event)).count();
    assert_eq!(presses, 1, "only the first frame's press was injected: {}", sent.len());
    assert!(!is_key_up(&sent[0]), "the first press came first");
    assert!(sent.len() > 1 && sent[1..].iter().all(is_key_up), "then only its release");
}

#[test]
fn a_revoke_committed_mid_batch_refuses_the_next_sas_in_the_same_read() {
    let t0 = Instant::now();
    let (mut injector, mut control, mut last, disk) = granted_by_key(t0, Recorder::default());
    let out = batch_with_commit_between(&mut injector, &mut control, &mut last, &disk, [Message::Sas, Message::Sas], state_bytes_with(&[9]), t0);
    assert!(matches!(out[0].0, Effect::Sas), "the first SAS ran under the live grant");
    assert!(matches!(out[1].0, Effect::None), "the second SAS is refused");
    assert!(codes(&out[1].1).iter().any(|code| code == "grant_required"), "{:?}", out[1].1);
}

#[test]
fn a_state_unreadable_mid_batch_refuses_the_next_frame() {
    // The read itself is the check: a failure there (no signal to miss)
    // fails closed for the very next frame.
    let t0 = Instant::now();
    let (mut injector, mut control, mut last, disk) = granted_by_key(t0, Recorder::default());
    let out = batch_with_commit_between(&mut injector, &mut control, &mut last, &disk, [Message::Sas, Message::Sas], b"{".to_vec(), t0);
    assert!(matches!(out[0].0, Effect::Sas));
    assert!(matches!(out[1].0, Effect::None) && control.suspended);
}

#[test]
fn a_committed_enroll_is_accepted_on_a_live_connection_without_a_restart() {
    let t0 = Instant::now();
    let mut injector = inject::Injector::with_sink(Recorder::default());
    // Only KEY is enrolled: a grant signed by KEY2 is refused.
    let (mut control, challenge) = active_control_keys(t0, vec![KEY]);
    let (_, refused) = feed(&mut injector, &mut control, grant(&challenge, 1, &GOOD_SIGNATURE2), t0);
    assert!(!codes(&refused).is_empty() && !control.authorized(t0));
    // Phone B is enrolled: the committed set now includes KEY2 — no reconnect.
    apply_key_set(&mut injector, &mut control, vec![KEY, KEY2], &mut Vec::new());
    // A fresh challenge, then B's grant is accepted.
    let t1 = t0 + crate::security::GRANT_REFRESH;
    let mut issued = Vec::new();
    tick(&mut injector, &mut control, t1, &mut issued);
    let challenge2 = issued_challenge(&issued);
    let (_, accepted) = feed(&mut injector, &mut control, grant(&challenge2, 1, &GOOD_SIGNATURE2), t1);
    assert!(codes(&accepted).is_empty() && control.authorized(t1), "B now controls without a restart");
}

#[test]
fn a_grant_no_enrolled_key_signed_is_refused() {
    let t0 = Instant::now();
    let mut injector = inject::Injector::with_sink(Recorder::default());
    // Only the first key is enrolled; a signature only the second produces.
    let (mut control, challenge) = active_control_keys(t0, vec![KEY]);
    let (_, replies) = feed(&mut injector, &mut control, grant(&challenge, 1, &GOOD_SIGNATURE2), t0);
    assert_eq!(codes(&replies), ["grant_bad_signature"]);
    assert!(control.granted_key.is_none());
}

#[test]
fn a_failed_injection_is_reported_once_per_blocked_period() {
    let t0 = Instant::now();
    let gate = Gate::default();
    let blocked = gate.blocked.clone();
    *blocked.borrow_mut() = true;
    let mut injector = inject::Injector::with_sink(gate);
    let mut control = Control::new(vec![0x33; 16], vec![KEY]);
    let mut replies = Vec::new();
    injector.pointer_move(1, 1);
    tick(&mut injector, &mut control, t0, &mut replies);
    injector.pointer_move(1, 1);
    tick(&mut injector, &mut control, t0, &mut replies);
    assert_eq!(codes(&replies), ["input_failed"], "one report for the blocked period");
    *blocked.borrow_mut() = false;
    injector.pointer_move(1, 1);
    *blocked.borrow_mut() = true;
    injector.pointer_move(1, 1);
    tick(&mut injector, &mut control, t0, &mut replies);
    assert_eq!(codes(&replies), ["input_failed", "input_failed"], "a new blocked period is reported again");
}

fn ctrl_down() -> Message {
    input(InputEvent::Key { down: true, vk: 0x11, scan: 0x1d, extended: false })
}

#[test]
fn a_failed_repeat_press_is_still_released_when_the_grant_lapses() {
    let t0 = Instant::now();
    let gate = Gate::default();
    let mut injector = inject::Injector::with_sink(gate.clone());
    let (mut control, challenge) = active_control(t0);
    feed_gate(&mut injector, &mut control, grant(&challenge, 1, &GOOD_SIGNATURE), t0);
    feed_gate(&mut injector, &mut control, ctrl_down(), t0);
    // The auto-repeat inserts nothing, even after re-attaching.
    *gate.blocked.borrow_mut() = true;
    feed_gate(&mut injector, &mut control, ctrl_down(), t0);
    *gate.blocked.borrow_mut() = false;
    gate.inserted.borrow_mut().clear();

    let mut replies = Vec::new();
    tick(&mut injector, &mut control, t0 + crate::security::GRANT_LIFETIME, &mut replies);
    assert!(codes(&replies).contains(&"grant_expired".to_string()), "{replies:?}");
    let released = std::mem::take(&mut *gate.inserted.borrow_mut());
    assert_eq!(released.len(), 1);
    assert!(is_key_up(&released[0]), "the press that landed is released");
}

#[test]
fn a_renewal_just_after_expiry_cannot_hide_the_lapse() {
    let t0 = Instant::now();
    let sink = Recorder::default();
    let mut injector = inject::Injector::with_sink(sink.clone());
    let (mut control, first) = active_control(t0);
    feed(&mut injector, &mut control, grant(&first, 1, &GOOD_SIGNATURE), t0);
    feed(&mut injector, &mut control, ctrl_down(), t0);
    // The next challenge, issued on cadence while the grant is live.
    let refresh = t0 + crate::security::GRANT_REFRESH;
    let mut replies = Vec::new();
    tick(&mut injector, &mut control, refresh, &mut replies);
    let second = issued_challenge(&replies);
    sink.0.borrow_mut().clear();

    // Its grant arrives just after the first one expired; no tick between.
    let late = t0 + crate::security::GRANT_LIFETIME;
    let (_, replies) = feed(&mut injector, &mut control, grant(&second, 1, &GOOD_SIGNATURE), late);
    assert_eq!(codes(&replies), ["grant_expired"], "the lapse is settled before the renewal");
    let sent = std::mem::take(&mut *sink.0.borrow_mut());
    assert_eq!(sent.len(), 1);
    assert!(is_key_up(&sent[0]), "the key held under the lapsed grant was released");
    assert!(control.authorized(late), "the renewal itself is valid");
}

#[test]
fn a_new_run_releases_and_revokes_before_a_grant_in_the_same_batch() {
    let t0 = Instant::now();
    let sink = Recorder::default();
    let mut injector = inject::Injector::with_sink(sink.clone());
    let (mut control, first) = active_control(t0);
    feed(&mut injector, &mut control, grant(&first, 1, &GOOD_SIGNATURE), t0);
    feed(&mut injector, &mut control, ctrl_down(), t0);
    let refresh = t0 + crate::security::GRANT_REFRESH;
    let mut replies = Vec::new();
    tick(&mut injector, &mut control, refresh, &mut replies);
    let open = issued_challenge(&replies);
    sink.0.borrow_mut().clear();

    // One batch: the new run, then a grant for it on the challenge still
    // open; no tick between.
    let (_, run_replies) = feed(&mut injector, &mut control, Message::VideoRun { epoch: 2 }, refresh);
    let (_, grant_replies) = feed(&mut injector, &mut control, grant(&open, 2, &GOOD_SIGNATURE), refresh);
    assert_eq!(codes(&run_replies), ["grant_expired"]);
    assert_eq!(codes(&grant_replies), ["grant_unknown_challenge"], "the old run's challenges are revoked");
    let sent = std::mem::take(&mut *sink.0.borrow_mut());
    assert_eq!(sent.len(), 1);
    assert!(is_key_up(&sent[0]), "the key held under the old run was released at the run change");
    assert!(!control.authorized(refresh));

    // A challenge issued for the new run grants control again.
    let mut replies = Vec::new();
    tick(&mut injector, &mut control, refresh, &mut replies);
    let fresh = issued_challenge(&replies);
    let (_, replies) = feed(&mut injector, &mut control, grant(&fresh, 2, &GOOD_SIGNATURE), refresh);
    assert!(replies.is_empty(), "{replies:?}");
    assert!(control.authorized(refresh));
    drop(injector);
    assert!(sink.0.borrow().is_empty(), "nothing from the old run was still held");
}

#[test]
fn an_injection_that_finds_the_desktop_gone_suspends_input_at_once() {
    let t0 = Instant::now();
    let gate = Gate::default();
    let mut injector = inject::Injector::with_sink(gate.clone());
    let (mut control, challenge) = active_control(t0);
    feed_gate(&mut injector, &mut control, grant(&challenge, 1, &GOOD_SIGNATURE), t0);
    let left = protocol::PointerButton::Left;
    feed_gate(&mut injector, &mut control, input(InputEvent::PointerButton { button: left, down: true, x: 1, y: 1 }), t0);

    // The input desktop goes away: an insert is blocked and re-attaching fails.
    *gate.blocked.borrow_mut() = true;
    *gate.desktop_gone.borrow_mut() = true;
    let replies = feed_gate(&mut injector, &mut control, input(InputEvent::PointerMove { x: 2, y: 2 }), t0);
    assert_eq!(codes(&replies), ["desktop_unavailable"]);
    assert!(!control.desktop_available, "capture and new input are suspended");
    let sends = *gate.sends.borrow();

    // Later input of the same batch is dropped without reaching SendInput
    // or asking for a grant, and the loss is not also an input failure.
    let replies = feed_gate(&mut injector, &mut control, input(InputEvent::Text { text: "y".into() }), t0);
    assert!(replies.is_empty(), "{replies:?}");
    assert_eq!(*gate.sends.borrow(), sends, "nothing was injected");
    let mut replies = Vec::new();
    tick(&mut injector, &mut control, t0, &mut replies);
    assert!(replies.is_empty(), "reported once, as the lost desktop: {replies:?}");

    // The serve loop's attach path brings the desktop back; input flows again.
    *gate.blocked.borrow_mut() = false;
    *gate.desktop_gone.borrow_mut() = false;
    control.desktop_available = true;
    gate.inserted.borrow_mut().clear();
    feed_gate(&mut injector, &mut control, input(InputEvent::PointerMove { x: 3, y: 3 }), t0);
    assert_eq!(gate.inserted.borrow().len(), 1);
    drop(injector);
    assert_eq!(gate.inserted.borrow().len(), 1, "the button's release was issued when the outage began");
}

#[test]
fn a_sas_whose_release_finds_the_desktop_gone_suspends_before_the_next_input() {
    let t0 = Instant::now();
    let gate = Gate::default();
    let mut injector = inject::Injector::with_sink(gate.clone());
    let (mut control, challenge) = active_control(t0);
    feed_gate(&mut injector, &mut control, grant(&challenge, 1, &GOOD_SIGNATURE), t0);
    feed_gate(&mut injector, &mut control, input(InputEvent::Key { down: true, vk: 0xa2, scan: 0x1d, extended: false }), t0);
    assert_eq!(gate.inserted.borrow().len(), 1, "Ctrl went in");

    *gate.blocked.borrow_mut() = true;
    *gate.desktop_gone.borrow_mut() = true;
    let mut replies = Vec::new();
    let effect = apply_control(&mut injector, &mut control, Message::Sas, t0, &fake_verify, &mut replies);
    assert!(matches!(effect, Effect::Sas));
    let raised = std::cell::Cell::new(false);
    request_sas(&mut injector, &mut control, || Ok(None), || raised.set(true), &mut replies);
    assert_eq!(codes(&replies), ["desktop_unavailable"]);
    assert!(!control.desktop_available, "suspended on the spot");
    assert!(!raised.get(), "no SAS while the desktop is unavailable");
    let sends = *gate.sends.borrow();
    let mut replies = Vec::new();
    apply_control(&mut injector, &mut control, input(InputEvent::Text { text: "y".into() }), t0, &fake_verify, &mut replies);
    assert_eq!(*gate.sends.borrow(), sends, "no injection was attempted");
    assert!(replies.is_empty(), "the outage was already reported: {replies:?}");
}

#[test]
fn a_pending_desktop_loss_is_settled_before_the_next_message() {
    let t0 = Instant::now();
    let gate = Gate::default();
    let mut injector = inject::Injector::with_sink(gate.clone());
    let (mut control, challenge) = active_control(t0);
    feed_gate(&mut injector, &mut control, grant(&challenge, 1, &GOOD_SIGNATURE), t0);
    feed_gate(&mut injector, &mut control, input(InputEvent::Key { down: true, vk: 0x41, scan: 0x1e, extended: false }), t0);
    // A release outside message dispatch meets a lost desktop.
    *gate.blocked.borrow_mut() = true;
    *gate.desktop_gone.borrow_mut() = true;
    injector.release_all();
    let sends = *gate.sends.borrow();
    let replies = feed_gate(&mut injector, &mut control, input(InputEvent::PointerMove { x: 1, y: 1 }), t0);
    assert_eq!(codes(&replies), ["desktop_unavailable"]);
    assert_eq!(*gate.sends.borrow(), sends, "the move was never attempted");
}

#[test]
fn a_sas_with_the_desktop_attached_releases_and_raises() {
    let t0 = Instant::now();
    let mut injector = inject::Injector::with_sink(Recorder::default());
    let (mut control, _) = active_control(t0);
    let raised = std::cell::Cell::new(false);
    let mut replies = Vec::new();
    request_sas(&mut injector, &mut control, || Ok(None), || raised.set(true), &mut replies);
    assert!(raised.get());
    assert!(replies.is_empty(), "{replies:?}");
    let raised = std::cell::Cell::new(false);
    request_sas(&mut injector, &mut control, || Ok(Some(0)), || raised.set(true), &mut replies);
    assert!(!raised.get());
    assert_eq!(codes(&replies), ["sas_disabled_by_policy"]);
}

#[test]
fn the_helper_takes_exactly_one_well_formed_token() {
    let token = "ab".repeat(crate::security::SHUTDOWN_TOKEN_HEX / 2);
    assert_eq!(parse_helper_args(&[token.clone()]), Some(token.as_str()));
    assert_eq!(parse_helper_args(&[]), None);
    assert_eq!(parse_helper_args(&[token.clone(), "1234".into()]), None, "the retired pid argument");
    assert_eq!(parse_helper_args(&["AB".repeat(crate::security::SHUTDOWN_TOKEN_HEX / 2)]), None);
    assert_eq!(parse_helper_args(&["ab".into()]), None);
}

#[test]
fn inactive_gate_admits_only_in_place_releases_of_held_input() {
    let sink = Recorder::default();
    let mut injector = inject::Injector::with_sink(sink.clone());
    let mut control = Control::new(vec![0x33; 16], vec![KEY]);
    let now = Instant::now();
    let left = protocol::PointerButton::Left;

    // Inactive: nothing that moves, presses, scrolls, or types gets through.
    for event in [
        InputEvent::PointerMove { x: 5, y: 5 },
        InputEvent::PointerButton { button: left, down: true, x: 5, y: 5 },
        InputEvent::PointerWheel { x: 5, y: 5, dx: 0, dy: 1 },
        InputEvent::Key { down: true, vk: 0x41, scan: 0x1e, extended: false },
        InputEvent::Text { text: "x".into() },
    ] {
        let (_, replies) = feed(&mut injector, &mut control, input(event), now);
        assert!(replies.is_empty(), "an inactive connection is not told about grants");
    }
    // Inactive releases of input this connection never pressed: no-ops.
    feed(&mut injector, &mut control, input(InputEvent::PointerButton { button: left, down: false, x: 9, y: 9 }), now);
    feed(&mut injector, &mut control, input(InputEvent::Key { down: false, vk: 0x5B, scan: 0x5b, extended: true }), now);
    assert!(sink.0.borrow().is_empty(), "inactive client injected nothing");

    // A press this connection still holds (as if left down when control
    // lapsed) is released in place: the client's coordinates are ignored
    // and the pointer does not move.
    injector.pointer_button(left, true, 1, 1);
    sink.0.borrow_mut().clear();
    feed(&mut injector, &mut control, input(InputEvent::PointerButton { button: left, down: false, x: 30_000, y: -30_000 }), now);
    let sent = std::mem::take(&mut *sink.0.borrow_mut());
    assert_eq!(sent.len(), 1);
    let mi = unsafe { sent[0].Anonymous.mi };
    assert_eq!(mi.dwFlags, MOUSEEVENTF_LEFTUP, "release only: no MOVE/ABSOLUTE");
    assert_eq!((mi.dx, mi.dy), (0, 0));

    // A second release of the same button is untracked now: a no-op.
    feed(&mut injector, &mut control, input(InputEvent::PointerButton { button: left, down: false, x: 0, y: 0 }), now);
    drop(injector);
    assert!(sink.0.borrow().is_empty());
}

#[test]
fn out_of_order_or_wrong_version_opening_is_rejected() {
    let st = state();
    let step = Handshake::new().advance(&mut Vec::new(), &st, "Default", Message::ClientAuth { mac: "x".into() });
    assert!(matches!(step, HandshakeStep::Fail));
    let step =
        Handshake::new().advance(&mut Vec::new(), &st, "Default", Message::ClientHello { protocol: PROTOCOL_VERSION - 1, client_nonce: generate_nonce() });
    assert!(matches!(step, HandshakeStep::Fail));
    let step = Handshake::new().advance(&mut Vec::new(), &st, "Default", Message::ClientHello { protocol: PROTOCOL_VERSION, client_nonce: "short".into() });
    assert!(matches!(step, HandshakeStep::Fail));
}
