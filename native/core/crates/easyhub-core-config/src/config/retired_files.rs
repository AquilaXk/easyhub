//! The data-folder traces of the retired direct Google sign-in (`antigravity-oauth`), removed at boot: its credential file
//! (Google tokens), its model roster and media-model caches, the credential files of its extra accounts and their folder,
//! its rows in `provider-accounts.json` and its key in `client-versions.json`. The config's own part of the retirement is in
//! `storage.rs`. Only plain files inside the data folder are deleted: a link, a folder or a file that cannot be inspected is
//! left, and so is a JSON file that does not parse. Whatever is left is looked at again by the next boot.

use std::convert::Infallible;
use std::path::Path;

use easyhub_rt::DurabilityIo;
use easyhub_rt::InLane;
use easyhub_statefile::Opts;
use easyhub_statefile::Peek;
use serde_json::Value;

const PROVIDER: &str = "antigravity-oauth";
const CREDENTIAL_FILE: &str = "antigravity-oauth.json";
const ROSTER_FILE: &str = "antigravity-oauth-models.json";
const MODEL_CACHE_PREFIX: &str = "studio-models-antigravity-oauth-";
const ACCOUNTS_DIR: &str = "provider-accounts";
const ACCOUNT_ROSTER_FILE: &str = "provider-accounts.json";
const CLIENT_VERSIONS_FILE: &str = "client-versions.json";
const CLIENT_VERSION_KEY: &str = "antigravity-hub";

/// Removes the retired provider's traces from `data_dir`; what is already gone is no work, so a second run does nothing.
pub(super) fn remove(lane: &InLane<DurabilityIo>, data_dir: &Path) {
    let caches = easyhub_statefile::list_dir(lane, data_dir)
        .unwrap_or_default()
        .into_iter()
        .filter(|name| name.starts_with(MODEL_CACHE_PREFIX) && name.ends_with(".json"));
    for name in [CREDENTIAL_FILE.to_owned(), ROSTER_FILE.to_owned()].into_iter().chain(caches) {
        remove_plain_file(lane, data_dir, &data_dir.join(name));
    }
    remove_account_files(lane, data_dir);
    // Each file keeps every other provider's or client's entries, as the state-file writer re-emits them.
    let roster = Opts { secret: true, fsync_dir: true, backup: true, ..Opts::default() };
    let versions = Opts { lock: true, ..Opts::default() };
    for (name, opts, section, key) in [(ACCOUNT_ROSTER_FILE, &roster, "providers", PROVIDER), (CLIENT_VERSIONS_FILE, &versions, "entries", CLIENT_VERSION_KEY)]
    {
        if let Err(why) = forget_json_entry(lane, data_dir, name, opts, section, key) {
            tracing::warn!("[config] {why}");
        }
    }
}

fn is_plain_file(lane: &InLane<DurabilityIo>, data_dir: &Path, path: &Path) -> bool {
    easyhub_statefile::link_below(lane, data_dir, path).is_none() && easyhub_statefile::symlink_metadata(lane, path).is_ok_and(|meta| meta.is_file())
}

fn remove_plain_file(lane: &InLane<DurabilityIo>, data_dir: &Path, path: &Path) {
    if is_plain_file(lane, data_dir, path)
        && let Err(error) = easyhub_statefile::remove_file(lane, path)
    {
        tracing::warn!("[config] the retired provider's file {} could not be removed: {error}", path.display());
    }
}

/// The plain files of the retired provider's account folder, then the folder itself once nothing is left in it.
fn remove_account_files(lane: &InLane<DurabilityIo>, data_dir: &Path) {
    let dir = data_dir.join(ACCOUNTS_DIR).join(PROVIDER);
    if easyhub_statefile::link_below(lane, data_dir, &dir).is_some() || !easyhub_statefile::symlink_metadata(lane, &dir).is_ok_and(|meta| meta.is_dir()) {
        return;
    }
    for name in easyhub_statefile::list_dir(lane, &dir).unwrap_or_default() {
        remove_plain_file(lane, data_dir, &dir.join(name));
    }
    if easyhub_statefile::list_dir(lane, &dir).is_ok_and(|left| left.is_empty())
        && let Err(error) = easyhub_statefile::remove_dir(lane, &dir)
    {
        tracing::warn!("[config] the retired provider's folder {} could not be removed: {error}", dir.display());
    }
}

