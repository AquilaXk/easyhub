//! End-to-end encrypted sessions between the desktop and a phone in both carrier forms, the transport session, sealed claims and
//! web-push keys.

use easyhub_remote::e2ee::*;

#[test]
fn rust_sessions_round_trip_and_reject_replay() {
    let server_identity = ServerIdentity::generate();
    let reloaded = ServerIdentity::from_json(&server_identity.to_json()).unwrap();
    assert_eq!(reloaded.server_public_key, server_identity.server_public_key);
    for binary in [true, false] {
        let challenge = Challenge::create(&["binaryFrames", "deflate", "mediaE2ee"]);
        let (hello, mut phone) = create_client_handshake(&reloaded.pairing(), &challenge, Default::default()).unwrap();
        let mut pc = accept_client_hello(&reloaded, &challenge, &hello).unwrap();
        let small = br#"{"jsonrpc":"2.0","id":1}"#.to_vec();
        let big = serde_json::to_vec(&serde_json::json!({"text": "x".repeat(4000)})).unwrap();
        for payload in [&small, &big] {
            let sealed = pc.seal(payload, binary).unwrap();
            let bytes;
            let text;
            let wire = match &sealed {
                Sealed::Binary(b) => {
                    bytes = b.clone();
                    Wire::Binary(&bytes)
                }
                Sealed::Text(t) => {
                    text = t.clone();
                    Wire::Text(&text)
                }
            };
            assert_eq!(&phone.open(wire).unwrap(), payload);
            assert_eq!(phone.open(wire).err(), Some(E2eeError::Replay));
        }
    }
}

