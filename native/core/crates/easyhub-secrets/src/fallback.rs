//! The Linux fallback file: on a headless host with no keychain provider (an SSH server, WSL) a
//! secret is kept in `<plugin data>/secrets/<account>.secret` — one owner-only (0600) file per
//! account in an owner-only (0700) directory, written atomically, never in the config file
//! (`keychain-cjs.cjs` "Linux fallback file").
//!
//! A read re-verifies that layout (no symlink, a regular file, this user's, no group or other
//! access) and treats a store that fails it as unreadable. Only a host that positively has no
//! provider uses it; a locked keyring must be unlocked, and an unknown failure fails closed.
//!
//! Order: the keychain is always tried first and wins when it has the account; the file is read
//! only when the keychain has nothing (or cannot be read), so a value saved here stays readable
//! after a keychain becomes available, and a later save into an available keychain supersedes
//! (and removes) the file value.

// The file layout code is POSIX-only and used on Linux; elsewhere the fallback is inert.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use easyhub_fsio::ReadProof;
use easyhub_fsio::WriteProof;
use easyhub_rt::DurabilityIo;

use super::SecretError;
use super::SecretStore;
use super::on_lane;

/// How a stat disqualifies the store, as the repair it needs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unsafe {
    /// A symlink or not a regular file / directory: remove it.
    Type,
    /// Someone else's: chown it.
    Owner,
    /// Group or other can reach it: chmod it.
    Permissions,
}

