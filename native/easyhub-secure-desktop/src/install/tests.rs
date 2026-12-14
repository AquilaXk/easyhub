use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};
use windows::Win32::System::Services::{
    SC_ACTION, SC_ACTION_NONE, SC_ACTION_RESTART, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS_CURRENT_STATE, SERVICE_STOPPED,
};
use windows::core::{PCWSTR, PWSTR};

use super::apps_entry::{APPS_ENTRY_KEY, EntryValue, apps_entry_values, process_is_elevated};
use super::check::{InstallCheck, StateStatus, enrollment_status, install_check};
use super::keys::{collect_controller_keys, collect_revoke_keys, delegation_still_authorized, install_state_for};
use super::lock::{InstallLock, acquire_install_lock};
use super::removal::{
    Cleanup, FILES_KEPT_FOR_SERVICE, RemovalFs, UninstallTarget, cleanup_outcome, is_within, may_remove_files, parking_dir_for, remove_tree_around_image,
    roll_back, uninstall_from,
};
use super::scm::{
    SERVICE_NOT_STOPPED, ServiceProgress, StartWait, delete_after_confirmed_stop, restart_policy, service_start_bound, service_stop_bound, stall_window,
    wait_slice, wait_until_running,
};
use super::staging::{
    STATE_TEMP_NAME, atomic_replace, create_protected_file, is_state_temp_name, owned_by_other_user, protected_dir_chain, remove_leftover_state_temps,
};
use super::{EXIT_OTHER_USER, enroll, revoke};
use crate::helper::SHUTDOWN_DEADLINE;
use crate::security::InstallState;
use crate::service::SERVICE_START_WAIT_HINT_MS;
use crate::winutil::{SecurityDescriptor, current_user_sid, now_ms, wide};
use crate::{paths, signature};

/// A fresh, uniquely named directory under `%TEMP%` (`create_dir` fails if
/// it exists, so nothing pre-existing is ever reused or cleared).
fn unique_temp_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("easyhub-sd-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    dir
}

/// The DACL of `path` as SDDL, read back from disk.
fn dacl_sddl(path: &Path) -> String {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    let wide_path = wide(&path.to_string_lossy());
    unsafe {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let status = GetNamedSecurityInfoW(PCWSTR(wide_path.as_ptr()), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, None, None, None, None, &mut descriptor);
        assert_eq!(status, ERROR_SUCCESS);
        let sddl = descriptor_dacl_sddl(descriptor);
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        sddl
    }
}

/// The DACL of `descriptor` as SDDL, the way Windows renders it.
fn descriptor_dacl_sddl(descriptor: PSECURITY_DESCRIPTOR) -> String {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{ConvertSecurityDescriptorToStringSecurityDescriptorW, SDDL_REVISION_1};
    unsafe {
        let mut text = PWSTR::null();
        ConvertSecurityDescriptorToStringSecurityDescriptorW(descriptor, SDDL_REVISION_1, DACL_SECURITY_INFORMATION, &mut text, None).unwrap();
        let sddl = text.to_string().unwrap();
        let _ = LocalFree(Some(HLOCAL(text.0 as *mut _)));
        sddl
    }
}

/// `sddl` rendered the way Windows prints a stored DACL. Windows abbreviates
/// SIDs that have an SDDL alias, so the same ACE reads back differently per
/// account: the built-in Administrator (the CI runner's user, RID 500) comes
/// back as `LA`, not `S-1-5-21-…-500`. Comparing a read-back DACL with this,
/// not with the raw input, keeps the check on the ACEs and flags rather than
/// on which spelling the running account happens to get.
fn rendered_sddl(sddl: &str) -> String {
    descriptor_dacl_sddl(SecurityDescriptor::from_sddl(sddl).unwrap().raw())
}

