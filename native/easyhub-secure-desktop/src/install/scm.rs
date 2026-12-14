//! Windows Service Control Manager (SCM) operations: registration, lifecycle waits, and recovery actions.

use std::time::{Duration, Instant};

use windows::Win32::Security::DACL_SECURITY_INFORMATION;
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService, CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW,
    QueryServiceStatusEx, SC_ACTION, SC_ACTION_NONE, SC_ACTION_RESTART, SC_HANDLE, SC_MANAGER_ALL_ACCESS, SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO,
    SERVICE_ALL_ACCESS, SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONFIG_FAILURE_ACTIONS_FLAG, SERVICE_CONTROL_STOP, SERVICE_DEMAND_START, SERVICE_ERROR_NORMAL,
    SERVICE_FAILURE_ACTIONS_FLAG, SERVICE_FAILURE_ACTIONSW, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS,
    SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_PROCESS, SERVICE_STOP, SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_WIN32_OWN_PROCESS,
    SetServiceObjectSecurity, StartServiceW,
};
use windows::core::{PCWSTR, PWSTR};

use super::apps_entry::write_apps_entry;
use crate::helper::SHUTDOWN_DEADLINE;
use crate::security::service_sddl;
use crate::service::SERVICE_START_WAIT_HINT_MS;
use crate::winutil::{SecurityDescriptor, is_win32_error, wide};
use crate::{log, paths};

const DELETE_ACCESS: u32 = 0x0001_0000; // DELETE
const ERROR_SERVICE_DOES_NOT_EXIST: u32 = 1060;

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn service_stop_bound() -> Duration {
    let hint = SHUTDOWN_DEADLINE.as_millis() as u32;
    SHUTDOWN_DEADLINE + stall_window(hint) + wait_slice(hint)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn service_start_bound() -> Duration {
    stall_window(SERVICE_START_WAIT_HINT_MS) + wait_slice(SERVICE_START_WAIT_HINT_MS)
}

/// RAII wrapper for an SC_HANDLE.
pub(super) struct ScHandle(pub(super) SC_HANDLE);
impl Drop for ScHandle {
    fn drop(&mut self) {
        // SAFETY: `ScHandle` exclusively owns a valid service or SCM handle.
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

/// Open the service control manager with `access`.
pub(super) fn open_manager(access: u32) -> Result<ScHandle, String> {
    // SAFETY: Passing null machine/database opens the local active SCM database and wraps the returned handle in `ScHandle`.
    unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), access) }
        .map(ScHandle)
        .map_err(|error| if access == SC_MANAGER_CONNECT { format!("open SCM: {error}") } else { format!("open SCM (elevation required): {error}") })
}

/// Open the bridge service with `access`; `None` when it is not registered.
pub(super) fn open_service(manager: &ScHandle, access: u32) -> Result<Option<ScHandle>, String> {
    let name = wide(paths::SERVICE_NAME);
    // SAFETY: `manager` holds a valid SCM handle and `name` is NUL-terminated UTF-16; returned handle is wrapped in `ScHandle`.
    match unsafe { OpenServiceW(manager.0, PCWSTR(name.as_ptr()), access) } {
        Ok(service) => Ok(Some(ScHandle(service))),
        Err(error) if is_win32_error(&error, ERROR_SERVICE_DOES_NOT_EXIST) => Ok(None),
        Err(error) => Err(format!("open service: {error}")),
    }
}

/// Whether the service is registered.
pub(super) fn service_registered() -> Result<bool, String> {
    open_manager(SC_MANAGER_CONNECT).and_then(|manager| open_service(&manager, SERVICE_QUERY_STATUS)).map(|service| service.is_some())
}

/// Stop an already-registered service (an older bridge being upgraded) so its
/// protected binary can be replaced. Nothing registered is success.
pub(super) fn stop_existing_service() -> Result<(), String> {
    let manager = open_manager(SC_MANAGER_ALL_ACCESS)?;
    match open_service(&manager, SERVICE_STOP | SERVICE_QUERY_STATUS)? {
        Some(service) if !stop_and_wait(&service) => Err("existing service did not confirm SERVICE_STOPPED within its wait hint".into()),
        _ => Ok(()),
    }
}

/// Why a service whose stop was not confirmed is left registered.
pub(super) const SERVICE_NOT_STOPPED: &str = "the service did not confirm SERVICE_STOPPED (no checkpoint progress for its whole wait hint, or its status could not be read); it stays registered, and its files, software SAS marker and uninstall entry are kept for a retry";

