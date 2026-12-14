use std::rc::Rc;

use super::*;
use crate::platform::{Button, window_id};

type Log = Rc<RefCell<Vec<String>>>;

struct Posts(Log);

impl Posts {
    fn note(&self, what: &str) -> Result<String, String> {
        self.0.borrow_mut().push(what.into());
        Ok("fake".into())
    }
}

impl platform::Background for Posts {
    fn validate(&self, _: Wid, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn pointer(&self, _: Wid, _: i32, _: i32, kind: &str, _: &[Mod]) -> Result<String, String> {
        self.note(kind)
    }
    fn wheel(&self, _: Wid, _: i32, _: i32, _: i32, _: bool, _: &[Mod]) -> Result<String, String> {
        self.note("wheel")
    }
    fn drag(&self, _: Wid, _: &[(i32, i32)], _: &[Mod]) -> Result<String, String> {
        self.note("drag")
    }
    fn keys(&self, _: Wid, _: &str) -> Result<String, String> {
        self.note("keys")
    }
    fn text(&self, _: Wid, _: &str) -> Result<String, String> {
        self.note("text")
    }
}

struct Menus(Log);

impl crate::a11y::Accessibility for Menus {
    fn available(&self) -> Result<(), String> {
        Ok(())
    }
    fn snapshot(&self, _: &WindowInfo, _: bool, _: usize) -> Result<Vec<crate::a11y::Node>, String> {
        Err("fake".into())
    }
    fn focused_masked(&self) -> bool {
        false
    }
    fn invoke_menu(&self, _: &WindowInfo, _: &[String], _: crate::platform::Authorize<'_>) -> Result<crate::a11y::MenuOutcome, String> {
        self.0.borrow_mut().push("menu".into());
        Ok(crate::a11y::MenuOutcome { path: "menu", verified: false, message: "fake".into() })
    }
}

/// A button living in `window`, pressable unless it is only a surface.
struct Button1 {
    window: Wid,
    log: Log,
    pressable: bool,
}

impl crate::a11y::Element for Button1 {
    fn identity(&self) -> String {
        "button".into()
    }
    fn window(&self) -> Wid {
        self.window
    }
    fn bounds(&self) -> Option<(f64, f64, f64, f64)> {
        Some((0.0, 0.0, 10.0, 10.0))
    }
    fn enabled(&self) -> bool {
        true
    }
    fn alive(&self) -> bool {
        true
    }
    fn press(&self) -> Result<(), String> {
        self.log.borrow_mut().push("press".into());
        Ok(())
    }
    fn can_press(&self) -> bool {
        self.pressable
    }
    fn toggle_state(&self) -> Option<String> {
        None
    }
    fn expand_state(&self) -> Option<String> {
        None
    }
    fn set_expanded(&self, _: bool) -> Result<(), String> {
        Err("fake".into())
    }
    fn value(&self) -> Option<String> {
        None
    }
    fn settable(&self) -> bool {
        false
    }
    fn set_value(&self, _: &str) -> Result<(), String> {
        Err("fake".into())
    }
    fn can_select(&self) -> bool {
        false
    }
    fn select(&self) -> Result<(), String> {
        Err("fake".into())
    }
    fn scroll(&self, _: bool, _: i32) -> Result<Option<(String, String)>, String> {
        Ok(None)
    }
    fn structure(&self) -> Obj {
        Obj::new()
    }
}

/// What a scripted desktop does once its log reaches a length.
#[derive(Clone, Copy)]
enum Trip {
    /// The person touches the mouse or keyboard.
    UserInput,
    /// This window takes the foreground.
    Foreground(Wid),
}

/// How the fake desktop behaves. The default refuses activation and
/// rejects every input.
#[derive(Default)]
struct Script {
    foreground: Cell<Wid>,
    /// Input is delivered and logged instead of rejected.
    live: Cell<bool>,
    /// `focus` gives the window the foreground.
    activates: Cell<bool>,
    cursor: Cell<(i32, i32)>,
    /// Pointer placement allows no miss, as on Windows.
    exact_cursor: Cell<bool>,
    /// The window that runs above this host's integrity.
    elevated: Cell<Wid>,
    /// What a button release fails with.
    release_error: Cell<Option<&'static str>>,
    /// What a button press fails with.
    press_error: Cell<Option<&'static str>>,
    /// The platform the desktop names; "fake" when unset.
    name: Cell<&'static str>,
    /// Windows 1-3 belong to process 100 * n instead of an unknown one.
    pids: Cell<bool>,
    trip: Cell<Option<(usize, Trip)>>,
    /// The desktop keeps a cursor theme (otherwise the platform default: none).
    themes: Cell<bool>,
    /// Every theme call, in order.
    theme_log: RefCell<Vec<String>>,
    /// The held theme, and whether it blanks the cursors.
    theme_held: Cell<Option<bool>>,
    /// What ending the theme fails with.
    theme_end_error: Cell<Option<&'static str>>,
    /// The watchdog refuses the lease, after the person touched the
    /// input when this is true.
    theme_refused: Cell<Option<bool>>,
}

/// Windows 1 (owner), 2 (owned by 1) and 3 (unrelated); point (50, 50)
/// lies inside window 2, point (90, 90) inside window 3.
struct Fake {
    script: Rc<Script>,
    posts: Posts,
    menus: Menus,
    /// While set, looking a window up records foreign input.
    armed: Rc<Cell<bool>>,
    shared: std::sync::Arc<crate::observer::Shared>,
    /// The effect port of the host's scope: every effect of this desktop goes through it before the script decides.
    port: std::sync::Arc<crate::port::fake::FakePort>,
}

impl Fake {
    /// Logs what the desktop did, then runs the scripted trip when due.
    fn note(&self, what: &str) {
        let length = {
            let mut log = self.posts.0.borrow_mut();
            log.push(what.into());
            log.len()
        };
        match self.script.trip.get() {
            Some((at, Trip::UserInput)) if at == length => self.shared.record(false),
            Some((at, Trip::Foreground(window))) if at == length => self.script.foreground.set(window),
            _ => {}
        }
    }

    fn deliver(&self, what: &str) -> Result<(), String> {
        self.port.act(what)?;
        self.landed(what)
    }

    /// What the script answers for an effect the port let through.
    fn landed(&self, what: &str) -> Result<(), String> {
        if !self.script.live.get() {
            return Err("fake".into());
        }
        self.note(what);
        Ok(())
    }

