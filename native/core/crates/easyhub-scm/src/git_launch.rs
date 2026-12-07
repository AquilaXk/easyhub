//! The git executable a child is started with, and the environment it starts with
//! (`src/runtime/shared/git-launch.mjs` at b6f10295a).
//!
//! On Windows `git` on PATH is usually Git for Windows' launcher, `<root>\cmd\git.exe` (or the
//! identical `<root>\bin\git.exe`), which only prepares an environment and starts
//! `<root>\<msystem>\bin\git.exe`. When PATH's git is that launcher the children start the real
//! binary directly with the environment the launcher would have built (git-wrapper.c's
//! `setup_environment`). Anything else — another platform, a scoop shim, MinGit, a `git.exe`
//! outside such a layout, an ambiguous or incomplete install — keeps plain `git` and the
//! caller's environment.

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::OnceLock;

use easyhub_fsio::ReadProof;

/// The wrapper's compile-time MSYSTEM, lower-cased, names its binary directory.
const MSYSTEM_DIRECTORIES: [&str; 3] = ["mingw64", "clangarm64", "mingw32"];

/// `resolveGitLaunch`'s answer: the layout behind PATH's `git`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub command: String,
    pub root: String,
    pub msystem: String,
    pub msys_config: Vec<String>,
}

/// What a child is started with: the program, and the environment variables to set on top of
/// the inherited ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub program: String,
    pub env: Vec<(String, String)>,
}

fn is_file<P: ReadProof>(proof: &P, path: &Path) -> bool {
    easyhub_fsio::metadata(proof, path).is_ok_and(|meta| meta.is_file())
}

fn is_dir<P: ReadProof>(proof: &P, path: &Path) -> bool {
    easyhub_fsio::metadata(proof, path).is_ok_and(|meta| meta.is_dir())
}

/// `path.win32.isAbsolute`.
fn win32_is_absolute(entry: &str) -> bool {
    let bytes = entry.as_bytes();
    let separator = |byte: u8| byte == b'/' || byte == b'\\';
    match bytes {
        [] => false,
        [first, ..] if separator(*first) => true,
        [letter, b':', third, ..] => letter.is_ascii_alphabetic() && separator(*third),
        _ => false,
    }
}

/// libuv's search for a bare `git` (no directory, no extension): each PATH entry in order,
/// `git.com` before `git.exe`.
fn launcher_on_path<P: ReadProof>(proof: &P, path_value: &str) -> Option<PathBuf> {
    for raw in path_value.split(';') {
        let raw = raw.trim();
        let entry = raw.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')).unwrap_or(raw);
        if entry.is_empty() {
            continue;
        }
        // A relative entry resolves against each child's cwd: not decidable once.
        if !win32_is_absolute(entry) {
            return None;
        }
        if is_file(proof, &Path::new(entry).join("git.com")) {
            return None;
        }
        let candidate = Path::new(entry).join("git.exe");
        if is_file(proof, &candidate) {
            return Some(candidate);
        }
    }
    None
}

/// `realpathSync.native`: libuv drops the `\\?\` of a drive path and turns `\\?\UNC\server\share`
/// into `\\server\share`; any other verbatim form is an error.
pub fn native_realpath<P: ReadProof>(proof: &P, path: &Path) -> Option<String> {
    let resolved = easyhub_fsio::canonicalize(proof, path).ok()?.to_string_lossy().into_owned();
    let Some(rest) = resolved.strip_prefix(r"\\?\") else {
        return Some(resolved);
    };
    normalize_verbatim(rest)
}

/// The part after `\\?\` of a final path name, as libuv words it.
pub fn normalize_verbatim(after_prefix: &str) -> Option<String> {
    if let Some(unc) = after_prefix.strip_prefix(r"UNC\") {
        return Some(format!(r"\\{unc}"));
    }
    let bytes = after_prefix.as_bytes();
    (bytes.len() >= 3 && bytes[1] == b':' && bytes[2] == b'\\').then(|| after_prefix.to_owned())
}