/// Rewrites the JSON file `name` without `doc[section][key]`, through the state-file writer (locked, atomic). A file that is
/// missing or has no such entry is not written; one that does not parse is left as it is and named in the `Err`.
fn forget_json_entry(lane: &InLane<DurabilityIo>, data_dir: &Path, name: &str, opts: &Opts, section: &str, key: &str) -> Result<(), String> {
    let path = data_dir.join(name);
    if !is_plain_file(lane, data_dir, &path) {
        return Ok(());
    }
    let without = |doc: &mut Value| doc.get_mut(section).and_then(Value::as_object_mut).is_some_and(|entries| entries.shift_remove(key).is_some());
    match easyhub_statefile::peek(lane, &path, None) {
        Ok(Peek::Value(doc)) if doc.get(section).and_then(Value::as_object).is_some_and(|entries| entries.contains_key(key)) => {
            easyhub_statefile::update_json(lane, &path, |current| Ok::<_, Infallible>(current.and_then(|mut doc| without(&mut doc).then_some(doc))), opts)
                .map(|_| ())
                .map_err(|error| format!("`{key}` could not be removed from {}: {error}", path.display()))
        }
        Ok(Peek::Damaged(reason)) => Err(format!("{} was left as it is, it does not parse: {reason}", path.display())),
        Ok(_) => Ok(()),
        Err(error) => Err(format!("{} could not be read: {error}", path.display())),
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "test setup reads the data folder directly")]
mod tests {
    use std::path::Path;

    use serde_json::Value;
    use serde_json::json;

    use crate::config::separation::tests::open;
    use crate::config::separation::tests::put;

    const NOW: i64 = 1_800_000_000_000;

    fn stale_config() -> Value {
        json!({ "agent": {
            "providers": {
                "antigravity-oauth": { "enabled": true },
                "cursor-oauth": { "enabled": true },
            },
            "developer": { "antigravityOAuth": true, "cursorOAuth": true },
            "default": "old",
            "presets": [
                { "id": "old", "name": "old", "provider": "antigravity-oauth", "model": "gemini-4-neon" },
                { "id": "kept", "name": "kept", "provider": "openai-oauth", "model": "gpt-5.5",
                  "fallbacks": [{ "provider": "antigravity-oauth", "model": "gemini-4-neon" }, { "provider": "anthropic-oauth", "model": "claude-opus-5.5" }] },
            ],
            "agents": {
                "worker": { "provider": "antigravity-oauth", "model": "gemini-4-neon" },
                "reviewer": { "provider": "anthropic-oauth", "model": "claude-opus-5.5" },
            },
            "modelSettings": {
                "antigravity-oauth/gemini-4-neon": { "favorite": true },
                "openai-oauth/gpt-5.5": { "favorite": true },
            },
            "webSearchRoute": { "provider": "antigravity-oauth", "model": "gemini-3-flash" },
        } })
    }