    /// A press or a release through the port: a release with a receipt goes out whatever the scope says.
    fn hold(&self, device: &str, code: String, down: bool, what: &str) -> Result<(), String> {
        let hold = crate::port::fake::Hold::new(device, &code);
        if down {
            self.port.press(hold).map(drop)?
        } else {
            self.port.release(&hold)?
        }
        self.landed(what)
    }
}

impl Desktop for Fake {
    fn name(&self) -> &'static str {
        match self.script.name.get() {
            "" => "fake",
            name => name,
        }
    }
    fn windows(&self) -> Result<Vec<WindowInfo>, String> {
        Ok([1, 2, 3].iter().filter_map(|w| self.info(*w)).collect())
    }
    fn info(&self, handle: Wid) -> Option<WindowInfo> {
        if self.armed.get() {
            self.shared.record(false);
        }
        [1, 2, 3].contains(&handle).then(|| WindowInfo { handle, title: format!("window {handle}"), ..Default::default() })
    }
    fn foreground(&self) -> Wid {
        self.script.foreground.get()
    }
    fn pid_of(&self, handle: Wid) -> u32 {
        if self.script.pids.get() && [1, 2, 3].contains(&handle) { handle as u32 * 100 } else { 0 }
    }
    fn focus(&self, handle: Wid) -> bool {
        if self.port.act("focus").is_err() {
            return false;
        }
        let activates = self.script.activates.get();
        if activates {
            self.script.foreground.set(handle);
        }
        self.note("focus");
        activates
    }
    fn integrity(&self, handle: Wid) -> Option<platform::Integrity> {
        (handle != 0 && handle == self.script.elevated.get()).then_some(platform::Integrity {
            own_rid: 0x2000,
            target_rid: 0x3000,
            own_name: "Medium",
            target_name: "High",
        })
    }
    fn cursor_tolerance(&self) -> i32 {
        if self.script.exact_cursor.get() { 0 } else { 1 }
    }
    fn window_at_point(&self, x: i32, y: i32) -> Wid {
        match (x, y) {
            (50, 50) => 2,
            (90, 90) => 3,
            _ => 0,
        }
    }
    fn related_windows(&self, _: Wid) -> Vec<Wid> {
        Vec::new()
    }
    fn is_owned_by(&self, candidate: Wid, owner: Wid) -> bool {
        (candidate, owner) == (2, 1)
    }
    fn move_window(&self, _: Wid, _: i32, _: i32, _: i32, _: i32) -> Result<(), String> {
        Err("fake".into())
    }
    fn set_window_state(&self, _: Wid, _: platform::WinState) -> Result<(), String> {
        Err("fake".into())
    }
    fn close_window(&self, _: Wid) -> Result<bool, String> {
        Err("fake".into())
    }
    fn is_responding(&self, _: Wid) -> bool {
        true
    }
    fn cursor(&self) -> (i32, i32) {
        self.script.cursor.get()
    }
    fn move_pointer(&self, x: i32, y: i32) -> Result<(), String> {
        self.deliver("move")?;
        self.script.cursor.set((x, y));
        Ok(())
    }
    fn button(&self, button: Button, down: bool, _: i32, _: i32, _: u32) -> Result<(), String> {
        match (self.script.release_error.get(), self.script.press_error.get()) {
            (Some(error), _) if !down => Err(error.into()),
            (_, Some(error)) if down => Err(error.into()),
            _ => self.hold("mouse", format!("{button:?}"), down, if down { "down" } else { "up" }),
        }
    }
    fn drag_move(&self, x: i32, y: i32) -> Result<(), String> {
        self.deliver("drag")?;
        self.script.cursor.set((x, y));
        Ok(())
    }
    fn wheel(&self, _: i32, _: i32, _: i32, _: bool) -> Result<(), String> {
        self.deliver("wheel")
    }
    fn key(&self, key: crate::keys::Key, down: bool) -> Result<(), String> {
        self.hold("keyboard", format!("{key:?}"), down, "key")
    }
    fn text(&self, text: &str) -> Result<(), String> {
        self.deliver(&format!("text:{text}"))
    }
    fn input_held(&self) -> bool {
        false
    }
    fn background(&self) -> Option<&dyn platform::Background> {
        Some(&self.posts)
    }
    fn accessibility(&self) -> Option<&dyn crate::a11y::Accessibility> {
        Some(&self.menus)
    }
    fn clipboard_read(&self) -> Result<String, String> {
        Err("fake".into())
    }
    fn clipboard_write(&self, _: &str) -> Result<bool, String> {
        self.port.act("clipboard")?;
        Err("fake".into())
    }
    fn launch(&self, _: &str, _: Option<&platform::AppEntry>) -> Result<platform::Launched, String> {
        self.port.act("launch")?;
        Err("fake".into())
    }
    fn installed_apps(&self) -> Result<Vec<platform::AppEntry>, String> {
        Err("fake".into())
    }
    fn ocr(&self, _: &[u8], _: &str, _: usize) -> Result<Value, String> {
        Err("fake".into())
    }
    fn ocr_status(&self, _: &str) -> Value {
        Value::Null
    }
    fn cursor_theme_reserve(&self) -> Result<bool, String> {
        if !self.script.themes.get() {
            return Ok(false);
        }
        self.script.theme_log.borrow_mut().push("reserve".into());
        Ok(self.script.theme_held.get().is_some())
    }
    fn cursor_theme_begin(&self, decorate: bool) -> Result<bool, String> {
        if !self.script.themes.get() {
            return Ok(false);
        }
        self.script.theme_log.borrow_mut().push(format!("begin:{decorate}"));
        if let Some(touched) = self.script.theme_refused.get() {
            if touched {
                self.shared.record(false);
            }
            return Err("computer_cursor_unavailable: theme activation was not confirmed; no input sent".into());
        }
        let held = self.script.theme_held.get().unwrap_or(decorate);
        self.script.theme_held.set(Some(held));
        Ok(held)
    }
    fn cursor_theme_end(&self) -> Result<bool, String> {
        if !self.script.themes.get() {
            return Ok(false);
        }
        self.script.theme_log.borrow_mut().push("end".into());
        if let Some(error) = self.script.theme_end_error.get() {
            return Err(error.into());
        }
        Ok(self.script.theme_held.take().is_some())
    }
}

/// A host whose observer is ready and saw foreign input just now when
/// `user_active`, and cannot observe input at all otherwise.
fn setup(foreground: Wid, user_active: bool) -> (Host, Log) {
    build(foreground, user_active, Rc::new(Cell::new(false)))
}

fn build(foreground: Wid, user_active: bool, armed: Rc<Cell<bool>>) -> (Host, Log) {
    let (host, log, _) = scripted(foreground, armed);
    if user_active {
        host.observer.shared.set_ready(true);
        host.observer.shared.record(false);
    }
    (host, log)
}

/// A host on a desktop that activates windows and delivers input, with an
/// observer that is ready and has seen nobody.
fn live(foreground: Wid) -> (Host, Log, Rc<Script>) {
    let (host, log, script) = scripted(foreground, Rc::new(Cell::new(false)));
    script.live.set(true);
    script.activates.set(true);
    host.observer.shared.set_ready(true);
    (host, log, script)
}

fn scripted(foreground: Wid, armed: Rc<Cell<bool>>) -> (Host, Log, Rc<Script>) {
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let observer = Observer::new();
    let script = Rc::new(Script::default());
    script.foreground.set(foreground);
    let scope = crate::port::Scope::open(SCOPE_EPOCH);
    let desktop = Fake {
        script: script.clone(),
        posts: Posts(log.clone()),
        menus: Menus(log.clone()),
        armed,
        shared: observer.shared.clone(),
        port: crate::port::fake::FakePort::new(&scope),
    };
    let host = Host::new(
        Config { read_actions: Default::default(), retain_ref_actions: Default::default(), sequence_settle_ms: 0, max_foreground_text: 4000, input_marker: 0 },
        Box::new(desktop),
        observer,
        Box::new(crate::lease_api::NoLease),
        scope,
    );
    (host, log, script)
}

