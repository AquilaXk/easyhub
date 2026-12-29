//! Volume identity and mount tables for search admission and call charging.

use super::*;

/// Node's name for a content search's request (`requestKind`, native-search-client.mjs:57-62), which a refusal for a
/// volume of given-up reads names ([`FsErrorKind::CancelStalled`]).
pub(super) const CONTENT: &str = "content";

pub(super) fn volume_of(path: &Path) -> String {
    #[cfg(windows)]
    {
        use std::path::Component;
        use std::path::Prefix;
        let Some(Component::Prefix(prefix)) = path.components().next() else { return String::new() };
        match prefix.kind() {
            Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => format!("{}:", char::from(drive).to_ascii_uppercase()),
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                format!(r"\\{}\{}", server.to_string_lossy(), share.to_string_lossy()).to_lowercase()
            }
            Prefix::DeviceNS(device) => format!(r"\\.\{}", device.to_string_lossy()).to_lowercase(),
            Prefix::Verbatim(name) => format!(r"\\?\{}", name.to_string_lossy()).to_lowercase(),
        }
    }
    #[cfg(unix)]
    return unix_io::volume_of(path);
    #[cfg(not(any(windows, unix)))]
    {
        let _ = path;
        String::new()
    }
}

pub(super) static KNOWN: LazyLock<Mutex<std::collections::HashMap<PathBuf, Known>>> = LazyLock::new(Default::default);
pub(super) const KNOWN_ROOTS: usize = 4_096;
pub(super) const KNOWN_FRESH: Duration = Duration::from_secs(5);

pub(super) struct Known {
    pub(super) volume: String,
    pub(super) at: Instant,
    pub(super) fixed: bool,
}

/// The volume `root` is admitted by: the one its last search found it on, else the one its text tells ([`volume_of`]).
pub(super) fn known_volume(root: &Path) -> String {
    locked(&KNOWN).get(root).map_or_else(|| volume_of(root), |known| known.volume.clone())
}

/// The volume a search of `root` found within [`KNOWN_FRESH`].
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn fresh_volume(root: &Path) -> Option<String> {
    locked(&KNOWN).get(root).filter(|known| known.at.elapsed() < KNOWN_FRESH).map(|known| known.volume.clone())
}

pub(super) fn remember_volume(root: &Path, (volume, fixed): (&str, bool)) {
    let mut known = locked(&KNOWN);
    if known.len() >= KNOWN_ROOTS && !known.contains_key(root) {
        known.clear();
    }
    known.insert(root.to_path_buf(), Known { volume: volume.to_owned(), at: Instant::now(), fixed });
}

pub(super) fn telling(root: &Path) -> String {
    format!("telling {}", root.to_string_lossy())
}

/// `root`'s volume by the filesystem's identity and whether it is fixed by the text ([`Known`]): [`volume_id`] on
/// Windows; on Unix the device of the mount its canonical path lies under ([`unix_io::tell`]).
#[cfg_attr(not(feature = "replay-controls"), allow(dead_code))]
pub(super) fn root_volume_id(root: &Path) -> Option<(String, bool)> {
    #[cfg(windows)]
    return volume_id(root);
    #[cfg(unix)]
    return unix_io::tell(root, unix_io::mount_table()).ok().map(|told| (told.volume, told.fixed)).filter(|(v, _)| !v.is_empty());
    #[cfg(not(any(windows, unix)))]
    {
        let _ = root;
        None
    }
}