    async fn write_files(dir: &Path, names: &[&str]) {
        for name in names {
            put(dir.join(name), format!("{{\"file\":\"{name}\"}}")).await;
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    /// A config that still names the retired provider loads, and after the boot pass holds none of it: the provider's entry,
    /// its Developer switch, the presets, agent routes, fallbacks, model settings and web-search route on it. The other
    /// providers' entries and routes stay, and a second pass changes nothing.
    #[tokio::test]
    async fn a_stale_config_loses_every_trace_of_the_retired_provider_and_a_second_boot_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path().join("easyhub-config.json"), stale_config().to_string()).await;
        let config = open(dir.path()).await;
        config.separate_defaults(NOW).await.expect("the stale config loads");

        let agent = serde_json::to_string(&config.agent()).unwrap();
        assert!(!agent.contains("antigravity-oauth") && !agent.contains("antigravityOAuth"), "{agent}");
        let agent = config.agent();
        assert_eq!(agent["providers"]["cursor-oauth"], json!({ "enabled": true }));
        assert_eq!(agent["developer"], json!({ "cursorOAuth": true }));
        assert_eq!(agent["default"], Value::Null, "the default preset was the retired provider's");
        let presets = agent["presets"].as_array().unwrap();
        assert_eq!(presets.iter().map(|preset| preset["id"].as_str().unwrap()).collect::<Vec<_>>(), ["kept"]);
        let fallbacks = presets[0]["fallbacks"].as_array().unwrap();
        assert_eq!(fallbacks.iter().map(|fallback| fallback["provider"].as_str().unwrap()).collect::<Vec<_>>(), ["anthropic-oauth"]);
        assert_eq!(agent["agents"]["reviewer"]["provider"], "anthropic-oauth");
        assert!(agent["agents"].get("worker").is_none());
        assert_eq!(agent["modelSettings"]["openai-oauth/gpt-5.5"]["favorite"], true);

        let on_disk = std::fs::read_to_string(dir.path().join("easyhub-config.json")).unwrap();
        assert!(!on_disk.contains("antigravity-oauth") && !on_disk.contains("antigravityOAuth"), "{on_disk}");

        let (before, listing) = (config.full(), names(dir.path()));
        config.separate_defaults(NOW + 1).await.unwrap();
        assert_eq!(config.full(), before);
        assert_eq!(names(dir.path()), listing, "no backup or file of a second pass");
        assert_eq!(std::fs::read_to_string(dir.path().join("easyhub-config.json")).unwrap(), on_disk);
    }

