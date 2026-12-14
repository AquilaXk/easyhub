use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use easyhub_core_api::domain::process::ExitStatus;

#[cfg(unix)]
use super::fs_security::bind_socket_atomic;
use super::fs_security::ct_eq;
#[cfg(unix)]
use super::fs_security::ensure_owner_dir;
use super::fs_security::generate_auth_token;
use super::fs_security::load_meta;
use super::fs_security::meta_path_for;
#[cfg(unix)]
use super::fs_security::socket_path_for;
use super::fs_security::validate_auth_token;
use super::fs_security::validate_meta;
#[cfg(unix)]
use super::fs_security::verify_peer_uid;
use super::protocol::AUTH_TOKEN_HEX_LEN;
use super::protocol::FRAME_OUTPUT;
use super::protocol::LEGACY_WELCOME_LEN;
use super::protocol::WorkerMeta;
use super::protocol::decode_auth;
use super::protocol::decode_fg_pgid;
use super::protocol::decode_welcome;
use super::protocol::effective_exit_retention;
use super::protocol::encode_auth;
use super::protocol::encode_fg_pgid;
use super::protocol::encode_welcome;
use super::protocol::read_frame;
use super::server::WorkerShared;
use super::*;

#[test]
fn tab_id_validation_rejects_traversal_and_oversize() {
    assert!(validate_tab_id("term_123_1").is_ok());
    assert!(validate_tab_id("session-terminal:abc_123:2").is_ok());
    assert!(validate_tab_id("").is_err());
    assert!(validate_tab_id("../escape").is_err());
    assert!(validate_tab_id("term/slash").is_err());
    assert!(validate_tab_id("term\\back").is_err());
    assert!(validate_tab_id(&"a".repeat(MAX_WORKER_TAB_ID_BYTES + 1)).is_err());
}

#[test]
fn frame_codec_rejects_oversize_frames_fail_closed() {
    let mut bad_header = [0u8; 5];
    bad_header[0] = FRAME_OUTPUT;
    bad_header[1..5].copy_from_slice(&((MAX_WORKER_FRAME_BYTES as u32) + 1).to_be_bytes());
    let mut cursor = io::Cursor::new(bad_header);
    let err = read_frame(&mut cursor).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
}

#[test]
fn ring_buffer_bounds_output_to_max_worker_ring_bytes() {
    assert_eq!(MAX_WORKER_RING_BYTES, 4 * 1024 * 1024);
    let mut shared = WorkerShared::new(80, 24);
    let first = vec![b'A'; MAX_WORKER_RING_BYTES];
    let second = vec![b'B'; 128];
    shared.push_output(&first);
    shared.push_output(&second);
    let snap = shared.snapshot_ring();
    assert_eq!(snap.len(), MAX_WORKER_RING_BYTES);
    assert!(snap.ends_with(&second));
    assert_eq!(snap[0], b'A');
}

#[test]
fn ring_buffer_tracks_monotonic_offsets_and_skipped_bytes() {
    let mut shared = WorkerShared::new(80, 24);
    // Empty ring returns zeroed cursor.
    let (empty_cursor, empty_data) = shared.snapshot_from(0);
    assert_eq!(empty_cursor, ReplayCursor { from: 0, skipped: 0, end: 0 });
    assert!(empty_data.is_empty());

    // Write 100 bytes; delta from 40 skips 0 and returns bytes 40..100.
    shared.push_output(&(0u8..100).collect::<Vec<_>>());
    let (delta_cursor, delta_data) = shared.snapshot_from(40);
    assert_eq!(delta_cursor, ReplayCursor { from: 40, skipped: 0, end: 100 });
    assert_eq!(delta_data, (40u8..100).collect::<Vec<_>>());

    // Offset at or beyond end returns empty delta at end.
    let (caught_up, caught_data) = shared.snapshot_from(100);
    assert_eq!(caught_up, ReplayCursor { from: 100, skipped: 0, end: 100 });
    assert!(caught_data.is_empty());
    let (beyond, beyond_data) = shared.snapshot_from(999);
    assert_eq!(beyond, ReplayCursor { from: 100, skipped: 0, end: 100 });
    assert!(beyond_data.is_empty());

    // Evict 256 bytes past the 4 MiB ring to test skipped calculation and wrapped VecDeque slices.
    let fill = vec![b'X'; MAX_WORKER_RING_BYTES];
    let tail = vec![b'Y'; 156];
    shared.push_output(&fill);
    shared.push_output(&tail);
    let expected_end = (100 + MAX_WORKER_RING_BYTES + 156) as u64;
    let expected_ring_start = expected_end - MAX_WORKER_RING_BYTES as u64;
    assert_eq!(expected_ring_start, 256);

    let (evicted_cursor, evicted_data) = shared.snapshot_from(50);
    assert_eq!(evicted_cursor, ReplayCursor { from: 256, skipped: 206, end: expected_end });
    assert_eq!(evicted_data.len(), MAX_WORKER_RING_BYTES);
    assert!(evicted_data.ends_with(&tail));

    let (tail_cursor, tail_data) = shared.snapshot_from(expected_end - 156);
    assert_eq!(tail_cursor, ReplayCursor { from: expected_end - 156, skipped: 0, end: expected_end });
    assert_eq!(tail_data, tail);
}

