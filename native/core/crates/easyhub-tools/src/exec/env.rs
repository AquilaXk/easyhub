//! The environment of a model shell: the daemon's environment minus loader,
//! agent-socket, credential and host-identity variables, a UTF-8 locale, the session scratch
//! directory as TEMP, and the skill launcher directory first on PATH.

use std::path::Path;
use std::path::PathBuf;

use easyhub_core_api::domain::process::EnvSpec;
use sha2::Digest;
use sha2::Sha256;

/// Whether `scrubLoaderVars`, `scrubProviderSecrets` or `scrubRuntimeRootVars` removes `name`.
/// Matching is ASCII case-insensitive so mixed-case or Windows spellings cannot slip past.
pub fn is_scrubbed(name: &str) -> bool {
    easyhub_js::env_scrub::is_scrubbed(name)
}

/// `<data>/scratch/s.<sha256(id)[..16]>`, or `None` for an id that is not `[A-Za-z0-9_-]+`.
pub fn session_scratch_dir(data_dir: &Path, session_id: &str) -> Option<PathBuf> {
    let usable = !session_id.is_empty() && session_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if !usable {
        return None;
    }
    let digest = Sha256::digest(session_id.as_bytes());
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    Some(data_dir.join("scratch").join(format!("s.{hex}")))
}

pub struct ShellEnv<'a> {
    pub cwd: &'a str,
    pub windows: bool,
    pub scratch_dir: Option<&'a Path>,
    pub skill_launcher_dir: Option<&'a Path>,
}

/// The `EnvSpec` of one shell run over the daemon's variables `vars`.
pub fn shell_env(vars: &[(String, String)], shell: &ShellEnv<'_>) -> EnvSpec {
    let has = |name: &str| vars.iter().any(|(k, _)| k == name);
    let mut set =
        vec![("LANG".to_owned(), "C.UTF-8".to_owned()), ("LC_ALL".to_owned(), "C.UTF-8".to_owned()), ("EASYHUB_SESSION_CWD".to_owned(), shell.cwd.to_owned())];
    if shell.windows {
        if !has("PYTHONUTF8") {
            set.push(("PYTHONUTF8".into(), "1".into()));
        }
        if !has("PYTHONIOENCODING") {
            set.push(("PYTHONIOENCODING".into(), "utf-8".into()));
        }
    }
    if let Some(dir) = shell.skill_launcher_dir {
        let delimiter = if shell.windows { ';' } else { ':' };
        let key = if shell.windows { vars.iter().map(|(k, _)| k.as_str()).find(|k| k.eq_ignore_ascii_case("PATH")) } else { None }.unwrap_or("PATH");
        let dir = dir.to_string_lossy().into_owned();
        let current = vars.iter().find(|(k, _)| k == key).map_or("", |(_, v)| v.as_str());
        let entries = current.split(delimiter).filter(|e| !e.is_empty() && *e != dir);
        let path: Vec<&str> = std::iter::once(dir.as_str()).chain(entries).collect();
        set.push((key.to_owned(), path.join(&delimiter.to_string())));
    }
    if let Some(dir) = shell.scratch_dir {
        let dir = dir.to_string_lossy().into_owned();
        for name in ["TEMP", "TMP", "TMPDIR"] {
            set.push((name.to_owned(), dir.clone()));
        }
    }
    let remove = vars.iter().map(|(k, _)| k.clone()).filter(|k| is_scrubbed(k)).collect();
    EnvSpec { inherit: true, set, remove }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    #[test]
    fn scrubbing_equals_nodes_lists() {
        for name in [
            "NODE_OPTIONS",
            "node_options",
            "LD_PRELOAD",
            "ld_preload",
            "LD_AUDIT",
            "DYLD_FRAMEWORK_PATH",
            "SSH_AUTH_SOCK",
            "IFS",
            "OPENAI_API_KEY",
            "openai_api_key",
            "FOO_API_KEY",
            "DB_PASSWORD",
            "DB_PASS",
            "PGPASSFILE",
            "GIT_ASKPASS",
            "SENTRY_DSN",
            "REDIS_URL",
            "MYSQL_PWD",
            "REDISCLI_AUTH",
            "PGSERVICEFILE",
            "STRIPE_SECRET_KEY",
            "MY_SECRET",
            "AWS_SESSION_TOKEN",
            "GH_TOKEN",
            "X_PRIVATE_KEY",
            "EASYHUB_ROOT",
            "easyhub_root",
            "NODE_ENV",
            "ELECTRON_RUN_AS_NODE",
            "EASYHUB_SERVER_PID",
            "npm_config__auth",
            "SERVICE_CREDENTIALS",
        ] {
            assert!(is_scrubbed(name), "{name}");
        }
        for name in [
            "PATH",
            "HOME",
            "PWD",
            "OLDPWD",
            "AWS_REGION",
            "GITHUB_WORKSPACE",
            "NPM_CONFIG_CACHE",
            "GPG_KEY",
            "NEXT_PUBLIC_API_KEY",
            "VITE_FIREBASE_API_KEY",
            "PUBLIC_TOKEN",
            "MY_KEY",
            "TOKEN_COUNT",
        ] {
            assert!(!is_scrubbed(name), "{name}");
        }
    }

    #[test]
    fn locale_scratch_and_launcher_path_are_applied() {
        let env = shell_env(
            &vars(&[("Path", "C:\\a;C:\\launch;C:\\b"), ("OPENAI_API_KEY", "k"), ("HOME", "h")]),
            &ShellEnv { cwd: "C:\\w", windows: true, scratch_dir: Some(Path::new("C:\\s")), skill_launcher_dir: Some(Path::new("C:\\launch")) },
        );
        assert!(env.inherit);
        assert_eq!(env.remove, vec!["OPENAI_API_KEY".to_owned()]);
        let get = |name: &str| env.set.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        assert_eq!(get("LANG"), Some("C.UTF-8"));
        assert_eq!(get("EASYHUB_SESSION_CWD"), Some("C:\\w"));
        assert_eq!(get("PYTHONUTF8"), Some("1"));
        assert_eq!(get("Path"), Some("C:\\launch;C:\\a;C:\\b"));
        assert_eq!(get("TMPDIR"), Some("C:\\s"));
    }

    #[test]
    fn scratch_dir_is_named_by_a_digest_of_a_usable_id() {
        let dir = session_scratch_dir(Path::new("/d"), "sess_1").unwrap();
        // sha256("sess_1")[..8 bytes]
        assert_eq!(dir.file_name().unwrap().to_str().unwrap().len(), 2 + 16);
        assert!(session_scratch_dir(Path::new("/d"), "bad id").is_none());
        assert!(session_scratch_dir(Path::new("/d"), "").is_none());
    }
}

/// `envFlag`: unset, empty or unrecognised keeps `fallback`; only the documented spellings flip it.
pub fn env_flag(name: &str, fallback: bool) -> bool {
    let Ok(raw) = std::env::var(name) else { return fallback };
    match easyhub_js::js_trim(&raw).to_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "off" | "no" => false,
        _ => fallback,
    }
}
