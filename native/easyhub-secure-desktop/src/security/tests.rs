use std::time::{Duration, Instant};

use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD},
};

use super::*;

#[test]
fn generated_secrets_are_32_bytes_and_unique() {
    let a = generate_secret();
    let b = generate_secret();
    assert_ne!(a, b);
    assert_eq!(BASE64.decode(a).unwrap().len(), SECRET_BYTES);
}

#[test]
fn secret_comparison_is_exact() {
    let secret = generate_secret();
    assert!(secret_matches(&secret, &secret.clone()));
    assert!(!secret_matches(&secret, &generate_secret()));
    assert!(!secret_matches("abc", "abcd"));
    assert!(!secret_matches("abc", "abd"));
    assert!(secret_matches("", ""));
}

#[test]
fn only_plain_sids_are_accepted() {
    for good in ["S-1-5-18", "S-1-5-32-544", "S-1-5-21-1004336348-1177238915-682003330-512"] {
        assert!(is_sid_literal(good), "expected {good:?} to be a SID");
    }
    for bad in ["", "S-1", "X-1-5-18", "S-2-5-18", "S-1-5-", "S-1-5-18 )(A;;GA;;;WD", "S-1-5-abc", "S-1-5-18;"] {
        assert!(!is_sid_literal(bad), "expected {bad:?} to be rejected");
    }
}

#[test]
fn sddl_embeds_only_validated_sids() {
    let sid = "S-1-5-21-1-2-3-1001";
    assert_eq!(pipe_sddl(sid).unwrap(), "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;S-1-5-21-1-2-3-1001)S:(ML;;NWNRNX;;;ME)");
    assert_eq!(state_file_sddl(sid).unwrap(), "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FR;;;S-1-5-21-1-2-3-1001)");
    // A malformed SID yields no SDDL rather than an injectable string.
    assert!(pipe_sddl("S-1-5-18)(A;;GA;;;WD").is_none());
    assert!(state_file_sddl("not-a-sid").is_none());
    assert!(service_sddl("bad").is_none());
    let service = service_sddl(sid).unwrap();
    assert!(service.ends_with("(A;;RPWPLCRC;;;S-1-5-21-1-2-3-1001)"));
    assert!(service.contains("(A;;CCLCSWRPWPDTLOCRRC;;;SY)"));
}

#[test]
fn install_path_sddls_lock_out_user_writes_and_label_the_pipe() {
    let sid = "S-1-5-21-1-2-3-1001";
    // The directory is owned by Administrators, protected, and the user is
    // granted only read+execute (never write/delete).
    let dir = state_dir_sddl(sid).unwrap();
    assert!(dir.starts_with("O:BAG:SYD:P("));
    assert!(dir.contains(&format!("(A;OICI;{USER_READ_EXECUTE};;;{sid})")));
    assert!(!dir.contains("FA;;;S-1-5-21")); // user never gets full access
    // Same posture on the copied binary.
    let bin = binary_sddl(sid).unwrap();
    assert!(bin.starts_with("O:BAG:SYD:P("));
    assert!(bin.ends_with(&format!("(A;;{USER_READ_EXECUTE};;;{sid})")));
    // The pipe carries a Medium mandatory label that blocks low-IL clients.
    assert!(pipe_sddl(sid).unwrap().ends_with("S:(ML;;NWNRNX;;;ME)"));
    // Malformed SIDs still yield nothing for the new builders.
    assert!(state_dir_sddl("nope").is_none());
    assert!(binary_sddl("S-1-5-18)(x").is_none());
}

#[test]
fn trusted_path_and_system_predicates() {
    assert!(is_system_sid("S-1-5-18"));
    assert!(is_system_sid("s-1-5-18"));
    assert!(!is_system_sid("S-1-5-32-544"));

    assert!(is_trusted_path_sid("S-1-5-18"));
    assert!(is_trusted_path_sid("S-1-5-32-544"));
    assert!(is_trusted_path_sid("S-1-3-0"));
    assert!(!is_trusted_path_sid("S-1-5-21-1-2-3-1001")); // a normal user
    assert!(!is_trusted_path_sid("S-1-1-0")); // Everyone

    // On a DIRECTORY, create-file/create-subdir are benign (the user may
    // create siblings under %ProgramData% without touching our element);
    // delete/write-dac/own/generic-write are not.
    assert!(!mask_can_modify_path(0x0000_0002, PathKind::Directory)); // FILE_ADD_FILE
    assert!(!mask_can_modify_path(0x0000_0004, PathKind::Directory)); // FILE_ADD_SUBDIRECTORY
    assert!(mask_can_modify_path(0x0001_0000, PathKind::Directory)); // DELETE
    assert!(mask_can_modify_path(0x0000_0040, PathKind::Directory)); // FILE_DELETE_CHILD
    assert!(mask_can_modify_path(0x0004_0000, PathKind::Directory)); // WRITE_DAC
    assert!(mask_can_modify_path(0x1000_0000, PathKind::Directory)); // GENERIC_ALL
    assert!(mask_can_modify_path(0x4000_0000, PathKind::Directory)); // GENERIC_WRITE

    // On a FILE, the SAME bits 0x02/0x04 are FILE_WRITE_DATA /
    // FILE_APPEND_DATA — content modification, so they MUST be rejected.
    // This is the P1 fix: an admin-owned exe writable by users must fail.
    assert!(mask_can_modify_path(0x0000_0002, PathKind::File)); // FILE_WRITE_DATA
    assert!(mask_can_modify_path(0x0000_0004, PathKind::File)); // FILE_APPEND_DATA
    assert!(mask_can_modify_path(0x0001_0000, PathKind::File)); // DELETE
    assert!(mask_can_modify_path(0x0004_0000, PathKind::File)); // WRITE_DAC
    assert!(mask_can_modify_path(0x4000_0000, PathKind::File)); // GENERIC_WRITE
    assert!(mask_can_modify_path(0x1000_0000, PathKind::File)); // GENERIC_ALL
    // FILE_DELETE_CHILD is meaningless on a file and not treated as modify.
    assert!(!mask_can_modify_path(0x0000_0040, PathKind::File));
    // Pure read/execute never counts as modify for either kind.
    assert!(!mask_can_modify_path(0x0012_00a9, PathKind::File)); // FILE_GENERIC_READ|EXECUTE
    assert!(!mask_can_modify_path(0x0012_00a9, PathKind::Directory));
}