fn type_request(text: &str) -> Req {
    Req(json!({
        "action": "type", "delivery": "foreground", "window_id": "hwnd:0x3", "text": text,
    }))
}

fn add_ref(host: &Host, log: &Log, window: Wid) {
    add_element(host, log, window, true);
}

fn add_element(host: &Host, log: &Log, window: Wid, pressable: bool) {
    host.session(|session| {
        session.refs.insert(
            "r1".into(),
            crate::session::RefRecord {
                element: Rc::new(Button1 { window, log: log.clone(), pressable }),
                window_id: window_id(window),
                generation: session.generation,
                identity: "button".into(),
                role: "Button".into(),
                name: String::new(),
                automation_id: String::new(),
                bounds: Some((0.0, 0.0, 10.0, 10.0)),
                source: "",
            },
        );
    });
}

fn run(host: &Host, request: Value) -> Obj {
    host.handle(&Req(request)).expect("action result")
}

fn code(result: &Obj) -> Option<&str> {
    result.get("code").and_then(Value::as_str)
}

#[test]
fn stale_observation_refuses_foreground_input_without_waiting() {
    let (host, log) = setup(3, true);
    let observed = host.observer.read();
    // The user touches the keyboard after the capture.
    host.observer.shared.record(false);
    let request = Req(json!({
        "action": "click", "delivery": "foreground", "window_id": "hwnd:0x3",
        "x": 90, "y": 90,
        "observed_input_monitor_id": observed.generation,
        "observed_input_user_sequence": observed.sequence,
    }));
    let error = host.handle(&request).unwrap_err();
    assert_eq!(error, "user_input_active: observation was superseded by external input");
    assert!(log.borrow().is_empty());
}

fn focus_request(observed: Option<&crate::observer::Snapshot>) -> Req {
    let mut request = json!({ "action": "focus_window", "window_id": "hwnd:0x3" });
    if let Some(observed) = observed {
        request["observed_input_monitor_id"] = json!(observed.generation);
        request["observed_input_user_sequence"] = json!(observed.sequence);
    }
    Req(request)
}

#[test]
fn focus_with_a_stale_observation_activates_nothing() {
    let (host, log) = setup(1, true);
    let observed = host.observer.read();
    host.observer.shared.record(false);
    let error = host.handle(&focus_request(Some(&observed))).unwrap_err();
    assert!(error.starts_with("user_input_active"), "{error}");
    assert!(log.borrow().is_empty());
    // The delivery field does not exempt it.
    let mut request = focus_request(Some(&observed));
    request.0["delivery"] = json!("background");
    let error = host.handle(&request).unwrap_err();
    assert!(error.starts_with("user_input_active"), "{error}");
    assert!(log.borrow().is_empty());
}

#[test]
fn focus_interrupted_before_activation_activates_nothing() {
    let armed = Rc::new(Cell::new(false));
    let (host, log) = build(1, true, armed.clone());
    let observed = host.observer.read();
    // Admitted on a current token; input arrives while the window resolves.
    armed.set(true);
    let error = host.handle(&focus_request(Some(&observed))).unwrap_err();
    assert!(error.starts_with("user_input_active"), "{error}");
    assert!(log.borrow().is_empty());
    // Without input in between, the same request reaches the activation.
    armed.set(false);
    let observed = host.observer.read();
    host.handle(&focus_request(Some(&observed))).unwrap();
    assert_eq!(*log.borrow(), ["focus"]);
}

#[test]
fn typing_stops_at_the_next_glyph_once_the_person_touches_the_input() {
    let (host, log, script) = live(3);
    // The activation, then three glyphs: the person moves the mouse.
    script.trip.set(Some((4, Trip::UserInput)));
    let error = host.handle(&type_request("abcdef")).unwrap_err();
    assert!(error.starts_with("user_input_active"), "{error}");
    assert_eq!(*log.borrow(), ["focus", "text:a", "text:b", "text:c"]);
}

#[test]
fn typing_stops_at_the_next_glyph_once_the_target_loses_the_foreground() {
    let (host, log, script) = live(3);
    script.trip.set(Some((3, Trip::Foreground(2))));
    let error = host.handle(&type_request("abcdef")).unwrap_err();
    assert!(error.starts_with("foreground_changed"), "{error}");
    assert_eq!(*log.borrow(), ["focus", "text:a", "text:b"]);
    // A key stream's literal text is typed under the same guard.
    let (host, log, script) = live(3);
    script.trip.set(Some((2, Trip::Foreground(2))));
    let keys = Req(json!({
        "action": "key", "delivery": "foreground", "window_id": "hwnd:0x3", "keys": "abc",
    }));
    let error = host.handle(&keys).unwrap_err();
    assert!(error.starts_with("foreground_changed"), "{error}");
    assert_eq!(*log.borrow(), ["focus", "text:a"]);
}

/// A foreground click at (90, 90) in window 3, as the pointer actions run it.
fn click_window_3(host: &Host) -> Res<Obj> {
    let mut body = || {
        host.glide(3, 90, 90)?;
        host.fg_click(Button::Left, 90, 90, 1)
    };
    host.foreground_input(3, "click", true, &mut body)
}

/// A click in window 3 as the request `request` describes it, with the
/// overlay presenting the arrow when `overlay`.
fn themed_click(host: &Host, overlay: bool, request: Value) -> Res<Obj> {
    host.feedback.borrow_mut().enabled = overlay;
    *host.request.borrow_mut() = Req(request);
    click_window_3(host)
}

fn themed(foreground: Wid) -> (Host, Rc<Script>) {
    let (host, _, script) = live(foreground);
    script.themes.set(true);
    (host, script)
}

#[test]
fn no_theme_decorates_without_an_overlay_that_draws_the_arrow() {
    let (host, script) = themed(3);
    let clicked = themed_click(&host, false, json!({ "action": "click", "delivery": "foreground" })).unwrap();
    assert_eq!(*script.theme_log.borrow(), ["reserve", "begin:false", "end"]);
    let feedback = clicked.get("cursor_feedback").expect("the cursor feedback");
    assert_eq!(feedback.get("system_theme_applied"), Some(&json!(false)));
    assert_eq!(feedback.get("system_theme_restored"), Some(&json!(false)));
    assert_eq!(script.theme_held.get(), None);
}

#[test]
fn an_overlay_hides_the_cursor_for_a_pointer_action_and_hands_it_back() {
    let (host, script) = themed(3);
    let clicked = themed_click(&host, true, json!({ "action": "click", "delivery": "foreground" })).unwrap();
    assert_eq!(*script.theme_log.borrow(), ["reserve", "begin:true", "end"]);
    let feedback = clicked.get("cursor_feedback").expect("the cursor feedback");
    assert_eq!(feedback.get("system_theme_applied"), Some(&json!(true)));
    assert_eq!(feedback.get("system_theme_restored"), Some(&json!(true)));
    assert_eq!(script.theme_held.get(), None);
    assert!(clicked.contains_key("foreground_phase_ms"));
}

