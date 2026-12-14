//! Win32 user32/kernel32 bindings and the testable `Native` trait for foreground leases.

pub(super) const LSFW_LOCK: u32 = 1;
pub(super) const LSFW_UNLOCK: u32 = 2;

/// What a LockSetForegroundWindow call returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Call {
    pub ok: bool,
    /// GetLastError after a false return, else 0.
    pub error: u32,
}

/// The calls of the lease thread; an `Err` is a call that could not be made.
/// The production implementation is `Win32`; tests stand in for user32.
pub trait Native: Send + 'static {
    /// Milliseconds on the performance counter.
    fn now(&self) -> std::result::Result<f64, String>;
    fn foreground_process_id(&self) -> std::result::Result<u32, String>;
    /// LockSetForegroundWindow(LSFW_LOCK).
    fn lock(&self) -> std::result::Result<Call, String>;
    /// LockSetForegroundWindow(LSFW_UNLOCK): false when this process does not
    /// hold the lock, which includes Windows having lifted it.
    fn unlock(&self) -> std::result::Result<Call, String>;
}

type Hwnd = isize;

#[link(name = "user32", kind = "raw-dylib")]
unsafe extern "system" {
    fn GetForegroundWindow() -> Hwnd;
    fn GetWindowThreadProcessId(hwnd: Hwnd, process_id: *mut u32) -> u32;
    fn LockSetForegroundWindow(code: u32) -> i32;
}

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn QueryPerformanceCounter(count: *mut i64) -> i32;
    fn QueryPerformanceFrequency(frequency: *mut i64) -> i32;
}

pub(super) fn lock_set_foreground(code: u32) -> Call {
    // SAFETY: `LockSetForegroundWindow` takes only a Win32 lock/unlock flag value and has no pointer preconditions.
    let ok = unsafe { LockSetForegroundWindow(code) } != 0;
    let error = if ok { 0 } else { std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32 };
    Call { ok, error }
}

/// The real user32 and kernel32.
pub struct Win32 {
    ticks_per_ms: f64,
}

impl Win32 {
    pub fn new() -> std::result::Result<Self, String> {
        let mut frequency = 0i64;
        // SAFETY: `&mut frequency` is a valid, aligned out-pointer to an `i64` for `QueryPerformanceFrequency`.
        if unsafe { QueryPerformanceFrequency(&mut frequency) } == 0 || frequency <= 0 {
            return Err("QueryPerformanceFrequency failed".to_owned());
        }
        Ok(Self { ticks_per_ms: frequency as f64 / 1000.0 })
    }
}

impl Native for Win32 {
    fn now(&self) -> std::result::Result<f64, String> {
        let mut count = 0i64;
        // SAFETY: `&mut count` is a valid, aligned out-pointer to an `i64` for `QueryPerformanceCounter`.
        if unsafe { QueryPerformanceCounter(&mut count) } == 0 {
            return Err("QueryPerformanceCounter failed".to_owned());
        }
        Ok(count as f64 / self.ticks_per_ms)
    }

    fn foreground_process_id(&self) -> std::result::Result<u32, String> {
        // SAFETY: `GetForegroundWindow` takes no arguments and returns 0 when no foreground window exists.
        let window = unsafe { GetForegroundWindow() };
        if window == 0 {
            return Ok(0);
        }
        let mut pid = 0u32;
        // SAFETY: `window` is a non-null HWND from `GetForegroundWindow` and `&mut pid` is a valid aligned `u32` out-pointer.
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
        Ok(pid)
    }

    fn lock(&self) -> std::result::Result<Call, String> {
        Ok(lock_set_foreground(LSFW_LOCK))
    }

    fn unlock(&self) -> std::result::Result<Call, String> {
        Ok(lock_set_foreground(LSFW_UNLOCK))
    }
}