#[test]
fn auth_welcome_and_fg_pgid_codecs_preserve_legacy_and_fail_closed() {
    let token = "a".repeat(AUTH_TOKEN_HEX_LEN);
    // Legacy 64-byte AUTH decodes with from=0.
    let (dec_tok, dec_off) = decode_auth(token.as_bytes()).unwrap();
    assert_eq!(dec_tok, token.as_bytes());
    assert_eq!(dec_off, 0);
    // Extended 72-byte AUTH round-trips monotonic offset.
    let encoded_auth = encode_auth(&token, 0x0102_0304_0506_0708);
    let (dec_tok, dec_off) = decode_auth(&encoded_auth).unwrap();
    assert_eq!(dec_tok, token.as_bytes());
    assert_eq!(dec_off, 0x0102_0304_0506_0708);
    // Malformed lengths fail closed.
    assert!(decode_auth(&[0u8; 63]).is_none());
    assert!(decode_auth(&[0u8; 71]).is_none());

    // Extended 41-byte WELCOME round-trips ReplayCursor.
    let cursor = ReplayCursor { from: 1024, skipped: 128, end: 4096 };
    let encoded_welcome = encode_welcome(4321, 120, 40, Some((7, 0)), cursor);
    let (pid, cols, rows, exited, dec_cursor) = decode_welcome(&encoded_welcome).unwrap();
    assert_eq!((pid, cols, rows, exited, dec_cursor), (4321, 120, 40, Some(ExitStatus::Code(7)), cursor));
    // Legacy 17-byte WELCOME still decodes with zeroed ReplayCursor.
    let (pid, cols, rows, exited, dec_cursor) = decode_welcome(&encoded_welcome[..LEGACY_WELCOME_LEN]).unwrap();
    assert_eq!((pid, cols, rows, exited, dec_cursor), (4321, 120, 40, Some(ExitStatus::Code(7)), ReplayCursor::default()));
    // Invalid welcome length fails closed.
    assert!(decode_welcome(&encoded_welcome[..16]).is_err());

    // FG PGID codec round-trips None/Some and rejects invalid tags/lengths.
    assert_eq!(decode_fg_pgid(&encode_fg_pgid(None)).unwrap(), None);
    assert_eq!(decode_fg_pgid(&encode_fg_pgid(Some(98765))).unwrap(), Some(98765));
    assert!(decode_fg_pgid(&[2, 0, 0, 0, 1]).is_err());
    assert!(decode_fg_pgid(&[1, 0, 0]).is_err());
}

#[test]
fn opt_in_env_and_exit_retention_respect_bounds() {
    let dir = Path::new("/tmp/eh-data");
    let exe = PathBuf::from("/usr/local/bin/easyhubd");
    assert!(DetachedWorkerConfig::from_opt_in_env_value(None, dir, exe.clone()).is_none());
    assert!(DetachedWorkerConfig::from_opt_in_env_value(Some("0"), dir, exe.clone()).is_none());
    assert!(DetachedWorkerConfig::from_opt_in_env_value(Some("false"), dir, exe.clone()).is_none());
    let cfg = DetachedWorkerConfig::from_opt_in_env_value(Some(" true "), dir, exe.clone()).unwrap();
    assert_eq!(cfg.dir, dir.join("terminal-workers"));
    assert_eq!(cfg.program, exe);
    assert_eq!(cfg.args, vec!["terminal-worker".to_owned()]);

    assert_eq!(effective_exit_retention(None, None), DEFAULT_WORKER_EXIT_RETENTION);
    assert_eq!(effective_exit_retention(Some(250), None), Duration::from_millis(250));
    assert_eq!(effective_exit_retention(None, Some("500")), Duration::from_millis(500));
    assert_eq!(effective_exit_retention(Some(999_999_999), None), MAX_WORKER_EXIT_RETENTION);
}

