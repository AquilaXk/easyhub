//! The resident host: request loop, per-request guards, and the shared
//! pieces every action builds on. Actions live in the sibling modules.

mod authority;
mod cursor;
mod elevated;
pub use elevated::input as elevated_input;
pub use elevated::worker as elevated_worker;
mod foreground;
mod frame;
mod frame_quality;
mod input;
mod lease;
mod marks;
mod misc;
mod protection;
mod saved_login;
mod semantic;
mod stdin;
mod targets;
#[cfg(test)]
mod tests;
mod windows;

use self::foreground::{Dispatch, Feedback, coded_or};
use crate::config::Config;
use crate::keys::Mod;
use crate::lease_api::ForegroundLease;
use crate::obj;
use crate::observer::{Observer, Scope};
use crate::platform::{self, Desktop, Wid, WindowInfo, parse_window_id};
use crate::protocol::{Obj, RESPONSE_MARKER, Req, write_line};
use crate::session::Session;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::Duration;

pub type Res<T> = Result<T, String>;

/// A pause between steps. It holds no permission: the next effect is arbitrated by the desktop's port again.
pub fn sleep_ms(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

pub struct Host {
    cfg: Config,
    desktop: Box<dyn Desktop>,
    observer: Observer,
    sessions: RefCell<HashMap<String, Session>>,
    current: RefCell<String>,
    request: RefCell<Req>,
    scope: RefCell<Scope>,
    dispatch: Cell<Option<Dispatch>>,
    feedback: RefCell<Feedback>,
    /// The desktop host's foreground-lock lease channel.
    lease: Box<dyn ForegroundLease>,
    /// What a failed request still reports under `result`, such as a capture's
    /// unconfirmed cleanup (runtime.ps1:255-264).
    error_result: RefCell<Option<Obj>>,
    /// Set when a resource this host used could not be confirmed released:
    /// the host exits once that request's reply is out.
    retire_after_reply: Cell<bool>,
    /// The activation guard's facts for the request being served.
    activation_facts: RefCell<Option<Value>>,
    /// Windows whose last unnamed-backend capture needed Windows Graphics
    /// Capture, with the process that owned them: the next one asks it first.
    wgc_windows: RefCell<HashMap<Wid, i64>>,
    /// The automation scope this host runs under: `desktop` was built with ports bound to it, so every effect it makes is
    /// arbitrated against its revocation. The host only reads it to refuse a request early.
    authority: crate::port::Scope,
}

/// One helper process runs under one scope: Off ends it, and On starts a new process.
const SCOPE_EPOCH: u64 = 1;

/// The resident host. It exits 3 when its scope was revoked and the input it
/// held could not all be released (the core records that cleanup as
/// unconfirmed); otherwise as before.
pub fn run() {
    let cfg = Config::from_env();
    let observer = Observer::new();
    let scope = crate::port::Scope::open(SCOPE_EPOCH);
    let desktop = platform::create(observer.shared.clone(), cfg.input_marker, &scope);
    let host = Host::new(cfg, desktop, observer, lease::from_env(), scope);
    let router = stdin::Router::stdin(host.authority.clone());
    if !host.serve_lines(router) {
        std::process::exit(3);
    }
}

/// Reports what this desktop can do, for diagnostics and packaging checks.
pub fn probe() -> i32 {
    let observer = Observer::new();
    let desktop = platform::create(observer.shared.clone(), crate::config::input_marker(), &crate::port::Scope::open(SCOPE_EPOCH));
    sleep_ms(300);
    let accessibility = desktop.accessibility().map(|a11y| match a11y.available() {
        Ok(()) => "ready".to_string(),
        Err(error) => error,
    });
    let windows = desktop.windows().map(|list| list.len());
    let report = json!({
        "platform": desktop.name(),
        "windows": windows.as_ref().ok(),
        "windows_error": windows.err(),
        "observer_ready": observer.read().ready,
        "accessibility": accessibility,
        "background": desktop.background().is_some(),
    });
    println!("{report}");
    0
}

impl Host {
    fn new(cfg: Config, desktop: Box<dyn Desktop>, observer: Observer, lease: Box<dyn ForegroundLease>, authority: crate::port::Scope) -> Host {
        Host {
            cfg,
            desktop,
            authority,
            observer,
            sessions: RefCell::new(HashMap::new()),
            current: RefCell::new("default".into()),
            request: RefCell::new(Req(Value::Null)),
            scope: RefCell::new(Scope::default()),
            dispatch: Cell::new(None),
            feedback: RefCell::new(Feedback::default()),
            lease,
            error_result: RefCell::new(None),
            retire_after_reply: Cell::new(false),
            activation_facts: RefCell::new(None),
            wgc_windows: RefCell::new(HashMap::new()),
        }
    }

    fn serve_lines(&self, requests: stdin::Router) -> bool {
        for line in requests {
            if self.authority.is_revoked() {
                break;
            }
            self.serve(&line);
            if self.retire_after_reply.get() || self.authority.is_revoked() {
                break;
            }
        }
        let released = self.release_on_exit();
        let drained = !self.authority.is_revoked() || self.authority.release_held();
        (released && drained) || !self.authority.is_revoked()
    }

    fn release_on_exit(&self) -> bool {
        let keys: Vec<String> = self.sessions.borrow().keys().cloned().collect();
        let previous = self.current.borrow().clone();
        let mut released = true;
        for key in keys {
            self.current.replace(key);
            released &= self.release_held_input().is_ok();
        }
        self.current.replace(previous);
        let _ = self.desktop.cursor_theme_end();
        self.desktop.release_process_holds();
        released
    }

    fn serve(&self, line: &str) {
        write_line(RESPONSE_MARKER, &self.reply(line));
    }

    fn reply(&self, line: &str) -> Value {
        let (id, req) = parse_request(line);
        let wants_feedback = req.as_ref().is_some_and(|req| req.bool_true("pointer_feedback"));
        {
            let mut feedback = self.feedback.borrow_mut();
            feedback.id = id;
            feedback.enabled = wants_feedback;
            feedback.generated = 0;
            feedback.failed = 0;
        }
        self.activation_facts.replace(None);
        protection::begin(self);
        let outcome = match &req {
            Some(req) => {
                let mut result = self.handle(req);
                self.feedback.borrow_mut().enabled = false;
                self.invalidate_refs_for(req);
                if let Ok(result) = &mut result {
                    protection::annotate(self, req, result);
                }
                result
            }
            None => Err("invalid request: expected one JSON object".to_string()),
        };
        self.envelope(id, outcome, wants_feedback)
    }

    fn envelope(&self, id: i64, outcome: Res<Obj>, wants_feedback: bool) -> Value {
        let error_result = self.error_result.take();
        let mut envelope = obj! { "id" => id };
        match outcome {
            Ok(result) => {
                envelope.insert("ok".into(), json!(true));
                envelope.insert("result".into(), Value::Object(result));
            }
            Err(error) => {
                envelope.insert("ok".into(), json!(false));
                envelope.insert("error".into(), json!(error));
                if let Some(result) = error_result {
                    envelope.insert("result".into(), Value::Object(result));
                }
            }
        }
        if wants_feedback {
            let feedback = self.feedback.borrow();
            envelope.insert("pointer_feedback".into(), json!({ "generated": feedback.generated, "failed": feedback.failed }));
        }
        Value::Object(envelope)
    }

    /// A sequence step whose later step addresses a ref of the same
    /// observation keeps the refs (Invalidate-RefsForRequest, runtime.ps1:45-52).
    fn invalidate_refs_for(&self, req: &Req) {
        if !req.bool_true("retain_refs") && !self.cfg.retain_ref_actions.contains(&req.action()) {
            self.session(|session| session.invalidate_refs());
        }
    }

    fn handle(&self, req: &Req) -> Res<Obj> {
        // A request read after the revocation, whatever it is, is refused.
        self.authority.check()?;
        let session_key = req.str("session_id").unwrap_or_else(|| "default".into());
        self.sessions.borrow_mut().entry(session_key.clone()).or_default();
        *self.current.borrow_mut() = session_key;
        let resolved = marks::resolve(self, req)?;
        let req = resolved.as_ref().unwrap_or(req);
        *self.request.borrow_mut() = req.clone();
        self.authorize(req, 0)?;
        let action = req.action();
        let read = self.cfg.is_read(&action);
        if req.truthy("read_only") && !read {
            return Err(format!("read_only run: '{action}' is a mutation"));
        }
        // Activating a window is foreground input whatever the delivery says.
        let input_scope = (req.delivery_foreground() || action == "focus_window") && !read;
        if input_scope {
            // Only input that can reach this action counts against it: input
            // into the target window's process, and any pointer input once
            // foreground input drives the shared pointer (runtime.ps1:79-89).
            let target = parse_window_id(&req.text("window_id"));
            let process = if target == 0 { 0 } else { self.desktop.pid_of(target) };
            let pointer = req.delivery_foreground() && action != "focus_window";
            let mut scope = self.scope.borrow_mut();
            match (req.str("observed_input_monitor_id"), req.int("observed_input_user_sequence")) {
                (Some(generation), Some(sequence)) => scope.begin_expected_for(&self.observer, &generation, sequence, process, pointer)?,
                _ => scope.begin_for(&self.observer, process, pointer)?,
            }
        }
        let routed = if input_scope { elevated::route(self, req) } else { None };
        let result = routed.unwrap_or_else(|| self.dispatch_action(&action, req));
        if input_scope {
            self.scope.borrow_mut().end();
        }
        result
    }

    fn dispatch_action(&self, action: &str, req: &Req) -> Res<Obj> {
        match action {
            "sequence_step" => self.sequence_step(req),
            "list_windows" => self.list_windows(),
            "window_snapshot" => self.window_snapshot(),
            "related_windows" => self.related_windows(req),
            "snapshot" | "find" => self.snapshot_window(req),
            "invoke" => {
                if req.delivery_foreground() {
                    self.click_family(req, "click")
                } else {
                    self.background_semantic(req, "release", |host| host.do_invoke(req, false).map(Option::unwrap_or_default))
                }
            }
            "set_value" => self.background_semantic(req, "type", |host| host.do_set_value(req, &req.text("text"))),
            "toggle" => self.background_semantic(req, "release", |host| host.do_toggle(req)),
            "click" => self.click_family(req, "click"),
            "double_click" => self.click_family(req, "double"),
            "right_click" => self.click_family(req, "right"),
            "middle_click" => self.click_family(req, "middle"),
            "triple_click" => self.click_family(req, "triple"),
            "mouse_move" => self.click_family(req, "move"),
            "mouse_down" => self.click_family(req, "press"),
            "mouse_up" => self.click_family(req, "release"),
            "wait" => self.do_wait(req),
            "drag" => self.do_drag(req),
            "scroll" => self.do_scroll(req),
            "focus_window" => self.do_focus(req),
            "window_bounds" => self.window_bounds(req),
            "window_capture" => self.window_capture(req),
            "validate_background_input" => self.validate_background_input(req),
            "window_predicates" => self.window_predicates(req),
            "accessibility_probe" => self.accessibility_probe(req),
            "invoke_menu" => self.invoke_menu(req),
            "window_integrity" => self.window_integrity(req),
            "input_recovery_state" => self.input_recovery_state(req),
            "input_idle_state" => Ok(self.input_idle_state(req)),
            "restore_input_state" => self.restore_input_state(req),
            "move_window" => self.move_window(req),
            "key" => self.do_key(req),
            "key_down" => self.do_key_hold(req, true),
            "key_up" => self.do_key_hold(req, false),
            "type" => self.do_type(req),
            "window_state" => self.window_state(req),
            "close_window" => self.close_window(req),
            "terminate_process" => self.terminate_process(req),
            "ocr_image" => self.ocr_image(req),
            "ocr_status" => Ok(self.ocr_status(req)),
            "clipboard_read" => self.clipboard_read(),
            "clipboard_write" => self.clipboard_write(req),
            "launch" => self.launch(req),
            "list_installed_apps" => self.list_installed_apps(req),
            "list_apps" => self.list_apps(req),
            "process_fate" => self.process_fate(req),
            "saved_login_check" | "saved_login_type" => self.saved_login(action, req),
            "release_session" => self.release_session_state(req),
            "release_held_input" => self.release_held_input(),
            "release_sequence_holds" => self.release_sequence_holds(),
            "release_cursor_theme" => self.release_cursor_theme(),
            other => Err(format!("unknown action: {other}")),
        }
    }

    // --- shared state ------------------------------------------------------

    fn session<R>(&self, f: impl FnOnce(&mut Session) -> R) -> R {
        let key = self.current.borrow().clone();
        let mut sessions = self.sessions.borrow_mut();
        f(sessions.entry(key).or_default())
    }

    fn current_request(&self) -> Req {
        self.request.borrow().clone()
    }

    // --- authorization -----------------------------------------------------

    /// The host's grant for this request: an expiry, and when present, the one
    /// window and process identity the input may reach.
    fn authorize(&self, req: &Req, actual: Wid) -> Res<()> {
        if let Some(expires) = req.int("authorization_expires_at") {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|elapsed| elapsed.as_millis() as i64).unwrap_or(i64::MAX);
            if now >= expires {
                return Err("computer_policy_expired: authorization expired before native dispatch".into());
            }
        }
        if let Some(pid) = req.int("authorization_pid") {
            let expected = parse_window_id(&req.text("authorization_window_id"));
            let requested = parse_window_id(&req.text("window_id"));
            if expected == 0 || requested != expected || (actual != 0 && actual != expected) {
                return Err("computer_policy_denied: native target is outside the authorization".into());
            }
            match self.desktop.info(expected) {
                Some(info) if info.pid == pid => {}
                _ => return Err("computer_policy_denied: native target process identity changed".into()),
            }
        }
        Ok(())
    }

    fn authorize_current(&self, actual: Wid) -> Res<()> {
        let req = self.current_request();
        self.authorize(&req, actual)
    }

    // --- windows -------------------------------------------------------------

    fn resolve_window(&self, req: &Req) -> Res<WindowInfo> {
        let (title, id) = (req.str("window"), req.str("window_id"));
        if let (None, None, Some(app)) = (&title, &id, req.str("app")) {
            if let Some(found) = targets::resolve_app(self, &app) {
                return found;
            }
        }
        self.resolve_window_parts(title.as_deref(), id.as_deref())
    }

    fn resolve_window_parts(&self, title: Option<&str>, id: Option<&str>) -> Res<WindowInfo> {
        if let Some(id) = id {
            let handle = parse_window_id(id);
            return self.desktop.info(handle).filter(|_| handle != 0).ok_or_else(|| format!("window_id is stale or invalid: {id}"));
        }
        let Some(title) = title else {
            let handle = self.desktop.foreground();
            return self.desktop.info(handle).filter(|_| handle != 0).ok_or_else(|| "foreground window not found".to_string());
        };
        let wanted = title.to_lowercase();
        let windows = self.desktop.windows()?;
        let exact: Vec<&WindowInfo> = windows.iter().filter(|info| info.title == title).collect();
        if exact.len() == 1 {
            return Ok(exact[0].clone());
        }
        if exact.len() > 1 {
            let ids: Vec<String> = exact.iter().map(|info| info.id()).collect();
            return Err(format!("window title is ambiguous: {title} (ids: {}); use window_id", ids.join(" | ")));
        }
        let partial: Vec<&WindowInfo> = windows.iter().filter(|info| !info.title.is_empty() && info.title.to_lowercase().contains(&wanted)).collect();
        if partial.len() == 1 {
            return Ok(partial[0].clone());
        }
        if partial.len() > 1 {
            let candidates: Vec<String> = partial.iter().map(|info| format!("{} {}", info.id(), info.title)).collect();
            return Err(format!("window title is ambiguous: {title} (matches: {}); use window_id", candidates.join(" | ")));
        }
        Err(format!("window not found: {title}"))
    }

    fn is_window(&self, handle: Wid) -> bool {
        self.desktop.is_window(handle)
    }

    /// Whether `candidate` is `surface` itself or drawn inside it.
    fn is_contained(&self, candidate: Wid, surface: Wid) -> bool {
        self.desktop.is_contained(candidate, surface)
    }

    fn allowed_point_target(&self, candidate: Wid, selected: Wid, allowed: &[String]) -> bool {
        if candidate == selected || self.is_contained(candidate, selected) {
            return true;
        }
        if self.desktop.is_owned_by(candidate, selected) {
            return allowed.iter().any(|id| parse_window_id(id) == candidate);
        }
        false
    }

    fn remember_focus_origin(&self, previous: Wid, target: Wid) {
        let snapshot = self.observer.read();
        self.session(|session| {
            if session.original_focus != 0 || previous == target {
                return;
            }
            session.original_focus = previous;
            if snapshot.ready {
                session.original_focus_monitor = snapshot.generation.clone();
                session.original_focus_sequence = Some(snapshot.sequence);
            }
        });
    }

    // --- results -------------------------------------------------------------

    fn action_result(&self, spec: ActionResult<'_>) -> Obj {
        let ActionResult { action, path, effect, verified, message, code, delivery, window } = spec;
        let accepted = code.is_none() && path != "none" && effect != "suspected_noop";
        obj! {
            "text" => message,
            "action" => action,
            "path" => path,
            "effect" => effect,
            "verified" => verified,
            "delivery_accepted" => accepted,
            "goal_verified" => verified,
            "code" => code,
            "delivery" => delivery,
            "window_id" => window,
        }
    }

    fn background_unavailable(&self, action: &str, message: &str, window: Option<String>, code: &str, may_have_executed: bool) -> Obj {
        let mut result = self.action_result(ActionResult {
            action,
            path: "none",
            effect: "suspected_noop",
            verified: false,
            message,
            code: Some(code),
            delivery: "background",
            window,
        });
        if may_have_executed {
            result.insert("delivery_accepted".into(), Value::Null);
            result.insert("effect".into(), json!("unverifiable"));
            result.insert("input_may_have_executed".into(), json!(true));
        }
        result
    }

    /// A failed background delivery, classified by the code its error names.
    fn background_failure(&self, action: &str, error: &str, window: Option<String>, prior_input: bool) -> Res<Obj> {
        if error.contains("input_cleanup_unconfirmed:") {
            return Err("input_cleanup_unconfirmed: background input release was not acknowledged; do not replay input".into());
        }
        let mut code = "background_unavailable";
        let mut detail = error.to_string();
        for candidate in [
            "background_target_hung",
            "background_blocked_uipi",
            "background_message_rejected",
            "background_target_ambiguous",
            "background_unsupported",
            "focus_required",
            "dialog_key_unsupported",
            "target_mismatch",
            "stale_target",
        ] {
            let marker = format!("{candidate}|");
            if let Some(at) = error.find(&marker) {
                code = candidate;
                detail = error[at + marker.len()..].trim_matches('"').to_string();
                break;
            }
        }
        // Only a complete preflight refusal proves that no input was attempted
        // (Native-BackgroundFailure, input-semantic.ps1:249-276); the dialog
        // refusals (input/background-dialog-input.ts:38-65) are such refusals.
        let refused = matches!(code, "background_unsupported" | "focus_required" | "dialog_key_unsupported");
        Ok(self.background_unavailable(action, &detail, window, code, prior_input || !refused))
    }
}

