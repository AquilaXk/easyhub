//! Authentication tokens, SHA-256 digests, process identity, CLI args, and response-file validation.

use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::Value;
use windows::Win32::Foundation::{ERROR_INVALID_PARAMETER, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, BCryptHash};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

use crate::platform::windows::native::Process;
use crate::platform::windows::process::creation_time;
use crate::protocol::Obj;

pub(super) const REQUEST_FILE: &str = "request.json";
pub(super) const RESPONSE_FILE: &str = "response.txt";
pub(super) const CANCEL_FILE: &str = "cancel";
/// The elevated worker's own no-activate and shield ledger, in the launch folder.
pub(super) const WORKER_LEDGER_FILE: &str = "worker.ledger";
pub(super) const INCOMPLETE: &str = "privileged worker environment is incomplete";

/// The launcher's grant: the worker's input child admits nothing before it.
pub(super) const GRANT_FILE: &str = "grant";
/// The launcher's revocation of the worker's scope.
pub(super) const REVOKE_FILE: &str = "revoke";
/// The supervisor's acknowledgement: the input child closed admission, or exited.
pub(super) const CLOSED_FILE: &str = "closed";

/// SHA-256 as lowercase hex (Get-Sha256Hex of elevated-program.ts).
pub(super) fn sha256_hex(bytes: &[u8]) -> Result<String, String> {
    let mut digest = [0u8; 32];
    // SAFETY: the buffers are valid for the lengths given; the algorithm is
    // the system's SHA-256 pseudo handle.
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut digest) };
    if status.is_err() {
        return Err(format!("privileged_worker_unavailable: SHA-256 failed ({:#x})", status.0));
    }
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// A random token of 43 URL-safe characters (the nonce of runElevatedRequest,
/// there randomBytes(24).toString('base64url')).
pub(super) fn new_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    // SAFETY: the buffer is valid for its length.
    let status = unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status.is_err() {
        return Err(format!("privileged_worker_unavailable: random token failed ({:#x})", status.0));
    }
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// The token shape the worker accepts (`^[A-Za-z0-9_-]{32,}$`).
pub(super) fn token_valid(token: &str) -> bool {
    token.len() >= 32 && token.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// Process identity: id and creation FILETIME.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Identity {
    pub(super) pid: u32,
    pub(super) created: i64,
}

impl Identity {
    /// `pid:created`, the text form both the command line and the response
    /// file carry.
    fn parse(text: &str) -> Option<Identity> {
        let (pid, created) = text.split_once(':')?;
        Some(Identity { pid: pid.parse().ok()?, created: created.parse().ok()? })
    }
}

pub(super) fn own_identity() -> Identity {
    // SAFETY: the pseudo handle needs no close.
    let (pid, created) = unsafe { (GetCurrentProcessId(), creation_time(GetCurrentProcess())) };
    Identity { pid, created }
}

const FILETIME_TO_DOTNET_TICKS: i64 = 504_911_232_000_000_000;
pub(super) fn dotnet_ticks(filetime: i64) -> Option<i64> {
    (filetime > 0).then(|| filetime.checked_add(FILETIME_TO_DOTNET_TICKS)).flatten()
}

/// A read-only identity query. Access denied is never reported as a missing PID.
pub fn process_start_ticks(pid: u32) -> Result<Option<i64>, String> {
    if pid == 0 {
        return Err("process identity query requires a positive PID".into());
    }
    // SAFETY: only query rights, no mutation or inherited handle.
    let process = match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) } {
        Ok(handle) => Process(handle),
        Err(error) if error.code() == ERROR_INVALID_PARAMETER.to_hresult() => return Ok(None),
        Err(error) => return Err(format!("process identity query failed: {error}")),
    };
    // SAFETY: `process.0` is an open process handle with `SYNCHRONIZE` access; timeout 0 polls without blocking.
    match unsafe { WaitForSingleObject(process.0, 0) } {
        WAIT_OBJECT_0 => return Ok(None),
        WAIT_TIMEOUT => {}
        _ => return Err("process identity query failed: process state is unavailable".into()),
    }
    dotnet_ticks(creation_time(process.0)).map(Some).ok_or_else(|| "process identity query failed: creation time is unavailable".into())
}

/// Whether a process's identity is the one expected. A creation time that
/// could not be read (0 on either side) leaves the id alone to decide.
pub(super) fn same_identity(expected: Identity, actual: Identity) -> bool {
    expected.pid == actual.pid && (expected.created == 0 || actual.created == 0 || expected.created == actual.created)
}

/// What the worker needs from its launcher, as command-line arguments.
#[derive(Debug, PartialEq)]
pub(super) struct Launch {
    pub(super) dir: PathBuf,
    pub(super) token: String,
    pub(super) request_sha256: String,
    pub(super) marker: Option<i64>,
    pub(super) ledger: Option<PathBuf>,
    pub(super) parent: Identity,
}

impl Launch {
    fn quoted(value: &Path) -> String {
        format!("\"{}\"", value.display())
    }