    /// The credential file, the roster and the media-model caches of the retired provider are deleted; every other file,
    /// the other providers' credentials and caches among them, stays; a second pass has nothing left to do.
    #[tokio::test]
    async fn the_retired_providers_files_are_deleted_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path().join("easyhub-config.json"), json!({ "agent": {} }).to_string()).await;
        let retired =
            ["antigravity-oauth.json", "antigravity-oauth-models.json", "studio-models-antigravity-oauth-0a1b.json", "studio-models-antigravity-oauth-ff.json"];
        let others = [
            "openai-oauth.json",
            "cursor-oauth.json",
            "anthropic-oauth-credentials.json",
            "studio-models-xai-0a1b.json",
            "studio-models-antigravity-oauth-note.txt",
            "antigravity-oauth.json.bak",
            "provider-accounts.json",
        ];
        write_files(dir.path(), &retired).await;
        write_files(dir.path(), &others).await;
        put(dir.path().join("provider-accounts").join("openai-oauth").join("a.json"), "{}".to_owned()).await;

        let config = open(dir.path()).await;
        config.separate_defaults(NOW).await.unwrap();
        let left = names(dir.path());
        for name in retired {
            assert!(!left.contains(&name.to_owned()), "{name} was removed");
        }
        for name in others {
            assert!(left.contains(&name.to_owned()), "{name} stays");
        }
        assert!(dir.path().join("provider-accounts").join("openai-oauth").join("a.json").exists());
        for name in others {
            assert_eq!(std::fs::read_to_string(dir.path().join(name)).unwrap(), format!("{{\"file\":\"{name}\"}}"), "{name} is untouched");
        }

        config.separate_defaults(NOW + 1).await.unwrap();
        assert_eq!(names(dir.path()), left, "the second run is a no-op");
    }

    /// A link is never followed or removed, and neither is a folder of the same name: nothing outside the data folder is
    /// reachable through the cleanup.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_link_or_a_folder_in_a_retired_name_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("tokens.json");
        put(secret.clone(), "{\"keep\":true}".to_owned()).await;
        put(dir.path().join("easyhub-config.json"), json!({ "agent": {} }).to_string()).await;
        std::os::unix::fs::symlink(&secret, dir.path().join("antigravity-oauth.json")).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("studio-models-antigravity-oauth-link.json")).unwrap();
        std::fs::create_dir(dir.path().join("antigravity-oauth-models.json")).unwrap();
        put(dir.path().join("antigravity-oauth-models.json").join("inside.json"), "{}".to_owned()).await;

        let config = open(dir.path()).await;
        config.separate_defaults(NOW).await.unwrap();
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "{\"keep\":true}");
        assert!(std::fs::symlink_metadata(dir.path().join("antigravity-oauth.json")).unwrap().file_type().is_symlink());
        assert!(std::fs::symlink_metadata(dir.path().join("studio-models-antigravity-oauth-link.json")).unwrap().file_type().is_symlink());
        assert!(dir.path().join("antigravity-oauth-models.json").join("inside.json").exists());
        assert!(outside.path().join("tokens.json").exists());
    }

    /// A directory junction, made with the system's own tool so no privilege is needed.
    #[cfg(windows)]
    fn junction(target: &Path, link: &Path) {
        // WHY: `mklink` is a `cmd` builtin that reads a `/` segment in a path as a switch; paths built from joined strings can carry one.
        let backslashed = |path: &Path| path.to_string_lossy().replace('/', "\\");
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(backslashed(link)).arg(backslashed(target)).output().unwrap();
        assert!(made.status.success(), "mklink: {}", String::from_utf8_lossy(&made.stderr));
    }

    /// A junction named like a retired file or a model cache is not followed or removed and its target stays whole, while a
    /// plain retired file beside them is still removed.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_junction_in_a_retired_file_name_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        put(outside.path().join("tokens.json"), "{\"keep\":true}".to_owned()).await;
        put(dir.path().join("easyhub-config.json"), json!({ "agent": {} }).to_string()).await;
        put(dir.path().join("studio-models-antigravity-oauth-plain.json"), "{}".to_owned()).await;
        junction(outside.path(), &dir.path().join("antigravity-oauth.json"));
        junction(outside.path(), &dir.path().join("studio-models-antigravity-oauth-link.json"));

        let config = open(dir.path()).await;
        config.separate_defaults(NOW).await.unwrap();
        assert!(!dir.path().join("studio-models-antigravity-oauth-plain.json").exists(), "a plain retired file is removed");
        assert!(std::fs::symlink_metadata(dir.path().join("antigravity-oauth.json")).unwrap().file_type().is_symlink());
        assert!(std::fs::symlink_metadata(dir.path().join("studio-models-antigravity-oauth-link.json")).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(outside.path().join("tokens.json")).unwrap(), "{\"keep\":true}");
    }

    /// A junction standing in for the account folder or for `provider-accounts`, or sitting inside the account folder in a
    /// retired file's name, is never followed or removed: its target and the files there stay whole.
    #[cfg(windows)]
    #[tokio::test]
    async fn junctions_on_and_inside_the_account_folder_are_left_alone() {
        let linked = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        put(outside.path().join("a.json"), "{}".to_owned()).await;
        put(linked.path().join("easyhub-config.json"), json!({ "agent": {} }).to_string()).await;
        std::fs::create_dir(linked.path().join("provider-accounts")).unwrap();
        junction(outside.path(), &linked.path().join("provider-accounts").join("antigravity-oauth"));
        let config = open(linked.path()).await;
        config.separate_defaults(NOW).await.unwrap();
        assert!(std::fs::symlink_metadata(linked.path().join("provider-accounts/antigravity-oauth")).unwrap().file_type().is_symlink());
        assert!(outside.path().join("a.json").exists());

        let nested = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        put(outside.path().join("keep.json"), "{}".to_owned()).await;
        put(nested.path().join("easyhub-config.json"), json!({ "agent": {} }).to_string()).await;
        std::fs::create_dir_all(nested.path().join("provider-accounts/antigravity-oauth")).unwrap();
        junction(outside.path(), &nested.path().join("provider-accounts").join("antigravity-oauth").join("a.json"));
        let config = open(nested.path()).await;
        config.separate_defaults(NOW).await.unwrap();
        assert!(std::fs::symlink_metadata(nested.path().join("provider-accounts/antigravity-oauth/a.json")).unwrap().file_type().is_symlink());
        assert!(nested.path().join("provider-accounts/antigravity-oauth").exists());
        assert!(outside.path().join("keep.json").exists());

        let parent = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(outside.path().join("antigravity-oauth")).unwrap();
        put(outside.path().join("antigravity-oauth/a.json"), "{}".to_owned()).await;
        put(parent.path().join("easyhub-config.json"), json!({ "agent": {} }).to_string()).await;
        junction(outside.path(), &parent.path().join("provider-accounts"));
        let config = open(parent.path()).await;
        config.separate_defaults(NOW).await.unwrap();
        assert!(std::fs::symlink_metadata(parent.path().join("provider-accounts")).unwrap().file_type().is_symlink());
        assert!(outside.path().join("antigravity-oauth/a.json").exists());
    }

    const ROSTER: &str = "provider-accounts.json";
    const VERSIONS: &str = "client-versions.json";

    fn roster() -> Value {
        json!({ "version": 1, "providers": {
            "openai-oauth": { "accounts": [{ "id": "11111111-2222-3333-4444-555555555555", "label": "work" }], "selected": "11111111-2222-3333-4444-555555555555" },
            "antigravity-oauth": { "accounts": [{ "id": "66666666-7777-8888-9999-000000000000", "label": "old" }] },
            "cursor-oauth": { "accounts": [] },
        } })
    }

    fn versions() -> Value {
        json!({ "version": 1, "entries": {
            "codex-cli": { "value": "0.170.1", "fetchedAt": 5 },
            "antigravity-hub": { "value": "2.33.0", "fetchedAt": 6 },
            "grok-cli": { "value": "1.0.99", "fetchedAt": 7 },
        } })
    }

    fn read(dir: &Path, name: &str) -> Value {
        serde_json::from_str(&std::fs::read_to_string(dir.join(name)).unwrap()).unwrap()
    }

    /// The extra accounts' credential files and their folder, the roster rows and the version key of the retired provider go;
    /// the other providers' folders, files, rows and keys stay as they were, and a second pass changes nothing.
    #[tokio::test]
    async fn the_accounts_the_roster_rows_and_the_version_key_of_the_retired_provider_go_and_nothing_else_does() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path().join("easyhub-config.json"), json!({ "agent": {} }).to_string()).await;
        put(dir.path().join(ROSTER), roster().to_string()).await;
        put(dir.path().join(VERSIONS), versions().to_string()).await;
        for file in ["provider-accounts/antigravity-oauth/a.json", "provider-accounts/antigravity-oauth/b.json"] {
            put(dir.path().join(file), "{\"refresh_token\":\"r\"}".to_owned()).await;
        }
        put(dir.path().join("provider-accounts/openai-oauth/c.json"), "{\"refresh_token\":\"keep\"}".to_owned()).await;

        let config = open(dir.path()).await;
        config.separate_defaults(NOW).await.unwrap();
        assert!(!dir.path().join("provider-accounts/antigravity-oauth").exists());
        assert_eq!(std::fs::read_to_string(dir.path().join("provider-accounts/openai-oauth/c.json")).unwrap(), "{\"refresh_token\":\"keep\"}");
        let mut kept = roster();
        kept["providers"].as_object_mut().unwrap().shift_remove("antigravity-oauth");
        assert_eq!(read(dir.path(), ROSTER), kept);
        let mut kept = versions();
        kept["entries"].as_object_mut().unwrap().shift_remove("antigravity-hub");
        assert_eq!(read(dir.path(), VERSIONS), kept);

        let (listing, roster_bytes, versions_bytes) =
            (names(dir.path()), std::fs::read(dir.path().join(ROSTER)).unwrap(), std::fs::read(dir.path().join(VERSIONS)).unwrap());
        config.separate_defaults(NOW + 1).await.unwrap();
        assert_eq!(names(dir.path()), listing);
        assert_eq!(std::fs::read(dir.path().join(ROSTER)).unwrap(), roster_bytes);
        assert_eq!(std::fs::read(dir.path().join(VERSIONS)).unwrap(), versions_bytes);
    }

    /// A folder that holds a subfolder is emptied of its files but stays; a linked account folder is neither followed nor removed.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_linked_account_folder_is_left_alone_and_a_folder_with_a_subfolder_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        put(outside.path().join("a.json"), "{}".to_owned()).await;
        std::fs::create_dir(dir.path().join("provider-accounts")).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("provider-accounts/antigravity-oauth")).unwrap();
        put(dir.path().join("easyhub-config.json"), json!({ "agent": {} }).to_string()).await;
        let config = open(dir.path()).await;
        config.separate_defaults(NOW).await.unwrap();
        assert!(std::fs::symlink_metadata(dir.path().join("provider-accounts/antigravity-oauth")).unwrap().file_type().is_symlink());
        assert!(outside.path().join("a.json").exists());

        std::fs::remove_file(dir.path().join("provider-accounts/antigravity-oauth")).unwrap();
        put(dir.path().join("provider-accounts/antigravity-oauth/a.json"), "{}".to_owned()).await;
        put(dir.path().join("provider-accounts/antigravity-oauth/sub/b.json"), "{}".to_owned()).await;
        config.separate_defaults(NOW + 1).await.unwrap();
        assert!(!dir.path().join("provider-accounts/antigravity-oauth/a.json").exists());
        assert!(dir.path().join("provider-accounts/antigravity-oauth/sub/b.json").exists(), "a folder is not a plain file");
    }

    /// A roster or version file that does not parse is neither rewritten nor moved aside: the boot names it and goes on.
    #[tokio::test]
    async fn a_json_file_that_does_not_parse_is_left_untouched_and_named() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path().join("easyhub-config.json"), json!({ "agent": {} }).to_string()).await;
        put(dir.path().join(ROSTER), "{not json".to_owned()).await;
        put(dir.path().join(VERSIONS), "[1, 2".to_owned()).await;
        let config = open(dir.path()).await;
        config.separate_defaults(NOW).await.unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join(ROSTER)).unwrap(), "{not json");
        assert_eq!(std::fs::read_to_string(dir.path().join(VERSIONS)).unwrap(), "[1, 2");
        assert!(names(dir.path()).iter().all(|name| !name.contains("corrupt") && !name.ends_with(".bak")), "{:?}", names(dir.path()));

        let why = super::super::separation::tests::lane({
            let path = dir.path().to_path_buf();
            move |lane| super::forget_json_entry(lane, &path, ROSTER, &easyhub_statefile::Opts::default(), "providers", "antigravity-oauth")
        })
        .await;
        assert!(why.unwrap_err().contains("it does not parse"), "the file is named with the reason");
    }

    /// A web-search route on another provider loses only the retired provider from its fallbacks, and the next pass finds nothing left to do.
    #[tokio::test]
    async fn a_web_search_route_loses_the_retired_provider_from_its_fallbacks_only() {
        let dir = tempfile::tempdir().unwrap();
        let route = json!({ "provider": "openai-oauth", "model": "gpt-5.5", "fallbacks": [
            { "provider": "antigravity-oauth", "model": "gemini-3-flash" },
            { "provider": "anthropic-oauth", "model": "claude-opus-5.5" },
        ] });
        put(dir.path().join("easyhub-config.json"), json!({ "agent": { "webSearchRoute": route } }).to_string()).await;
        let config = open(dir.path()).await;
        config.separate_defaults(NOW).await.unwrap();
        let agent = config.agent();
        assert_eq!(agent["webSearchRoute"]["provider"], "openai-oauth");
        let fallbacks = agent["webSearchRoute"]["fallbacks"].as_array().unwrap();
        assert_eq!(fallbacks.iter().map(|fallback| fallback["provider"].as_str().unwrap()).collect::<Vec<_>>(), ["anthropic-oauth"]);
        let before = config.full();
        config.separate_defaults(NOW + 1).await.unwrap();
        assert_eq!(config.full(), before);
    }
}