/// Microsoft Learn, *DeleteService*: it "marks a service for deletion … The database
/// entry is not removed until all open handles to the service have been closed
/// … and the service is not running", so it would succeed on a service that
/// still runs from its files. An unconfirmed stop is an error and `delete` is not called.
pub(super) fn delete_after_confirmed_stop(stopped: bool, delete: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    if !stopped {
        return Err(SERVICE_NOT_STOPPED.into());
    }
    delete()
}

/// Stop and delete the service if it is registered; see
/// [`delete_after_confirmed_stop`] for the stop it requires first.
pub(super) fn remove_service() -> Result<(), String> {
    let manager = open_manager(SC_MANAGER_ALL_ACCESS)?;
    let Some(service) = open_service(&manager, SERVICE_STOP | SERVICE_QUERY_STATUS | DELETE_ACCESS)? else {
        // Distinguish "not installed" (idempotent success) from a real failure
        // to open the service, which open_service reports as an error.
        log::event("uninstall", "service already absent");
        return Ok(());
    };
    // SAFETY: `service` is a valid service handle opened with `DELETE` access.
    delete_after_confirmed_stop(stop_and_wait(&service), || unsafe { DeleteService(service.0) }.map_err(|error| format!("delete service: {error}")))?;
    log::event("uninstall", "service stopped and deleted");
    Ok(())
}

/// Create or reconfigure the service against the protected binary, grant the installing
/// user start/stop/query, set recovery, write the Apps & Features entry and start it.
pub(super) fn register_service(sid: &str, bin_path: &str) -> Result<ScHandle, String> {
    let manager = open_manager(SC_MANAGER_ALL_ACCESS)?;

    let name = wide(paths::SERVICE_NAME);
    let display = wide(paths::SERVICE_DISPLAY_NAME);
    let bin = wide(bin_path);
    let service = match open_service(&manager, SERVICE_ALL_ACCESS)? {
        // Upgrade: re-assert the registration against the protected copy.
        Some(service) => {
            // SAFETY: `service` is a valid service handle and `bin`/`display` are NUL-terminated UTF-16 strings.
            unsafe {
                ChangeServiceConfigW(
                    service.0,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_DEMAND_START,
                    SERVICE_ERROR_NORMAL,
                    PCWSTR(bin.as_ptr()),
                    PCWSTR::null(),
                    None,
                    PCWSTR::null(),
                    PCWSTR::null(), // account unchanged (LocalSystem)
                    PCWSTR::null(),
                    PCWSTR(display.as_ptr()),
                )
            }
            .map_err(|error| format!("reconfigure service: {error}"))?;
            service
        }
        None => ScHandle(
            // SAFETY: `manager` is a valid SCM handle and `name`/`display`/`bin` are NUL-terminated UTF-16 strings; returned handle is wrapped in `ScHandle`.
            unsafe {
                CreateServiceW(
                    manager.0,
                    PCWSTR(name.as_ptr()),
                    PCWSTR(display.as_ptr()),
                    SERVICE_ALL_ACCESS,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_DEMAND_START,
                    SERVICE_ERROR_NORMAL,
                    PCWSTR(bin.as_ptr()),
                    PCWSTR::null(),
                    None,
                    PCWSTR::null(),
                    PCWSTR::null(), // LocalSystem
                    PCWSTR::null(),
                )
            }
            .map_err(|error| format!("create service: {error}"))?,
        ),
    };

    let sddl = service_sddl(sid).ok_or("invalid user SID for the service security")?;
    let descriptor = SecurityDescriptor::from_sddl(&sddl).map_err(|error| format!("build the service security: {error}"))?;
    // SAFETY: `service` is a valid service handle and `descriptor` outlives `SetServiceObjectSecurity`.
    unsafe { SetServiceObjectSecurity(service.0, DACL_SECURITY_INFORMATION, descriptor.raw()) }
        .map_err(|error| format!("set the service security: {error}"))?;

    set_failure_actions(&service)?;
    write_apps_entry()?;

    // SAFETY: `service` is a valid service handle opened with `SERVICE_ALL_ACCESS`.
    unsafe { StartServiceW(service.0, None) }.map_err(|error| format!("start service: {error}"))?;
    Ok(service)
}

/// Query the service's process status, or `None` if the query fails.
pub(super) fn query_process_status(service: &ScHandle) -> Option<SERVICE_STATUS_PROCESS> {
    let mut buffer = [0u8; std::mem::size_of::<SERVICE_STATUS_PROCESS>()];
    let mut needed = 0u32;
    // SAFETY: `service` is valid and `buffer` has exact size `size_of::<SERVICE_STATUS_PROCESS>()` for `SC_STATUS_PROCESS_INFO`.
    unsafe { QueryServiceStatusEx(service.0, SC_STATUS_PROCESS_INFO, Some(&mut buffer), &mut needed) }.ok()?;
    // SAFETY: `QueryServiceStatusEx` initialized a full `SERVICE_STATUS_PROCESS` struct in `buffer`; read unaligned in case `buffer` is 1-byte aligned.
    Some(unsafe { std::ptr::read_unaligned(buffer.as_ptr() as *const SERVICE_STATUS_PROCESS) })
}