/// The volume `path` lies on by the filesystem's own identity, on Windows: the volume GUID of the volume mount point
/// `GetVolumePathNameW` finds for it, which follows junctions and mounted folders (`C:\x\j\a`, `j` a junction to a
/// folder of D:, is on D:'s volume); a network share by its `\\server\share` (a mapped drive by the share it maps, a
/// `subst` drive by the folder it stands for). `None` when it cannot be told (a path no volume answers for). It reads
/// on the volumes the path passes through, so only a producer calls it, as its first call ([`Volumes::start`]). With
/// it, whether the volume is fixed by the path's text ([`Known`]): its volume mount point is the root of the drive or
/// share the text names, found without a `subst` or mapped drive's step.
#[cfg(windows)]
pub(super) fn volume_id(path: &Path) -> Option<(String, bool)> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Storage::FileSystem::GetVolumeNameForVolumeMountPointW;
    use windows_sys::Win32::Storage::FileSystem::GetVolumePathNameW;
    use windows_sys::Win32::Storage::FileSystem::QueryDosDeviceW;
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    let text = |buf: &[u16]| String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())]);
    let mut resolved = path.to_path_buf();
    // A `subst` drive stands for a folder, which may be on another such drive: a few steps at most.
    for step in 0..4 {
        let name = wide(resolved.as_os_str());
        let mut point = vec![0u16; 32_768];
        // SAFETY: `name` is NUL-terminated and `point` holds the length given.
        if unsafe { GetVolumePathNameW(name.as_ptr(), point.as_mut_ptr(), point.len() as u32) } == 0 {
            return None;
        }
        let point = text(&point);
        let fixed = step == 0 && own_root(path, &point);
        let mut guid = [0u16; 64];
        // SAFETY: the mount point is NUL-terminated and `guid` holds the length given.
        if unsafe { GetVolumeNameForVolumeMountPointW(wide(point.as_ref()).as_ptr(), guid.as_mut_ptr(), guid.len() as u32) } != 0 {
            return Some((text(&guid).to_ascii_lowercase(), fixed));
        }
        let bare = point.strip_prefix(r"\\?\").unwrap_or(&point);
        let Some(drive) = bare.get(..2).filter(|d| d.ends_with(':') && d.as_bytes()[0].is_ascii_alphabetic()) else {
            return Some((share_key(&point), fixed));
        };
        let mut target = vec![0u16; 32_768];
        // SAFETY: the drive name is NUL-terminated and `target` holds the length given.
        if unsafe { QueryDosDeviceW(wide(drive.as_ref()).as_ptr(), target.as_mut_ptr(), target.len() as u32) } == 0 {
            return Some((drive.to_ascii_lowercase(), false));
        }
        let target = text(&target);
        if let Some(share) = redirected_share(&target) {
            return Some((share, false));
        }
        let Some(folder) = target.strip_prefix(r"\??\") else { return Some((target.to_ascii_lowercase(), false)) };
        let rest: PathBuf = resolved.components().filter(|c| matches!(c, std::path::Component::Normal(_))).collect();
        resolved = PathBuf::from(folder).join(rest);
    }
    None
}

/// Whether `point`, the volume mount point `GetVolumePathNameW` found for `path`, is the root of the drive or share
/// `path`'s text names ([`volume_of`]): `C:\` for `C:\x`, `\\server\share\` for `\\server\share\x`.
#[cfg(windows)]
pub(super) fn own_root(path: &Path, point: &str) -> bool {
    let point = point.strip_prefix(r"\\?\UNC\").map_or_else(|| point.strip_prefix(r"\\?\").unwrap_or(point).to_owned(), |rest| format!(r"\\{rest}"));
    point.trim_end_matches('\\').eq_ignore_ascii_case(&volume_of(path))
}

/// A network volume mount point as a key: `\\?\UNC\server\share\` and `\\server\share\` as `\\server\share\`,
/// lowercased.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn share_key(point: &str) -> String {
    let point = point.strip_prefix(r"\\?\UNC\").map_or_else(|| point.to_owned(), |rest| format!(r"\\{rest}"));
    let mut key = point.to_lowercase();
    if !key.ends_with('\\') {
        key.push('\\');
    }
    key
}

/// The share a mapped drive's device target names (`QueryDosDeviceW`): `\Device\LanmanRedirector\;Z:0000…\srv\share`
/// or `\Device\Mup\;LanmanRedirector\;Z:0000…\srv\share\sub` is `\\srv\share\` ([`share_key`]); `None` for a target
/// that is not a redirected drive.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn redirected_share(target: &str) -> Option<String> {
    let parts: Vec<&str> = target.split('\\').collect();
    let drive = parts.iter().rposition(|part| part.starts_with(';') && part.contains(':'))?;
    let (server, share) = (parts.get(drive + 1)?, parts.get(drive + 2)?);
    (!server.is_empty() && !share.is_empty()).then(|| share_key(&format!(r"\\{server}\{share}")))
}

pub(super) fn charged(mounts: Option<&[(PathBuf, String)]>, root_volume: &str, path: &Path) -> String {
    match mounts {
        Some(mounts) => mounts
            .iter()
            .filter(|(point, _)| path.starts_with(point))
            .max_by_key(|(point, _)| point.components().count())
            .map_or_else(|| root_volume.to_owned(), |(_, volume)| volume.clone()),
        None => format!("unknown mount {}", path.to_string_lossy()),
    }
}

/// The mount points a walk may read on below its root, each with its volume, `None` when the table cannot be read
/// ([`charged`]): Unix, the kernel's table ([`unix_io::mount_table`]); elsewhere none, as a walk follows no junction,
/// mounted folder or link (Node's walk does not either).
pub(super) type MountTable = Box<dyn Fn() -> Option<Vec<(PathBuf, String)>> + Send>;

pub(super) fn mount_table() -> MountTable {
    #[cfg(unix)]
    return Box::new(unix_io::mount_table);
    #[cfg(not(unix))]
    Box::new(|| Some(Vec::new()))
}

pub(super) struct Volumes {
    pub(super) ticket: Option<Arc<Ticket>>,
    /// The producer's slot, not kept by this: a walk's helper threads each keep a clone of it ([`tree::Tree`]), so the
    /// producer ends only once they have, as for the other threads a producer starts.
    pub(super) hold: std::sync::Weak<Started>,
    pub(super) root: PathBuf,
    /// Where the mount points are read from ([`mount_table`]); a test puts a table of its own in its place.
    pub(super) table: MountTable,
    /// The root's volume, empty until told or when it cannot be told.
    pub(super) root_volume: String,
    /// The mount points below the root, as the walk names them, each with its volume ([`charged`]).
    pub(super) mounts: Option<Vec<(PathBuf, String)>>,
    /// The volume named last.
    pub(super) named: String,
}
pub(super) type SharedVolumes = Arc<Mutex<Volumes>>;
impl Volumes {
    pub(super) fn shared(root: &Path) -> SharedVolumes {
        Arc::new(Mutex::new(Self {
            ticket: None,
            hold: std::sync::Weak::new(),
            root: root.to_path_buf(),
            table: mount_table(),
            root_volume: String::new(),
            mounts: Some(Vec::new()),
            named: String::new(),
        }))
    }

    /// The producer that names the volumes, by its slot: until it is set, nothing is named.
    pub(super) fn bind(&mut self, hold: &Hold) {
        self.ticket = Some(hold.ticket.clone());
        self.hold = Arc::downgrade(hold);
    }

    pub(super) fn start(&mut self) -> Result<(), Option<FsErrorKind>> {
        let Some(ticket) = self.ticket.clone() else { return Ok(()) };
        #[cfg(unix)]
        let told = match unix_io::tell(&self.root, (self.table)()) {
            Ok(told) => {
                self.mounts = told.mounts;
                Some(told.volume).filter(|v| !v.is_empty()).inspect(|v| remember_volume(&self.root, (v, told.fixed)))
            }
            Err(_) => {
                self.mounts = None;
                None
            }
        };
        #[cfg(windows)]
        let told = {
            self.mounts = (self.table)();
            match fresh_volume(&self.root).filter(|_| !ticket.retell.load(Ordering::SeqCst)) {
                Some(volume) => Some(volume),
                None => volume_id(&self.root).inspect(|(volume, fixed)| remember_volume(&self.root, (volume, *fixed))).map(|(volume, _)| volume),
            }
        };
        #[cfg(not(any(unix, windows)))]
        let told: Option<String> = {
            self.mounts = (self.table)();
            None
        };
        let Some(id) = told else { return Ok(()) };
        self.root_volume.clone_from(&id);
        self.named.clone_from(&id);
        ticket.read_on(&id)
    }

    /// Before a call that reads on `path`: names its volume ([`charged`]) unless it was named last.
    pub(super) fn name(&mut self, path: &Path) -> Result<(), Option<FsErrorKind>> {
        let Some(ticket) = &self.ticket else { return Ok(()) };
        let volume = charged(self.mounts.as_deref(), &self.root_volume, path);
        if volume == self.named {
            return Ok(());
        }
        ticket.read_on(&volume)?;
        self.named = volume;
        Ok(())
    }

    /// Whether every call below the root reads on the root's volume ([`charged`]): the mount table was read and names no
    /// mount point below it.
    pub(super) fn single(&self) -> bool {
        self.mounts.as_ref().is_some_and(Vec::is_empty)
    }

    /// Whether the mount table names `path` a mount point: a folder, told without a call.
    pub(super) fn mount_point(&self, path: &Path) -> bool {
        self.mounts.as_ref().is_some_and(|mounts| mounts.iter().any(|(point, _)| point == path))
    }
}

/// Free/total space snapshot for a mounted filesystem volume.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolumeSpace {
    pub mount_point: PathBuf,
    pub device: String,
    pub total_bytes: u64,
    pub available_bytes: u64,
}