#[test]
fn ace_types_classify_allow_deny_and_fail_closed() {
    // Plain allow is parsed; deny-family is skipped.
    assert_eq!(classify_ace_type(0x00), AceClass::Allow);
    assert_eq!(classify_ace_type(0x01), AceClass::Deny); // ACCESS_DENIED
    assert_eq!(classify_ace_type(0x06), AceClass::Deny); // ACCESS_DENIED_OBJECT
    assert_eq!(classify_ace_type(0x0A), AceClass::Deny); // DENIED_CALLBACK
    assert_eq!(classify_ace_type(0x0C), AceClass::Deny); // DENIED_CALLBACK_OBJECT
    // Object/callback ALLOW aces and unknown types fail closed: the SID is
    // not at the plain offset, so they must not be silently ignored.
    assert_eq!(classify_ace_type(0x05), AceClass::Unsupported); // ALLOWED_OBJECT
    assert_eq!(classify_ace_type(0x09), AceClass::Unsupported); // ALLOWED_CALLBACK
    assert_eq!(classify_ace_type(0x0B), AceClass::Unsupported); // ALLOWED_CALLBACK_OBJECT
    assert_eq!(classify_ace_type(0x11), AceClass::Unsupported); // SYSTEM_AUDIT etc.
}

#[test]
fn only_the_inherit_only_flag_stops_an_ace_controlling_access() {
    const OBJECT_INHERIT: u8 = 0x01;
    const CONTAINER_INHERIT: u8 = 0x02;
    const NO_PROPAGATE_INHERIT: u8 = 0x04;
    const INHERITED: u8 = 0x10;
    // Effective ACEs: this object, with or without inheritance flags, and
    // inherited copies that are not inherit-only.
    for flags in [
        0x00,
        OBJECT_INHERIT,
        CONTAINER_INHERIT,
        OBJECT_INHERIT | CONTAINER_INHERIT,
        OBJECT_INHERIT | NO_PROPAGATE_INHERIT,
        INHERITED,
        CONTAINER_INHERIT | INHERITED,
        OBJECT_INHERIT | CONTAINER_INHERIT | INHERITED,
    ] {
        assert!(ace_controls_access(flags), "flags {flags:#04x} are effective");
    }
    // Inherit-only (stock `C:\`: OI|CI|IO = 0x0B), inherited or not, with
    // any propagation flags, and bare `IO`.
    for flags in [
        INHERIT_ONLY_ACE,
        OBJECT_INHERIT | CONTAINER_INHERIT | INHERIT_ONLY_ACE,
        OBJECT_INHERIT | CONTAINER_INHERIT | INHERIT_ONLY_ACE | INHERITED,
        CONTAINER_INHERIT | NO_PROPAGATE_INHERIT | INHERIT_ONLY_ACE,
        INHERIT_ONLY_ACE | INHERITED,
    ] {
        assert!(!ace_controls_access(flags), "flags {flags:#04x} are inherit-only");
    }
    assert_eq!(OBJECT_INHERIT | CONTAINER_INHERIT | INHERIT_ONLY_ACE, 0x0B);
}

#[test]
fn challenge_response_tags_match_only_with_the_shared_secret() {
    let secret = generate_secret();
    let client_nonce = decode_nonce(&generate_nonce()).unwrap();
    let server_nonce = decode_nonce(&generate_nonce()).unwrap();

    // Both parties holding the same secret and nonces agree on each tag.
    let server_tag = server_auth_tag(&secret, &client_nonce, &server_nonce);
    assert!(secret_matches(&server_tag, &server_auth_tag(&secret, &client_nonce, &server_nonce)));
    let client_tag = client_auth_tag(&secret, &server_nonce, &client_nonce);
    assert!(secret_matches(&client_tag, &client_auth_tag(&secret, &server_nonce, &client_nonce)));

    // The server's tag and the client's tag are not interchangeable: a
    // captured server tag cannot be replayed as the client's reply.
    assert!(!secret_matches(&server_tag, &client_tag));

    // A party without the real secret computes a different (useless) tag.
    let wrong = generate_secret();
    assert!(!secret_matches(&server_tag, &server_auth_tag(&wrong, &client_nonce, &server_nonce)));
    assert!(!secret_matches(&client_tag, &client_auth_tag(&wrong, &server_nonce, &client_nonce)));

    // Changing either nonce changes the tag (no fixed-nonce replay).
    let other_nonce = decode_nonce(&generate_nonce()).unwrap();
    assert!(!secret_matches(&server_tag, &server_auth_tag(&secret, &client_nonce, &other_nonce)));
}