/// etc\git-bash.config `MSYS=` lines, each prepended to MSYS in file order.
fn read_msys_config<P: ReadProof>(proof: &P, root: &Path) -> Vec<String> {
    let Ok(bytes) = easyhub_fsio::read(proof, root.join("etc").join("git-bash.config")) else {
        return Vec::new();
    };
    String::from_utf8_lossy(&bytes)
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter_map(|line| line.strip_prefix("MSYS=").map(str::to_owned))
        .collect()
}

/// `process.platform` of this build: the platform the product resolves its own git for.
pub const BUILD_PLATFORM: &str = if cfg!(windows) {
    "win32"
} else if cfg!(target_os = "macos") {
    "darwin"
} else {
    "linux"
};

/// `resolveGitLaunch({ platform, pathValue })`: only Windows has a launcher to bypass.
pub fn resolve_layout<P: ReadProof>(proof: &P, platform: &str, path_value: &str) -> Option<Layout> {
    if platform != "win32" {
        return None;
    }
    let found = launcher_on_path(proof, path_value)?;
    let launcher = PathBuf::from(native_realpath(proof, &found)?);
    if !launcher.file_name()?.eq_ignore_ascii_case("git.exe") {
        return None;
    }
    let directory = launcher.parent()?;
    let name = directory.file_name()?;
    if !name.eq_ignore_ascii_case("cmd") && !name.eq_ignore_ascii_case("bin") {
        return None;
    }
    let root = directory.parent()?;
    // The installer and PortableGit ship git-bash.exe; MinGit and other layouts do not.
    if !is_file(proof, &root.join("git-bash.exe")) || !is_dir(proof, &root.join("usr").join("bin")) {
        return None;
    }
    let installed: Vec<&str> = MSYSTEM_DIRECTORIES.into_iter().filter(|name| is_file(proof, &root.join(name).join("bin").join("git.exe"))).collect();
    let [msystem_directory] = installed.as_slice() else {
        return None;
    };
    Some(Layout {
        command: root.join(msystem_directory).join("bin").join("git.exe").to_string_lossy().into_owned(),
        root: root.to_string_lossy().into_owned(),
        msystem: msystem_directory.to_uppercase(),
        msys_config: read_msys_config(proof, root),
    })
}

pub type Env = Vec<(String, String)>;

/// Windows names are case-insensitive. Of several spellings in one environment Node passes the
/// first in sorted order to the child, so that one is read and written.
fn env_key(env: &Env, name: &str) -> String {
    let upper = name.to_uppercase();
    env.iter().map(|(key, _)| key).filter(|key| key.to_uppercase() == upper).min().cloned().unwrap_or_else(|| name.to_owned())
}

fn env_value(env: &Env, name: &str) -> Option<String> {
    let key = env_key(env, name);
    env.iter().find(|(k, _)| *k == key).map(|(_, value)| value.clone())
}

fn env_set(env: &mut Env, name: &str, value: String) {
    let key = env_key(env, name);
    match env.iter_mut().find(|(k, _)| *k == key) {
        Some(entry) => entry.1 = value,
        None => env.push((key, value)),
    }
}

/// The wrapper's my_path_append: one backslash between the parts.
fn append_path(list: &str, part: &str) -> String {
    if list.ends_with('\\') { format!("{list}{part}") } else { format!("{list}\\{part}") }
}

/// `path.win32.join(base, 'System32')`, for comparing a directory with the system one.
fn win32_join_system32(base: &str) -> String {
    let unified = format!("{base}\\System32").replace('/', "\\");
    let (prefix, rest) = match unified.strip_prefix(r"\\") {
        Some(unc) => (r"\\", unc),
        None => ("", unified.as_str()),
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split('\\').filter(|p| !p.is_empty() && *p != ".") {
        if part == ".." && parts.last().is_some_and(|last| *last != ".." && !last.ends_with(':')) {
            parts.pop();
        } else {
            parts.push(part);
        }
    }
    let rooted = if prefix.is_empty() && rest.starts_with('\\') { "\\" } else { prefix };
    format!("{rooted}{}", parts.join("\\"))
}

fn is_system_directory(path: &str, system_root: &str) -> bool {
    path.to_lowercase() == win32_join_system32(system_root).to_lowercase()
}

/// `SystemRoot || windir || 'C:\Windows'` of this process.
fn process_system_root() -> String {
    ["SystemRoot", "windir"].iter().find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty())).unwrap_or_else(|| "C:\\Windows".to_owned())
}

