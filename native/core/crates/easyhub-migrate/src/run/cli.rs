//! `easyhubd migrate`: the argument-driven entry. SPEC/LR define the subcommand only as
//! "convert a 1.4.5 data directory (one-shot)", resumable by running it again; there is
//! no status, dry-run or verify mode (the journal and `complete.json` are the status).
//! Home histories are handed to `serve`, which owns the prerequisite bot classification.

use std::ffi::OsString;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use easyhub_store::paths::Paths;
use easyhub_store::schema::migration::Complete;

use super::Front;
use super::MigrateOptions;
use super::Migrator;
use super::product_drivers;
use crate::error::Blocked;
use crate::framework::MigrationRoots;
use crate::index::IndexProjector;
use crate::session::context_blobs::OfficeExtractor;

/// Arguments of `easyhubd migrate`; every `None` falls back to the environment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrateArgs {
    /// `<D>`: `--data-dir`, else the daemon's data dir ([`Paths`]: `$EASYHUB_DATA_DIR`, else
    /// `<$EASYHUB_HOME or ~/.easyhub>/data`).
    pub data_dir: Option<PathBuf>,
    /// `<H>`: `--home`, else `$EASYHUB_HOME`, else `~/.easyhub`.
    pub home: Option<PathBuf>,
    /// `<P>`: the launcher's `--desktop-profile`, else `$EASYHUB_DESKTOP_USER_DATA`; with neither there is no profile and none is migrated.
    pub desktop_profile: Option<PathBuf>,
}

/// Exit status: the migration reached `complete.json` (now or in an earlier run).
pub const EXIT_COMPLETE: u8 = 0;
/// Exit status: `migration_blocked` (SM §11.5); running again resumes.
pub const EXIT_BLOCKED: u8 = 1;
/// Exit status: no data dir could be resolved (no home in the environment).
pub const EXIT_NO_DATA_DIR: u8 = 2;