#[test]
fn a_key_action_takes_a_quiet_lease_unless_a_sequence_continues_into_pointer_input() {
    let (host, script) = themed(3);
    host.feedback.borrow_mut().enabled = true;
    *host.request.borrow_mut() = Req(json!({ "action": "key", "delivery": "foreground" }));
    let mut run = cursor::ThemeRun::default();
    host.theme_acquire(&mut run, "key").unwrap();
    assert_eq!(*script.theme_log.borrow(), ["begin:false"]);
    script.theme_held.set(None);
    script.theme_log.borrow_mut().clear();
    *host.request.borrow_mut() = Req(json!({ "action": "key", "delivery": "foreground", "input_continues": true }));
    host.theme_acquire(&mut run, "key").unwrap();
    assert_eq!(*script.theme_log.borrow(), ["begin:true"]);
}

#[test]
fn a_sequence_and_a_held_pointer_keep_the_theme_and_the_next_action_reuses_it() {
    let (host, script) = themed(3);
    let first = json!({ "action": "click", "delivery": "foreground", "input_continues": true });
    let clicked = themed_click(&host, true, first).unwrap();
    assert_eq!(script.theme_held.get(), Some(true), "kept for the next step");
    assert_eq!(clicked["cursor_feedback"]["system_theme_restored"], json!(false));
    // The next step finds the lease held, and ends it as the last step.
    let last = themed_click(&host, true, json!({ "action": "click", "delivery": "foreground" })).unwrap();
    assert_eq!(*script.theme_log.borrow(), ["reserve", "begin:true", "reserve", "begin:true", "end"]);
    assert_eq!(last["cursor_feedback"]["system_theme_restored"], json!(true));
    assert_eq!(script.theme_held.get(), None);
    // hold_pointer keeps a decorated lease the same way; release_cursor_theme ends it.
    let held = themed_click(&host, true, json!({ "action": "mouse_down", "delivery": "foreground", "hold_pointer": true })).unwrap();
    assert_eq!(held["cursor_feedback"]["system_theme_restored"], json!(false));
    assert_eq!(script.theme_held.get(), Some(true));
    let released = run(&host, json!({ "action": "release_cursor_theme" }));
    assert_eq!(released.get("system_theme_restored"), Some(&json!(true)));
    assert_eq!(script.theme_held.get(), None);
}

/// A `sequence_step` request carrying `step`, as the core sends it.
fn sequence_request(step: Value) -> Req {
    Req(json!({ "action": "sequence_step", "delivery": "background", "session_id": "s", "step": step }))
}

fn typing_step() -> Value {
    json!({ "action": "type", "delivery": "background", "session_id": "s", "window_id": "hwnd:0x3", "text": "x" })
}

fn with_field(mut value: Value, key: &str, field: Value) -> Value {
    value[key] = field;
    value
}

#[test]
fn a_sequence_step_is_admitted_only_as_one_exact_window_background_input_of_its_session() {
    let (host, log, _) = live(3);
    let mut no_window = typing_step();
    no_window.as_object_mut().unwrap().remove("window_id");
    let refused = [
        with_field(typing_step(), "action", json!("launch")),
        with_field(typing_step(), "action", json!("sequence_step")),
        with_field(typing_step(), "delivery", json!("foreground")),
        with_field(typing_step(), "session_id", json!("other")),
        with_field(typing_step(), "window", json!("Notepad")),
        with_field(typing_step(), "read_only", json!(true)),
        no_window,
    ];
    for step in refused {
        let error = host.handle(&sequence_request(step.clone())).unwrap_err();
        assert!(error.starts_with("sequence_step_invalid: expected one exact-window background input"), "{step}: {error}");
    }
    // A step that is no object at all, and a foreground envelope around a good step.
    assert!(host.handle(&sequence_request(json!("type"))).unwrap_err().starts_with("sequence_step_invalid"));
    let foreground = Req(json!({ "action": "sequence_step", "delivery": "foreground", "session_id": "s", "step": typing_step() }));
    assert!(host.handle(&foreground).unwrap_err().starts_with("sequence_step_invalid"));
    assert!(log.borrow().is_empty(), "nothing was sent for a refused step: {:?}", log.borrow());
}

#[test]
fn a_sequence_waits_between_zero_and_five_seconds() {
    let (host, log, _) = live(3);
    let wait = |duration: Value| {
        let mut step = json!({ "action": "wait", "delivery": "background", "session_id": "s", "window_id": "hwnd:0x3" });
        if !duration.is_null() {
            step["duration"] = duration;
        }
        host.handle(&sequence_request(step))
    };
    for refused in [json!(5.5), json!(6), json!(-1), json!("soon"), Value::Null] {
        let error = wait(refused.clone()).unwrap_err();
        assert_eq!(error, "sequence_step_invalid: wait requires 0..5 seconds", "{refused}");
    }
    for admitted in [json!(0), json!(5)] {
        let outcome = wait(admitted.clone());
        assert!(!matches!(&outcome, Err(error) if error.starts_with("sequence_step_invalid")), "{admitted} is within 0..5 seconds: {outcome:?}");
    }
    assert!(log.borrow().iter().all(|entry| entry != "text" && entry != "keys"));
}

#[test]
fn a_held_key_is_not_a_background_sequence_step() {
    let (host, log, _) = live(3);
    for action in ["key_down", "key_up"] {
        let step = with_field(with_field(typing_step(), "action", json!(action)), "key", json!("a"));
        let error = host.handle(&sequence_request(step)).unwrap_err();
        assert_eq!(error, "background_unsupported|a held key requires the real keyboard; use explicit foreground delivery", "{action}");
    }
    assert!(log.borrow().is_empty());
}

#[test]
fn a_read_only_run_refuses_a_sequence_step() {
    let (host, log, _) = live(3);
    let mut request = sequence_request(typing_step());
    request.0["read_only"] = json!(true);
    assert_eq!(host.handle(&request).unwrap_err(), "read_only run: 'sequence_step' is a mutation");
    assert!(log.borrow().is_empty());
}

#[test]
fn a_refusal_before_any_input_hands_the_theme_straight_back() {
    let (host, script) = themed(1);
    script.elevated.set(1);
    // The elevated holder refuses before the reservation is made.
    let refused = host.foreground_input(3, "click", false, &mut || Ok(())).unwrap();
    assert_eq!(code(&refused), Some("foreground_unavailable"));
    assert!(script.theme_log.borrow().is_empty());
    // A refused activation, after the reservation, drops it unused.
    script.elevated.set(0);
    script.activates.set(false);
    let refused = host.foreground_input(3, "click", false, &mut || Ok(())).unwrap();
    assert_eq!(code(&refused), Some("foreground_unavailable"));
    assert_eq!(*script.theme_log.borrow(), ["reserve", "end"]);
}

#[test]
fn a_lease_the_persons_input_stopped_names_that_input_and_not_the_theme() {
    let (host, script) = themed(3);
    let click = json!({ "action": "click", "delivery": "foreground" });
    script.theme_refused.set(Some(false));
    let refused = themed_click(&host, true, click.clone()).unwrap_err();
    assert!(refused.starts_with("computer_cursor_unavailable:"), "{refused}");
    script.theme_refused.set(Some(true));
    let refused = themed_click(&host, true, click).unwrap_err();
    assert!(refused.starts_with("user_input_active:"), "{refused}");
}

