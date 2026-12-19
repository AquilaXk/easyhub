use std::sync::Arc;

/// The recorded task folder, when it is an absolute path. A blank or relative value is not a folder
/// this process can own, so the default applies.
pub(super) fn recorded_task_workspace(recorded: Option<serde_json::Value>) -> Option<std::path::PathBuf> {
    let recorded = recorded?;
    let path = std::path::Path::new(recorded.as_str()?.trim());
    path.is_absolute().then(|| path.to_path_buf())
}

/// `promptConfigSlice(config)` (`prompt-settings.mjs:36`) over the whole in-memory config: `??` falls through on `null`/absent only.
pub(super) fn prompt_config_slice(root: &serde_json::Map<String, serde_json::Value>) -> serde_json::Value {
    let agent = root.get("agent").and_then(serde_json::Value::as_object);
    let pick = |key: &str, with_agent: bool| {
        let own = root.get(key).filter(|v| !v.is_null());
        let from_agent = || agent.and_then(|a| a.get(key)).filter(|v| !v.is_null());
        own.or_else(|| if with_agent { from_agent() } else { None }).cloned().unwrap_or(serde_json::Value::Null)
    };
    serde_json::json!({ "outputStyle": pick("outputStyle", false), "profile": pick("profile", true), "instructionFiles": pick("instructionFiles", true) })
}

/// The tracked secret store whose keychain failures raise the `secret-storage-failed` desktop notice (`keychain-cjs.cjs` `_noticeSecretStoreFailure` →
/// `raiseDesktopNotice('secret-storage', 'secret-storage-failed')`), through the `notice` section.
pub(super) fn tracked_secret_store(
    io: easyhub_rt::DurabilityIo,
    data_dir: &std::path::Path,
    notices: &Arc<easyhub_core_domains::notify::desktop_notice::DesktopNotices>,
) -> (Arc<dyn easyhub_secrets::SecretStore>, Arc<easyhub_secrets::StatusTracker>) {
    easyhub_secrets::default_store_with_status(io, data_dir, notices.secret_storage_failed())
}

pub(super) fn pc_provider_switched_off(agent: &serde_json::Map<String, serde_json::Value>, name: &str) -> bool {
    match agent.get("providers").and_then(serde_json::Value::as_object) {
        Some(decisions) => easyhub_ai::registry::providers::stored_off(decisions, name),
        None => easyhub_ai::registry::providers::stored_off(&serde_json::Map::new(), name),
    }
}

/// How long the start-up's catalog republish after the rooms' first load may take: every room mutation that awaited that load waits
/// for it (`ready::recover`), so it is bounded (Node's `republishCatalog` only starts its listing, `session-host.ts:353-356`).
pub(super) const ROOM_RECOVERY_REPUBLISH: std::time::Duration = std::time::Duration::from_secs(60);

/// Table methods whose protocol rows landed before the service that answers them (the migration's protocol wiring
/// runs ahead of the domain services). Until then a call is answered as any unclaimed method is (`CapabilityUnavailable`),
/// and none of them is used by a client today. Each wiring task that registers the service removes its names here.
pub(super) const SERVICE_PENDING: &[&str] = &[
    // The browser engine composed into easyhubd; the test hook only with EASYHUBD_TEST_HOOKS=1 (a `test-hooks` build), so an ordinary
    // start leaves it unclaimed.
    "test/browserEngine/run",
    // s3-13 (registered by G2.5-WIRE): DevComputerRun, served only by a `test-hooks` build started with EASYHUBD_TEST_HOOKS=1,
    // so an ordinary start leaves the name unclaimed.
    "dev/computer/run",
    // s3-bridge-core: the desktop bridge's commands (easyhub-tools ComputerBridgeRun), served only where a computer pool exists, so a start
    // without a helper leaves them unclaimed.
    "computer/bridge/run",
    "computer/bridge/abort",
];