/// `gitLaunchEnvironment(layout, base)`: `base` as the launcher would hand it to the real git
/// (setup_environment).
pub fn launch_environment<P: ReadProof>(proof: &P, layout: &Layout, base: &Env) -> Env {
    launch_environment_in(proof, layout, base, &process_system_root())
}

fn launch_environment_with(layout: &Layout, base: &Env, system_root: &str, mut probe_dir: impl FnMut(&Path) -> Option<bool>) -> Option<Env> {
    let mut env = base.clone();
    env_set(&mut env, "MSYSTEM", layout.msystem.clone());
    if env_value(&env, "PLINK_PROTOCOL").is_none() {
        env_set(&mut env, "PLINK_PROTOCOL", "ssh".to_owned());
    }
    if env_value(&env, "HOME").is_none() {
        let home_path = env_value(&env, "HOMEPATH");
        let drive = format!("{}{}", env_value(&env, "HOMEDRIVE").unwrap_or_default(), home_path.clone().unwrap_or_default());
        let use_drive = if home_path.is_some() && !is_system_directory(&drive, system_root) { probe_dir(Path::new(&drive))? } else { false };
        if use_drive {
            env_set(&mut env, "HOME", drive);
        } else if let Some(profile) = env_value(&env, "USERPROFILE") {
            env_set(&mut env, "HOME", profile);
        }
    }
    // <root>\<msystem>\bin;<root>\usr\bin;<HOME>\bin; ahead of the inherited PATH.
    let prefix = format!(
        "{};{}{}",
        append_path(&layout.root, &format!("{}\\bin", layout.msystem.to_lowercase())),
        append_path(&layout.root, "usr\\bin;"),
        append_path(&env_value(&env, "HOME").unwrap_or_default(), "bin;"),
    );
    let path = format!("{prefix}{}", env_value(&env, "PATH").unwrap_or_default());
    env_set(&mut env, "PATH", path);
    for msys in &layout.msys_config {
        let joined = match env_value(&env, "MSYS") {
            None => msys.clone(),
            Some(current) => format!("{msys} {current}"),
        };
        env_set(&mut env, "MSYS", joined);
    }
    Some(env)
}

fn launch_environment_in<P: ReadProof>(proof: &P, layout: &Layout, base: &Env, system_root: &str) -> Env {
    launch_environment_with(layout, base, system_root, |dir| Some(is_dir(proof, dir))).expect("lane probe always decides")
}

fn launch_from_layout(layout: Layout, base: &Env, built: Env) -> Launch {
    let changed = built.into_iter().filter(|(key, value)| base.iter().find(|(k, _)| k == key).is_none_or(|(_, before)| before != value)).collect();
    Launch { program: layout.command, env: changed }
}

/// PATH value -> its layout (or none), resolved once per PATH: a child is started with the git
/// its own environment's PATH names, as bare `git` is.
fn resolved() -> &'static Mutex<HashMap<String, Option<Layout>>> {
    static RESOLVED: OnceLock<Mutex<HashMap<String, Option<Layout>>>> = OnceLock::new();
    RESOLVED.get_or_init(Mutex::default)
}

fn layout_for<P: ReadProof>(proof: &P, path_value: &str) -> Option<Layout> {
    let mut cache = resolved().lock().unwrap_or_else(|e| e.into_inner());
    cache.entry(path_value.to_owned()).or_insert_with(|| resolve_layout(proof, BUILD_PLATFORM, path_value)).clone()
}

/// The environment of this process.
pub fn process_env() -> Env {
    std::env::vars_os().map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned())).collect()
}

/// `gitCommand(env)` and `gitChildEnv(env)` together, for `base` (the environment the child
/// would inherit): the program, and the variables that differ from `base`.
pub fn launch_for<P: ReadProof>(proof: &P, base: &Env) -> Launch {
    let Some(layout) = layout_for(proof, &env_value(base, "PATH").unwrap_or_default()) else {
        return Launch { program: "git".to_owned(), env: Vec::new() };
    };
    let built = launch_environment(proof, &layout, base);
    launch_from_layout(layout, base, built)
}