#[test]
fn a_restoration_the_watchdog_did_not_confirm_fails_the_action() {
    let (host, script) = themed(3);
    script.theme_end_error.set(Some("input_cleanup_unconfirmed: cursor watchdog did not confirm restoration"));
    let error = themed_click(&host, true, json!({ "action": "click", "delivery": "foreground" })).unwrap_err();
    assert_eq!(error, "input_cleanup_unconfirmed: cursor watchdog did not confirm restoration");
}

#[test]
fn releasing_a_session_lets_go_of_input_and_then_the_theme() {
    let (host, script) = themed(3);
    script.theme_held.set(Some(true));
    let released = run(&host, json!({ "action": "release_session" }));
    assert_eq!(released.get("text"), Some(&json!("computer session released")));
    assert_eq!(*script.theme_log.borrow(), ["end"]);
    assert_eq!(script.theme_held.get(), None);
    script.theme_held.set(Some(true));
    script.theme_end_error.set(Some("input_cleanup_unconfirmed: cursor watchdog did not confirm restoration"));
    let failed = host.handle(&Req(json!({ "action": "release_session" }))).unwrap_err();
    assert!(failed.starts_with("input_cleanup_unconfirmed"), "{failed}");
}

#[test]
fn a_pending_pointer_activation_holds_only_for_the_window_that_kept_the_foreground() {
    // Window 1 keeps the foreground: the click itself activates window 3.
    let (host, log, script) = live(1);
    script.activates.set(false);
    let clicked = click_window_3(&host).unwrap();
    assert_eq!(clicked.get("path"), Some(&json!("foreground_pointer_activation")));
    assert_eq!(log.borrow()[log.borrow().len() - 2..], ["down", "up"]);
    assert!(host.dispatch.get().is_none());
    // A third window comes forward between two glide steps.
    let (host, log, script) = live(1);
    script.activates.set(false);
    script.trip.set(Some((3, Trip::Foreground(2))));
    let error = click_window_3(&host).unwrap_err();
    assert!(error.starts_with("foreground_changed"), "{error}");
    assert_eq!(*log.borrow(), ["focus", "move", "move"]);
    // The drag check refuses it too, and accepts the holder and the target.
    let pending = |holder| {
        host.dispatch.set(Some(Dispatch { target: 3, ready: false, holder: Some(holder) }));
        host.assert_drag_target(3, 90, 90)
    };
    assert_eq!(pending(1).unwrap_err(), "target_mismatch|drag target changed; observe fresh state before retrying");
    assert_eq!(pending(2), Ok(()));
    script.foreground.set(3);
    assert_eq!(pending(1), Ok(()));
}

#[test]
fn an_elevated_foreground_window_refuses_before_anything_moves() {
    let (host, log, script) = live(1);
    script.elevated.set(1);
    let text = "the foreground belongs to 'window 1', which runs at High integrity above this host (Medium); Windows lets a lower process neither take the foreground from it nor type into it, so no input was sent. Ask the user to switch away from that window.";
    let typed = host.handle(&type_request("a")).unwrap();
    assert_eq!(code(&typed), Some("foreground_unavailable"));
    assert_eq!(typed.get("text"), Some(&json!(text)));
    assert_eq!(typed.get("window_id"), Some(&json!(window_id(3))));
    assert_eq!(typed.get("restore_point"), None);
    let clicked = click_window_3(&host).unwrap();
    assert_eq!(code(&clicked), Some("foreground_unavailable"));
    let focused = host.handle(&focus_request(None)).unwrap();
    assert_eq!(code(&focused), Some("foreground_unavailable"));
    assert_eq!(focused.get("action"), Some(&json!("focus_window")));
    assert_eq!(focused.get("text"), Some(&json!(text)));
    assert!(log.borrow().is_empty());
    // The elevated window as the target itself is not refused here.
    script.elevated.set(3);
    assert_eq!(code(&host.handle(&focus_request(None)).unwrap()), None);
}

#[test]
fn a_window_the_target_owns_holds_the_foreground_for_it_once_it_is_in_front() {
    let owned = |window: Wid| window == 9;
    let ready = Dispatch { target: 3, ready: true, holder: None };
    assert!(ready.holds(3, owned));
    assert!(ready.holds(9, owned), "a dialog the target owns");
    assert!(!ready.holds(2, owned), "any other window stops the input");
    let pending = Dispatch { target: 3, ready: false, holder: Some(1) };
    assert!(!pending.holds(9, owned), "the pending activation keeps its holder");
    // An owned window of another process (or of an unknown one) is not the target's.
    let (host, _, script) = live(1);
    assert!(!host.owned_by_target(2, 1), "no process known");
    script.pids.set(true);
    assert!(!host.owned_by_target(2, 1), "window 2 runs in another process than window 1");
}

#[test]
fn focus_is_confirmed_only_when_the_target_keeps_the_foreground() {
    let (host, log, script) = live(1);
    // Another window takes the foreground while the focus settles.
    script.trip.set(Some((1, Trip::Foreground(2))));
    let moved = host.handle(&focus_request(None)).unwrap();
    assert_eq!(code(&moved), Some("foreground_changed"));
    assert_eq!(moved.get("text"), Some(&json!("the foreground moved away from window 3 before focus settled")));
    assert_eq!(host.session(|session| session.last_focus), 0);
    // The person touches the input while it settles.
    script.trip.set(Some((2, Trip::UserInput)));
    let error = host.handle(&focus_request(None)).unwrap_err();
    assert!(error.starts_with("user_input_active"), "{error}");
    script.trip.set(None);
    let focused = host.handle(&focus_request(None)).unwrap();
    assert_eq!(focused.get("effect"), Some(&json!("confirmed")));
    assert_eq!(host.session(|session| session.last_focus), 3);
    assert_eq!(*log.borrow(), ["focus", "focus", "focus"]);
}

#[test]
fn a_refused_activation_names_the_foreground_lock_on_windows_only() {
    let (host, _, script) = live(1);
    script.activates.set(false);
    let refused = host.handle(&type_request("a")).unwrap();
    assert_eq!(code(&refused), Some("foreground_unavailable"));
    // The fake desktop is not Windows.
    assert_eq!(refused.get("text"), Some(&json!("the target window could not be activated; no input was sent")));
    script.name.set("windows");
    let refused = host.handle(&type_request("a")).unwrap();
    assert_eq!(code(&refused), Some("foreground_unavailable"));
    assert_eq!(refused.get("text"), Some(&json!("Windows foreground lock prevented target activation; no input was sent")));
}

#[test]
fn the_cursor_must_reach_the_point_within_the_desktops_tolerance() {
    let (host, _, script) = live(3);
    script.cursor.set((91, 90));
    assert_eq!(host.assert_cursor_at(90, 90), Ok(()));
    script.exact_cursor.set(true);
    assert_eq!(host.assert_cursor_at(90, 90).unwrap_err(), "target_mismatch|cursor did not reach the observed point; no positive pointer input sent");
    script.cursor.set((90, 90));
    assert_eq!(host.assert_cursor_at(90, 90), Ok(()));
}