#[test]
fn transport_session_negotiates_confirms_and_separates_domains() {
    let identity = ServerIdentity::generate();
    let challenge = Challenge::create(&["binaryFrames", "transportWebrtc"]);
    let options = ClientHandshakeOptions { transport: true, ..Default::default() };
    let (hello, mut phone) = create_client_handshake(&identity.pairing(), &challenge, options).unwrap();
    let mut pc = accept_client_hello(&identity, &challenge, &hello).unwrap();
    assert!(pc.transport_enabled() && phone.transport_enabled());
    // Nothing is sent before the server's transcript is confirmed.
    assert_eq!(phone.seal(b"{}", true).err(), Some(E2eeError::Unconfirmed));
    let ready = serde_json::json!({"type":"e2ee-ready","transcript":pc.handshake_confirmation().unwrap()});
    let Sealed::Binary(ready_box) = pc.seal(ready.to_string().as_bytes(), true).unwrap() else { panic!() };
    phone.open(Wire::Binary(&ready_box)).unwrap();
    assert_eq!(phone.confirm_handshake(&serde_json::json!({"type":"e2ee-ready","transcript":"forged"})).err(), Some(E2eeError::TranscriptMismatch));
    phone.confirm_handshake(&ready).unwrap();
    phone.seal(b"{}", true).unwrap();

    let lane = ControlLane::direct(1, "conn-a").unwrap();
    assert!(pc.seal_control(b"{}", &lane).is_err(), "unregistered lane");
    for side in [&mut pc, &mut phone] {
        side.register_control_lane(&lane).unwrap();
    }
    let boxed = pc.seal_control(br#"{"t":"ack"}"#, &lane).unwrap();
    assert_eq!(phone.open_control(&boxed, &lane).unwrap(), ControlOpen::Fresh { sequence: 1, value: br#"{"t":"ack"}"#.to_vec() });
    assert_eq!(phone.open_control(&boxed, &lane).unwrap(), ControlOpen::Stale { sequence: 1 });
    let other = ControlLane::direct(2, "conn-b").unwrap();
    phone.register_control_lane(&other).unwrap();
    assert!(phone.open_control(&boxed, &other).is_err(), "a box opens only on the lane it was sealed for");
    phone.retire_control_lane(&other).unwrap();
    assert!(phone.register_control_lane(&other).is_err(), "a retired epoch never returns");
    // An app box does not open as control, and the oversize bound holds before a sequence is spent.
    assert!(pc.seal(&vec![b'a'; 1024 * 1024 + 1], true).is_err());
}

#[test]
fn a_hello_with_a_wrong_proof_or_for_another_challenge_is_refused() {
    let identity = ServerIdentity::generate();
    let challenge = Challenge::create(&["binaryFrames"]);
    let (hello, _) = create_client_handshake(&identity.pairing(), &challenge, Default::default()).unwrap();
    assert!(accept_client_hello(&identity, &challenge, &hello).is_ok());
    let mut forged = hello.clone();
    forged["proof"] = serde_json::json!("A".repeat(43));
    assert_eq!(accept_client_hello(&identity, &challenge, &forged).err(), Some(E2eeError::Auth));
    let other = Challenge::create(&["binaryFrames"]);
    assert_eq!(accept_client_hello(&identity, &other, &hello).err(), Some(E2eeError::Auth));
    let stranger = ServerIdentity::generate();
    assert_eq!(accept_client_hello(&stranger, &challenge, &hello).err(), Some(E2eeError::Auth));
}

#[test]
fn a_sealed_pairing_opens_only_with_the_claim_key_it_was_sealed_for() {
    let identity = ServerIdentity::generate();
    let pair = generate_claim_key_pair();
    let sealed = seal_pairing(&identity.pairing(), &pair.public_key).unwrap();
    assert_eq!(open_sealed_pairing(&sealed, &pair), Some(identity.pairing()));
    assert_eq!(open_sealed_pairing(&sealed, &generate_claim_key_pair()), None);
    assert!(seal_pairing(&identity.pairing(), "short").is_err());
}

#[test]
fn web_push_keys_open_for_their_own_endpoint_only() {
    let identity = ServerIdentity::generate();
    let keys = WebPushKeys { p256dh: "B".repeat(87), auth: "a".repeat(22) };
    let sealed = seal_web_push_keys(&identity.pairing(), "https://push.example/1", &keys).unwrap();
    assert_eq!(open_web_push_keys(&identity, "https://push.example/1", &sealed), Some(keys));
    assert!(open_web_push_keys(&identity, "https://other.invalid/", &sealed).is_none());
    assert!(open_web_push_keys(&ServerIdentity::generate(), "https://push.example/1", &sealed).is_none());
}

#[test]
fn minimum_security_mode_rejects_legacy_downgrade_and_accepts_transport() {
    let identity = ServerIdentity::generate();
    let challenge = Challenge::create(&["binaryFrames", "transportWebrtc"]);
    let (legacy_hello, _) = create_client_handshake(&identity.pairing(), &challenge, ClientHandshakeOptions::default()).unwrap();
    let policy = AcceptHelloPolicy { minimum_mode: MinimumSecurityMode::Transport };
    assert_eq!(accept_client_hello_with_policy(&identity, &challenge, &legacy_hello, policy).err(), Some(E2eeError::DowngradeRejected));

    let (transport_hello, _) =
        create_client_handshake(&identity.pairing(), &challenge, ClientHandshakeOptions { transport: true, ..Default::default() }).unwrap();
    let channel = accept_client_hello_with_policy(&identity, &challenge, &transport_hello, policy).unwrap();
    assert!(channel.transport_enabled());

    // ClientTable enforces minimum_mode and closes with the downgrade reason.
    let mut table = easyhub_remote::clients::ClientTable::default();
    table.set_minimum_mode(MinimumSecurityMode::Transport);
    let challenge_json = table.open("c1", "cred-1", &["binaryFrames", "transportWebrtc"]).unwrap();
    let table_challenge = Challenge::parse(serde_json::from_str(&challenge_json).unwrap()).unwrap();
    let (table_legacy_hello, _) = create_client_handshake(&identity.pairing(), &table_challenge, ClientHandshakeOptions::default()).unwrap();
    let routing = serde_json::Map::new();
    let ready = easyhub_remote::clients::ReadyContext { host_name: "PC", routing: &routing };
    let received = table.receive(&identity, "c1", &easyhub_remote::leg::frame::Payload::Text(table_legacy_hello.to_string()), &ready);
    assert!(matches!(received, easyhub_remote::clients::Received::Close("relay encryption mode downgraded")));
}

#[test]
fn verify_transcript_option_checks_ready_transcript_without_transport_opt_in() {
    let identity = ServerIdentity::generate();
    let challenge = Challenge::create(&["binaryFrames", "transportWebrtc"]);
    let (hello, mut phone) =
        create_client_handshake(&identity.pairing(), &challenge, ClientHandshakeOptions { transport: false, verify_transcript: true, ..Default::default() })
            .unwrap();
    assert!(!phone.transport_enabled());
    let pc = accept_client_hello(&identity, &challenge, &hello).unwrap();
    assert!(!pc.transport_enabled());
    // Unconfirmed until transcript is checked.
    assert_eq!(phone.seal(b"{}", true).err(), Some(E2eeError::Unconfirmed));
    // Missing or tampered transcript must be rejected.
    assert_eq!(phone.confirm_handshake(&serde_json::json!({"type":"e2ee-ready"})).err(), Some(E2eeError::TranscriptMismatch));
    assert_eq!(phone.confirm_handshake(&serde_json::json!({"type":"e2ee-ready","transcript":"tampered"})).err(), Some(E2eeError::TranscriptMismatch));
    // Matching transcript confirms the channel.
    let ready = serde_json::json!({"type":"e2ee-ready","transcript":pc.handshake_confirmation().unwrap()});
    phone.confirm_handshake(&ready).unwrap();
    assert!(phone.seal(b"{}", true).is_ok());
}

#[test]
fn pre_decrypt_and_control_and_sealed_bounds_fail_closed() {
    let identity = ServerIdentity::generate();
    // 1. Control lane bounds (seal & open), without advancing sequence on rejection.
    let challenge = Challenge::create(&["binaryFrames", "transportWebrtc"]);
    let (hello, mut phone) =
        create_client_handshake(&identity.pairing(), &challenge, ClientHandshakeOptions { transport: true, ..Default::default() }).unwrap();
    let mut pc = accept_client_hello(&identity, &challenge, &hello).unwrap();
    phone.confirm_handshake(&serde_json::json!({"type":"e2ee-ready","transcript":pc.handshake_confirmation().unwrap()})).unwrap();
    let relay = ControlLane::Relay;
    assert_eq!(pc.seal_control(&vec![b'x'; CONTROL_MAX_PLAINTEXT_BYTES + 1], &relay).err(), Some(E2eeError::TooLarge));
    let valid_ctl = pc.seal_control(br#"{"t":"ping"}"#, &relay).unwrap();
    assert_eq!(phone.open_control(&valid_ctl, &relay).unwrap(), ControlOpen::Fresh { sequence: 1, value: br#"{"t":"ping"}"#.to_vec() });
    assert_eq!(phone.open_control(&vec![0u8; CONTROL_MAX_BOX_BYTES + 1], &relay).err(), Some(E2eeError::TooLarge));

    // 2. Legacy receive pre-decrypt length bounds (binary & text).
    let legacy_challenge = Challenge::create(&["binaryFrames"]);
    let (legacy_hello, _) = create_client_handshake(&identity.pairing(), &legacy_challenge, Default::default()).unwrap();
    let mut legacy_pc = accept_client_hello(&identity, &legacy_challenge, &legacy_hello).unwrap();
    let oversize_bin = vec![0u8; LEGACY_MAX_BOX_BYTES + 1];
    assert_eq!(legacy_pc.open(Wire::Binary(&oversize_bin)).err(), Some(E2eeError::TooLarge));
    let oversize_text = format!(
        r#"{{"type":"e2ee-box","version":1,"sequence":1,"nonce":"AAAAAAAAAAAAAAAA","ciphertext":"{}"}}"#,
        "A".repeat((LEGACY_MAX_CIPHERTEXT_BYTES * 4).div_ceil(3) + 4)
    );
    assert_eq!(legacy_pc.open(Wire::Text(&oversize_text)).err(), Some(E2eeError::TooLarge));

    // 3. Sealed box pre-decrypt ciphertext length caps.
    let pair = generate_claim_key_pair();
    let mut pairing_box = seal_pairing(&identity.pairing(), &pair.public_key).unwrap();
    pairing_box.ciphertext = "A".repeat(MAX_SEALED_BOX_CIPHERTEXT_B64_LEN + 4);
    assert_eq!(open_sealed_pairing(&pairing_box, &pair), None);

    let keys = WebPushKeys { p256dh: "B".repeat(87), auth: "a".repeat(22) };
    let mut push_box = seal_web_push_keys(&identity.pairing(), "https://push.example/1", &keys).unwrap();
    push_box.ciphertext = "A".repeat(MAX_SEALED_BOX_CIPHERTEXT_B64_LEN + 4);
    assert_eq!(open_web_push_keys(&identity, "https://push.example/1", &push_box), None);
}
