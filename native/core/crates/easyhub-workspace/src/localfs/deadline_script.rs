//! Search deadlines a replay scripts instead of a clock, for the searches whose root lies under a scripted scope. The
//! rest of the deadline's handling is the production one.

use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::PoisonError;

/// The scopes [`unstick`] released, and its signal.
static UNSTUCK: (Mutex<Vec<PathBuf>>, std::sync::Condvar) = (Mutex::new(Vec::new()), std::sync::Condvar::new());

/// Ends the held calls of the searches under `scope` ([`Script::Stuck`]), and of every later one under it.
pub fn unstick(scope: &Path) {
    UNSTUCK.0.lock().unwrap_or_else(PoisonError::into_inner).push(scope.to_path_buf());
    UNSTUCK.1.notify_all();
}

/// A search held in a call that ignores its cancel ([`Script::Stuck`]).
pub(super) struct Held {
    pub(super) root: PathBuf,
}

/// A search that queues nothing and ends when stopped, holding the search it stands for until then.
pub(super) struct Silent {
    pub(super) _search: Box<dyn Send>,
}

#[derive(Clone, Copy, Debug)]
pub enum Script {
    /// The soft deadline passes once this many files with matches were searched, or when the search ends (a
    /// deadline that passed during its last file).
    AfterFiles(usize),
    /// The soft deadline never passes: every search of the recording answered before its own, however long the
    /// replay's machine takes to reach the same point.
    Unpassed,
    /// The search never answers: it queues nothing and ends only when stopped (a server stuck past every deadline).
    Silent,
    /// Every slot is taken and the queue is full: a walk or search that stands for a search-server request is refused
    /// ([`super::Producers::enqueue`], [`super::FsErrorKind::Saturated`]).
    QueueFull,
    /// The search is held in a call that ignores its cancel (a read on a dead mount) until [`unstick`] releases the
    /// searches under its scope: it is given up once its stream let go of it and the grace has passed.
    Stuck,
}
/// A batch oplock held on a file, as a recorder's `lib/oplock-holder.ps1` holds it: another handle's open of the
/// file for its data breaks the oplock and waits, as the break is never acknowledged, until this is dropped.
#[cfg(windows)]
pub struct OplockHold {
    file: windows_sys::Win32::Foundation::HANDLE,
    event: windows_sys::Win32::Foundation::HANDLE,
    /// The request's OVERLAPPED, written by the system until the request completes.
    overlapped: Box<windows_sys::Win32::System::IO::OVERLAPPED>,
}
#[cfg(windows)]
impl OplockHold {
    pub fn new(path: &Path) -> std::io::Result<Self> {
        use std::os::windows::ffi::OsStrExt as _;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::Storage::FileSystem::CreateFileW;
        use windows_sys::Win32::System::IO::DeviceIoControl;
        use windows_sys::Win32::System::Threading::CreateEventW;
        const GENERIC_READ: u32 = 0x8000_0000;
        const SHARE_ALL: u32 = 7;
        const OPEN_EXISTING: u32 = 3;
        const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
        const FSCTL_REQUEST_BATCH_OPLOCK: u32 = 0x0009_0008;
        const ERROR_IO_PENDING: i32 = 997;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: `wide` is a NUL-terminated path; the handle returned is owned here.
        let file = unsafe { CreateFileW(wide.as_ptr(), GENERIC_READ, SHARE_ALL, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_OVERLAPPED, std::ptr::null_mut()) };
        if file == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: a manual-reset event, unnamed; the handle is owned here.
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        // SAFETY: OVERLAPPED is plain data; zeroed is its initial state.
        let mut overlapped: Box<windows_sys::Win32::System::IO::OVERLAPPED> = Box::new(unsafe { std::mem::zeroed() });
        overlapped.hEvent = event;
        // SAFETY: `file` is open for overlapped I/O; the OVERLAPPED lives in a box this keeps until the request ends.
        let done =
            unsafe { DeviceIoControl(file, FSCTL_REQUEST_BATCH_OPLOCK, std::ptr::null(), 0, std::ptr::null_mut(), 0, std::ptr::null_mut(), &mut *overlapped) };
        let error = std::io::Error::last_os_error();
        if done != 0 || error.raw_os_error() != Some(ERROR_IO_PENDING) {
            // SAFETY: both handles are owned here; a request that is not pending holds no reference to the OVERLAPPED.
            unsafe {
                CloseHandle(file);
                CloseHandle(event);
            }
            return Err(std::io::Error::other(format!("no batch oplock on {}: {error}", path.display())));
        }
        Ok(Self { file, event, overlapped })
    }