#[test]
fn shutdown_tokens_are_fresh_hex_and_validated_strictly() {
    let a = generate_shutdown_token();
    let b = generate_shutdown_token();
    assert!(is_shutdown_token(&a) && is_shutdown_token(&b));
    assert_ne!(a, b);
    assert!(!is_shutdown_token(""));
    assert!(!is_shutdown_token(&a[1..]));
    assert!(!is_shutdown_token(&a.to_uppercase().replace(|c: char| c.is_ascii_digit(), "A")));
    assert!(!is_shutdown_token(&format!("{}\\", &a[1..])), "no path separators");
    let (stop, ack) = crate::paths::shutdown_event_names(&a);
    assert!(stop.starts_with(r"Global\") && ack.starts_with(r"Global\"));
    assert_ne!(stop, ack);
    assert!(stop.ends_with(&a) && ack.ends_with(&a));
}

/// Known-answer vector computed independently (Python `hmac`), shared with
/// the TypeScript client test so both sides provably agree on the wire.
#[test]
fn auth_tags_match_the_shared_known_answer_vector() {
    let key_bytes: Vec<u8> = (0u8..32).collect();
    let key_b64 = BASE64.encode(&key_bytes);
    let secret = key_b64.as_str();
    let client_nonce = [0xAAu8; NONCE_BYTES];
    let server_nonce = [0xBBu8; NONCE_BYTES];
    assert_eq!(server_auth_tag(secret, &client_nonce, &server_nonce), "dEuYYaY1byiY4cjlZ7augOQsK58KQpWFOJEHJbvkvPI=");
    assert_eq!(client_auth_tag(secret, &server_nonce, &client_nonce), "u6+CvqeI2faMMsAAXKRZ0rlEFHvLJi8d+7lKZq13vYQ=");
}

#[test]
fn nonces_decode_only_at_the_exact_length() {
    let good = generate_nonce();
    assert_eq!(decode_nonce(&good).unwrap().len(), NONCE_BYTES);
    assert!(decode_nonce("").is_none());
    assert!(decode_nonce("not-base64!!").is_none());
    // A valid base64 of the wrong length is rejected.
    assert!(decode_nonce(&BASE64.encode([0u8; NONCE_BYTES + 1])).is_none());
}

#[test]
fn install_state_round_trips_and_validates() {
    let state = InstallState::new("0.1.0", "S-1-5-21-1-2-3-1001", crate::paths::PIPE_NAME, 123);
    let json = state.to_json();
    let parsed = InstallState::from_json(&json).expect("round trip");
    assert_eq!(parsed, state);
    assert!(InstallState::from_json("{}").is_err());
}

/// A valid controller key made distinct by `fill` (two leading body bytes),
/// so more than 256 distinct keys can be generated for the cap test.
fn a_key(fill: u16) -> String {
    let mut body = [7u8; 64];
    body[0] = (fill >> 8) as u8;
    body[1] = fill as u8;
    URL_SAFE_NO_PAD.encode([&[4u8][..], &body[..]].concat())
}

#[test]
fn install_state_enrolls_only_valid_controller_keys() {
    let key = a_key(7);
    let state = InstallState::new("0.1.0", "S-1-5-18", crate::paths::PIPE_NAME, 0).with_controller_keys(std::slice::from_ref(&key)).unwrap();
    let parsed = InstallState::from_json(&state.to_json()).unwrap();
    assert_eq!(parsed.controller_keys_bytes()[0][0], 4);
    assert!(parsed.is_key_enrolled(&key));
    // A state without a key still parses (the helper then refuses control),
    // and no key field is written at all.
    let bare = InstallState::new("0.1.0", "S-1-5-18", crate::paths::PIPE_NAME, 0);
    assert!(!bare.to_json().contains("controllerKey"));
    assert!(InstallState::from_json(&bare.to_json()).unwrap().controller_keys_bytes().is_empty());
    // Compressed points, wrong lengths and non-base64url are refused.
    let compressed = URL_SAFE_NO_PAD.encode([&[2u8][..], &[7u8; 64][..]].concat());
    for bad in [compressed.as_str(), "AAAA", "not base64!"] {
        assert!(InstallState::new("0.1.0", "S-1-5-18", "p", 0).with_controller_keys(&[bad.to_string()]).is_err());
        let mut forged = bare.clone();
        forged.controller_keys = vec![bad.to_string()];
        assert!(InstallState::from_json(&forged.to_json()).is_err());
    }
}

#[test]
fn enroll_is_idempotent_adds_others_and_revoke_removes_only_its_own() {
    let mut state = InstallState::new("0.1.0", "S-1-5-18", "p", 0);
    assert_eq!(state.enroll_key(&a_key(1)), Ok(true));
    assert_eq!(state.enroll_key(&a_key(1)), Ok(false), "already enrolled");
    assert_eq!(state.enroll_key(&a_key(2)), Ok(true));
    assert_eq!(state.controller_keys_bytes().len(), 2);
    assert!(state.revoke_key(&a_key(1)));
    assert!(!state.revoke_key(&a_key(1)), "already gone");
    assert!(state.is_key_enrolled(&a_key(2)) && !state.is_key_enrolled(&a_key(1)));
}

#[test]
fn delegation_is_off_until_an_elevated_opt_in_records_the_app_signer() {
    let mut state = InstallState::new("0.1.0", "S-1-5-18", "p", 0);
    // Fresh install: delegation is off and serializes to nothing (the
    // on-disk shape of a never-delegated install is unchanged).
    assert!(state.delegation.is_default());
    assert_eq!(state.delegation.authorized_signer(), None);
    assert!(!state.to_json().contains("delegation"));
    // The elevated opt-in records the authorized app signer.
    state.enable_delegation("CN=Example Publisher", "1.3.6.1.4.1.311.97.1.2.3");
    assert_eq!(state.delegation.authorized_signer(), Some(("CN=Example Publisher", "1.3.6.1.4.1.311.97.1.2.3")));
    let round = InstallState::from_json(&state.to_json()).unwrap();
    assert_eq!(round.delegation, state.delegation, "the policy round-trips");
    // A security disable stops honoring delegated requests at once, but
    // keeps the recorded identity for audit; re-enabling needs elevation.
    state.disable_delegation();
    assert_eq!(state.delegation.authorized_signer(), None, "no delegated request is honored");
    assert_eq!(state.delegation.app_subject.as_deref(), Some("CN=Example Publisher"), "identity kept for audit");
}

#[test]
fn an_install_made_before_delegation_reads_as_disabled() {
    let legacy = format!(r#"{{"schema":1,"productVersion":"0.1.0","userSid":"S-1-5-18","secret":"{}","pipeName":"p","installedAtMs":0}}"#, generate_secret());
    let parsed = InstallState::from_json(&legacy).unwrap();
    assert!(parsed.delegation.is_default() && parsed.delegation.authorized_signer().is_none());
}

#[test]
fn the_key_set_is_capped_at_the_relay_pairing_limit() {
    let mut state = InstallState::new("0.1.0", "S-1-5-18", "p", 0);
    for fill in 0..MAX_CONTROLLER_KEYS as u16 {
        state.controller_keys.push(a_key(fill));
    }
    assert_eq!(state.controller_keys.len(), MAX_CONTROLLER_KEYS);
    assert!(state.enroll_key(&a_key(MAX_CONTROLLER_KEYS as u16)).is_err(), "the cap is enforced");
}

// ---- control grants (pure) ----

const NONCE: [u8; NONCE_BYTES] = [0x11; NONCE_BYTES];

/// A book with `epoch` declared and one challenge issued at `at`.
fn book_with_challenge(epoch: u64, at: Instant) -> (GrantBook, String) {
    let mut book = GrantBook::new(NONCE.to_vec());
    book.set_epoch(epoch);
    let challenge = generate_challenge();
    book.issue(at, challenge.clone());
    (book, encode_nonce(&challenge))
}

fn signature() -> String {
    BASE64.encode([9u8; GRANT_SIGNATURE_BYTES])
}

#[test]
fn a_grant_for_an_open_challenge_and_the_current_run_goes_live_for_its_lifetime() {
    let t0 = Instant::now();
    let (mut book, challenge) = book_with_challenge(4, t0);
    let mut signed = Vec::new();
    let at = t0 + Duration::from_millis(300);
    let result = book.accept(at, &challenge, 4, &signature(), |payload, _| {
        signed = payload.to_vec();
        true
    });
    assert_eq!(result, Ok(()));
    assert_eq!(signed, grant_payload(&NONCE, &decode_nonce(&challenge).unwrap(), 4));
    // Live from the challenge's issue time, not from receipt.
    assert!(book.live(t0 + GRANT_LIFETIME - Duration::from_millis(1)));
    assert!(!book.live(t0 + GRANT_LIFETIME));
}

#[test]
fn a_bad_signature_is_refused_and_consumes_the_challenge() {
    let t0 = Instant::now();
    let (mut book, challenge) = book_with_challenge(1, t0);
    assert_eq!(book.accept(t0, &challenge, 1, &signature(), |_, _| false), Err(GrantRefusal::BadSignature));
    assert!(!book.live(t0));
    // The same challenge cannot be tried again, even with a good signature.
    assert_eq!(book.accept(t0, &challenge, 1, &signature(), |_, _| true), Err(GrantRefusal::UnknownChallenge));
}

#[test]
fn an_expired_challenge_is_refused() {
    let t0 = Instant::now();
    let (mut book, challenge) = book_with_challenge(1, t0);
    let late = t0 + GRANT_LIFETIME + Duration::from_millis(1);
    assert_eq!(book.accept(late, &challenge, 1, &signature(), |_, _| true), Err(GrantRefusal::Expired));
    assert!(!book.live(late));
    // At exactly the lifetime it is still accepted (and lapses at once).
    let (mut edge, challenge) = book_with_challenge(1, t0);
    assert_eq!(edge.accept(t0 + GRANT_LIFETIME, &challenge, 1, &signature(), |_, _| true), Ok(()));
}

#[test]
fn a_challenge_from_another_connection_or_a_forged_one_is_unknown() {
    let t0 = Instant::now();
    let (mut book, _) = book_with_challenge(1, t0);
    let (_, other_connection) = book_with_challenge(1, t0);
    assert_eq!(book.accept(t0, &other_connection, 1, &signature(), |_, _| true), Err(GrantRefusal::UnknownChallenge));
    assert_eq!(book.accept(t0, "short", 1, &signature(), |_, _| true), Err(GrantRefusal::Malformed));
}

#[test]
fn the_signed_payload_binds_the_connection_nonce() {
    // A signature over another connection's nonce does not verify here:
    // the verifier sees this connection's nonce in the payload.
    let t0 = Instant::now();
    let (mut book, challenge) = book_with_challenge(1, t0);
    let foreign = grant_payload(&[0x22; NONCE_BYTES], &decode_nonce(&challenge).unwrap(), 1);
    assert_eq!(book.accept(t0, &challenge, 1, &signature(), |payload, _| payload == foreign.as_slice()), Err(GrantRefusal::BadSignature));
}

#[test]
fn a_grant_for_another_run_or_before_any_run_is_refused_and_a_new_run_ends_the_grant() {
    let t0 = Instant::now();
    let (mut book, challenge) = book_with_challenge(5, t0);
    assert_eq!(book.accept(t0, &challenge, 4, &signature(), |_, _| true), Err(GrantRefusal::WrongEpoch));

    let mut fresh = GrantBook::new(NONCE.to_vec());
    let challenge = generate_challenge();
    fresh.issue(t0, challenge.clone());
    assert_eq!(fresh.accept(t0, &encode_nonce(&challenge), 1, &signature(), |_, _| true), Err(GrantRefusal::NoEpoch));

    let (mut live, challenge) = book_with_challenge(5, t0);
    assert_eq!(live.accept(t0, &challenge, 5, &signature(), |_, _| true), Ok(()));
    assert!(!live.set_epoch(5), "re-declaring the same run changes nothing");
    assert!(live.live(t0));
    assert!(live.set_epoch(6));
    assert!(!live.live(t0), "a new run ends the grant");
}

#[test]
fn a_replayed_grant_is_refused() {
    let t0 = Instant::now();
    let (mut book, challenge) = book_with_challenge(1, t0);
    assert_eq!(book.accept(t0, &challenge, 1, &signature(), |_, _| true), Ok(()));
    assert_eq!(book.accept(t0 + Duration::from_millis(10), &challenge, 1, &signature(), |_, _| true), Err(GrantRefusal::UnknownChallenge));
}

#[test]
fn an_accepted_grant_does_not_make_the_next_challenge_due_early() {
    let t0 = Instant::now();
    let (mut book, challenge) = book_with_challenge(1, t0);
    let answered = t0 + Duration::from_millis(200);
    assert_eq!(book.accept(answered, &challenge, 1, &signature(), |_, _| true), Ok(()));
    assert!(book.open.is_empty(), "the grant consumed the only open challenge");
    assert!(!book.needs_challenge(answered), "no new challenge right after a grant");
    assert!(!book.needs_challenge(t0 + GRANT_REFRESH - Duration::from_millis(1)));
    assert!(book.needs_challenge(t0 + GRANT_REFRESH), "due one refresh after the last issue");
    // Neither a refusal, re-declaring the same run, nor a revocation
    // restarts the cadence...
    assert_eq!(book.accept(answered, "AAAAAAAAAAAAAAAAAAAAAA==", 1, &signature(), |_, _| true), Err(GrantRefusal::UnknownChallenge));
    assert!(!book.set_epoch(1));
    book.revoke();
    assert!(!book.needs_challenge(answered));
    // ...only (re)activating control does.
    book.restart_cadence();
    assert!(book.needs_challenge(answered));
}

#[test]
fn a_new_video_run_makes_a_challenge_due_at_once() {
    let t0 = Instant::now();
    let (mut book, challenge) = book_with_challenge(1, t0);
    assert_eq!(book.accept(t0, &challenge, 1, &signature(), |_, _| true), Ok(()));
    let switched = t0 + Duration::from_millis(100);
    assert!(!book.needs_challenge(switched), "mid-cadence");
    assert!(book.set_epoch(2), "the UAC prompt starts a new run");
    assert!(!book.live(switched), "the old grant ended with the run");
    assert!(book.needs_challenge(switched), "a challenge is due at once, not at the next refresh");
    // Once issued, the cadence runs from that issue.
    let challenge = generate_challenge();
    book.issue(switched, challenge.clone());
    assert!(!book.needs_challenge(switched + GRANT_REFRESH - Duration::from_millis(1)));
    assert_eq!(book.accept(switched, &encode_nonce(&challenge), 2, &signature(), |_, _| true), Ok(()));
    assert!(book.live(switched));
}

#[test]
fn challenges_are_refreshed_on_cadence_and_expired_ones_dropped() {
    let t0 = Instant::now();
    let mut book = GrantBook::new(NONCE.to_vec());
    assert!(book.needs_challenge(t0), "none issued yet");
    book.issue(t0, generate_challenge());
    assert!(!book.needs_challenge(t0 + GRANT_REFRESH - Duration::from_millis(1)));
    assert!(book.needs_challenge(t0 + GRANT_REFRESH));
    // Issuing every refresh period never keeps more than lifetime/refresh + 1 open.
    let mut at = t0;
    for _ in 0..20 {
        at += GRANT_REFRESH;
        book.issue(at, generate_challenge());
        assert!(book.open.len() <= (GRANT_LIFETIME.as_millis() / GRANT_REFRESH.as_millis()) as usize + 1);
    }
    book.revoke();
    assert!(book.open.is_empty() && !book.live(at));
}

// ---- software SAS policy ----

#[test]
fn sas_policy_never_overrides_an_administrator() {
    assert_eq!(sas_policy(None), SasPolicy::EnableTemporarily);
    assert_eq!(sas_policy(Some(1)), SasPolicy::Allowed);
    assert_eq!(sas_policy(Some(3)), SasPolicy::Allowed);
    assert_eq!(sas_policy(Some(0)), SasPolicy::DisabledByPolicy);
    assert_eq!(sas_policy(Some(2)), SasPolicy::DisabledByPolicy, "Ease of Access only excludes services");
    assert_eq!(sas_policy(Some(99)), SasPolicy::DisabledByPolicy);
}

/// An in-memory registry value and marker file, with an operation log.
#[derive(Default)]
struct FakeRegistry {
    value: Option<u32>,
    marker: Option<String>,
    ops: Vec<String>,
    fail_delete: bool,
}

impl SasPolicyStore for FakeRegistry {
    fn value(&mut self) -> Result<Option<u32>, String> {
        Ok(self.value)
    }
    fn set_value(&mut self, data: u32) -> Result<(), String> {
        assert!(self.marker.is_some(), "the marker is written before the value");
        self.ops.push(format!("set {data}"));
        self.value = Some(data);
        Ok(())
    }
    fn delete_value(&mut self) -> Result<(), String> {
        if self.fail_delete {
            return Err("access denied".into());
        }
        self.ops.push("delete".into());
        self.value = None;
        Ok(())
    }
    fn marker(&mut self) -> Result<Option<String>, String> {
        Ok(self.marker.clone())
    }
    fn write_marker(&mut self, text: &str) -> Result<(), String> {
        self.ops.push("mark".into());
        self.marker = Some(text.into());
        Ok(())
    }
    fn clear_marker(&mut self) -> Result<(), String> {
        self.ops.push("unmark".into());
        self.marker = None;
        Ok(())
    }
}

#[test]
fn an_absent_value_is_set_under_a_marker_and_removed_after_the_sas() {
    let registry = std::cell::RefCell::new(FakeRegistry::default());
    let sent = send_sas_under_policy(&mut RegistryCell(&registry), || {
        assert_eq!(registry.borrow().value, Some(1), "services are allowed during the call");
        Ok(())
    });
    assert_eq!(sent, Ok(SasSent::Temporarily(Ok(SasCleanup::Removed))));
    let registry = registry.into_inner();
    assert_eq!(registry.ops, ["mark", "set 1", "delete", "unmark"]);
    assert_eq!((registry.value, registry.marker), (None, None), "the machine is left as it was");
}

#[test]
fn a_pre_existing_value_is_never_written_or_removed() {
    for existing in [1, 3] {
        let mut registry = FakeRegistry { value: Some(existing), ..Default::default() };
        assert_eq!(send_sas_under_policy(&mut registry, || Ok(())), Ok(SasSent::AsConfigured));
        assert!(registry.ops.is_empty());
        assert_eq!(registry.value, Some(existing));
    }
    for excluded in [0, 2, 99] {
        let mut registry = FakeRegistry { value: Some(excluded), ..Default::default() };
        let mut called = false;
        let result = send_sas_under_policy(&mut registry, || {
            called = true;
            Ok(())
        });
        assert!(result.unwrap_err().starts_with("sas_disabled_by_policy"));
        assert!(!called && registry.ops.is_empty());
        assert_eq!(registry.value, Some(excluded));
    }
}

#[test]
fn an_administrator_change_between_set_and_delete_is_left_alone() {
    // The SAS call stands in for the window in which an admin acts.
    for (admin, left) in [(Some(0), Some(0)), (Some(3), Some(3)), (None, None)] {
        let registry = std::cell::RefCell::new(FakeRegistry::default());
        let mut store = RegistryCell(&registry);
        let sent = send_sas_under_policy(&mut store, || {
            registry.borrow_mut().value = admin;
            Ok(())
        });
        assert_eq!(sent, Ok(SasSent::Temporarily(Ok(SasCleanup::LeftAlone(left)))));
        let registry = registry.into_inner();
        assert_eq!(registry.value, admin, "the administrator's change survives");
        assert_eq!(registry.marker, None, "our marker is cleared");
        assert!(!registry.ops.contains(&"delete".to_string()));
    }
}

/// Lets the `send` closure reach the same fake the policy code drives.
struct RegistryCell<'a>(&'a std::cell::RefCell<FakeRegistry>);

impl SasPolicyStore for RegistryCell<'_> {
    fn value(&mut self) -> Result<Option<u32>, String> {
        self.0.borrow_mut().value()
    }
    fn set_value(&mut self, data: u32) -> Result<(), String> {
        self.0.borrow_mut().set_value(data)
    }
    fn delete_value(&mut self) -> Result<(), String> {
        self.0.borrow_mut().delete_value()
    }
    fn marker(&mut self) -> Result<Option<String>, String> {
        self.0.borrow_mut().marker()
    }
    fn write_marker(&mut self, text: &str) -> Result<(), String> {
        self.0.borrow_mut().write_marker(text)
    }
    fn clear_marker(&mut self) -> Result<(), String> {
        self.0.borrow_mut().clear_marker()
    }
}

#[test]
fn a_crash_is_recovered_at_the_next_start() {
    // Crashed after setting, before removing: the marker names our value.
    let ours = SasPolicyMarker::new(SOFTWARE_SAS_SERVICES).to_json();
    let mut crashed = FakeRegistry { value: Some(1), marker: Some(ours.clone()), ..Default::default() };
    assert_eq!(restore_software_sas(&mut crashed), Ok(SasCleanup::Removed));
    assert_eq!((crashed.value, crashed.marker), (None, None));

    // Crashed after marking, before setting: nothing to remove.
    let mut early = FakeRegistry { marker: Some(ours.clone()), ..Default::default() };
    assert_eq!(restore_software_sas(&mut early), Ok(SasCleanup::LeftAlone(None)));
    assert!(early.marker.is_none());

    // An administrator changed it while the service was down: left alone.
    let mut changed = FakeRegistry { value: Some(0), marker: Some(ours.clone()), ..Default::default() };
    assert_eq!(restore_software_sas(&mut changed), Ok(SasCleanup::LeftAlone(Some(0))));
    assert_eq!(changed.value, Some(0));

    // A marker torn mid-write (so the value was never set) or about
    // something else never touches the registry.
    for foreign in [&ours[..ours.len() / 2], r#"{"schema":1,"key":"X","value":"Y","wrote":1}"#] {
        let mut torn = FakeRegistry { value: Some(1), marker: Some(foreign.into()), ..Default::default() };
        assert_eq!(restore_software_sas(&mut torn), Ok(SasCleanup::UnrecognizedMarker));
        assert_eq!(torn.value, Some(1));
        assert!(torn.marker.is_none());
    }

    // No marker: nothing happens.
    let mut clean = FakeRegistry { value: Some(1), ..Default::default() };
    assert_eq!(restore_software_sas(&mut clean), Ok(SasCleanup::Nothing));
    assert!(clean.ops.is_empty());
}

#[test]
fn a_failed_removal_keeps_the_marker_and_the_next_sas_retries_it() {
    let mut registry = FakeRegistry { fail_delete: true, ..Default::default() };
    let sent = send_sas_under_policy(&mut registry, || Ok(())).unwrap();
    assert!(matches!(sent, SasSent::Temporarily(Err(_))));
    assert_eq!(registry.value, Some(1));
    assert!(registry.marker.is_some(), "kept for the retry");
    // The next request resolves the leftover first, so it reads "absent",
    // not "allowed", and still removes its own value afterwards.
    registry.fail_delete = false;
    registry.ops.clear();
    let sent = send_sas_under_policy(&mut registry, || Ok(()));
    assert_eq!(sent, Ok(SasSent::Temporarily(Ok(SasCleanup::Removed))));
    assert_eq!(registry.ops, ["delete", "unmark", "mark", "set 1", "delete", "unmark"]);
    assert_eq!((registry.value, registry.marker), (None, None));
}

// ---- ECDSA verification (CNG) ----

/// A signature Web Crypto produced (`subtle.sign({name: 'ECDSA', hash:
/// 'SHA-256'})` in Node) over `grant_payload(16×0x11, 16×0x22, 7)`, with
/// its raw public key — the same vector the TypeScript grant test signs
/// against, so the phone's signatures provably verify here.
#[cfg(windows)]
const WEBCRYPTO_KEY: &str = "BFMTubOayMgiaqjwgklABnQmjjrTxu5TQuOHmPTppFG2vj9uZCLNO6WJHxAGNFdDcGBkouDzC89begQZP4IG1sM";
#[cfg(windows)]
const WEBCRYPTO_SIGNATURE: &str = "1QIXNgBaL93HIMfss7f+5S+r+FwIgDMRcK/OpkjEVCeWqvbJVAjbOp9ZiN9u/2psrToskvBclx+f9t+xbGwwlg==";

#[test]
fn grant_payload_matches_the_shared_vector() {
    let payload = grant_payload(&[0x11; NONCE_BYTES], &[0x22; NONCE_BYTES], 7);
    let hex: String = payload.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(
        hex,
        "656173796875622d7365637572652d6465736b746f702d6772616e742d7631001111111111111111111111111111111122222222222222222222222222222222\
         0000000000000007"
    );
}

#[cfg(windows)]
#[test]
fn a_web_crypto_signature_verifies_and_any_change_breaks_it() {
    let key = decode_controller_key(WEBCRYPTO_KEY).unwrap();
    let signature = BASE64.decode(WEBCRYPTO_SIGNATURE).unwrap();
    let payload = grant_payload(&[0x11; NONCE_BYTES], &[0x22; NONCE_BYTES], 7);
    assert!(ecdsa_p256_verify(&key, &payload, &signature));
    // Another epoch, another nonce, a flipped signature bit, another key.
    assert!(!ecdsa_p256_verify(&key, &grant_payload(&[0x11; NONCE_BYTES], &[0x22; NONCE_BYTES], 8), &signature));
    assert!(!ecdsa_p256_verify(&key, &grant_payload(&[0x12; NONCE_BYTES], &[0x22; NONCE_BYTES], 7), &signature));
    let mut flipped = signature.clone();
    flipped[10] ^= 1;
    assert!(!ecdsa_p256_verify(&key, &payload, &flipped));
    let (_, other) = cng::key_pair();
    assert!(!ecdsa_p256_verify(&other, &payload, &signature));
    assert!(!ecdsa_p256_verify(&key, &payload, &signature[..63]));
}

#[cfg(windows)]
#[test]
fn a_grant_signed_by_the_enrolled_key_goes_live_end_to_end() {
    let (private, public) = cng::key_pair();
    let t0 = Instant::now();
    let (mut book, challenge) = book_with_challenge(3, t0);
    let payload = grant_payload(&NONCE, &decode_nonce(&challenge).unwrap(), 3);
    let signed = BASE64.encode(cng::sign(&private, &payload));
    assert_eq!(book.accept(t0, &challenge, 3, &signed, |payload, signature| ecdsa_p256_verify(&public, payload, signature)), Ok(()));
    assert!(book.live(t0));
    // The same signature against a challenge of the same book is refused.
    let second = generate_challenge();
    book.issue(t0, second.clone());
    assert_eq!(
        book.accept(t0, &encode_nonce(&second), 3, &signed, |payload, signature| ecdsa_p256_verify(&public, payload, signature)),
        Err(GrantRefusal::BadSignature)
    );
}

/// A throwaway CNG P-256 signing key for the tests.
#[cfg(windows)]
mod cng {
    use sha2::{Digest, Sha256};
    use windows::Win32::Security::Cryptography::{
        BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALG_HANDLE, BCRYPT_FLAGS, BCRYPT_KEY_HANDLE, BCryptDestroyKey, BCryptExportKey, BCryptFinalizeKeyPair,
        BCryptGenerateKeyPair, BCryptSignHash,
    };

    pub struct Key(BCRYPT_KEY_HANDLE);

    impl Drop for Key {
        fn drop(&mut self) {
            unsafe {
                let _ = BCryptDestroyKey(self.0);
            }
        }
    }

    pub fn key_pair() -> (Key, [u8; super::CONTROLLER_KEY_BYTES]) {
        unsafe {
            let mut handle = BCRYPT_KEY_HANDLE(std::ptr::null_mut());
            assert!(BCryptGenerateKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, &mut handle, 256, 0).is_ok());
            assert!(BCryptFinalizeKeyPair(handle, 0).is_ok());
            let mut blob = [0u8; 8 + 64];
            let mut written = 0u32;
            assert!(BCryptExportKey(handle, None, BCRYPT_ECCPUBLIC_BLOB, Some(&mut blob), &mut written, 0).is_ok());
            let mut public = [0u8; super::CONTROLLER_KEY_BYTES];
            public[0] = 4;
            public[1..].copy_from_slice(&blob[8..]);
            (Key(handle), public)
        }
    }

    pub fn sign(key: &Key, message: &[u8]) -> Vec<u8> {
        let digest = Sha256::digest(message);
        let mut signature = vec![0u8; super::GRANT_SIGNATURE_BYTES];
        let mut written = 0u32;
        unsafe {
            assert!(BCryptSignHash(key.0, None, &digest, Some(&mut signature), &mut written, BCRYPT_FLAGS(0)).is_ok());
        }
        signature
    }
}

#[test]
fn install_state_rejects_a_bad_secret_or_sid() {
    let mut state = InstallState::new("0.1.0", "S-1-5-18", crate::paths::PIPE_NAME, 0);
    state.secret = "not-base64!!".into();
    assert!(InstallState::from_json(&state.to_json()).is_err());
    let mut state = InstallState::new("0.1.0", "S-1-5-18", crate::paths::PIPE_NAME, 0);
    state.user_sid = "bogus".into();
    assert!(InstallState::from_json(&state.to_json()).is_err());
}