#[test]
fn constant_time_token_comparison_matches_exact_bytes_only() {
    assert!(ct_eq(b"abcdef", b"abcdef"));
    assert!(!ct_eq(b"abcdef", b"abcdeg"));
    assert!(!ct_eq(b"abcdef", b"abcde"));
}

#[test]
fn load_meta_and_list_live_workers_reject_escaped_endpoint_bad_token_and_oversize_files() {
    let dir = std::env::temp_dir().join(format!("eh-pw-unit-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let tab_id = "term_meta_check";
    let valid_token = "a".repeat(AUTH_TOKEN_HEX_LEN);

    // Escaped endpoint fails closed.
    let escaped = WorkerMeta {
        tab_id: tab_id.to_owned(),
        pid: 1,
        worker_pid: 2,
        cwd: "/tmp".to_owned(),
        shell: "sh".to_owned(),
        cols: 80,
        rows: 24,
        auth_token: valid_token.clone(),
        endpoint: "/tmp/evil.sock".to_owned(),
        created_at_ms: 1,
    };
    assert!(validate_meta(&dir, &escaped).is_err());
    fs::write(meta_path_for(&dir, tab_id), serde_json::to_vec(&escaped).unwrap()).unwrap();
    assert!(load_meta(&dir, tab_id).is_err());

    // Non-hex / short auth token fails closed.
    let bad_token = WorkerMeta {
        auth_token: "Z".repeat(AUTH_TOKEN_HEX_LEN),
        #[cfg(unix)]
        endpoint: socket_path_for(&dir, tab_id).to_string_lossy().into_owned(),
        #[cfg(not(unix))]
        endpoint: "127.0.0.1:4242".to_owned(),
        ..escaped.clone()
    };
    assert!(validate_meta(&dir, &bad_token).is_err());

    // Oversize meta file fails closed in load_meta and list_live_workers.
    fs::write(meta_path_for(&dir, tab_id), vec![b' '; MAX_WORKER_SPEC_BYTES + 16]).unwrap();
    assert!(load_meta(&dir, tab_id).is_err());
    let cfg = DetachedWorkerConfig { dir: dir.clone(), program: PathBuf::from("/bin/sh"), args: Vec::new() };
    assert!(list_live_workers(&cfg).is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn generate_auth_token_returns_distinct_valid_hex_tokens() {
    let a = generate_auth_token().unwrap();
    let b = generate_auth_token().unwrap();
    validate_auth_token(&a).unwrap();
    validate_auth_token(&b).unwrap();
    assert_ne!(a, b);
}

#[cfg(unix)]
#[test]
fn ensure_owner_dir_rejects_symlinks_and_restricts_mode_to_0700() {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::fs::PermissionsExt;

    let base = std::env::temp_dir().join(format!("eh-pw-dir-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();

    let target = base.join("real");
    fs::create_dir_all(&target).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
    ensure_owner_dir(&target).unwrap();
    let mode = fs::symlink_metadata(&target).unwrap().mode() & 0o777;
    assert_eq!(mode, 0o700);

    let link = base.join("symlink-dir");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let err = ensure_owner_dir(&link).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);

    let _ = fs::remove_dir_all(&base);
}

#[cfg(unix)]
#[test]
fn bind_socket_atomic_publishes_0600_socket_and_peer_uid_matches_self() {
    use std::os::unix::fs::MetadataExt;

    let dir = std::env::temp_dir().join(format!("eh-pw-sock-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    ensure_owner_dir(&dir).unwrap();
    let sock_path = socket_path_for(&dir, "term_atomic_test");

    let (listener, dev_ino) = bind_socket_atomic(&sock_path).unwrap();
    let meta = fs::symlink_metadata(&sock_path).unwrap();
    assert_eq!(meta.mode() & 0o777, 0o600);
    assert_eq!((meta.dev(), meta.ino()), dev_ino);
    assert!(!sock_path.with_extension("bind").exists());

    let client = std::os::unix::net::UnixStream::connect(&sock_path).unwrap();
    listener.set_nonblocking(false).unwrap();
    let (server_stream, _) = listener.accept().unwrap();
    verify_peer_uid(&server_stream).unwrap();
    drop(client);
    drop(server_stream);
    drop(listener);

    let symlink_parent = dir.join("link-parent");
    std::os::unix::fs::symlink(&dir, &symlink_parent).unwrap();
    let err = bind_socket_atomic(&socket_path_for(&symlink_parent, "term_symlink_reject")).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);

    let _ = fs::remove_dir_all(&dir);
}