/// The roots `args` names under the environment `env` and the user home `user_home`
/// (`os.homedir()`); `None` when neither the arguments nor the environment give a home.
pub fn resolve_roots(args: &MigrateArgs, env: &dyn Fn(&str) -> Option<OsString>, user_home: Option<PathBuf>) -> Option<MigrationRoots> {
    let set = |name: &str| env(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let easyhub_home = || user_home.as_ref().map(|h| h.join(".easyhub"));
    // The data dir the daemon serves; the migration has no plugin root to resolve, so the
    // package root `Paths` only reads for that is left empty.
    let data = match &args.data_dir {
        Some(dir) => dir.clone(),
        None => Paths::resolve(Path::new(""), env, user_home.clone())?.data_dir,
    };
    let home = args.home.clone().or_else(|| set("EASYHUB_HOME")).or_else(easyhub_home)?;
    let profile = crate::desktop_profile::desktop_profile_dir_with(args.desktop_profile.as_deref(), env);
    Some(MigrationRoots { data, home, profile })
}

/// Runs (or resumes) the migration of the roots `args` resolves to.
pub fn migrate(roots: MigrationRoots, projector: Arc<dyn IndexProjector>, office: OfficeExtractor) -> Result<Complete, Blocked> {
    Migrator::new(roots, product_drivers(projector, office), MigrateOptions::default()).run()
}

/// Runs (or resumes) what a core waits for before it serves ([`Migrator::front`]); the rest is the returned
/// [`super::Back`], which converts the sessions behind the serving core. `options.verified` and a `projector` that names
/// its serving index are that core's way to take each session in.
pub fn front(roots: MigrationRoots, projector: Arc<dyn IndexProjector>, office: OfficeExtractor, options: MigrateOptions) -> Result<super::Front, Blocked> {
    front_with(roots, projector, office, options, &|| {})
}

/// [`front`], calling `on_converting` once before earlier-version data is actually converted.
pub fn front_with(
    roots: MigrationRoots,
    projector: Arc<dyn IndexProjector>,
    office: OfficeExtractor,
    options: MigrateOptions,
    on_converting: &dyn Fn(),
) -> Result<super::Front, Blocked> {
    Migrator::new(roots, product_drivers(projector, office), options).front_with(on_converting)
}

/// The roots of `easyhubd migrate`: `args` over the process environment; when there are none,
/// says why on stderr and gives `EXIT_NO_DATA_DIR`.
pub fn roots(args: &MigrateArgs) -> Result<MigrationRoots, u8> {
    resolve_roots(args, &|name| std::env::var_os(name), std::env::home_dir()).ok_or_else(|| {
        eprintln!("easyhubd migrate: no data dir (set --data-dir, EASYHUB_DATA_DIR or HOME)");
        EXIT_NO_DATA_DIR
    })
}

/// `easyhubd migrate` over [`roots`]: runs the migration, prints `complete.json` on stdout or the
/// blocking error on stderr, and returns the exit status (`EXIT_*`). Call it outside every async
/// context: `office` is driven with its runtime handle from this thread.
pub fn main(roots: MigrationRoots, projector: Arc<dyn IndexProjector>, office: OfficeExtractor) -> u8 {
    let outcome = match front(roots, projector, office, MigrateOptions::default()) {
        Ok(Front::Complete(complete)) => Ok(complete),
        Ok(Front::Pending(back)) if back.has_pending_home_history() => {
            eprintln!("easyhubd migrate: migration_blocked: run easyhubd serve with these roots to classify bots before converting their home histories");
            return EXIT_BLOCKED;
        }
        Ok(Front::Pending(back)) => back.run(),
        Err(blocked) => Err(blocked),
    };
    match outcome {
        Ok(complete) => {
            println!("{}", serde_json::to_string(&complete).expect("complete encodes"));
            EXIT_COMPLETE
        }
        Err(blocked) => {
            eprintln!("easyhubd migrate: migration_blocked: {blocked}");
            EXIT_BLOCKED
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| vars.iter().find(|(k, _)| *k == name).map(|(_, v)| OsString::from(v))
    }

    #[test]
    fn arguments_win_over_the_environment() {
        let args = MigrateArgs { data_dir: Some("/d".into()), home: Some("/h".into()), desktop_profile: Some("/p".into()) };
        let vars = [("EASYHUB_DATA_DIR", "/x"), ("EASYHUB_HOME", "/y")];
        let roots = resolve_roots(&args, &env(&vars), Some("/u".into())).unwrap();
        assert_eq!(roots.data, Path::new("/d"));
        assert_eq!(roots.home, Path::new("/h"));
        assert!(roots.profile.unwrap().ends_with("p"));
    }

    #[test]
    fn defaults_follow_the_user_home() {
        let roots = resolve_roots(&MigrateArgs::default(), &env(&[]), Some("/u".into())).unwrap();
        assert_eq!(roots.data, Path::new("/u").join(".easyhub").join("data"));
        assert_eq!(roots.home, Path::new("/u").join(".easyhub"));
        assert_eq!(resolve_roots(&MigrateArgs::default(), &env(&[]), None), None);
    }

    /// Node's `resolvePluginData()`: `EASYHUB_DATA_DIR || join(EASYHUB_HOME || ~/.easyhub, 'data')`,
    /// the same dir the daemon serves (`easyhub_store::paths::Paths`).
    #[test]
    fn the_data_dir_follows_easyhub_home_as_the_daemon_does() {
        let vars = [("EASYHUB_HOME", "/x")];
        let roots = resolve_roots(&MigrateArgs::default(), &env(&vars), Some("/u".into())).unwrap();
        assert_eq!(roots.data, Path::new("/x").join("data"));
        assert_eq!(roots.home, Path::new("/x"));
        let daemon = Paths::resolve(Path::new("/pkg"), &env(&vars), Some("/u".into())).unwrap();
        assert_eq!(roots.data, daemon.data_dir);
        let empty = [("EASYHUB_HOME", ""), ("EASYHUB_DATA_DIR", "")];
        let roots = resolve_roots(&MigrateArgs::default(), &env(&empty), Some("/u".into())).unwrap();
        assert_eq!(roots.data, Path::new("/u").join(".easyhub").join("data"), "empty counts as unset");
    }
}
