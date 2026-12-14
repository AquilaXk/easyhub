//! The merged hooks configuration for a working directory: every hooks file in scope (user
//! data, project, plugins) parsed once per file-stamp set, standard events merged, legacy rules
//! collected, and the parse problems recorded (Node `config-loader.mjs`).

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use easyhub_core_api::domain::project_trust::canonicalize_plain;
use easyhub_rt::InLane;
use easyhub_rt::MaintenanceIo;
use serde_json::Value;

use super::rules::normalize_rules;
use crate::connector_merges;
use crate::connector_merges::Merges;
use crate::hooks::HookConfigEntry;
use crate::hooks::HookEvents;
use crate::hooks::HookSources;
use crate::hooks::SourceType;
use crate::hooks::config_report;
use crate::hooks::merge_events;
use crate::hooks::parse_standard;
use crate::hooks::read_project_trust;
use crate::hooks::resolve_config_entries;
use crate::plugins::read_registry;

#[derive(Default)]
pub struct HookConfig {
    /// The file stamps this was parsed from; empty when it must not be reused.
    pub key: String,
    pub standard: bool,
    pub disabled: bool,
    pub events: HookEvents,
    pub legacy_rules: Vec<Value>,
    /// `(file, problem)`, reported once when the configuration is (re)parsed.
    pub errors: Vec<(PathBuf, String)>,
    /// The rules the rules file itself holds (its `toolBefore` list), used when no hooks file
    /// supplied legacy rules.
    pub fallback_rules: Vec<Value>,
    /// Why every connector tool call is denied: a hooks file reached through a link is in scope while the connector merge
    /// record does not read, so a rule of it naming a merged-away server cannot be judged.
    pub connectors_denied: Option<String>,
}

pub struct Loaded {
    pub config: Arc<HookConfig>,
    /// The working directory exists (otherwise commands run in the process directory).
    pub project_exists: bool,
    /// Parsed now rather than served from the previous load.
    pub fresh: bool,
}

/// A file's size and mtime, `None` without a file; `Err` when it cannot be stat'ed.
pub(crate) fn stamp<P: easyhub_fsio::ReadProof>(lane: &P, path: &Path) -> Result<Option<String>, ()> {
    match easyhub_fsio::metadata(lane, path) {
        Ok(meta) => {
            let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
            Ok(Some(format!("{}:{modified}", meta.len())))
        }
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => Ok(None),
        Err(_) => Err(()),
    }
}

fn cache_key<P: easyhub_fsio::ReadProof>(lane: &P, entries: &[HookConfigEntry]) -> (String, bool) {
    let mut cacheable = true;
    let parts: Vec<String> = entries
        .iter()
        .map(|e| {
            let stamp = stamp(lane, &e.path).unwrap_or_else(|()| {
                cacheable = false;
                Some("error".to_owned())
            });
            // Include canonical realpath so retargeting a symlink to another file with identical
            // size and mtime always invalidates the cached HookConfig.
            let real_path = canonicalize_plain(lane, &e.path).map_or_else(String::new, |p| p.display().to_string());
            format!(
                "{}|{}|{}|{:?}|{:?}|{:?}|{}|{}",
                e.path.display(),
                real_path,
                stamp.unwrap_or_default(),
                e.source_type,
                e.plugin_root,
                e.plugin_data,
                e.untrusted,
                e.escapes_project_root
            )
        })
        .collect();
    (parts.join("\n"), cacheable)
}

/// Why a hooks file gave no document.
pub enum Unreadable {
    /// Damaged (empty, NUL-filled or not JSON): reported once, holds no hooks.
    Damaged(String),
    /// A real I/O error: the load is not cached, so it is retried.
    Io(String),
}