#[test]
fn a_state_temp_is_created_new_with_its_final_dacl_and_leftovers_are_removed() {
    let dir = unique_temp_dir("state");
    let user = current_user_sid().unwrap();
    // The final, protected DACL (the user keeps full access only so the
    // test can clean up; the real state grants it FR).
    let sddl = format!("D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;{user})");
    let temp = dir.join(STATE_TEMP_NAME);
    create_protected_file(&temp, b"{\"x\":1}", &sddl).unwrap();
    assert_eq!(std::fs::read(&temp).unwrap(), b"{\"x\":1}");
    // Born with exactly that descriptor: protected, nothing inherited from %TEMP%.
    assert_eq!(dacl_sddl(&temp), rendered_sddl(&sddl));
    // CREATE_NEW: a pre-existing (possibly pre-planted) file is never reused.
    assert!(create_protected_file(&temp, b"other", &sddl).is_err());
    assert_eq!(std::fs::read(&temp).unwrap(), b"{\"x\":1}");
    // A crash's leftovers (this name and an earlier build's) go on the next
    // locked write; the live state file and unrelated files are kept.
    std::fs::write(dir.join("state.4242.tmp"), b"old").unwrap();
    std::fs::write(dir.join("state.json"), b"live").unwrap();
    std::fs::write(dir.join("other.tmp"), b"keep").unwrap();
    remove_leftover_state_temps(&dir).unwrap();
    assert!(!temp.exists() && !dir.join("state.4242.tmp").exists());
    assert!(dir.join("state.json").exists() && dir.join("other.tmp").exists());
    // The replace swaps in a whole new file.
    create_protected_file(&temp, b"new", &sddl).unwrap();
    atomic_replace(&temp, &dir.join("state.json")).unwrap();
    assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), b"new");
    assert!(!temp.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn only_state_temp_names_are_leftovers() {
    assert!(is_state_temp_name(STATE_TEMP_NAME));
    assert!(is_state_temp_name("state.1234.tmp"));
    assert!(!is_state_temp_name("state.json"));
    assert!(!is_state_temp_name("other.tmp"));
    assert!(!is_state_temp_name("sas-policy-marker.json"));
}

#[test]
fn check_reports_missing_only_when_nothing_is_left() {
    assert_eq!(install_check(false, StateStatus::Missing, false, false), InstallCheck::Missing);
    assert_eq!(install_check(false, StateStatus::Missing, false, false).exit_code(), 1);
    // A leftover state directory without a registration still needs the
    // elevated step (install repairs it, uninstall removes it).
    assert_eq!(install_check(false, StateStatus::Valid, true, true), InstallCheck::Stale);
}

#[test]
fn check_reports_current_only_for_a_complete_matching_install() {
    assert_eq!(install_check(true, StateStatus::Valid, true, true), InstallCheck::Current);
    assert_eq!(install_check(true, StateStatus::Valid, true, true).exit_code(), 0);
}

#[test]
fn check_reports_stale_for_a_different_binary_or_unusable_state() {
    // An app update that ships a different bridge binary.
    assert_eq!(install_check(true, StateStatus::Valid, true, false), InstallCheck::Stale);
    // State invalid/corrupt.
    assert_eq!(install_check(true, StateStatus::Invalid, true, true), InstallCheck::Stale);
    // Registered, but the state directory is gone.
    assert_eq!(install_check(true, StateStatus::Missing, false, false), InstallCheck::Stale);
    assert_eq!(install_check(true, StateStatus::Valid, true, false).exit_code(), 2);
}

#[test]
fn check_reports_other_user_for_a_registered_install_whose_state_is_denied() {
    // Registered + state unreadable (denied) by this account = another
    // user's install; a request must not silently take it over.
    assert_eq!(install_check(true, StateStatus::AccessDenied, true, false), InstallCheck::OtherUser);
    assert_eq!(install_check(true, StateStatus::AccessDenied, true, false).exit_code(), 4);
    // Denied state with no registration is not "other-user": nothing owns
    // the machine's SCM slot, so install can repair it.
    assert_eq!(install_check(false, StateStatus::AccessDenied, true, false), InstallCheck::Stale);
}

/// A valid controller key: base64url of an uncompressed P-256 point.
fn controller_key(fill: u8) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([&[4u8][..], &[fill; 64][..]].concat())
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|arg| arg.to_string()).collect()
}

#[test]
fn install_collects_zero_or_more_controller_keys_and_refuses_invalid_ones() {
    // Zero keys is allowed now (the helper installs but refuses input
    // until a key is enrolled).
    assert_eq!(collect_controller_keys(&args(&[])), Ok(vec![]));
    assert!(collect_controller_keys(&args(&["--controller-key"])).is_err());
    assert!(collect_controller_keys(&args(&["--controller-key", "not-a-key"])).is_err());
    let compressed = {
        use base64::Engine as _;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([&[2u8][..], &[7u8; 32][..]].concat())
    };
    assert!(collect_controller_keys(&args(&["--controller-key", &compressed])).is_err());
    // Several valid keys collect in order.
    let (a, b) = (controller_key(7), controller_key(9));
    assert_eq!(collect_controller_keys(&args(&["--controller-key", &a, "--controller-key", &b])), Ok(vec![a.clone(), b.clone()]));
    // `--revoke-key` collects the pending revokes enroll applies.
    assert_eq!(collect_revoke_keys(&args(&["--revoke-key", &a, "--revoke-key", &b])), Ok(vec![a, b]));
    assert!(collect_revoke_keys(&args(&["--revoke-key", "nope"])).is_err());
    assert_eq!(collect_revoke_keys(&args(&[])), Ok(vec![]));
}

#[test]
fn install_writes_every_enrolled_key_into_the_state() {
    let (a, b) = (controller_key(7), controller_key(9));
    let state = install_state_for("S-1-5-21-1-2-3-1001", &[a.clone(), b.clone()], 1).unwrap();
    let parsed = InstallState::from_json(&state.to_json()).unwrap();
    assert!(parsed.is_key_enrolled(&a) && parsed.is_key_enrolled(&b));
    assert_eq!(enrollment_status(&parsed, Some(&a)), StateStatus::Valid);
    // A zero-key install parses and reads unenrolled.
    let empty = install_state_for("S-1-5-21-1-2-3-1001", &[], 1).unwrap();
    assert_eq!(enrollment_status(&empty, None), StateStatus::Unenrolled);
    assert!(install_state_for("S-1-5-21-1-2-3-1001", &["bad".into()], 1).is_err());
}

#[test]
fn a_current_install_without_any_key_only_needs_an_enroll() {
    // A zero-key install is current but enrolls nobody: the answer is
    // not-enrolled (add a key), never a reinstall; a different binary is
    // still stale.
    let bare = InstallState::new("0.1.0", "S-1-5-21-1-2-3-1001", paths::PIPE_NAME, 0);
    assert_eq!(enrollment_status(&bare, None), StateStatus::Unenrolled);
    assert_eq!(enrollment_status(&bare, Some(&controller_key(7))), StateStatus::Unenrolled);
    let outcome = install_check(true, enrollment_status(&bare, None), true, true);
    assert_eq!((outcome, outcome.exit_code()), (InstallCheck::NotEnrolled, 7));
    let outcome = install_check(true, enrollment_status(&bare, None), true, false);
    assert_eq!((outcome, outcome.exit_code()), (InstallCheck::Stale, 2));
}