/// One poll slice, as written in Microsoft Learn "Starting a Service"
/// (`DoStartSvc`): "A good interval is one-tenth of the wait hint but not less
/// than 1 second and not more than 10 seconds."
pub(super) fn wait_slice(wait_hint: u32) -> Duration {
    Duration::from_millis((wait_hint / 10).clamp(1000, 10000) as u64)
}

/// How long a pending service may go without advancing its checkpoint before
/// it counts as stalled: exactly its wait hint, as in the same sample
/// (`GetTickCount() - dwStartTickCount > ssStatus.dwWaitHint` — "No progress
/// made within the wait hint").
pub(super) fn stall_window(wait_hint: u32) -> Duration {
    Duration::from_millis(wait_hint as u64)
}

/// Stop the service and wait for `SERVICE_STOPPED`, bounded by the service's
/// reported wait hint and checkpoint progress (never a fixed sleep). Returns
/// whether the service confirmed it stopped.
fn stop_and_wait(service: &ScHandle) -> bool {
    let mut status = SERVICE_STATUS::default();
    // SAFETY: `service` is a valid service handle and `status` is a valid out-pointer.
    let _ = unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) };

    let Some(mut info) = query_process_status(service) else {
        return false;
    };
    if info.dwCurrentState == SERVICE_STOPPED {
        return true;
    }
    let mut previous_checkpoint = info.dwCheckPoint;
    let mut deadline = Instant::now() + stall_window(info.dwWaitHint);
    while info.dwCurrentState == SERVICE_STOP_PENDING {
        std::thread::sleep(wait_slice(info.dwWaitHint));
        info = match query_process_status(service) {
            Some(info) => info,
            None => return false,
        };
        if info.dwCurrentState == SERVICE_STOPPED {
            return true;
        }
        if info.dwCheckPoint > previous_checkpoint {
            // The service is making progress: extend the window by its own hint.
            previous_checkpoint = info.dwCheckPoint;
            deadline = Instant::now() + stall_window(info.dwWaitHint);
        } else if Instant::now() > deadline {
            return false; // stalled past its own wait hint
        }
    }
    info.dwCurrentState == SERVICE_STOPPED
}

/// Restart policy, matching Chrome Remote Desktop's host service: restart
/// after 60 s, at most three times, with the failure count reset daily.
///
/// Source (reference parity, the cited standard pattern): the Chrome Remote
/// Desktop host installer, upstream Chromium `remoting/host/win/chromoting.wxs`,
/// whose `util:ServiceConfig` restarts the host service on the first, second
/// and subsequent failures after 60 s with a 1-day failure-count reset.
const RESTART_DELAY_MS: u32 = 60_000;
const RESTART_ATTEMPTS: usize = 3;
const FAILURE_RESET_SECONDS: u32 = 24 * 60 * 60;

/// The SCM recovery actions and their reset period. Pure; unit-tested.
///
/// `SERVICE_FAILURE_ACTIONSW` (Microsoft Learn, Remarks): "When the service
/// fails for the Nth time, the service controller performs the action
/// specified in element [N-1] of the lpsaActions array. If N is greater than
/// cActions, the service controller repeats the last action in the array."
/// Three restarts alone would therefore restart every minute forever; the
/// trailing `SC_ACTION_NONE` is what makes the fourth and every later failure
/// (until the daily reset) leave the service stopped.
pub(super) fn restart_policy() -> ([SC_ACTION; RESTART_ATTEMPTS + 1], u32) {
    let restart = SC_ACTION { Type: SC_ACTION_RESTART, Delay: RESTART_DELAY_MS };
    let stay_stopped = SC_ACTION { Type: SC_ACTION_NONE, Delay: 0 };
    ([restart, restart, restart, stay_stopped], FAILURE_RESET_SECONDS)
}