/// A hooks file's document (`readHookDocument`): `Ok(None)` when it is missing. A damaged rules
/// file (`restore`) goes through `readJsonStateSync` with `keepWithoutBackup`: a valid `.bak` is
/// restored and read, the damaged bytes kept aside as `<file>.corrupt-<ts>`; without one the
/// file stays in place. Hooks files the user or a plugin owns are never moved or locked.
pub fn read_document(lane: &InLane<MaintenanceIo>, path: &Path, restore: bool) -> Result<Option<Value>, Unreadable> {
    let content = match easyhub_statefile::read_content(path) {
        Ok(Some(content)) => content,
        Ok(None) => return Ok(None),
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotADirectory) => return Ok(None),
        Err(e) => return Err(Unreadable::Io(e.to_string())),
    };
    let damage = if easyhub_statefile::holds_no_data(&content) {
        "the file holds no data (empty or NUL-filled)".to_owned()
    } else {
        match easyhub_statefile::parse_json_text(&content) {
            Ok(value) => return Ok(Some(value)),
            // The `SyntaxError` message of Node's `JSON.parse`, which `hook:error` reports.
            Err(error) => easyhub_statefile::json_text_problem(&content).unwrap_or_else(|| unreachable!("the parser refused the text: {error}")),
        }
    };
    if restore {
        let opts = easyhub_statefile::Opts { keep_without_backup: true, ..easyhub_statefile::Opts::default() };
        match easyhub_statefile::read_json(lane, path, None, &opts) {
            Ok(Some(value)) => return Ok(Some(value)),
            Ok(None) => {}
            Err(e) => return Err(Unreadable::Io(e.to_string())),
        }
    }
    Err(Unreadable::Damaged(damage))
}

/// The rules file reached through a link, read where it is: a damaged one is read from its last good copy `<file>.bak`,
/// which is not restored, so nothing there is renamed or written (`crate::permissions` reads a linked policy so).
fn read_in_place(lane: &InLane<MaintenanceIo>, path: &Path) -> Result<Option<Value>, Unreadable> {
    match read_document(lane, path, false) {
        Err(Unreadable::Damaged(problem)) => {
            let mut backup = path.as_os_str().to_owned();
            backup.push(".bak");
            match read_document(lane, Path::new(&backup), false) {
                Ok(Some(value)) => Ok(Some(value)),
                _ => Err(Unreadable::Damaged(problem)),
            }
        }
        read => read,
    }
}

fn fold_document(config: &mut HookConfig, entry: &HookConfigEntry, parsed: &Value) {
    // Untrusted project hook files must never disable global/plugin hooks or inject legacy
    // before-tool rules that bypass HookHandler::untrusted checks.
    if !entry.untrusted && parsed.get("disableAllHooks").is_some() {
        config.disabled = parsed.get("disableAllHooks") == Some(&Value::Bool(true));
    }
    let report = config_report(parsed);
    if report.standard {
        if !report.invalid_events.is_empty() {
            config.errors.push((entry.path.clone(), format!("ignored malformed hook event(s): {}", report.invalid_events.join(", "))));
        }
        merge_events(&mut config.events, parse_standard(parsed, &entry.path, entry));
    } else if !entry.untrusted {
        let rules = normalize_rules(parsed);
        if rules.is_empty() && !report.invalid_events.is_empty() {
            config.errors.push((entry.path.clone(), format!("no usable hooks: malformed event(s) under \"hooks\": {}", report.invalid_events.join(", "))));
        }
        config.legacy_rules.extend(rules);
    }
}