#[test]
fn a_phone_whose_key_is_not_enrolled_is_offered_enroll_not_a_reinstall() {
    // Two phones enrolled; a third asks.
    let (a, b, c) = (controller_key(7), controller_key(9), controller_key(11));
    let installed = install_state_for("S-1-5-21-1-2-3-1001", &[a.clone(), b.clone()], 1).unwrap();
    // Either enrolled phone (or a check naming none) is current…
    assert_eq!(install_check(true, enrollment_status(&installed, Some(&a)), true, true).exit_code(), 0);
    assert_eq!(install_check(true, enrollment_status(&installed, Some(&b)), true, true).exit_code(), 0);
    assert_eq!(install_check(true, enrollment_status(&installed, None), true, true).exit_code(), 0);
    // …the third sees not-enrolled (exit 7: add my key), not stale…
    assert_eq!(install_check(true, enrollment_status(&installed, Some(&c)), true, true), InstallCheck::NotEnrolled);
    assert_eq!(install_check(true, enrollment_status(&installed, Some(&c)), true, true).exit_code(), 7);
    // …but a different *binary* is still stale for that phone (reinstall).
    assert_eq!(install_check(true, enrollment_status(&installed, Some(&c)), true, false).exit_code(), 2);
}

#[test]
fn enroll_and_revoke_add_and_remove_only_their_own_key() {
    let (a, b) = (controller_key(7), controller_key(9));
    let mut state = install_state_for("S-1-5-21-1-2-3-1001", &[a.clone()], 1).unwrap();
    assert_eq!(state.enroll_key(&b), Ok(true));
    assert!(state.is_key_enrolled(&a) && state.is_key_enrolled(&b));
    assert!(state.revoke_key(&a));
    assert!(!state.is_key_enrolled(&a) && state.is_key_enrolled(&b));
}

#[test]
fn a_disable_or_signer_change_fails_the_under_lock_delegation_recheck() {
    let expected = signature::SignerPolicy { subject: "CN=Example Publisher".into(), profile_eku: "1.3.6.1.4.1.311.97.1.2.3".into() };
    let mut state = InstallState::new("0.1.0", "S-1-5-21-1-2-3-1001", paths::PIPE_NAME, 0);
    state.enable_delegation(&expected.subject, &expected.profile_eku);
    assert!(delegation_still_authorized(&state, &expected), "enabled + matching signer");
    // A security disable that lands during an in-flight request fails the recheck.
    state.disable_delegation();
    assert!(!delegation_still_authorized(&state, &expected), "a disable is honored");
    // A changed authorized signer fails it too.
    let mut changed = InstallState::new("0.1.0", "S-1-5-21-1-2-3-1001", paths::PIPE_NAME, 0);
    changed.enable_delegation("CN=OTHER", &expected.profile_eku);
    assert!(!delegation_still_authorized(&changed, &expected), "a signer change is honored");
}

#[test]
fn enroll_and_revoke_require_the_elevated_or_logon_path() {
    if process_is_elevated().expect("query own elevation") {
        return;
    }
    let key = controller_key(7);
    assert_eq!(enroll(&args(&["--controller-key", &key])), 1, "unelevated enroll is refused at the lock");
    assert_eq!(revoke(&args(&["--controller-key", &key])), 1, "unelevated revoke is refused at the lock");
}

#[test]
fn rollback_is_clean_only_when_both_removals_succeed() {
    let mut problems = Vec::new();
    assert_eq!(cleanup_outcome(&Ok(()), &Ok(()), &mut problems), Cleanup::Clean);
    assert!(problems.is_empty());
}

#[test]
fn rollback_keeps_files_and_reports_incomplete_when_the_service_cannot_be_removed() {
    // The files may only be deleted once the registration is gone.
    assert!(!may_remove_files(&Err("delete service: denied".into())));
    assert!(may_remove_files(&Ok(())));

    let mut problems = Vec::new();
    let service_removed: Result<(), String> = Err("delete service: denied".into());
    // Files are kept in place (not attempted) when the service remains.
    let files_removed: Result<(), String> = Err(FILES_KEPT_FOR_SERVICE.into());
    assert_eq!(cleanup_outcome(&service_removed, &files_removed, &mut problems), Cleanup::Incomplete);
    assert!(problems.iter().any(|p| p.contains("service removal failed")));
    assert!(problems.iter().any(|p| p.contains("state removal failed")));
}

#[test]
fn rollback_reports_incomplete_when_only_file_removal_fails() {
    let mut problems = Vec::new();
    let outcome = cleanup_outcome(&Ok(()), &Err("state removal failed: busy".into()), &mut problems);
    assert_eq!(outcome, Cleanup::Incomplete);
    assert_eq!(problems.len(), 1);
    assert!(problems[0].contains("state removal failed"));
}

#[test]
fn dir_chain_walks_every_missing_level_below_the_base() {
    let base = Path::new(r"C:\ProgramData");
    let leaf = Path::new(r"C:\ProgramData\EasyHub\SecureDesktop\bin");
    let chain = protected_dir_chain(base, leaf).unwrap();
    assert_eq!(
        chain,
        vec![
            PathBuf::from(r"C:\ProgramData\EasyHub"),
            PathBuf::from(r"C:\ProgramData\EasyHub\SecureDesktop"),
            PathBuf::from(r"C:\ProgramData\EasyHub\SecureDesktop\bin"),
        ]
    );
}