/// Configure SCM recovery with `ChangeServiceConfig2W` (Microsoft Learn):
/// - `SERVICE_CONFIG_FAILURE_ACTIONS` with `SERVICE_FAILURE_ACTIONSW`:
///   `dwResetPeriod` in seconds "after which to reset the failure count to
///   zero", one `SC_ACTION_RESTART` per attempt with its `Delay` in
///   milliseconds (the handle needs `SERVICE_START` access, which
///   `SERVICE_ALL_ACCESS` includes);
/// - `SERVICE_CONFIG_FAILURE_ACTIONS_FLAG` with
///   `fFailureActionsOnNonCrashFailures = TRUE`, so the actions also run when
///   the service reaches SERVICE_STOPPED with a non-zero exit code, not only
///   when its process dies without reporting SERVICE_STOPPED.
fn set_failure_actions(service: &ScHandle) -> Result<(), String> {
    let (mut actions, reset_seconds) = restart_policy();
    let failure_actions = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: reset_seconds,
        lpRebootMsg: PWSTR::null(),
        lpCommand: PWSTR::null(),
        cActions: actions.len() as u32,
        lpsaActions: actions.as_mut_ptr(),
    };
    // SAFETY: `service` is a valid service handle and `failure_actions` (referencing live `actions`) matches `SERVICE_CONFIG_FAILURE_ACTIONS`.
    unsafe { ChangeServiceConfig2W(service.0, SERVICE_CONFIG_FAILURE_ACTIONS, Some(&failure_actions as *const SERVICE_FAILURE_ACTIONSW as *const _)) }
        .map_err(|error| format!("set the service failure actions: {error}"))?;
    let non_crash = SERVICE_FAILURE_ACTIONS_FLAG { fFailureActionsOnNonCrashFailures: true.into() };
    // SAFETY: `service` is a valid service handle and `non_crash` matches `SERVICE_CONFIG_FAILURE_ACTIONS_FLAG`.
    unsafe { ChangeServiceConfig2W(service.0, SERVICE_CONFIG_FAILURE_ACTIONS_FLAG, Some(&non_crash as *const SERVICE_FAILURE_ACTIONS_FLAG as *const _)) }
        .map_err(|error| format!("set the service failure-actions flag: {error}"))
}

/// A service's progress as the SCM reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ServiceProgress {
    pub(super) state: SERVICE_STATUS_CURRENT_STATE,
    pub(super) checkpoint: u32,
    pub(super) wait_hint: u32,
}

impl ServiceProgress {
    pub(super) fn of(status: &SERVICE_STATUS_PROCESS) -> Self {
        ServiceProgress { state: status.dwCurrentState, checkpoint: status.dwCheckPoint, wait_hint: status.dwWaitHint }
    }
}

/// Where following a start ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StartWait {
    Running,
    /// Left START_PENDING for a state other than running (e.g. it stopped).
    Settled(SERVICE_STATUS_CURRENT_STATE),
    /// Still START_PENDING with no checkpoint progress for its whole wait hint.
    Stalled,
    QueryFailed,
}

/// Follow a start to `SERVICE_RUNNING` or a terminal state, exactly as the
/// documented SCM pattern does (Microsoft Learn "Starting a Service",
/// `DoStartSvc`): poll every slice of the wait hint, restart the stall timer
/// whenever the checkpoint advances, and give up when it has not advanced
/// within the wait hint. The pattern has no overall cap, so neither does this:
/// a service that keeps reporting progress is followed; for this crate's
/// service the bound is [`service_start_bound`]. Elapsed time is
/// measured on `now`; clock and sleep are injected so tests drive a fake clock.
pub(super) fn wait_until_running(
    mut query: impl FnMut() -> Option<ServiceProgress>,
    mut sleep: impl FnMut(Duration),
    mut now: impl FnMut() -> Instant,
) -> StartWait {
    let Some(mut progress) = query() else {
        return StartWait::QueryFailed;
    };
    let mut checkpoint = progress.checkpoint;
    let mut progressed_at = now();
    while progress.state == SERVICE_START_PENDING {
        sleep(wait_slice(progress.wait_hint));
        progress = match query() {
            Some(progress) => progress,
            None => return StartWait::QueryFailed,
        };
        let at = now();
        if progress.checkpoint > checkpoint {
            checkpoint = progress.checkpoint;
            progressed_at = at;
        } else if progress.state == SERVICE_START_PENDING && at.saturating_duration_since(progressed_at) > stall_window(progress.wait_hint) {
            return StartWait::Stalled;
        }
    }
    if progress.state == SERVICE_RUNNING { StartWait::Running } else { StartWait::Settled(progress.state) }
}

/// Why a followed start did not reach running; `None` when it did.
pub(super) fn start_failure(outcome: StartWait) -> Option<String> {
    match outcome {
        StartWait::Running => None,
        StartWait::Settled(state) => Some(format!("the service settled in state {} instead of running", state.0)),
        StartWait::Stalled => Some("the service stopped making start progress within its wait hint".into()),
        StartWait::QueryFailed => Some("the service status could not be queried".into()),
    }
}