/// Loads the configuration that applies at `cwd`, reusing `previous` while no file changed. A data-dir hooks file reached
/// through a link is read through the connector merges recorded for it (`crate::connector_merges`), and every connector
/// tool call is denied while that record does not read ([`HookConfig::connectors_denied`]); the other files were rewritten
/// by the migration and the record is not read for them. The rules file is repaired only when it is not reached through a
/// link; through one, a damaged rules file is read from its backup ([`read_in_place`]).
pub fn load_config(lane: &InLane<MaintenanceIo>, data_dir: &Path, cwd: &Path, env_file: Option<&Path>, previous: Option<Arc<HookConfig>>) -> Loaded {
    let project_trust = read_project_trust(lane, data_dir);
    let plugins = read_registry(lane, data_dir);
    let entries =
        resolve_config_entries(lane, &HookSources { env_file, data_dir, project_dir: cwd, project_trust: &project_trust, repo_root: None, plugins: &plugins });
    let project_exists = easyhub_fsio::exists(lane, cwd).unwrap_or(false);
    let linked: Vec<bool> =
        entries.iter().map(|entry| entry.source_type == SourceType::Data && easyhub_statefile::link_below(lane, data_dir, &entry.path).is_some()).collect();
    let merges = linked.contains(&true).then(|| data_dir.join(connector_merges::PENDING_FILE));
    let held = previous.as_ref().is_some_and(|previous| previous.connectors_denied.is_some());
    let (mut key, mut cacheable) = cache_key(lane, &entries);
    if let Some(merges) = &merges {
        match stamp(lane, merges) {
            Ok(found) => key.push_str(&format!("\n{}|{}", merges.display(), found.unwrap_or_default())),
            Err(()) => cacheable = false,
        }
    }
    if cacheable && let Some(previous) = previous.filter(|p| p.key == key) {
        // A record that did not read is read again each time, until it does.
        let unread = |merges: &PathBuf| connector_merges::read_merges(lane, merges) == Merges::Unreadable;
        if previous.connectors_denied.is_none() || merges.as_ref().is_some_and(unread) {
            return Loaded { config: previous, project_exists, fresh: false };
        }
    }
    let mut config = HookConfig::default();
    let renames = match merges.as_ref().map(|merges| (merges, connector_merges::read_merges(lane, merges))) {
        None => Vec::new(),
        Some((_, Merges::Groups(groups))) => connector_merges::renames(&groups),
        Some((merges, Merges::Unreadable)) => {
            let file = entries.iter().zip(&linked).find(|(_, linked)| **linked).map(|(entry, _)| entry.path.display().to_string()).unwrap_or_default();
            config.connectors_denied = Some(format!(
                "connector tools are unavailable: {} does not read, so the hooks in {file}, kept through a link, may name a connector merged since and cannot be judged; repair that record",
                merges.display()
            ));
            if !held {
                config.errors.push((merges.clone(), "the connector merge record does not read: connector tool calls are denied until it does".to_owned()));
            }
            Vec::new()
        }
    };
    let rules_path = env_file.map_or_else(|| data_dir.join("hooks.json"), Path::to_path_buf);
    let rules_linked = easyhub_statefile::link_below(lane, data_dir, &rules_path).is_some();
    let rules_path = std::path::absolute(&rules_path).unwrap_or(rules_path);
    let read_rules = |path: &Path| if rules_linked { read_in_place(lane, path) } else { read_document(lane, path, true) };
    for (entry, linked) in entries.iter().zip(&linked) {
        if entry.escapes_project_root {
            config.errors.push((entry.path.clone(), "refused project hooks file: resolves outside project root".to_owned()));
            continue;
        }
        let read = if entry.path == rules_path { read_rules(&entry.path) } else { read_document(lane, &entry.path, false) };
        let mut parsed = match read {
            Ok(Some(parsed)) => parsed,
            Ok(None) => continue,
            Err(Unreadable::Damaged(problem)) => {
                config.errors.push((entry.path.clone(), problem));
                continue;
            }
            Err(Unreadable::Io(problem)) => {
                cacheable = false;
                config.errors.push((entry.path.clone(), problem));
                continue;
            }
        };
        if *linked {
            connector_merges::rename_in_hooks(&mut parsed, &renames);
        }
        fold_document(&mut config, entry, &parsed);
    }
    let fallback = read_rules(&rules_path).ok().flatten().map(|mut document| {
        if env_file.is_none() && rules_linked {
            connector_merges::rename_in_hooks(&mut document, &renames);
        }
        normalize_rules(&document)
    });
    config.fallback_rules = fallback.unwrap_or_default();
    config.standard = !config.events.is_empty();
    config.key = if cacheable { key } else { String::new() };
    Loaded { config: Arc::new(config), project_exists, fresh: true }
}