#[test]
fn dir_chain_never_includes_the_preexisting_base() {
    let base = Path::new(r"C:\ProgramData");
    // Even when leaf == base, the shared base is never returned for
    // (re-)permissioning.
    assert!(protected_dir_chain(base, base).unwrap().is_empty());
    // The real install target's first created level is %ProgramData%\EasyHub.
    let chain = protected_dir_chain(base, Path::new(r"C:\ProgramData\EasyHub")).unwrap();
    assert_eq!(chain, vec![PathBuf::from(r"C:\ProgramData\EasyHub")]);
}

#[test]
fn dir_chain_rejects_a_leaf_outside_the_base() {
    let base = Path::new(r"C:\ProgramData");
    assert!(protected_dir_chain(base, Path::new(r"C:\Windows\Temp")).is_err());
}

#[test]
fn install_refuses_only_a_registration_recorded_for_another_account() {
    let me = "S-1-5-21-1-2-3-1001";
    let other = "S-1-5-21-1-2-3-1002";
    assert!(owned_by_other_user(true, Some(other), me));
    assert!(!owned_by_other_user(true, Some(me), me));
    assert!(!owned_by_other_user(true, Some(&me.to_lowercase()), me));
    // No registration: another account's leftover state is repaired.
    assert!(!owned_by_other_user(false, Some(other), me));
    // Registered without a readable state: no owner is left to protect.
    assert!(!owned_by_other_user(true, None, me));
}

#[test]
fn the_install_lock_is_exclusive_and_cannot_be_squatted_without_elevation() {
    let elevated = process_is_elevated().expect("query own elevation");
    match acquire_install_lock() {
        InstallLock::Held(first) => {
            assert!(elevated, "an unelevated process must not be able to create (squat) the install lock");
            assert!(matches!(acquire_install_lock(), InstallLock::Busy), "a second install sees it busy");
            drop(first);
            assert!(matches!(acquire_install_lock(), InstallLock::Held(_)), "closing it releases it");
        }
        InstallLock::Denied => {
            assert!(!elevated, "an elevated administrator must be able to take the install lock")
        }
        InstallLock::Busy => panic!("the install lock is busy with no install running"),
        InstallLock::Error(error) => panic!("install lock: {error}"),
    }
}

fn progress(state: SERVICE_STATUS_CURRENT_STATE, checkpoint: u32) -> ServiceProgress {
    ServiceProgress { state, checkpoint, wait_hint: 2000 }
}

/// Answers `states` in order, then repeats the last one.
fn replay(states: Vec<ServiceProgress>) -> impl FnMut() -> Option<ServiceProgress> {
    let mut index = 0;
    move || {
        let state = states[index.min(states.len() - 1)];
        index += 1;
        Some(state)
    }
}

/// Run the waiter on a fake clock that only the injected sleep advances;
/// returns the outcome and every slice slept.
fn wait_on_fake_clock(query: impl FnMut() -> Option<ServiceProgress>) -> (StartWait, Vec<Duration>) {
    let clock = std::cell::Cell::new(Instant::now());
    let slept = std::cell::RefCell::new(Vec::new());
    let outcome = wait_until_running(
        query,
        |slice| {
            clock.set(clock.get() + slice);
            slept.borrow_mut().push(slice);
        },
        || clock.get(),
    );
    (outcome, slept.into_inner())
}

#[test]
fn start_follows_start_pending_to_running() {
    let (outcome, slept) =
        wait_on_fake_clock(replay(vec![progress(SERVICE_START_PENDING, 1), progress(SERVICE_START_PENDING, 2), progress(SERVICE_RUNNING, 0)]));
    assert_eq!(outcome, StartWait::Running);
    // One slice per pending poll: a tenth of the 2 s hint, clamped to 1 s.
    assert_eq!(slept, vec![Duration::from_secs(1); 2]);
}

#[test]
fn the_poll_slice_is_a_tenth_of_the_hint_within_one_and_ten_seconds() {
    assert_eq!(wait_slice(0), Duration::from_secs(1));
    assert_eq!(wait_slice(30_000), Duration::from_secs(3));
    assert_eq!(wait_slice(600_000), Duration::from_secs(10));
    assert_eq!(stall_window(2_000), Duration::from_secs(2));
}

#[test]
fn a_start_that_keeps_progressing_is_followed_like_the_documented_pattern() {
    // No overall cap: 100 progressing polls (100 s), then running.
    let mut polls = 0;
    let (outcome, slept) = wait_on_fake_clock(move || {
        polls += 1;
        Some(if polls > 100 { progress(SERVICE_RUNNING, 0) } else { progress(SERVICE_START_PENDING, polls) })
    });
    assert_eq!(outcome, StartWait::Running);
    assert_eq!(slept.iter().sum::<Duration>(), Duration::from_secs(100));
}

#[test]
fn start_reports_an_already_running_service_without_waiting() {
    let (outcome, slept) = wait_on_fake_clock(replay(vec![progress(SERVICE_RUNNING, 0)]));
    assert_eq!(outcome, StartWait::Running);
    assert!(slept.is_empty());
}

#[test]
fn start_reports_a_service_that_stops_instead_of_running() {
    let (outcome, _) = wait_on_fake_clock(replay(vec![progress(SERVICE_START_PENDING, 1), progress(SERVICE_STOPPED, 0)]));
    assert_eq!(outcome, StartWait::Settled(SERVICE_STOPPED));
}

#[test]
fn start_gives_up_when_the_checkpoint_stalls_past_the_wait_hint() {
    let (outcome, slept) = wait_on_fake_clock(replay(vec![progress(SERVICE_START_PENDING, 1)]));
    assert_eq!(outcome, StartWait::Stalled);
    // Stalled once more than the whole 2 s hint passed without progress.
    assert_eq!(slept.iter().sum::<Duration>(), Duration::from_secs(3));
}