#[test]
fn a_press_is_refused_after_input_from_the_person_without_feedback() {
    let (host, log, _) = live(3);
    // The person moves the mouse in the pause before a drag's press.
    let mut body = || {
        host.observer.shared.record(false);
        host.fg_button(Button::Left, true, 90, 90, 1)
    };
    let error = host.foreground_input(3, "drag", true, &mut body).unwrap_err();
    assert!(error.starts_with("user_input_active"), "{error}");
    assert_eq!(*log.borrow(), ["focus"]);
}

#[test]
fn input_from_the_person_before_a_drag_press_sends_no_press() {
    let (host, log, script) = live(3);
    // The glide from (0, 0) to (90, 90) is 15 moves after the focus; the
    // person moves the mouse right after the last, in the pause before
    // the press.
    script.trip.set(Some((16, Trip::UserInput)));
    let mut body = || host.fg_drag_path(3, &[(90, 90), (90, 90)], Button::Left);
    let error = host.foreground_input(3, "drag", true, &mut body).unwrap_err();
    assert!(error.starts_with("user_input_active"), "{error}");
    let log = log.borrow();
    assert_eq!(log.iter().filter(|what| *what == "move").count(), 15, "{log:?}");
    assert!(!log.iter().any(|what| what == "down"), "{log:?}");
}

#[test]
fn a_failed_release_reports_as_cleanup_and_a_failed_press_as_delivery() {
    let (host, _, script) = live(3);
    let release = || host.fg_button(Button::Left, false, 90, 90, 1).unwrap_err();
    script.release_error.set(Some("fake"));
    assert_eq!(release(), "input_cleanup_unconfirmed: pointer button release failed: fake");
    let unaccepted = "input_cleanup_unconfirmed: native input release was not accepted";
    script.release_error.set(Some(unaccepted));
    assert_eq!(release(), unaccepted);
    // The whole click fails with the release's code.
    let error = host.fg_click(Button::Left, 0, 0, 1).unwrap_err();
    assert_eq!(error, unaccepted);
    // A press the platform already coded keeps its code.
    script.release_error.set(None);
    let held = "input_cleanup_unconfirmed: native input was not fully delivered";
    script.press_error.set(Some(held));
    assert_eq!(host.fg_button(Button::Left, true, 90, 90, 1).unwrap_err(), held);
    let failed = "input_delivery_failed: native input was not delivered";
    script.press_error.set(Some(failed));
    assert_eq!(host.fg_button(Button::Left, true, 90, 90, 1).unwrap_err(), failed);
    // A release never passes as a retryable delivery failure.
    script.release_error.set(Some(failed));
    assert_eq!(release(), format!("input_cleanup_unconfirmed: pointer button release failed: {failed}"));
    script.release_error.set(None);
    script.press_error.set(None);
    script.live.set(false);
    assert_eq!(host.fg_button(Button::Left, true, 90, 90, 1).unwrap_err(), "input_delivery_failed: pointer button was rejected: fake");
}

#[test]
fn input_idle_state_counts_only_input_that_reached_the_target() {
    let (host, _, script) = live(1);
    script.pids.set(true);
    let idle = |target: Option<Wid>| {
        let request = match target {
            Some(target) => json!({ "input_target_window_id": window_id(target) }),
            None => json!({}),
        };
        host.input_idle_state(&Req(request))
    };
    let state = idle(Some(3));
    for key in ["ready", "observer_ready", "observer_reason", "desktop_ready", "monitor", "sequence", "target_sequence", "idleMs", "held"] {
        assert!(state.contains_key(key), "{key}");
    }
    assert_eq!(state["ready"], json!(true));
    // The person moves the mouse over another app: not input into the
    // target (ReadFor reads without the pointer scope).
    host.observer.shared.record_event(false, 0, true, &[999]);
    let state = idle(Some(3));
    assert_eq!(state["sequence"], json!(1));
    assert_eq!(state["target_sequence"], json!(0));
    // A key into the target's process is.
    host.observer.shared.record_event(false, 0, false, &[300]);
    let state = idle(Some(3));
    assert_eq!(state["target_sequence"], json!(2));
    // An unknown or absent target is reached by all input.
    host.observer.shared.record_event(false, 0, true, &[999]);
    assert_eq!(idle(None)["target_sequence"], json!(3));
    assert_eq!(idle(Some(77))["target_sequence"], json!(3));
}

#[test]
fn a_first_focus_window_reports_the_restore_point() {
    let (host, _, script) = live(1);
    script.cursor.set((4, 5));
    let focused = run(&host, json!({ "action": "focus_window", "window_id": "hwnd:0x3" }));
    assert_eq!(focused.get("verified"), Some(&json!(true)), "{focused:?}");
    assert_eq!(
        focused.get("restore_point"),
        Some(&json!({
            "target_window_id": window_id(3),
            "restore_window_id": window_id(1),
            "cursor_x": 4,
            "cursor_y": 5,
        }))
    );
    let typed = host.handle(&type_request("a")).unwrap();
    assert_eq!(typed.get("restore_point"), None);
}

#[test]
fn the_restore_point_is_reported_by_the_first_foreground_input_only() {
    let (host, _, script) = live(1);
    script.cursor.set((7, 9));
    let first = host.handle(&type_request("a")).unwrap();
    assert_eq!(
        first.get("restore_point"),
        Some(&json!({
            "target_window_id": window_id(3),
            "restore_window_id": window_id(1),
            "cursor_x": 7,
            "cursor_y": 9,
        }))
    );
    script.cursor.set((20, 20));
    let second = host.handle(&type_request("a")).unwrap();
    assert_eq!(second.get("restore_point"), None);
    // A released session starts over.
    run(&host, json!({ "action": "release_session" }));
    script.foreground.set(3);
    let again = host.handle(&type_request("a")).unwrap();
    assert_eq!(
        again.get("restore_point"),
        Some(&json!({
            "target_window_id": window_id(3),
            "restore_window_id": window_id(3),
            "cursor_x": 20,
            "cursor_y": 20,
        }))
    );
}

#[test]
fn a_failed_first_foreground_input_still_reports_its_restore_point() {
    let (host, _, script) = live(1);
    script.trip.set(Some((2, Trip::UserInput)));
    let request = r#"{"id":7,"action":"type","delivery":"foreground","window_id":"hwnd:0x3","text":"ab"}"#;
    let reply = host.reply(request);
    assert_eq!(reply["ok"], json!(false), "{reply}");
    assert_eq!(
        reply["result"]["restore_point"],
        json!({
            "target_window_id": window_id(3),
            "restore_window_id": window_id(1),
            "cursor_x": 0,
            "cursor_y": 0,
        })
    );
    script.trip.set(None);
    let reply = host.reply(request);
    assert_eq!(reply["ok"], json!(true), "{reply}");
    assert_eq!(reply["result"].get("restore_point"), None);
}