pub(in crate::host) struct ActionResult<'a> {
    pub(in crate::host) action: &'a str,
    pub(in crate::host) path: &'a str,
    pub(in crate::host) effect: &'a str,
    pub(in crate::host) verified: bool,
    pub(in crate::host) message: &'a str,
    pub(in crate::host) code: Option<&'a str>,
    pub(in crate::host) delivery: &'a str,
    pub(in crate::host) window: Option<String>,
}

fn parse_request(line: &str) -> (i64, Option<Req>) {
    match serde_json::from_str::<Value>(line) {
        Ok(value @ Value::Object(_)) => {
            let req = Req(value);
            (req.int("id").unwrap_or(0), Some(req))
        }
        _ => (0, None),
    }
}

/// Pointer modifiers as the host names them: "ctrl+shift".
pub fn parse_modifiers(value: &str) -> Res<Vec<Mod>> {
    let mut modifiers = Vec::new();
    for part in value.to_lowercase().split('+') {
        let modifier = match part.trim() {
            "" => continue,
            "ctrl" | "control" => Mod::Ctrl,
            "shift" => Mod::Shift,
            "alt" | "option" => Mod::Alt,
            "win" | "super" | "cmd" | "command" | "meta" => Mod::Super,
            other => return Err(format!("unknown modifier: {other} (use ctrl, shift, alt, {})", super_name())),
        };
        if !modifiers.contains(&modifier) {
            modifiers.push(modifier);
        }
    }
    Ok(modifiers)
}

fn super_name() -> &'static str {
    if cfg!(target_os = "macos") { "cmd" } else { "super" }
}
