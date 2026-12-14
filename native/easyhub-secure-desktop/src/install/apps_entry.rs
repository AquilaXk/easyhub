//! Windows Apps & Features uninstall registry entry and elevation probe/launcher.

use serde_json::json;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SAM_FLAGS, REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegDeleteTreeW, RegSetValueExW,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcessToken, WaitForSingleObject};
use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::PCWSTR;

use super::{emit, fail};
use crate::paths;
use crate::winutil::{OwnedHandle, is_win32_error, wide};

pub(super) const APPS_ENTRY_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\EasyHubSecureDesktop";
const APPS_ENTRY_DISPLAY_NAME: &str = "EasyHub 원격 접근";
pub(super) const FROM_APPS_ARG: &str = "--from-apps";

/// A registry value of the Apps & Features entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum EntryValue {
    Text(String),
    Number(u32),
}

/// The Apps & Features entry's values ("Uninstall Registry Key", Microsoft
/// Learn). Pure; unit-tested.
pub(super) fn apps_entry_values(bin_exe: &str, version: &str) -> Vec<(&'static str, EntryValue)> {
    vec![
        ("DisplayName", EntryValue::Text(APPS_ENTRY_DISPLAY_NAME.into())),
        ("DisplayVersion", EntryValue::Text(version.into())),
        ("Publisher", EntryValue::Text("EasyHub".into())),
        ("DisplayIcon", EntryValue::Text(format!("\"{bin_exe}\""))),
        ("UninstallString", EntryValue::Text(format!("\"{bin_exe}\" uninstall {FROM_APPS_ARG}"))),
        ("NoModify", EntryValue::Number(1)),
        ("NoRepair", EntryValue::Number(1)),
    ]
}

/// Write the Apps & Features entry (64-bit HKLM view).
pub(super) fn write_apps_entry() -> Result<(), String> {
    let key_name = wide(APPS_ENTRY_KEY);
    let mut key = HKEY::default();
    // SAFETY: `key_name` is NUL-terminated UTF-16 and `key` receives an opened registry key closed below via `RegCloseKey`.
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key_name.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            REG_SAM_FLAGS(KEY_WRITE.0 | KEY_WOW64_64KEY.0),
            None,
            &mut key,
            None,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!("create the Apps & Features entry (error {})", status.0));
    }
    let result = apps_entry_values(&paths::bin_exe().to_string_lossy(), env!("CARGO_PKG_VERSION")).into_iter().try_for_each(|(name, value)| {
        let name_wide = wide(name);
        let (kind, data) = match &value {
            EntryValue::Text(text) => (REG_SZ, wide(text).iter().flat_map(|unit| unit.to_le_bytes()).collect::<Vec<u8>>()),
            EntryValue::Number(number) => (REG_DWORD, number.to_le_bytes().to_vec()),
        };
        // SAFETY: `key` is a valid writable `HKEY`, `name_wide` is NUL-terminated UTF-16, and `data` matches `kind` (`REG_SZ` UTF-16LE NUL-terminated or `REG_DWORD`).
        let status = unsafe { RegSetValueExW(key, PCWSTR(name_wide.as_ptr()), None, kind, Some(&data)) };
        if status == ERROR_SUCCESS { Ok(()) } else { Err(format!("write the Apps & Features entry's {name} (error {})", status.0)) }
    });
    // SAFETY: `key` was opened by `RegCreateKeyExW` above and is closed once here.
    unsafe {
        let _ = RegCloseKey(key);
    }
    result
}

/// Remove the Apps & Features entry; an absent entry is success.
pub(super) fn remove_apps_entry() -> Result<(), String> {
    let key_name = wide(APPS_ENTRY_KEY);
    // SAFETY: `key_name` is NUL-terminated UTF-16 under `HKEY_LOCAL_MACHINE`.
    let status = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, PCWSTR(key_name.as_ptr())) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND { Ok(()) } else { Err(format!("remove the Apps & Features entry (error {})", status.0)) }
}

/// Whether this process runs with an elevated token.
pub(super) fn process_is_elevated() -> Result<bool, String> {
    let mut token = HANDLE::default();
    // SAFETY: `GetCurrentProcess` returns a valid pseudo-handle and `token` receives an owned handle wrapped in `OwnedHandle`.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.map_err(|error| format!("open own token: {error}"))?;
    let token = OwnedHandle::new(token).ok_or("own token handle is invalid")?;
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0u32;
    // SAFETY: `token` is a valid `TOKEN_QUERY` handle and `elevation` matches `TokenElevation` (`TOKEN_ELEVATION`).
    unsafe {
        GetTokenInformation(
            token.get(),
            TokenElevation,
            Some(&mut elevation as *mut TOKEN_ELEVATION as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        )
    }
    .map_err(|error| format!("query own elevation: {error}"))?;
    Ok(elevation.TokenIsElevated != 0)
}

pub(super) fn uninstall_elevated_from_apps() -> i32 {
    const ERROR_CANCELLED: u32 = 1223;
    let image = match std::env::current_exe() {
        Ok(image) => image,
        Err(error) => return fail(&format!("resolve own image: {error}")),
    };
    let file = wide(&image.to_string_lossy());
    let verb = wide("runas");
    let parameters = wide("uninstall");
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: `verb`, `file`, and `parameters` are NUL-terminated UTF-16 buffers outliving `ShellExecuteExW`, and `info.cbSize` matches `SHELLEXECUTEINFOW`.
    if let Err(error) = unsafe { ShellExecuteExW(&mut info) } {
        if is_win32_error(&error, ERROR_CANCELLED) {
            emit(json!({ "ok": false, "error": "the administrator prompt was declined" }));
            return ERROR_CANCELLED as i32;
        }
        return fail(&format!("run the elevated uninstall: {error}"));
    }
    let Some(process) = OwnedHandle::new(info.hProcess) else {
        return fail("the elevated uninstall has no process handle");
    };
    // SAFETY: `process` owns a valid child process handle returned by `ShellExecuteExW`.
    unsafe { WaitForSingleObject(process.get(), INFINITE) };
    let mut code = 0u32;
    // SAFETY: `process` owns a valid process handle and `code` is a valid out-pointer.
    match unsafe { GetExitCodeProcess(process.get(), &mut code) } {
        Ok(()) => code as i32,
        Err(error) => fail(&format!("read the elevated uninstall's exit code: {error}")),
    }
}