/// [launch_for] when this PATH was resolved before and no filesystem probe is needed: no file
/// system is touched, so a caller may take it without leaving its turn. Returns `None` if this
/// PATH is uncached or if `HOME` is unset and `HOMEPATH` requires an `is_dir` check on a lane.
pub fn launch_if_resolved(base: &Env) -> Option<Launch> {
    let path = env_value(base, "PATH").unwrap_or_default();
    let cached = resolved().lock().unwrap_or_else(|e| e.into_inner()).get(&path).cloned()?;
    let Some(layout) = cached else {
        return Some(Launch { program: "git".to_owned(), env: Vec::new() });
    };
    let built = launch_environment_with(&layout, base, &process_system_root(), |_| None)?;
    Some(launch_from_layout(layout, base, built))
}

/// `gitCommand()`: the program a git child of this process is started with, and the one a
/// timeout message names (`run-child.mjs`: `${command} ${args} timed out after ${ms}ms`).
pub fn git_command() -> String {
    let base = process_env();
    layout_for(&easyhub_fsio::Unlaned, &env_value(&base, "PATH").unwrap_or_default()).map_or_else(|| "git".to_owned(), |layout| layout.command)
}

/// `forgetMissingGit`: whether a spawn of `program` failed because that resolved binary is gone
/// (an uninstalled or moved Git). Its resolutions are dropped then, so the next resolution reads
/// PATH afresh.
pub fn forget_missing<P: ReadProof>(proof: &P, program: &str) -> bool {
    if program == "git" || is_file(proof, Path::new(program)) {
        return false;
    }
    resolved().lock().unwrap_or_else(|e| e.into_inner()).retain(|_, layout| layout.as_ref().is_none_or(|l| l.command != program));
    true
}

/// Whether PATH (`env`'s, else this process's) holds the file a bare `git` child is started from, found without starting it:
/// the spawner starts an extensionless name as `<name>.exe` on Windows whatever `PATHEXT` lists. Blocking: call it from a lane job.
pub fn git_on_path<P: easyhub_fsio::ReadProof>(proof: &P, env: Option<&HashMap<String, String>>) -> bool {
    easyhub_core_api::domain::command::which(proof, if cfg!(windows) { "git.exe" } else { "git" }, env, None).is_some()
}