/// Extracts the APFS synthesized container prefix (e.g. `"/dev/disk3"`) from a macOS APFS volume
/// or sealed-snapshot device name such as `"/dev/disk3s1s1"` or `"/dev/disk3s5"`.
pub fn apfs_container_device(device: &str) -> Option<&str> {
    let rest = device.strip_prefix("/dev/disk")?;
    let disk_digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if disk_digits == 0 {
        return None;
    }
    let after_disk = &rest[disk_digits..];
    let slice = after_disk.strip_prefix('s')?;
    let slice_digits = slice.bytes().take_while(u8::is_ascii_digit).count();
    if slice_digits == 0 {
        return None;
    }
    let tail = &slice[slice_digits..];
    // Optional APFS snapshot suffix (`s<digits>`), nothing else.
    if !tail.is_empty() {
        let snap = tail.strip_prefix('s')?;
        if snap.is_empty() || !snap.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    Some(&device[.."/dev/disk".len() + disk_digits])
}

/// Deduplicates macOS APFS System (`/`) and Data (`/System/Volumes/Data`) volumes (and sibling
/// APFS volumes sharing the same APFS container) into a single drive entry so free-space checks
/// never double-count the same physical container.
pub fn deduplicate_apfs_volumes(entries: Vec<VolumeSpace>) -> Vec<VolumeSpace> {
    let mut out: Vec<VolumeSpace> = Vec::with_capacity(entries.len());
    let mut container_index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for entry in entries {
        let Some(container) = apfs_container_device(&entry.device).map(str::to_owned) else {
            out.push(entry);
            continue;
        };
        if let Some(&idx) = container_index.get(&container) {
            // Prefer `/System/Volumes/Data` over `/` or auxiliary system volumes as the writable representative.
            let is_data = entry.mount_point == Path::new("/System/Volumes/Data");
            let current_is_data = out[idx].mount_point == Path::new("/System/Volumes/Data");
            let is_root = entry.mount_point == Path::new("/");
            let current_is_root = out[idx].mount_point == Path::new("/");
            if is_data || (is_root && !current_is_data && !current_is_root) {
                out[idx] = entry;
            }
        } else {
            container_index.insert(container, out.len());
            out.push(entry);
        }
    }
    out
}

/// Computes total available bytes across `entries`, deduplicating macOS APFS System/Data siblings
/// that share one physical container.
pub fn total_available_space(entries: &[VolumeSpace]) -> u64 {
    deduplicate_apfs_volumes(entries.to_vec()).iter().fold(0u64, |acc, v| acc.saturating_add(v.available_bytes))
}

/// Returns deduplicated mounted volume free-space snapshots on macOS (`getfsstat` with `MNT_NOWAIT`).
#[cfg(target_os = "macos")]
pub fn mounted_volume_spaces() -> Option<Vec<VolumeSpace>> {
    Some(deduplicate_apfs_volumes(unix_io::raw_volume_spaces()?))
}

#[cfg(test)]
mod apfs_space_tests {
    use super::*;

    #[test]
    fn apfs_container_device_parses_apfs_volumes_and_snapshots() {
        assert_eq!(apfs_container_device("/dev/disk3s1s1"), Some("/dev/disk3"));
        assert_eq!(apfs_container_device("/dev/disk3s5"), Some("/dev/disk3"));
        assert_eq!(apfs_container_device("/dev/disk12s2"), Some("/dev/disk12"));
        assert_eq!(apfs_container_device("/dev/disk3"), None);
        assert_eq!(apfs_container_device("/dev/sda1"), None);
        assert_eq!(apfs_container_device("map auto_home"), None);
    }

    #[test]
    fn deduplicate_apfs_volumes_treats_system_and_data_as_single_drive() {
        let entries = vec![
            VolumeSpace { mount_point: PathBuf::from("/"), device: "/dev/disk3s1s1".into(), total_bytes: 500_000_000_000, available_bytes: 120_000_000_000 },
            VolumeSpace {
                mount_point: PathBuf::from("/System/Volumes/Data"),
                device: "/dev/disk3s5".into(),
                total_bytes: 500_000_000_000,
                available_bytes: 120_000_000_000,
            },
            VolumeSpace {
                mount_point: PathBuf::from("/System/Volumes/VM"),
                device: "/dev/disk3s6".into(),
                total_bytes: 500_000_000_000,
                available_bytes: 120_000_000_000,
            },
            VolumeSpace {
                mount_point: PathBuf::from("/Volumes/External"),
                device: "/dev/disk5s1".into(),
                total_bytes: 1_000_000_000_000,
                available_bytes: 200_000_000_000,
            },
        ];
        let deduped = deduplicate_apfs_volumes(entries.clone());
        assert_eq!(deduped.len(), 2, "APFS System + Data + VM collapse into one drive");
        assert_eq!(deduped[0].mount_point, PathBuf::from("/System/Volumes/Data"));
        assert_eq!(deduped[1].mount_point, PathBuf::from("/Volumes/External"));
        assert_eq!(total_available_space(&entries), 320_000_000_000);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_mounted_volume_spaces_never_duplicates_system_and_data_root() {
        let spaces = mounted_volume_spaces().expect("getfsstat succeeds on macOS");
        let has_root = spaces.iter().any(|v| v.mount_point == Path::new("/"));
        let has_data = spaces.iter().any(|v| v.mount_point == Path::new("/System/Volumes/Data"));
        assert!(!(has_root && has_data), "APFS System (/) and Data (/System/Volumes/Data) must not both appear: {spaces:?}");
    }
}
