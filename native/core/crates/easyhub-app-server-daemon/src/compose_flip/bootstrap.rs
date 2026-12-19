use std::sync::Arc;

use easyhub_core_base::state::StateRuntime;
use easyhub_core_config::config::{Config, ConfigLanes};

use crate::compose::ComposeError;

use super::built::Built;

/// Where the boot retirement reads the shipped files (`defaults/shipped-history.json`, skills, agents, ...): the one root every reader of
/// the shipped files uses, `EASYHUB_ROOT` or else `<package>/src`. A packaged desktop sets `EASYHUB_ROOT` to the unpacked tree, as the
/// archive itself cannot be read as files.
pub(crate) fn retirement_paths(
    package_root: &std::path::Path,
    data_dir: &std::path::Path,
    env: &dyn Fn(&str) -> Option<std::ffi::OsString>,
) -> easyhub_core_config::workflow::WorkflowPaths {
    easyhub_core_config::workflow::WorkflowPaths { root: easyhub_store::paths::Paths::plugin_root_of(package_root, env), data: data_dir.to_path_buf() }
}

/// The configuration file of the data directory the core is composed over (`configPath()` of `shared/config.mjs`, which reads
/// `EASYHUB_DATA_DIR` when it is called: the core's data directory is the one it was started with).
pub(crate) fn config_file(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join(easyhub_core_config::user_data::CONFIG_FILE)
}

/// Section 1 of `real_core`: the one section state, the first-start retirement of shipped copies, the config and its separations.
pub(super) async fn open_state_and_config(b: &Built) -> Result<(Arc<StateRuntime>, Config, easyhub_app_protocol::v1::DefaultsSeparation), ComposeError> {
    // The app feed has ONE section state: the composed one (`ComposedCore::sections()`, which `serving::start` takes too); a second would split the sections.
    let routes = Arc::new(easyhub_core_base::state::ScopedRouteTable::default());
    let state = Arc::new(StateRuntime {
        publisher: Arc::new(easyhub_core_base::state::StateHub::new(b.sections.clone(), routes.clone())),
        routes,
        app: b.sections.clone(),
    });
    // Node's `prepareStandaloneEnvironment` (once per process and data dir, at the first runtime start, before any config load) retires the user's untouched copies of
    // shipped skills, workflows, agents, output styles and orchestration modes into `backups/`, so the shipped versions apply again.
    {
        let paths = retirement_paths(&b.package_root, &b.data_dir, &|name| (b.env)(name).map(std::ffi::OsString::from));
        easyhub_core_base::support::on_lane(b.tokens.maintenance_io, &easyhub_rt::CancellationToken::new(), move |lane| {
            easyhub_core_config::workflow::retire::retire_seeded_copies(lane, &paths, &|| {
                easyhub_rt::utc_now!().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            })
        })
        .await
        .map_err(|e| ComposeError::Config(format!("{e:?}")))?
        .map_err(ComposeError::Config)?;
    }
    let (config, _config_changes) =
        Config::open(config_file(&b.data_dir), state.publisher.clone(), ConfigLanes { read: b.tokens.interactive_io, write: b.tokens.durability_io })
            .await
            .map_err(|e| ComposeError::Config(format!("{e:?}")))?;
    // Node's boot runs `ensureDefaultsSeparated` before any session reads the config: a file from before the separation is backed up and
    // rewritten with only what differs from the defaults (the agent roster as a delta: advisor starts off) and takes the marker.
    let boot_ms = easyhub_core_session::session::Clock::now_ms(&easyhub_core_session::session::SystemClock);
    b.log.boot_mark("before-config-separate-defaults");
    config.separate_defaults(boot_ms).await.map_err(|e| ComposeError::Config(format!("{e:?}")))?;
    // From K1 the daemon is the only config writer, so the desktop's one-time `desktop` section separation
    // (`DesktopSettingsStore.separateDefaults`, which Node's app ran at app-ready, after the daemon had separated the file) runs here, as
    // a pass of its own with its own backup. Once this returns the `desktop` section is separated, or (as in Node, where the app's catch wrote
    // `defaults-separation-failed` to its diagnostics log and went on) the failure is on record, the marker unset for the next start's retry.
    let desktop_ms = easyhub_core_session::session::Clock::now_ms(&easyhub_core_session::session::SystemClock);
    let defaults_separation = crate::desktop_defaults::separate(&config, desktop_ms, boot_ms).await;
    config.adopt_legacy_markdown_view(b.user_data_dir.clone()).await.map_err(|e| ComposeError::Config(format!("{e:?}")))?;
    // Node's notification store stamps `migratedAt: now` when it first loads with no document; so does the boot (notify owner: `audience.rs`
    // reads `migrated_at()` and no longer sees 0 for a store nobody wrote). The desktop pass above carried it when it wrote.
    config.stamp_notifications(boot_ms).await.map_err(|e| ComposeError::Config(format!("{e:?}")))?;
    Ok((state, config, defaults_separation))
}