#[cfg(test)]
mod launch_tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Env {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    fn layout(msys_config: &[&str]) -> Layout {
        Layout {
            command: "C:\\Git\\mingw64\\bin\\git.exe".into(),
            root: "C:\\Git".into(),
            msystem: "MINGW64".into(),
            msys_config: msys_config.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    /// Only Windows has a launcher to bypass: elsewhere, whatever PATH holds, plain `git` is started.
    #[test]
    fn no_layout_is_resolved_off_windows() {
        for platform in ["linux", "darwin"] {
            assert_eq!(resolve_layout(&easyhub_fsio::Unlaned, platform, "C:\\Git\\cmd"), None);
        }
    }

    /// The launcher's environment: the MSYSTEM of the install, ssh as the PLINK protocol unless set, HOME from the user profile when
    /// the home variables name nothing usable, the install's directories ahead of PATH, and each `MSYS=` line of the install's
    /// config prepended in file order.
    #[test]
    fn the_launch_environment_is_what_the_launcher_would_build() {
        let base = env(&[("Path", "C:\\Windows"), ("USERPROFILE", "C:\\Users\\me")]);
        let built = launch_environment_in(&easyhub_fsio::Unlaned, &layout(&[]), &base, "C:\\Windows");
        let get = |name: &str| built.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        assert_eq!(get("MSYSTEM"), Some("MINGW64"));
        assert_eq!(get("PLINK_PROTOCOL"), Some("ssh"));
        assert_eq!(get("HOME"), Some("C:\\Users\\me"));
        assert_eq!(get("Path"), Some("C:\\Git\\mingw64\\bin;C:\\Git\\usr\\bin;C:\\Users\\me\\bin;C:\\Windows"), "the variable keeps the spelling it had");
        assert_eq!(get("PATH"), None);

        let kept = env(&[("PATH", "p"), ("HOME", "C:\\h"), ("PLINK_PROTOCOL", "telnet"), ("MSYS", "old")]);
        let built = launch_environment_in(&easyhub_fsio::Unlaned, &layout(&["a", "b"]), &kept, "C:\\Windows");
        let get = |name: &str| built.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        assert_eq!((get("HOME"), get("PLINK_PROTOCOL")), (Some("C:\\h"), Some("telnet")));
        assert_eq!(get("MSYS"), Some("b a old"));
        assert_eq!(get("PATH"), Some("C:\\Git\\mingw64\\bin;C:\\Git\\usr\\bin;C:\\h\\bin;p"));
    }

    /// A home drive and path that name a folder that does not exist are not used: HOME falls back to the user profile.
    #[test]
    fn a_home_that_does_not_exist_is_replaced_by_the_user_profile() {
        let base = env(&[("PATH", "p"), ("HOMEDRIVE", "Z:"), ("HOMEPATH", "\\no\\such\\home"), ("USERPROFILE", "C:\\Users\\me")]);
        let built = launch_environment_in(&easyhub_fsio::Unlaned, &layout(&[]), &base, "C:\\Windows");
        assert_eq!(built.iter().find(|(k, _)| k == "HOME").map(|(_, v)| v.as_str()), Some("C:\\Users\\me"));
    }

    /// An install laid out `<root>\<cmd|bin>\git.exe` with `git-bash.exe`, `usr\bin` and exactly one `<msystem>\bin\git.exe`.
    #[cfg(windows)]
    fn install(root: &Path, launcher_dir: &str, msystems: &[&str]) {
        easyhub_testkit::create_dir_all(root.join(launcher_dir));
        easyhub_testkit::write(root.join(launcher_dir).join("git.exe"), b"");
        easyhub_testkit::write(root.join("git-bash.exe"), b"");
        easyhub_testkit::create_dir_all(root.join("usr").join("bin"));
        for msystem in msystems {
            easyhub_testkit::create_dir_all(root.join(msystem).join("bin"));
            easyhub_testkit::write(root.join(msystem).join("bin").join("git.exe"), b"");
        }
    }

    #[cfg(windows)]
    #[test]
    fn git_for_windows_launcher_resolves_to_the_real_git_of_its_install() {
        for launcher_dir in ["cmd", "bin"] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("Git");
            install(&root, launcher_dir, &["mingw64"]);
            easyhub_testkit::create_dir_all(root.join("etc"));
            easyhub_testkit::write(root.join("etc").join("git-bash.config"), "x=1\r\nMSYS=winsymlinks:nativestrict\r\nMSYS=noglob\n");
            let real_root = native_realpath(&easyhub_fsio::Unlaned, &root).unwrap();
            let found = resolve_layout(&easyhub_fsio::Unlaned, "win32", &format!("{};C:\\Elsewhere", root.join(launcher_dir).display())).expect(launcher_dir);
            assert_eq!(found.root, real_root);
            assert_eq!(found.command, format!("{real_root}\\mingw64\\bin\\git.exe"));
            assert_eq!(found.msystem, "MINGW64");
            assert_eq!(found.msys_config, ["winsymlinks:nativestrict", "noglob"]);
        }
    }