/// `encodeURIComponent` of an account name (the file name).
fn encode_component(account: &str) -> String {
    let mut out = String::new();
    for byte in account.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn unsafe_error(message: &str, kind: Option<Unsafe>) -> SecretError {
    SecretError::new(format!("{message}{}", kind.map(|k| format!(" ({k:?})")).unwrap_or_default()))
}

#[derive(Clone)]
struct SecretsFiles {
    dir: PathBuf,
}

impl SecretsFiles {
    fn new(plugin_data: &Path) -> Self {
        Self { dir: plugin_data.join("secrets") }
    }

    fn file(&self, account: &str) -> PathBuf {
        self.dir.join(format!("{}.secret", encode_component(account)))
    }
}

#[cfg(unix)]
mod fs_unix {
    use std::fs;
    use std::io::Read;
    use std::io::Write;
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn unsafe_kind(meta: &fs::Metadata, directory: bool) -> Option<Unsafe> {
        let right_type = if directory { meta.is_dir() } else { meta.is_file() };
        if !right_type {
            return Some(Unsafe::Type);
        }
        // SAFETY: getuid has no preconditions.
        if meta.uid() != unsafe { libc::getuid() } {
            return Some(Unsafe::Owner);
        }
        (meta.mode() & 0o077 != 0).then_some(Unsafe::Permissions)
    }

    /// The verified secrets directory, or `None` when absent. A symlink, a non-directory or a
    /// directory owned by someone else is refused; when `require_private` is set, group or other
    /// access is refused as well.
    fn verify_dir<P: ReadProof>(lane: &P, files: &SecretsFiles, require_private: bool) -> Result<Option<PathBuf>, SecretError> {
        let io = |e: std::io::Error| SecretError::new(e.to_string());
        let before = match easyhub_fsio::symlink_metadata(lane, &files.dir) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io(e)),
        };
        let kind = unsafe_kind(&before, true);
        if kind.is_some_and(|k| k != Unsafe::Permissions || require_private) {
            return Err(unsafe_error("the secrets directory is not a private directory owned by this user", kind));
        }
        Ok(Some(files.dir.clone()))
    }

    /// Creates or verifies the secrets directory and repairs its mode to 0700. A symlink, a
    /// non-directory or a directory owned by someone else is refused: following it would chmod
    /// and write outside the data dir.
    fn ensure_dir<P: WriteProof>(lane: &P, files: &SecretsFiles) -> Result<PathBuf, SecretError> {
        let io = |e: std::io::Error| SecretError::new(e.to_string());
        let before = match easyhub_fsio::symlink_metadata(lane, &files.dir) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if let Some(parent) = files.dir.parent() {
                    easyhub_fsio::DirBuilder::new().recursive(true).mode(0o700).create(lane, parent).map_err(io)?;
                }
                easyhub_fsio::DirBuilder::new().mode(0o700).create(lane, &files.dir).map_err(io)?;
                easyhub_fsio::symlink_metadata(lane, &files.dir).map_err(io)?
            }
            Err(e) => return Err(io(e)),
        };
        let kind = unsafe_kind(&before, true);
        if kind.is_some_and(|k| k != Unsafe::Permissions) {
            return Err(unsafe_error("the secrets directory is not a private directory owned by this user", kind));
        }
        easyhub_fsio::set_permissions(lane, &files.dir, fs::Permissions::from_mode(0o700)).map_err(io)?;
        // The chmod must have hit the directory that was verified, not a swapped-in link.
        let after = easyhub_fsio::symlink_metadata(lane, &files.dir).map_err(io)?;
        if !after.is_dir() || after.ino() != before.ino() || after.dev() != before.dev() {
            return Err(unsafe_error("the secrets directory changed while it was being secured", None));
        }
        Ok(files.dir.clone())
    }

    /// A stored value is served only from a private regular file owned by this user, opened
    /// without following a symlink or blocking on a FIFO and judged by fstat on the descriptor
    /// that is actually read.
    pub fn get<P: ReadProof>(lane: &P, files: &SecretsFiles, account: &str) -> Result<Option<String>, SecretError> {
        #[cfg(feature = "count-work")]
        crate::work::secret_read();
        if verify_dir(lane, files, true)?.is_none() {
            return Ok(None);
        }
        let opened = easyhub_fsio::File::open_with_flags(lane, files.file(account), libc::O_NOFOLLOW | libc::O_NONBLOCK);
        let mut file = match opened {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
                return Err(unsafe_error("the secret file is a symbolic link, not a private file", Some(Unsafe::Type)));
            }
            Err(e) => return Err(SecretError::new(e.to_string())),
        };
        let meta = file.metadata(lane).map_err(|e| SecretError::new(e.to_string()))?;
        if let Some(kind) = unsafe_kind(&meta, false) {
            return Err(unsafe_error("the secret file is not a private regular file owned by this user", Some(kind)));
        }
        let mut text = String::new();
        file.read_to_string(&mut text).map_err(|e| SecretError::new(e.to_string()))?;
        Ok((!text.is_empty()).then_some(text))
    }

    pub fn set<P: WriteProof>(lane: &P, files: &SecretsFiles, account: &str, value: &str) -> std::io::Result<()> {
        let dir = ensure_dir(lane, files).map_err(|e| std::io::Error::other(e.message))?;
        let target = files.file(account);
        let temporary = dir.join(format!(
            "{}.easyhub-tmp-{}-{:08x}",
            target.file_name().and_then(|n| n.to_str()).unwrap_or("secret"),
            std::process::id(),
            rand::random::<u32>()
        ));
        let written = (|| {
            let mut file = easyhub_fsio::OpenOptions::new().write(true).create_new(true).mode(0o600).open(lane, &temporary)?;
            file.write_all(value.as_bytes())?;
            file.sync_all(lane)?;
            easyhub_fsio::rename(lane, &temporary, &target)?;
            let _ = easyhub_fsio::set_permissions(lane, &target, fs::Permissions::from_mode(0o600));
            if let Ok(directory) = easyhub_fsio::File::open(lane, &dir) {
                let _ = directory.sync_all(lane);
            }
            Ok(())
        })();
        if written.is_err() {
            let _ = easyhub_fsio::remove_file(lane, &temporary);
        }
        written
    }

    pub fn remove<P: WriteProof>(lane: &P, files: &SecretsFiles, account: &str) -> Result<(), SecretError> {
        if verify_dir(lane, files, false)?.is_none() {
            return Ok(());
        }
        match easyhub_fsio::remove_file(lane, files.file(account)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(SecretError::new(e.to_string())),
        }
    }

    /// `(dir, kind)` when the store has a layout `get` refuses (so its keys read as absent).
    pub fn unsafe_store<P: ReadProof>(lane: &P, files: &SecretsFiles) -> Option<(PathBuf, Unsafe)> {
        match verify_dir(lane, files, true) {
            Ok(None) => None,
            Ok(Some(dir)) => easyhub_fsio::read_dir(lane, &dir).ok()?.flatten().find_map(|entry| {
                let name = entry.file_name();
                if !name.to_string_lossy().ends_with(".secret") {
                    return None;
                }
                let kind = unsafe_kind(&easyhub_fsio::symlink_metadata(lane, entry.path()).ok()?, false)?;
                Some((dir.clone(), kind))
            }),
            Err(_) => Some((files.dir.clone(), Unsafe::Type)),
        }
    }
}