#[test]
fn start_reports_a_failed_status_query() {
    assert_eq!(wait_on_fake_clock(|| None).0, StartWait::QueryFailed);
}

/// An in-memory machine for `uninstall_from`, recording what was removed.
struct FakeMachine {
    caller: &'static str,
    registered: bool,
    owner: Option<&'static str>,
    removed_service: bool,
    removed_files: bool,
    removed_entry: bool,
    files_fail: bool,
    sas_fail: bool,
    /// The stop never confirms SERVICE_STOPPED.
    stop_unconfirmed: bool,
    /// Removal steps in the order they ran.
    steps: Vec<&'static str>,
}

impl FakeMachine {
    fn new(registered: bool, owner: Option<&'static str>) -> Self {
        FakeMachine {
            caller: ME,
            registered,
            owner,
            removed_service: false,
            removed_files: false,
            removed_entry: false,
            files_fail: false,
            sas_fail: false,
            stop_unconfirmed: false,
            steps: Vec::new(),
        }
    }
}

impl UninstallTarget for FakeMachine {
    fn caller_sid(&self) -> Result<String, String> {
        Ok(self.caller.into())
    }
    fn service_registered(&self) -> Result<bool, String> {
        Ok(self.registered)
    }
    fn recorded_owner(&self) -> Option<String> {
        self.owner.map(str::to_string)
    }
    fn remove_service(&mut self) -> Result<(), String> {
        self.steps.push("stop+delete service");
        let removed_service = &mut self.removed_service;
        delete_after_confirmed_stop(!self.stop_unconfirmed, || {
            *removed_service = true;
            Ok(())
        })
    }
    fn recover_software_sas(&mut self) -> Result<(), String> {
        self.steps.push("recover software SAS");
        if self.sas_fail {
            return Err("the software SAS policy could not be restored (access denied)".into());
        }
        Ok(())
    }
    fn remove_state_dir(&mut self, _warnings: &mut Vec<String>) -> Result<(), String> {
        self.steps.push("remove state folder");
        if self.files_fail {
            return Err("move the running uninstaller: not the same device".into());
        }
        self.removed_files = true;
        Ok(())
    }
    fn remove_apps_entry(&mut self) -> Result<(), String> {
        self.steps.push("remove entry");
        self.removed_entry = true;
        Ok(())
    }
}

const ME: &str = "S-1-5-21-1-2-3-1001";
const OTHER: &str = "S-1-5-21-1-2-3-1002";

#[test]
fn uninstall_recovers_the_software_sas_after_the_stop_and_before_the_state_folder_goes() {
    let mut machine = FakeMachine::new(true, Some(ME));
    assert_eq!(uninstall_from(&mut machine), 0);
    assert_eq!(machine.steps, ["stop+delete service", "recover software SAS", "remove state folder", "remove entry"]);
}

#[test]
fn a_failed_software_sas_recovery_keeps_the_marker_folder_and_the_entry() {
    let mut machine = FakeMachine::new(true, Some(ME));
    machine.sas_fail = true;
    // The service is gone; cleanup is reported incomplete, and the state
    // folder (with the marker) and the entry stay for a retry.
    assert_eq!(uninstall_from(&mut machine), 0);
    assert_eq!(machine.steps, ["stop+delete service", "recover software SAS"]);
    assert!(!machine.removed_files && !machine.removed_entry);
}

#[test]
fn an_unconfirmed_stop_never_deletes_the_registration() {
    let mut deleted = false;
    let result = delete_after_confirmed_stop(false, || {
        deleted = true;
        Ok(())
    });
    assert_eq!(result, Err(SERVICE_NOT_STOPPED.to_string()));
    assert!(!deleted, "DeleteService on a running service only marks it");
    assert_eq!(delete_after_confirmed_stop(true, || Ok(())), Ok(()));
}

#[test]
fn uninstall_after_an_unconfirmed_stop_keeps_the_marker_the_files_and_the_entry() {
    let mut machine = FakeMachine::new(true, Some(ME));
    machine.stop_unconfirmed = true;
    assert_eq!(uninstall_from(&mut machine), 1);
    // Nothing after the stop ran: no SAS recovery, no file removal, no
    // entry removal, and the registration stays.
    assert_eq!(machine.steps, ["stop+delete service"]);
    assert!(!machine.removed_service && !machine.removed_files && !machine.removed_entry);
}

#[test]
fn rollback_after_an_unconfirmed_stop_keeps_the_marker_the_files_and_the_entry() {
    let mut machine = FakeMachine::new(true, Some(ME));
    machine.stop_unconfirmed = true;
    let (cleanup, problems) = roll_back(&mut machine);
    assert_eq!(cleanup, Cleanup::Incomplete);
    assert_eq!(machine.steps, ["stop+delete service"]);
    assert!(!machine.removed_service && !machine.removed_files && !machine.removed_entry);
    assert!(problems.iter().any(|p| p.contains(SERVICE_NOT_STOPPED)));
    assert!(problems.iter().any(|p| p.contains(FILES_KEPT_FOR_SERVICE)));
}

#[test]
fn rollback_after_a_confirmed_stop_recovers_the_sas_before_the_files_and_the_entry() {
    let mut machine = FakeMachine::new(true, Some(ME));
    let (cleanup, problems) = roll_back(&mut machine);
    assert_eq!(cleanup, Cleanup::Clean, "{problems:?}");
    assert_eq!(machine.steps, ["stop+delete service", "recover software SAS", "remove state folder", "remove entry"]);
}