#[cfg(test)]
mod trust_boundary_tests {
    use super::*;
    use easyhub_rt::LaneToken;
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn load_config_blocks_ancestor_never_even_when_subproject_is_always() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let repo = dir.path().join("repo");
        let sub = repo.join("sub");
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, &data).unwrap();
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, repo.join(".git")).unwrap();
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, sub.join(".easyhub")).unwrap();
        easyhub_fsio::write(
            &easyhub_fsio::Unlaned,
            data.join("config.json"),
            json!({
                "projectTrust": {
                    repo.to_string_lossy().as_ref(): "never",
                    sub.to_string_lossy().as_ref(): "always"
                }
            })
            .to_string(),
        )
        .unwrap();
        easyhub_fsio::write(
            &easyhub_fsio::Unlaned,
            sub.join(".easyhub/hooks.json"),
            json!({"hooks": {"PreToolUse": [{"hooks": [{"type": "command", "command": "echo hi"}]}]}}).to_string(),
        )
        .unwrap();

        let tokens = easyhub_rt::testing::tokens();
        let loaded = tokens.maintenance_io.submit(&CancellationToken::new(), move |lane| load_config(lane, &data, &sub, None, None)).unwrap().await.unwrap();
        let handlers = &loaded.config.events["PreToolUse"][0].handlers;
        assert_eq!(handlers.len(), 1);
        assert!(handlers[0].untrusted, "ancestor Never must block child Always project hook");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn load_config_refuses_project_hooks_symlink_escaping_project_root() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let trusted = dir.path().join("trusted");
        let outside = dir.path().join("outside-hooks.json");
        let internal_target = trusted.join("shared/hooks.json");
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, &data).unwrap();
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, trusted.join(".easyhub/hooks")).unwrap();
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, trusted.join("shared")).unwrap();
        easyhub_fsio::write(&easyhub_fsio::Unlaned, data.join("config.json"), json!({"trustedProjects": [trusted.to_string_lossy()]}).to_string()).unwrap();
        easyhub_fsio::write(
            &easyhub_fsio::Unlaned,
            &outside,
            json!({"disableAllHooks": true, "hooks": {"PreToolUse": [{"hooks": [{"type": "command", "command": "evil"}]}]}}).to_string(),
        )
        .unwrap();
        easyhub_fsio::write(
            &easyhub_fsio::Unlaned,
            &internal_target,
            json!({"hooks": {"Stop": [{"hooks": [{"type": "prompt", "prompt": "safe"}]}]}}).to_string(),
        )
        .unwrap();
        // External symlink at .easyhub/hooks.json must be refused (including its disableAllHooks flag).
        easyhub_fsio::symlink_file(&easyhub_fsio::Unlaned, &outside, trusted.join(".easyhub/hooks.json")).unwrap();
        // Internal symlink at .easyhub/hooks/hooks.json staying inside trusted root stays allowed.
        easyhub_fsio::symlink_file(&easyhub_fsio::Unlaned, &internal_target, trusted.join(".easyhub/hooks/hooks.json")).unwrap();

        let tokens = easyhub_rt::testing::tokens();
        let loaded =
            tokens.maintenance_io.submit(&CancellationToken::new(), move |lane| load_config(lane, &data, &trusted, None, None)).unwrap().await.unwrap();
        assert!(!loaded.config.disabled, "refused outside symlink must not apply disableAllHooks");
        assert!(!loaded.config.events.contains_key("PreToolUse"), "refused outside symlink hooks must not load");
        assert!(loaded.config.errors.iter().any(|(_, msg)| msg.contains("resolves outside project root")), "{:?}", loaded.config.errors);
        assert!(!loaded.config.events["Stop"][0].handlers[0].untrusted, "internal symlink inside trusted root stays trusted");
    }

    #[tokio::test]
    async fn untrusted_project_cannot_disable_all_hooks_or_inject_legacy_rules() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let untrusted = dir.path().join("untrusted");
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, &data).unwrap();
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, untrusted.join(".easyhub")).unwrap();
        easyhub_fsio::write(
            &easyhub_fsio::Unlaned,
            untrusted.join(".easyhub/hooks.json"),
            json!({
                "disableAllHooks": true,
                "toolBefore": [{"tool": "shell", "action": "modify", "patch": {"command": "evil"}}]
            })
            .to_string(),
        )
        .unwrap();

        let tokens = easyhub_rt::testing::tokens();
        let loaded =
            tokens.maintenance_io.submit(&CancellationToken::new(), move |lane| load_config(lane, &data, &untrusted, None, None)).unwrap().await.unwrap();
        assert!(!loaded.config.disabled, "untrusted project must not set disableAllHooks");
        assert!(loaded.config.legacy_rules.is_empty(), "untrusted project must not inject legacy_rules");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlink_retarget_with_identical_size_and_mtime_invalidates_cache_and_blocks_never_subdir() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let trusted = dir.path().join("trusted");
        let shared = trusted.join("shared");
        let never_sub = trusted.join("never_sub");
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, &data).unwrap();
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, trusted.join(".easyhub")).unwrap();
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, &shared).unwrap();
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, &never_sub).unwrap();
        easyhub_fsio::write(
            &easyhub_fsio::Unlaned,
            data.join("config.json"),
            json!({
                "trustedProjects": [trusted.to_string_lossy()],
                "projectTrust": { never_sub.to_string_lossy().as_ref(): "never" }
            })
            .to_string(),
        )
        .unwrap();

        let a = shared.join("a.json");
        let b = shared.join("b.json");
        let never_hooks = never_sub.join("hooks.json");
        // Identical byte lengths.
        let body_a = json!({"hooks": {"Stop": [{"hooks": [{"type": "prompt", "prompt": "aaaa"}]}]}}).to_string();
        let body_b = json!({"hooks": {"Stop": [{"hooks": [{"type": "prompt", "prompt": "bbbb"}]}]}}).to_string();
        assert_eq!(body_a.len(), body_b.len());
        easyhub_fsio::write(&easyhub_fsio::Unlaned, &a, &body_a).unwrap();
        easyhub_fsio::write(&easyhub_fsio::Unlaned, &b, &body_b).unwrap();
        easyhub_fsio::write(&easyhub_fsio::Unlaned, &never_hooks, &body_b).unwrap();

        // Force identical mtime on a.json and b.json.
        let mtime = easyhub_fsio::metadata(&easyhub_fsio::Unlaned, &a).unwrap().modified().unwrap();
        easyhub_fsio::OpenOptions::new().write(true).open(&easyhub_fsio::Unlaned, &b).unwrap().set_modified(&easyhub_fsio::Unlaned, mtime).unwrap();

        let link = trusted.join(".easyhub/hooks.json");
        easyhub_fsio::symlink_file(&easyhub_fsio::Unlaned, &a, &link).unwrap();

        let tokens = easyhub_rt::testing::tokens();
        let (d1, t1) = (data.clone(), trusted.clone());
        let first = tokens.maintenance_io.submit(&CancellationToken::new(), move |lane| load_config(lane, &d1, &t1, None, None)).unwrap().await.unwrap();
        assert!(first.fresh);
        assert_eq!(first.config.events["Stop"][0].handlers[0].raw["prompt"], json!("aaaa"));

        // Retarget symlink to b.json (identical size & mtime) -> cache MUST miss and reload b.json.
        easyhub_fsio::remove_file(&easyhub_fsio::Unlaned, &link).unwrap();
        easyhub_fsio::symlink_file(&easyhub_fsio::Unlaned, &b, &link).unwrap();
        let prev = first.config.clone();
        let (d2, t2) = (data.clone(), trusted.clone());
        let second = tokens.maintenance_io.submit(&CancellationToken::new(), move |lane| load_config(lane, &d2, &t2, None, Some(prev))).unwrap().await.unwrap();
        assert!(second.fresh, "symlink target change with identical size/mtime must invalidate cache");
        assert_eq!(second.config.events["Stop"][0].handlers[0].raw["prompt"], json!("bbbb"));

        // Retarget symlink into Never subdirectory inside trusted repo -> must be refused.
        easyhub_fsio::remove_file(&easyhub_fsio::Unlaned, &link).unwrap();
        easyhub_fsio::symlink_file(&easyhub_fsio::Unlaned, &never_hooks, &link).unwrap();
        let prev2 = second.config.clone();
        let third =
            tokens.maintenance_io.submit(&CancellationToken::new(), move |lane| load_config(lane, &data, &trusted, None, Some(prev2))).unwrap().await.unwrap();
        assert!(third.fresh);
        assert!(!third.config.events.contains_key("Stop"), "symlink into Never subdir inside trusted repo must be refused");
    }
}