#[cfg(not(unix))]
mod fs_unix {
    use super::*;

    pub fn get<P: ReadProof>(_: &P, _: &SecretsFiles, _: &str) -> Result<Option<String>, SecretError> {
        Ok(None)
    }
    pub fn set<P: WriteProof>(_: &P, _: &SecretsFiles, _: &str, _: &str) -> std::io::Result<()> {
        Err(std::io::Error::other("the secrets file is a Linux fallback"))
    }
    pub fn remove<P: WriteProof>(_: &P, _: &SecretsFiles, _: &str) -> Result<(), SecretError> {
        Ok(())
    }
    pub fn unsafe_store<P: ReadProof>(_: &P, _: &SecretsFiles) -> Option<(PathBuf, Unsafe)> {
        None
    }
}

/// The layout problem that makes the fallback store's keys read as absent, if any (for the
/// keychain status). Call it from a lane job.
pub fn unsafe_store<P: ReadProof>(lane: &P, plugin_data: &Path) -> Option<(PathBuf, Unsafe)> {
    if cfg!(target_os = "linux") { fs_unix::unsafe_store(lane, &SecretsFiles::new(plugin_data)) } else { None }
}

/// The keychain with the private secrets file behind it, for hosts with no keychain provider.
pub struct FallbackStore {
    keychain: Arc<dyn SecretStore>,
    files: SecretsFiles,
    io: DurabilityIo,
}

impl FallbackStore {
    pub fn new(keychain: Arc<dyn SecretStore>, plugin_data: &Path, io: DurabilityIo) -> Self {
        Self { keychain, files: SecretsFiles::new(plugin_data), io }
    }

    async fn file_get(&self, account: &str) -> Result<Option<String>, SecretError> {
        if !cfg!(target_os = "linux") {
            return Ok(None);
        }
        let (files, account) = (self.files.clone(), account.to_owned());
        on_lane(self.io, move |lane| fs_unix::get(lane, &files, &account)).await?
    }

    async fn file_remove(&self, account: &str) -> Result<(), SecretError> {
        if !cfg!(target_os = "linux") {
            return Ok(());
        }
        let (files, account) = (self.files.clone(), account.to_owned());
        on_lane(self.io, move |lane| fs_unix::remove(lane, &files, &account)).await?
    }
}

#[async_trait]
impl SecretStore for FallbackStore {
    async fn probe_keychain(&self, interactive: bool) -> Result<(), SecretError> {
        self.keychain.probe_keychain(interactive).await
    }

    async fn get(&self, account: &str) -> Result<Option<String>, SecretError> {
        match self.keychain.get(account).await {
            Ok(Some(value)) => Ok(Some(value)),
            Ok(None) => self.file_get(account).await,
            // An unreadable keychain: a secret saved to the file is still there; otherwise the
            // keychain error stands, never masked by an unreadable file.
            Err(error) => match self.file_get(account).await.ok().flatten() {
                Some(value) => Ok(Some(value)),
                None => Err(error),
            },
        }
    }

    async fn set(&self, account: &str, value: &str) -> Result<(), SecretError> {
        match self.keychain.set(account, value).await {
            Ok(()) => {
                // The file value is now stale; best effort, the keychain write succeeded.
                if let Err(error) = self.file_remove(account).await {
                    tracing::debug!(%error, "could not remove superseded fallback secret");
                }
                Ok(())
            }
            Err(error) if error.no_provider && cfg!(target_os = "linux") => {
                let (files, account, value) = (self.files.clone(), account.to_owned(), value.to_owned());
                // The message carries the filesystem error only, never the value.
                on_lane(self.io, move |lane| fs_unix::set(lane, &files, &account, &value)).await?.map_err(|e| {
                    let reason = e.raw_os_error().map_or_else(|| "unknown error".to_owned(), |c| format!("os error {c}"));
                    SecretError::new(format!("{}\n  The private secrets file could not be written either: {reason}", error.message))
                })
            }
            Err(error) => Err(error),
        }
    }