#[test]
fn every_external_wait_has_its_own_bound() {
    // Stop: SHUTDOWN_DEADLINE of progress, then a whole hint without
    // progress, noticed at the next slice (hint/10 clamped to [1, 10] s).
    assert_eq!(SHUTDOWN_DEADLINE, Duration::from_secs(10));
    assert_eq!(service_stop_bound(), Duration::from_secs(10 + 10 + 1));
    // Start: one 3 s hint without progress, noticed at the next 1 s slice.
    assert_eq!(service_start_bound(), Duration::from_secs(3 + 1));
    // Online revocation retrieval: Windows' default cumulative bound.
    assert_eq!(signature::REVOCATION_RETRIEVAL_TIMEOUT_MS, 20_000);
    // Chain-building fetches (root auto-update, AIA issuers) in both
    // WinVerifyTrust and the revocation chain: Windows' default per-URL
    // bound, which neither call overrides or disables.
    assert_eq!(signature::WINDOWS_DEFAULT_URL_RETRIEVAL_TIMEOUT_MS, 15_000);
    const WTD_CACHE_ONLY_URL_RETRIEVAL: u32 = 0x1000;
    assert_eq!(signature::wintrust_provider_flags().0 & WTD_CACHE_ONLY_URL_RETRIEVAL, 0);
}

#[test]
fn the_start_bound_covers_the_slowest_start_the_waiter_accepts() {
    // One START_PENDING with the service's 3 s hint, then no progress.
    let clock = std::cell::Cell::new(Instant::now());
    let started = clock.get();
    let outcome = wait_until_running(
        || Some(ServiceProgress { state: SERVICE_START_PENDING, checkpoint: 1, wait_hint: SERVICE_START_WAIT_HINT_MS }),
        |slice| clock.set(clock.get() + slice),
        || clock.get(),
    );
    assert_eq!(outcome, StartWait::Stalled);
    assert!(clock.get() - started <= service_start_bound());
}

#[test]
fn the_stop_bound_covers_the_slowest_stop_the_waiter_accepts() {
    // Drive the documented waiter's stall rule on a fake clock against the
    // service's worst case: progress every poll for SHUTDOWN_DEADLINE, then
    // none. It gives up no later than the derived bound.
    let hint = SHUTDOWN_DEADLINE.as_millis() as u32;
    let (mut elapsed, mut progressed_at) = (Duration::ZERO, Duration::ZERO);
    loop {
        elapsed += wait_slice(hint);
        if elapsed <= SHUTDOWN_DEADLINE {
            progressed_at = elapsed;
        } else if elapsed - progressed_at > stall_window(hint) {
            break;
        }
    }
    assert!(elapsed <= service_stop_bound(), "{elapsed:?}");
}

#[test]
fn uninstall_refuses_another_accounts_install_before_removing_anything() {
    let mut machine = FakeMachine::new(true, Some(OTHER));
    assert_eq!(uninstall_from(&mut machine), EXIT_OTHER_USER);
    assert!(!machine.removed_service, "the other account's service must stay registered");
    assert!(!machine.removed_files, "the other account's state must stay in place");
    assert!(!machine.removed_entry, "the other account's Apps & Features entry must stay");
}

#[test]
fn uninstall_keeps_the_apps_entry_when_file_cleanup_fails() {
    let mut machine = FakeMachine::new(true, Some(ME));
    machine.files_fail = true;
    // The service is gone (exit 0, cleanup reported incomplete), but the
    // entry stays so the removal can be retried from Apps & Features.
    assert_eq!(uninstall_from(&mut machine), 0);
    assert!(machine.removed_service);
    assert!(!machine.removed_entry, "the entry must stay while files remain");
}

/// The action the SCM takes on the `failure`-th failure (1-based) since the
/// count was last reset, as `SERVICE_FAILURE_ACTIONSW` documents it: element
/// [N-1], and "If N is greater than cActions, the service controller repeats
/// the last action in the array."
fn scm_action_for_failure(actions: &[SC_ACTION], failure: usize) -> SC_ACTION {
    actions[failure.min(actions.len()) - 1]
}

#[test]
fn the_service_restarts_three_times_then_stays_stopped_until_the_daily_reset() {
    let (actions, reset_seconds) = restart_policy();
    for failure in 1..=3 {
        let action = scm_action_for_failure(&actions, failure);
        assert_eq!((action.Type, action.Delay), (SC_ACTION_RESTART, 60_000), "failure {failure}");
    }
    for failure in 4..=50 {
        assert_eq!(scm_action_for_failure(&actions, failure).Type, SC_ACTION_NONE, "failure {failure}");
    }
    assert_eq!(reset_seconds, 86_400);
    // The defect this guards against: three restarts alone repeat the last
    // restart for every later failure.
    assert_eq!(scm_action_for_failure(&actions[..3], 4).Type, SC_ACTION_RESTART);
}

#[test]
fn the_apps_entry_uninstalls_through_the_protected_copy() {
    let exe = r"C:\ProgramData\EasyHub\SecureDesktop\bin\easyhub-secure-desktop.exe";
    let values = apps_entry_values(exe, "1.2.3");
    let value = |name: &str| values.iter().find(|(key, _)| *key == name).map(|(_, value)| value.clone());
    // Quoted, so a space in the path cannot split it; the only verb that
    // asks for elevation itself.
    assert_eq!(value("UninstallString"), Some(EntryValue::Text(format!("\"{exe}\" uninstall --from-apps"))));
    assert_eq!(value("DisplayVersion"), Some(EntryValue::Text("1.2.3".into())));
    assert_eq!(value("NoModify"), Some(EntryValue::Number(1)));
    assert_eq!(value("NoRepair"), Some(EntryValue::Number(1)));
    assert_eq!(value("DisplayName"), Some(EntryValue::Text("EasyHub 원격 접근".into())));
    // The key an earlier install wrote (under the old display name) is the
    // same key, so an update rewrites it and uninstall still finds it.
    assert_eq!(APPS_ENTRY_KEY, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\EasyHubSecureDesktop");
}

/// A fake filesystem: a set of existing paths on volumes named by their
/// first component, an operation log, and injectable failures.
#[derive(Default)]
struct FakeFs {
    files: std::collections::BTreeSet<PathBuf>,
    log: Vec<String>,
    fail_create: bool,
    fail_schedule: Vec<PathBuf>,
    fail_remove_tree: bool,
    fail_restore: bool,
}

fn volume(path: &Path) -> std::path::Component<'_> {
    path.components().next().unwrap()
}