    /// The worker's command line after the program name.
    pub(super) fn command_line(&self) -> String {
        let mut line = format!(
            "--elevated-request {} --token {} --sha256 {} --parent {}:{}",
            Self::quoted(&self.dir),
            self.token,
            self.request_sha256,
            self.parent.pid,
            self.parent.created
        );
        if let Some(marker) = self.marker {
            line.push_str(&format!(" --marker {marker}"));
        }
        if let Some(ledger) = &self.ledger {
            line.push_str(&format!(" --ledger {}", Self::quoted(ledger)));
        }
        line
    }

    /// The arguments after `--elevated-request`: the directory, then
    /// `--name value` pairs.
    pub(super) fn parse(args: &[String]) -> Result<Launch, String> {
        let mut args = args.iter();
        let dir = PathBuf::from(args.next().ok_or(INCOMPLETE)?);
        let (mut token, mut sha, mut marker, mut ledger, mut parent) = (None, None, None, None, None);
        while let Some(name) = args.next() {
            let value = args.next().ok_or(INCOMPLETE)?;
            match name.as_str() {
                "--token" => token = Some(value.clone()),
                "--sha256" => sha = Some(value.to_ascii_lowercase()),
                "--marker" => marker = value.parse::<i64>().ok(),
                "--ledger" => ledger = Some(PathBuf::from(value)),
                "--parent" => parent = Identity::parse(value),
                _ => return Err(INCOMPLETE.into()),
            }
        }
        let (Some(token), Some(request_sha256), Some(parent)) = (token, sha, parent) else {
            return Err(INCOMPLETE.into());
        };
        if !token_valid(&token) {
            return Err("privileged worker token is malformed".into());
        }
        Ok(Launch { dir, token, request_sha256, marker, ledger, parent })
    }
}

/// The response file: the token, the worker's identity, then one JSON body.
pub(super) fn response_text(token: &str, worker: Identity, body: &Value) -> String {
    format!("{token}\n{}:{}\n{body}\n", worker.pid, worker.created)
}

/// Authenticates a response file against the token and the process that was
/// started, then reads the reply it carries (assertElevatedReceipt,
/// parseElevatedResponse).
pub(super) fn authenticated_body(text: &str, token: &str, worker: Identity, id: i64) -> Result<Value, String> {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    let claimed = lines.next().unwrap_or_default();
    let identity = lines.next().and_then(Identity::parse);
    if claimed != token {
        return Err("privileged_worker_rejected: response authentication failed".into());
    }
    if !identity.is_some_and(|actual| same_identity(worker, actual)) {
        return Err("privileged_worker_rejected: response identity mismatch".into());
    }
    let body: Value = serde_json::from_str(lines.collect::<Vec<_>>().join("\n").trim())
        .map_err(|_| "privileged_worker_failed: structured response is missing".to_string())?;
    if body.get("worker_error").and_then(Value::as_str).is_none() && body.get("id").and_then(Value::as_i64) != Some(id) {
        return Err("privileged_worker_rejected: response id mismatch".into());
    }
    Ok(body)
}

pub(super) fn read_response(text: &str, token: &str, worker: Identity, id: i64) -> Result<Obj, String> {
    let body = authenticated_body(text, token, worker, id)?;
    if let Some(error) = body.get("worker_error").and_then(Value::as_str) {
        return Err(format!("privileged_worker_failed: {error}"));
    }
    if body.get("ok").and_then(Value::as_bool) == Some(true) {
        return Ok(match body.get("result") {
            Some(Value::Object(result)) => result.clone(),
            _ => Obj::new(),
        });
    }
    Err(body.get("error").and_then(Value::as_str).unwrap_or("privileged_worker_failed: structured response is missing").to_string())
}

/// Why there is no response file (elevatedLauncherFailure).
pub(super) fn missing_response(exit_code: u32) -> String {
    match exit_code {
        1223 => "privileged_worker_cancelled: UAC consent was declined".into(),
        0 => "privileged_worker_unavailable: elevated worker returned no response".into(),
        code => format!("privileged_worker_launcher_failed: elevated worker exited with code {code}"),
    }
}

pub(super) fn pipe_message(message: &Value) -> Result<(&Value, i64, i64, &str), String> {
    let request = message.get("request").filter(|value| value.is_object()).ok_or("privileged worker request is not an object")?;
    let id = request.get("id").and_then(Value::as_i64).ok_or(INCOMPLETE)?;
    let marker = message.get("inputMarker").and_then(Value::as_str).and_then(|value| value.parse::<i64>().ok()).ok_or(INCOMPLETE)?;
    let ledger = message.get("inactiveLedger").and_then(Value::as_str).filter(|value| !value.is_empty()).ok_or(INCOMPLETE)?;
    Ok((request, id, marker, ledger))
}

/// The request line with the admission token the child maps its admission word by.
pub(super) fn admission_request(line: &str, token: &str) -> Vec<u8> {
    match serde_json::from_str::<Value>(line) {
        Ok(Value::Object(mut request)) => {
            request.insert("admission_token".into(), Value::String(token.to_string()));
            format!("{}\n", Value::Object(request))
        }
        _ => format!("{line}\n"),
    }
    .into_bytes()
}