    async fn delete(&self, account: &str) -> Result<(), SecretError> {
        self.file_remove(account).await?;
        match self.keychain.delete(account).await {
            Ok(()) => Ok(()),
            // No keychain provider here: nothing can be stored in it to delete.
            Err(error) if error.no_provider && cfg!(target_os = "linux") => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// `hasFallbackSecret`: a value the keychain holds wins over the file; an unreadable file
    /// or keychain counts as "not served by the file". `Err` only when a read never ran.
    async fn is_fallback(&self, account: &str) -> Result<bool, SecretError> {
        match self.keychain.get(account).await {
            Ok(Some(_)) => return Ok(false),
            Err(error) if error.unrun => return Err(error),
            _ => {}
        }
        match self.file_get(account).await {
            Ok(value) => Ok(value.is_some()),
            Err(error) if error.unrun => Err(error),
            Err(_) => Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_are_uri_components() {
        assert_eq!(encode_component("mcp-oauth.ab12"), "mcp-oauth.ab12");
        assert_eq!(encode_component("a/b c"), "a%2Fb%20c");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_file_layout_is_private_and_a_loosened_one_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let data = tempfile::tempdir().unwrap();
        let files = SecretsFiles::new(data.path());
        let proof = &easyhub_fsio::Unlaned;
        assert_eq!(fs_unix::get(proof, &files, "acct").unwrap(), None);
        fs_unix::set(proof, &files, "acct", "s3cret").unwrap();
        assert_eq!(fs_unix::get(proof, &files, "acct").unwrap().as_deref(), Some("s3cret"));
        let mode = |p: &Path| easyhub_fsio::metadata(proof, p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&data.path().join("secrets")), mode(&files.file("acct"))), (0o700, 0o600));
        easyhub_fsio::set_permissions(proof, files.file("acct"), std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(fs_unix::get(proof, &files, "acct").is_err(), "group/other access makes the store unreadable");
        assert_eq!(unsafe_store(proof, data.path()).map(|(_, k)| k), Some(Unsafe::Permissions));
        easyhub_fsio::set_permissions(proof, files.file("acct"), std::fs::Permissions::from_mode(0o600)).unwrap();
        fs_unix::remove(proof, &files, "acct").unwrap();
        assert_eq!(fs_unix::get(proof, &files, "acct").unwrap(), None);
    }

    /// The file of an account is `encodeURIComponent(account).secret` under `secrets/`, and holds the value as it is.
    #[test]
    fn the_file_of_an_account_is_its_uri_encoded_name() {
        let files = SecretsFiles::new(Path::new("data"));
        for (account, name) in [("plain", "plain.secret"), ("a/b c", "a%2Fb%20c.secret"), ("é", "%C3%A9.secret"), ("mcp-oauth.ab12", "mcp-oauth.ab12.secret")]
        {
            assert_eq!(files.file(account).file_name().unwrap().to_str().unwrap(), name, "{account}");
            assert_eq!(files.file(account).parent().unwrap(), Path::new("data").join("secrets"));
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_private_file_in_the_store_is_read_and_labelled_a_fallback() {
        use std::os::unix::fs::PermissionsExt;
        let data = tempfile::tempdir().unwrap();
        let dir = data.path().join("secrets");
        let proof = &easyhub_fsio::Unlaned;
        easyhub_fsio::create_dir_all(proof, &dir).unwrap();
        easyhub_fsio::set_permissions(proof, &dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        easyhub_fsio::write(proof, dir.join("a%2Fb.secret"), "value with spaces").unwrap();
        easyhub_fsio::set_permissions(proof, dir.join("a%2Fb.secret"), std::fs::Permissions::from_mode(0o600)).unwrap();
        let store = FallbackStore::new(Arc::new(crate::MemoryStore::default()), data.path(), easyhub_rt::testing::tokens().durability_io);
        assert_eq!(store.get("a/b").await.unwrap().as_deref(), Some("value with spaces"));
        assert!(store.is_fallback("a/b").await.unwrap());
        assert_eq!(store.get("absent").await.unwrap(), None);
        assert!(!store.is_fallback("absent").await.unwrap());
    }
}