    /// Waits at most `limit` for the oplock's break: another handle's open of the file, now waiting.
    pub fn wait_broken(&self, limit: std::time::Duration) -> bool {
        let ms = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: `event` is open.
        unsafe { windows_sys::Win32::System::Threading::WaitForSingleObject(self.event, ms) == 0 }
    }
}
#[cfg(windows)]
impl Drop for OplockHold {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        // SAFETY: the handles are owned here. Closing the file ends the request (it completes, setting the event), so
        // the OVERLAPPED is freed only once the system is done with it; one not done within 10 s is leaked instead.
        unsafe {
            CloseHandle(self.file);
            let ended = windows_sys::Win32::System::Threading::WaitForSingleObject(self.event, 10_000) == 0;
            CloseHandle(self.event);
            if !ended {
                std::mem::forget(std::mem::replace(&mut self.overlapped, Box::new(std::mem::zeroed())));
            }
        }
    }
}
impl super::Produce<easyhub_core_api::domain::fs::SearchMatch> for Held {
    fn run(self: Box<Self>, _out: super::Out<easyhub_core_api::domain::fs::SearchMatch>, hold: super::Hold) {
        // Its root's volume told as a search tells it, so its give-up charges that volume.
        let volumes = super::Volumes::shared(&self.root);
        let mut volumes = super::locked(&volumes);
        volumes.bind(&hold);
        let _ = volumes.start();
        drop(volumes);
        let mut unstuck = UNSTUCK.0.lock().unwrap_or_else(PoisonError::into_inner);
        while !unstuck.iter().any(|scope| self.root.starts_with(scope)) {
            unstuck = UNSTUCK.1.wait(unstuck).unwrap_or_else(PoisonError::into_inner);
        }
    }
}
static SCRIPTS: Mutex<Vec<(PathBuf, Script)>> = Mutex::new(Vec::new());
/// Scripts the searches under `scope` (`None` removes the script).
pub fn set(scope: &Path, script: Option<Script>) {
    let mut scripts = SCRIPTS.lock().unwrap_or_else(PoisonError::into_inner);
    scripts.retain(|(s, _)| s != scope);
    if let Some(script) = script {
        scripts.push((scope.to_path_buf(), script));
    }
}
pub(super) fn for_root(root: &Path) -> Option<Script> {
    let scripts = SCRIPTS.lock().unwrap_or_else(PoisonError::into_inner);
    scripts.iter().find(|(scope, _)| root.starts_with(scope)).map(|(_, script)| *script)
}
pub(super) fn queue_full(root: &Path) -> bool {
    matches!(for_root(root), Some(Script::QueueFull))
}
impl super::Produce<easyhub_core_api::domain::fs::SearchMatch> for Silent {
    fn run(self: Box<Self>, out: super::Out<easyhub_core_api::domain::fs::SearchMatch>, _hold: super::Hold) {
        while !out.ctl.stopped() {
            easyhub_fsio::sleep(&easyhub_fsio::Unlaned, std::time::Duration::from_millis(1));
        }
        // The search it stands for ends before the hold `close` waits for (parameters drop in reverse order, the
        // hold first).
        drop(self);
    }
}