#[test]
fn background_input_proceeds_while_the_user_is_active() {
    let (host, log) = setup(3, true);
    // `setup(.., true)` recorded one foreign input event: the user is active.
    assert_eq!(host.observer.read().sequence, 1);
    let click = json!({
        "action": "click", "delivery": "background", "window_id": "hwnd:0x3",
        "x": 90, "y": 90,
    });
    assert_eq!(code(&run(&host, click)), None);
    let text = json!({
        "action": "type", "delivery": "background", "window_id": "hwnd:0x3", "text": "a",
    });
    assert_eq!(code(&run(&host, text)), None);
    add_ref(&host, &log, 3);
    let invoke = json!({ "action": "invoke", "delivery": "background", "ref": "r1" });
    assert_eq!(code(&run(&host, invoke)), None);
    assert_eq!(*log.borrow(), ["click", "text", "press"]);
}

#[test]
fn retain_refs_keeps_the_refs_for_a_later_step() {
    let (host, log) = setup(3, false);
    add_ref(&host, &log, 3);
    let kept = host.reply(r#"{"id":1,"action":"wait","duration":0,"retain_refs":true}"#);
    assert_eq!(kept["ok"], json!(true), "{kept}");
    assert!(host.ref_record("r1").is_ok());
    host.reply(r#"{"id":2,"action":"wait","duration":0}"#);
    let error = host.ref_record("r1").err().expect("the ref is retired");
    assert!(error.starts_with("ref r1 is stale"), "{error}");
    // Only an explicit true keeps them.
    add_ref(&host, &log, 3);
    host.reply(r#"{"id":3,"action":"wait","duration":0,"retain_refs":"false"}"#);
    assert!(host.ref_record("r1").is_err());
}

#[test]
fn an_error_result_is_reported_under_result_of_a_failed_reply() {
    let (host, _) = setup(3, false);
    let cleanup = obj! { "capture_cleanup" => json!({ "status": "unconfirmed" }) };
    host.error_result.replace(Some(cleanup.clone()));
    let reply = host.reply(r#"{"id":4,"action":"no_such_action"}"#);
    assert_eq!(
        reply,
        json!({
            "id": 4,
            "ok": false,
            "error": "unknown action: no_such_action",
            "result": { "capture_cleanup": { "status": "unconfirmed" } },
        })
    );
    assert!(host.error_result.borrow().is_none());
    // A successful reply keeps its own result and drops the value.
    host.error_result.replace(Some(cleanup));
    let reply = host.reply(r#"{"id":5,"action":"wait","duration":0}"#);
    assert_eq!(reply["result"], json!({ "text": "waited 0s" }));
    assert!(host.error_result.borrow().is_none());
}

#[test]
fn the_end_of_input_releases_the_theme_and_the_process_holds() {
    let (host, log, script) = scripted(3, Rc::new(Cell::new(false)));
    script.themes.set(true);
    script.live.set(true);
    host.desktop.key(crate::keys::Key::Char('a'), true).unwrap();
    log.borrow_mut().clear();
    host.sessions.borrow_mut().entry("other".into()).or_default().held_keys.push(("a".into(), Vec::new(), crate::keys::Key::Char('a')));
    host.serve_lines(stdin::Router::new(std::io::Cursor::new(""), host.authority.clone()));
    assert!(script.theme_log.borrow().iter().any(|entry| entry == "end"));
    // The key held in a session that was not current was let go.
    assert!(log.borrow().iter().any(|entry| entry == "key"));
    assert!(host.sessions.borrow()["other"].held_keys.is_empty());
    assert_eq!(*host.current.borrow(), "default");
}

#[test]
fn retire_after_reply_ends_the_request_loop_after_that_reply() {
    let input = concat!(
        "{\"id\":1,\"action\":\"wait\",\"duration\":0,\"session_id\":\"first\"}\n",
        "\n",
        "{\"id\":2,\"action\":\"wait\",\"duration\":0,\"session_id\":\"second\"}\n",
    );
    // The end of these inputs may be read before the loop runs: it revokes a scope of its own here, so the order of the
    // requests is what is tested.
    let (serving, _) = setup(3, false);
    serving.serve_lines(stdin::Router::new(std::io::Cursor::new(input), crate::port::Scope::open(SCOPE_EPOCH)));
    assert!(serving.sessions.borrow().contains_key("first"));
    assert!(serving.sessions.borrow().contains_key("second"));
    let (retiring, _) = setup(3, false);
    retiring.retire_after_reply.set(true);
    retiring.serve_lines(stdin::Router::new(std::io::Cursor::new(input), crate::port::Scope::open(SCOPE_EPOCH)));
    assert!(retiring.sessions.borrow().contains_key("first"));
    assert!(!retiring.sessions.borrow().contains_key("second"));
}

/// Once the scope is revoked every request is refused, a primitive inside one included, and the loop ends with the teardown:
/// the held key is let go, nothing else is done.
#[test]
fn a_revoked_scope_refuses_every_request_and_only_releases_on_the_way_out() {
    let (host, log, script) = scripted(3, Rc::new(Cell::new(false)));
    script.live.set(true);
    // The key is held through the port: its receipt is what lets its release out after Off.
    host.desktop.key(crate::keys::Key::Char('a'), true).unwrap();
    host.sessions.borrow_mut().entry("default".into()).or_default().held_keys.push(("a".into(), Vec::new(), crate::keys::Key::Char('a')));
    host.authority.revoke();
    let refused = host.reply("{\"id\":1,\"action\":\"clipboard_write\",\"text\":\"x\"}");
    assert_eq!(refused["ok"], json!(false));
    assert!(refused["error"].as_str().unwrap().starts_with("computer_scope_revoked:"), "{refused}");
    assert_eq!(host.desktop.move_pointer(1, 1), Err(crate::port::REVOKED.to_string()));
    assert!(!host.desktop.focus(1));
    // A release the port holds no receipt for is an ordinary submission, refused.
    assert_eq!(host.desktop.key(crate::keys::Key::Char('b'), false), Err(crate::port::REVOKED.to_string()));
    log.borrow_mut().clear();
    let input = "{\"id\":2,\"action\":\"launch\",\"target\":\"x\"}\n";
    assert!(host.serve_lines(stdin::Router::new(std::io::Cursor::new(input), host.authority.clone())));
    assert_eq!(*log.borrow(), ["key"], "only the held key was let go");
    assert!(host.sessions.borrow()["default"].held_keys.is_empty());
}

/// A request whose wait is held unresolved (its settle sleep) while Off is acknowledged cannot submit afterwards: the
/// acknowledgement does not wait for it, and its continuation is refused at the port.
#[test]
fn off_is_acknowledged_during_a_wait_and_the_continuation_cannot_submit() {
    let (host, log, script) = scripted(3, Rc::new(Cell::new(false)));
    script.live.set(true);
    let scope = host.authority.clone();
    let (waiting, revoked) = (std::sync::Arc::new(std::sync::Barrier::new(2)), std::sync::Arc::new(std::sync::Barrier::new(2)));
    let (at_wait, after) = (waiting.clone(), revoked.clone());
    let revoker = std::thread::spawn(move || {
        at_wait.wait();
        // Returns while the request is still inside its wait: nothing holds the scope across it.
        scope.revoke();
        after.wait();
    });
    host.desktop.move_pointer(1, 1).unwrap();
    waiting.wait();
    revoked.wait();
    assert_eq!(host.desktop.move_pointer(2, 2), Err(crate::port::REVOKED.to_string()));
    assert_eq!(host.desktop.text("x"), Err(crate::port::REVOKED.to_string()));
    revoker.join().unwrap();
    assert_eq!(*log.borrow(), ["move"]);
}

#[test]
fn the_new_platform_defaults_keep_todays_behaviour() {
    let (host, log) = setup(3, false);
    let desktop = &*host.desktop;
    assert_eq!(desktop.resolve_glyph('a'), None);
    assert_eq!(desktop.window_surface_backend(3, "print_window", 1500).err().map(|failure| failure.text), desktop.window_surface(3).err());
    assert_eq!(desktop.window_surface_backend(3, "wgc", 1500).err().map(|failure| failure.text).as_deref(), Some(platform::UNKNOWN_CAPTURE_BACKEND));
    let mut calls = 0;
    let (result, facts) = desktop.guard_semantic(3, 9, &crate::lease_api::NoLease, &mut || {
        calls += 1;
        Ok(obj! { "text" => "done" })
    });
    assert_eq!((calls, result, facts), (1, Ok(obj! { "text" => "done" }), None));
    assert_eq!(desktop.process_fate("42", ""), json!({ "state": "unknown", "created": "" }));
    assert!(desktop.saved_login().is_none());
    assert!(desktop.elevated_run(&Req(json!({}))).is_none());
    assert_eq!(desktop.cursor_theme_reserve(), Ok(false));
    assert_eq!(desktop.cursor_theme_begin(true), Ok(false));
    assert_eq!(desktop.cursor_theme_end(), Ok(false));

    let background = desktop.background().expect("the fake posts input");
    assert_eq!(background.keys_to(3, 7, "a"), Ok("fake".to_string()));
    assert_eq!(background.text_to(3, 7, "a"), Ok("fake".to_string()));
    assert_eq!(*log.borrow(), ["keys", "text"]);
    assert_eq!(background.validate_target(3, 7, "key", Some("{ENTER}")), Ok(()));
    assert_eq!(background.begin_scope(3), Ok(()));
    assert_eq!(background.end_scope(3), Ok(()));
    assert_eq!(background.hold(3), Ok(0));
    assert_eq!(background.release_hold(3), Ok(()));
    assert!(!background.is_web_content_host(3));
    let unsupported = Err(platform::NO_NATIVE_EDIT_SELECTION.to_string());
    assert_eq!(background.select_all(3, 7, true), unsupported);
    assert_eq!(background.text_end(3, 7), unsupported);
    assert_eq!(background.native_state(7, "type"), None);
    assert!(!background.take_activation_unprotected());
    assert_eq!(background.dialog_refusal(3, 0, "key", Some("{ENTER}")), None);
}

#[test]
fn a_guarded_ref_click_keeps_its_native_fallback() {
    // The person is in window 1; the ref's window 3 is behind it, so the
    // semantic call runs through the desktop's activation guard.
    let (host, log) = setup(1, false);
    add_element(&host, &log, 3, true);
    let click = json!({ "action": "click", "delivery": "background", "ref": "r1" });
    let pressed = run(&host, click.clone());
    assert_eq!(pressed.get("path"), Some(&json!("a11y_invoke")));
    assert_eq!(*log.borrow(), ["press"]);
    assert!(host.activation_facts.borrow().is_none());
    // An element with no semantic action leaves the click to the native route.
    log.borrow_mut().clear();
    add_element(&host, &log, 3, false);
    let clicked = run(&host, click);
    assert_eq!(clicked.get("path"), Some(&json!(input::NATIVE_MESSAGE)), "{clicked:?}");
    assert_eq!(*log.borrow(), ["click"]);
}

#[test]
fn dialog_refusals_are_preflight_refusals() {
    let (host, _) = setup(3, false);
    for code in ["focus_required", "dialog_key_unsupported"] {
        let error = format!("{code}|the dialog would discard it; no input was sent");
        let result = host.background_failure("key", &error, None, false).unwrap();
        assert_eq!(result.get("code"), Some(&json!(code)));
        assert_eq!(result.get("text"), Some(&json!("the dialog would discard it; no input was sent")));
        assert_eq!(result.get("input_may_have_executed"), None);
        assert_eq!(result.get("delivery_accepted"), Some(&json!(false)));
    }
}

#[test]
fn the_new_actions_answer_as_before() {
    let (host, _) = setup(3, false);
    let held = run(&host, json!({ "action": "release_sequence_holds" }));
    assert_eq!(Value::Object(held), json!({ "text": "sequence holds released", "released": 0 }));
    let theme = run(&host, json!({ "action": "release_cursor_theme" }));
    assert_eq!(Value::Object(theme), json!({ "text": "cursor theme released", "system_theme_restored": false }));
    let fate = run(&host, json!({ "action": "process_fate", "pid": "42", "created": "" }));
    assert_eq!(Value::Object(fate), json!({ "state": "unknown", "created": "" }));
    let refused = host.handle(&Req(json!({ "action": "saved_login_type", "field": "password" }))).unwrap_err();
    assert_eq!(refused, platform::SAVED_LOGIN_UNSUPPORTED);
    // The fake has no catalogue: list_apps answers its running windows,
    // one unnamed app, and an empty catalogue's total.
    let apps = run(&host, json!({ "action": "list_apps" }));
    let listed: Value = serde_json::from_str(apps["text"].as_str().unwrap_or_default()).expect("list_apps answers JSON text");
    assert_eq!(listed["apps"][0]["window_count"], json!(3));
    assert_eq!(listed["installed_total"], json!(0));
    assert_eq!(listed.get("installed"), None);
}

#[test]
fn a_named_app_never_resolves_to_the_foreground_window() {
    // Window 3 is in front; the fake's windows carry only titles.
    let (host, log) = setup(3, false);
    let act = |request: Value| host.handle(&Req(request));
    // The fake's windows have no bounds, so the refusal names the target.
    assert_eq!(act(json!({ "action": "window_bounds", "app": "window 1" })), Err("window has no capturable bounds: hwnd:0x1".to_string()));
    let kill = act(json!({ "action": "terminate_process", "app": "window 1" })).expect("a confirmation request");
    assert_eq!(kill.get("window_id"), Some(&json!("hwnd:0x1")));
    for action in ["close_window", "terminate_process", "snapshot", "window_capture"] {
        assert_eq!(
            act(json!({ "action": action, "app": "Notepad", "confirm": "terminate", "text": "a" })),
            Err("window_target_not_found: no visible window matched app \"Notepad\"".to_string()),
            "{action}"
        );
        let ambiguous = act(json!({ "action": action, "app": "window", "text": "a" })).unwrap_err();
        assert!(ambiguous.starts_with("ambiguous_window_target: app \"window\" matched 3 windows (hwnd:0x1 "), "{ambiguous}");
    }
    assert!(log.borrow().is_empty());
    // An exact window still wins over the app's name.
    let exact = act(json!({ "action": "terminate_process", "app": "Notepad", "window_id": "hwnd:0x2" })).expect("a confirmation request");
    assert_eq!(exact.get("window_id"), Some(&json!("hwnd:0x2")));
}