impl RemovalFs for FakeFs {
    fn create_parking_dir(&mut self, dir: &Path) -> Result<(), String> {
        self.log.push(format!("mkdir {}", dir.display()));
        if self.fail_create || !self.files.insert(dir.to_path_buf()) {
            return Err("cannot create".into());
        }
        Ok(())
    }
    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        self.log.push(format!("move {} -> {}", from.display(), to.display()));
        if volume(from) != volume(to) {
            return Err("The system cannot move the file to a different disk drive. (os error 17)".into());
        }
        if self.fail_restore && to.starts_with(Path::new("C:/state")) {
            return Err("bin directory is gone".into());
        }
        if !self.files.remove(from) {
            return Err("not found".into());
        }
        self.files.insert(to.to_path_buf());
        Ok(())
    }
    fn remove_tree(&mut self, dir: &Path) -> Result<(), String> {
        self.log.push(format!("rmtree {}", dir.display()));
        if self.fail_remove_tree {
            return Err("access denied".into());
        }
        self.files.retain(|path| !path.starts_with(dir));
        Ok(())
    }
    fn remove_empty_dir(&mut self, dir: &Path) -> Result<(), String> {
        self.log.push(format!("rmdir {}", dir.display()));
        self.files.remove(dir);
        Ok(())
    }
    fn delete_at_restart(&mut self, path: &Path) -> Result<(), String> {
        self.log.push(format!("delete-at-restart {}", path.display()));
        if self.fail_schedule.iter().any(|failing| failing == path) {
            return Err("access denied".into());
        }
        Ok(())
    }
}

const STATE: &str = r"C:\state";
const IMAGE: &str = r"C:\state\bin\helper.exe";
const PARKING: &str = r"C:\state.uninstalled-1";
const PARKED: &str = r"C:\state.uninstalled-1\helper.exe";

fn fake_install() -> FakeFs {
    let mut fs = FakeFs::default();
    fs.files.extend([PathBuf::from(IMAGE), PathBuf::from("C:/state/state.json")]);
    fs
}

fn remove(fs: &mut FakeFs, parking: &str, warnings: &mut Vec<String>) -> Result<Option<PathBuf>, String> {
    remove_tree_around_image(fs, Path::new(STATE), Some(Path::new(IMAGE)), Path::new(parking), warnings)
}