    /// Anything but the plain Git for Windows layout keeps plain `git`: MinGit (no `git-bash.exe`), a launcher in a folder not named
    /// `cmd` or `bin`, two or no `<msystem>\bin\git.exe`, a relative PATH entry before it, or a `git.com` ahead of the `git.exe`.
    #[cfg(windows)]
    #[test]
    fn other_layouts_keep_plain_git() {
        let dir = tempfile::tempdir().unwrap();
        let path_of = |root: &Path, launcher_dir: &str| format!("{}", root.join(launcher_dir).display());
        let mingit = dir.path().join("mingit");
        install(&mingit, "cmd", &["mingw64"]);
        easyhub_testkit::remove_file(mingit.join("git-bash.exe"));
        assert_eq!(resolve_layout(&easyhub_fsio::Unlaned, "win32", &path_of(&mingit, "cmd")), None);

        let shim = dir.path().join("scoop");
        install(&shim, "shims", &["mingw64"]);
        assert_eq!(resolve_layout(&easyhub_fsio::Unlaned, "win32", &path_of(&shim, "shims")), None);

        let two = dir.path().join("two");
        install(&two, "cmd", &["mingw64", "mingw32"]);
        assert_eq!(resolve_layout(&easyhub_fsio::Unlaned, "win32", &path_of(&two, "cmd")), None);

        let none = dir.path().join("none");
        install(&none, "cmd", &[]);
        assert_eq!(resolve_layout(&easyhub_fsio::Unlaned, "win32", &path_of(&none, "cmd")), None);

        let good = dir.path().join("good");
        install(&good, "cmd", &["mingw64"]);
        assert!(resolve_layout(&easyhub_fsio::Unlaned, "win32", &path_of(&good, "cmd")).is_some());
        assert_eq!(
            resolve_layout(&easyhub_fsio::Unlaned, "win32", &format!("relative;{}", path_of(&good, "cmd"))),
            None,
            "a relative entry cannot be decided once"
        );
        easyhub_testkit::write(good.join("cmd").join("git.com"), b"");
        assert_eq!(resolve_layout(&easyhub_fsio::Unlaned, "win32", &path_of(&good, "cmd")), None, "git.com is found before git.exe");
        assert_eq!(resolve_layout(&easyhub_fsio::Unlaned, "win32", ""), None);
    }

    /// The first PATH entry that holds a `git.exe` decides, a quoted entry is read unquoted, and an empty one is skipped.
    #[cfg(windows)]
    #[test]
    fn the_first_git_on_path_decides() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        install(&first, "cmd", &["mingw64"]);
        install(&second, "cmd", &["mingw64"]);
        let path = format!(";\"{}\";{}", first.join("cmd").display(), second.join("cmd").display());
        let found = resolve_layout(&easyhub_fsio::Unlaned, "win32", &path).unwrap();
        assert_eq!(found.root, native_realpath(&easyhub_fsio::Unlaned, &first).unwrap());
    }

    /// A resolved binary that is gone (an uninstalled Git) is forgotten; plain `git` and a binary still there are not.
    #[test]
    fn a_missing_resolved_binary_is_forgotten_and_others_are_not() {
        assert!(!forget_missing(&easyhub_fsio::Unlaned, "git"));
        let dir = tempfile::tempdir().unwrap();
        let present = dir.path().join("git.exe");
        easyhub_testkit::write(&present, b"");
        assert!(!forget_missing(&easyhub_fsio::Unlaned, &present.to_string_lossy()));
        assert!(forget_missing(&easyhub_fsio::Unlaned, &dir.path().join("gone.exe").to_string_lossy()));
    }

    #[test]
    fn launch_if_resolved_never_touches_disk_and_defers_when_homepath_needs_probe() {
        let key_some = format!("__easyhub_test_cached_some_{}__", std::process::id());
        let key_none = format!("__easyhub_test_cached_none_{}__", std::process::id());
        {
            let mut cache = resolved().lock().unwrap_or_else(|e| e.into_inner());
            cache.insert(key_some.clone(), Some(layout(&[])));
            cache.insert(key_none.clone(), None);
        }
        let plain = launch_if_resolved(&env(&[("PATH", &key_none)])).expect("cached None resolves purely");
        assert_eq!(plain, Launch { program: "git".to_owned(), env: Vec::new() });

        let with_home = launch_if_resolved(&env(&[("PATH", &key_some), ("HOME", "C:\\h")])).expect("cached layout with HOME resolves purely");
        assert_eq!(with_home.program, "C:\\Git\\mingw64\\bin\\git.exe");

        let needs_probe = launch_if_resolved(&env(&[("PATH", &key_some), ("HOMEDRIVE", "C:"), ("HOMEPATH", "\\Users\\me")]));
        assert_eq!(needs_probe, None, "HOMEPATH probe must defer to the lane instead of touching the filesystem");

        let mut cache = resolved().lock().unwrap_or_else(|e| e.into_inner());
        cache.remove(&key_some);
        cache.remove(&key_none);
    }
}