#[test]
fn the_parking_directory_is_a_unique_sibling_of_the_state_directory() {
    let state = Path::new(r"C:\ProgramData\EasyHub\SecureDesktop");
    let parking = parking_dir_for(state, "42-7").unwrap();
    assert_eq!(parking, Path::new(r"C:\ProgramData\EasyHub\SecureDesktop.uninstalled-42-7"));
    // Same parent directory as the image's tree, so the same volume, and
    // not inside the tree that is about to be removed.
    assert_eq!(parking.parent(), state.parent());
    assert!(!parking.starts_with(state));
    assert_eq!(parking_dir_for(Path::new(r"C:\"), "1"), None);
}

#[test]
fn the_running_image_is_parked_and_scheduled_before_the_tree_is_removed() {
    let mut fs = fake_install();
    let mut warnings = Vec::new();
    assert_eq!(remove(&mut fs, PARKING, &mut warnings), Ok(Some(PathBuf::from(PARKED))));
    assert_eq!(
        fs.log,
        [
            format!("mkdir {PARKING}"),
            format!("move {IMAGE} -> {PARKED}"),
            format!("delete-at-restart {PARKED}"),
            format!("delete-at-restart {PARKING}"),
            format!("rmtree {STATE}"),
        ]
    );
    assert!(warnings.is_empty());
    // Only the parked (scheduled) image and its directory are left.
    assert_eq!(fs.files, [PathBuf::from(PARKING), PathBuf::from(PARKED)].into_iter().collect());
}

#[test]
fn a_parking_place_on_another_volume_leaves_everything_in_place() {
    let mut fs = fake_install();
    let before = fs.files.clone();
    let error = remove(&mut fs, "D:/parking", &mut Vec::new()).unwrap_err();
    assert!(error.contains("different disk drive"), "{error}");
    assert!(error.contains("left in place"), "{error}");
    // Nothing scheduled, nothing removed; only the empty parking directory
    // it had created is removed again.
    assert!(!fs.log.iter().any(|op| op.starts_with("delete-at-restart") || op.starts_with("rmtree")));
    assert_eq!(fs.log.last().unwrap(), "rmdir D:/parking");
    assert_eq!(fs.files, before);
}

#[test]
fn an_unusable_parking_directory_leaves_everything_in_place() {
    let mut fs = fake_install();
    fs.fail_create = true;
    let before = fs.files.clone();
    assert!(remove(&mut fs, PARKING, &mut Vec::new()).is_err());
    assert_eq!(fs.log, [format!("mkdir {PARKING}")]);
    assert_eq!(fs.files, before);
}

#[test]
fn an_image_that_cannot_be_scheduled_is_moved_back_and_never_left_parked() {
    let mut fs = fake_install();
    fs.fail_schedule = vec![PathBuf::from(PARKED)];
    let before = fs.files.clone();
    let error = remove(&mut fs, PARKING, &mut Vec::new()).unwrap_err();
    assert!(error.contains("schedule") && error.contains("left in place"), "{error}");
    assert!(fs.log.contains(&format!("move {PARKED} -> {IMAGE}")));
    assert!(!fs.log.iter().any(|op| op.starts_with("rmtree")));
    assert_eq!(fs.files, before);
}

#[test]
fn an_unscheduled_empty_parking_directory_is_only_a_warning() {
    let mut fs = fake_install();
    fs.fail_schedule = vec![PathBuf::from(PARKING)];
    let mut warnings = Vec::new();
    assert_eq!(remove(&mut fs, PARKING, &mut warnings), Ok(Some(PathBuf::from(PARKED))));
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("empty admin-only directory"), "{}", warnings[0]);
}

#[test]
fn a_failed_tree_removal_moves_the_image_back_for_a_retry() {
    let mut fs = fake_install();
    fs.fail_remove_tree = true;
    let error = remove(&mut fs, PARKING, &mut Vec::new()).unwrap_err();
    assert!(error.contains("access denied"), "{error}");
    // Scheduled before the failing removal, then moved back so the kept
    // Apps & Features entry still runs it.
    let scheduled = fs.log.iter().position(|op| *op == format!("delete-at-restart {PARKED}")).unwrap();
    let removal = fs.log.iter().position(|op| *op == format!("rmtree {STATE}")).unwrap();
    assert!(scheduled < removal);
    assert_eq!(fs.log.last().unwrap(), &format!("move {PARKED} -> {IMAGE}"));
    assert!(fs.files.contains(Path::new(IMAGE)));
}

#[test]
fn a_failed_tree_removal_that_cannot_move_back_reports_the_scheduled_image() {
    let mut fs = fake_install();
    fs.fail_remove_tree = true;
    fs.fail_restore = true;
    let error = remove(&mut fs, PARKING, &mut Vec::new()).unwrap_err();
    assert!(error.contains("could not be moved back"), "{error}");
    // It stays parked, and was scheduled for deletion before anything failed.
    assert!(fs.files.contains(Path::new(PARKED)));
    assert!(fs.log.contains(&format!("delete-at-restart {PARKED}")));
}

#[test]
fn an_image_whose_path_differs_only_in_case_is_still_parked() {
    let mut fs = fake_install();
    let image = Path::new(r"c:\STATE\Bin\HELPER.exe");
    fs.files.insert(image.to_path_buf());
    let result = remove_tree_around_image(&mut fs, Path::new(STATE), Some(image), Path::new(PARKING), &mut Vec::new());
    // Parked (not the direct removal that would fail on the running image).
    assert_eq!(result, Ok(Some(PathBuf::from(r"C:\state.uninstalled-1\HELPER.exe"))));
    assert_eq!(fs.log[0], format!("mkdir {PARKING}"));
}

#[test]
fn containment_is_case_insensitive_on_component_boundaries_only() {
    assert!(is_within(Path::new(r"C:\ProgramData\EasyHub\SecureDesktop"), Path::new(r"c:\PROGRAMDATA\easyhub\securedesktop\bin\x.exe")));
    assert!(is_within(Path::new(r"C:\State"), Path::new(r"c:\state")));
    // A sibling sharing a name prefix is not inside.
    assert!(!is_within(Path::new(r"C:\state"), Path::new(r"C:\state.uninstalled-1\x.exe")));
    assert!(!is_within(Path::new(r"C:\state\bin"), Path::new(r"C:\state")));
    assert!(!is_within(Path::new(r"C:\state"), Path::new(r"D:\state\x.exe")));
}

#[test]
fn containment_compares_canonical_paths_of_existing_files() {
    let root = std::env::temp_dir().join(format!("easyhub-sd-case-{}-{}", std::process::id(), now_ms()));
    let image = root.join("Bin").join("Helper.exe");
    std::fs::create_dir_all(image.parent().unwrap()).unwrap();
    std::fs::write(&image, b"x").unwrap();
    // Different case and a `..` detour; both resolve through the real files.
    let upper = PathBuf::from(root.to_string_lossy().to_uppercase());
    let detour = root.join("Bin").join("..").join("bin").join("HELPER.EXE");
    assert!(is_within(&upper, &detour));
    assert!(!is_within(&root.join("Bin").join("Helper.exe"), &root));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn removing_the_tree_from_outside_it_deletes_it_directly() {
    let mut fs = fake_install();
    let outside = Path::new("C:/app/helper.exe");
    let result = remove_tree_around_image(&mut fs, Path::new(STATE), Some(outside), Path::new(PARKING), &mut Vec::new());
    assert_eq!(result, Ok(None));
    assert_eq!(fs.log, [format!("rmtree {STATE}")]);
    assert!(fs.files.is_empty());
}

#[test]
fn uninstall_removes_the_callers_own_ownerless_or_leftover_install() {
    // Its own install; a registration with no readable state; another
    // account's leftover state with no registration.
    for (registered, owner) in [(true, Some(ME)), (true, None), (false, Some(OTHER))] {
        let mut machine = FakeMachine::new(registered, owner);
        assert_eq!(uninstall_from(&mut machine), 0);
        assert!(machine.removed_service && machine.removed_files && machine.removed_entry);
    }
}
