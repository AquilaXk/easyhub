//! Pointer feedback reporting, input observation, and guarded foreground dispatch.

use serde_json::{Value, json};

use super::cursor::ThemeRun;
use super::{ActionResult, Host, Res, sleep_ms};
use crate::keys::Mod;
use crate::obj;
use crate::observer::now_ms;
use crate::platform::{Button, Wid, window_id};
use crate::protocol::{Obj, POINTER_MARKER, write_line};
use crate::session::RestorePoint;

const GLIDE_WAIT_MS: u64 = 360;
const GLIDE_MIN_WAIT_MS: u64 = 140;
const GLIDE_SPEED_PX_PER_MS: f64 = 1.4;
const GLIDE_SEED_OFFSET: f64 = 140.0;

pub(super) fn coded_or(error: String, context: &str) -> String {
    let cleanup = error.starts_with("input_cleanup_unconfirmed:");
    let delivery = error.starts_with("input_delivery_failed:");
    if cleanup || (delivery && !context.starts_with("input_cleanup_unconfirmed:")) { error } else { format!("{context}: {error}") }
}

#[derive(Default)]
pub(super) struct Feedback {
    pub(super) id: i64,
    pub(super) enabled: bool,
    pub(super) generated: i64,
    pub(super) failed: i64,
    pub(super) last: Option<(i32, i32)>,
    pub(super) last_wait_ms: u64,
}

/// The target a foreground action dispatches to: every input it sends is
/// re-authorized, and once dispatch starts the target must keep the foreground.
#[derive(Clone, Copy)]
pub(super) struct Dispatch {
    pub(super) target: Wid,
    pub(super) ready: bool,
    /// The window that kept the foreground when the target refused activation
    /// and the pointer gesture itself is to activate it
    /// (MixWin32.BeginPointerActivation).
    pub(super) holder: Option<Wid>,
}

impl Dispatch {
    pub(super) fn holds(&self, foreground: Wid, owned: impl Fn(Wid) -> bool) -> bool {
        if foreground == self.target || (self.ready && owned(foreground)) {
            return true;
        }
        match self.holder {
            Some(holder) => foreground == holder,
            None => !self.ready,
        }
    }
}

impl Host {
    // --- pointer feedback ----------------------------------------------------

    pub(super) fn report_pointer(&self, x: i32, y: i32, held: bool, phase: &str) {
        let mut feedback = self.feedback.borrow_mut();
        if !feedback.enabled {
            return;
        }
        feedback.generated += 1;
        let (dx, dy) = match feedback.last {
            Some((px, py)) => ((x - px) as f64, (y - py) as f64),
            None => (GLIDE_SEED_OFFSET, GLIDE_SEED_OFFSET),
        };
        let travel = (dx * dx + dy * dy).sqrt() / GLIDE_SPEED_PX_PER_MS;
        feedback.last_wait_ms = (travel.round() as u64).clamp(GLIDE_MIN_WAIT_MS, GLIDE_WAIT_MS);
        feedback.last = Some((x, y));
        let id = feedback.id;
        drop(feedback);
        // What the desktop's overlay needs of the request besides the point
        // (classifyWorkerRequest: the delivery and the target window).
        let request = self.request.borrow();
        let mode = if request.delivery_foreground() { "foreground" } else { "background" };
        let event = json!({
            "id": id, "x": x, "y": y, "held": held, "phase": phase,
            "mode": mode, "window_id": request.str("window_id"),
        });
        drop(request);
        write_line(POINTER_MARKER, &event);
    }

    pub(super) fn report_current_pointer(&self, phase: &str) {
        let (x, y) = self.desktop.cursor();
        self.report_pointer(x, y, false, phase);
    }

    pub(super) fn pointer_failed(&self) {
        self.feedback.borrow_mut().failed += 1;
    }

    pub(super) fn feedback_enabled(&self) -> bool {
        self.feedback.borrow().enabled
    }

    pub(super) fn last_glide_wait_ms(&self) -> u64 {
        self.feedback.borrow().last_wait_ms
    }

    // --- input observation and guarded dispatch ------------------------------

    /// Every input a foreground action sends passes here first: the grant still
    /// holds, the target still has the foreground, and nobody else has touched
    /// the mouse or keyboard since the action began.
    pub(super) fn assert_continue(&self) -> Res<()> {
        // Each next input of a compound action stops at a revoked scope here,
        // before its other checks; the primitive itself commits under the
        // scope again (`guarded`).
        self.authority.check()?;
        if let Some(dispatch) = self.dispatch.get() {
            self.authorize_current(dispatch.target)?;
            let foreground = self.desktop.foreground();
            if !dispatch.holds(foreground, |window| self.owned_by_target(window, dispatch.target)) {
                return Err("foreground_changed: target lost foreground before input dispatch".into());
            }
        }
        self.scope.borrow().assert_continue(&self.observer)
    }

    /// A dialog or popup of the target's own process whose owner chain reaches
    /// the target; a window of another process is never the target's.
    pub(super) fn owned_by_target(&self, window: Wid, target: Wid) -> bool {
        let process = self.desktop.pid_of(target);
        process != 0 && self.desktop.pid_of(window) == process && self.desktop.is_owned_by(window, target)
    }

    /// The target, or a window it owns, has the foreground.
    fn target_or_owned_in_front(&self, target: Wid) -> bool {
        let foreground = self.desktop.foreground();
        foreground == target || self.owned_by_target(foreground, target)
    }

    pub(super) fn mark_own(&self) {
        self.observer.shared.mark_own_input(250);
    }

    pub(super) fn physical_idle_ms(&self) -> u64 {
        if !self.observer.read().ready {
            return i32::MAX as u64;
        }
        self.observer.foreign_idle_ms().min(i32::MAX as u64)
    }

    pub(super) fn fg_move(&self, x: i32, y: i32) -> Res<()> {
        self.assert_continue()?;
        self.mark_own();
        self.desktop.move_pointer(x, y).map_err(|error| coded_or(error, "input_delivery_failed: pointer movement was rejected"))
    }

    /// AssertCursorPosition (MixWin32Foreground.cs:160-168), within the miss
    /// this desktop's pointer placement is allowed: none on Windows.
    pub(super) fn assert_cursor_at(&self, x: i32, y: i32) -> Res<()> {
        self.assert_continue()?;
        let (cx, cy) = self.desktop.cursor();
        let tolerance = self.desktop.cursor_tolerance();
        if (cx - x).abs() > tolerance || (cy - y).abs() > tolerance {
            return Err("target_mismatch|cursor did not reach the observed point; no positive pointer input sent".into());
        }
        Ok(())
    }

    pub(super) fn assert_drag_target(&self, target: Wid, x: i32, y: i32) -> Res<()> {
        let hit = self.desktop.window_at_point(x, y);
        let foreground = self.desktop.foreground();
        let held = match self.dispatch.get() {
            Some(dispatch) => dispatch.holds(foreground, |window| self.owned_by_target(window, dispatch.target)),
            None => foreground == target,
        };
        if !self.is_window(target) || !held || (hit != target && !self.is_contained(hit, target)) {
            return Err("target_mismatch|drag target changed; observe fresh state before retrying".into());
        }
        Ok(())
    }

    /// Moves the real pointer to the point in visible steps, checking the
    /// target and the user at every step.
    pub(super) fn glide(&self, target: Wid, x: i32, y: i32) -> Res<()> {
        self.assert_continue()?;
        let (sx, sy) = self.desktop.cursor();
        let distance = (((x - sx) as f64).powi(2) + ((y - sy) as f64).powi(2)).sqrt();
        let steps = ((distance * 0.25).clamp(240.0, 650.0) / 16.0).ceil().max(1.0) as i32;
        for step in 1..=steps {
            self.assert_continue()?;
            self.assert_drag_target(target, x, y)?;
            let t = (step as f64 / steps as f64).clamp(0.0, 1.0);
            let eased = t * t * (3.0 - 2.0 * t);
            let px = (sx as f64 + (x - sx) as f64 * eased).round() as i32;
            let py = (sy as f64 + (y - sy) as f64 * eased).round() as i32;
            self.fg_move(px, py)?;
            let (ax, ay) = self.desktop.cursor();
            self.report_pointer(ax, ay, false, "move");
            sleep_ms(16);
        }
        self.assert_continue()?;
        self.assert_drag_target(target, x, y)?;
        self.assert_cursor_at(x, y)
    }

    pub(super) fn fg_button(&self, button: Button, down: bool, x: i32, y: i32, clicks: u32) -> Res<()> {
        if down {
            self.assert_continue()?;
            if self.feedback_enabled() {
                self.report_pointer(x, y, false, "prepare");
                sleep_ms(120);
                self.assert_continue()?;
            }
        }
        self.mark_own();
        self.desktop.button(button, down, x, y, clicks).map_err(|error| {
            coded_or(
                error,
                if down { "input_delivery_failed: pointer button was rejected" } else { "input_cleanup_unconfirmed: pointer button release failed" },
            )
        })?;
        self.report_pointer(x, y, down, if down { "press" } else { "release" });
        Ok(())
    }

    /// Presses and releases `button` `count` times at the point.
    pub(super) fn fg_click(&self, button: Button, x: i32, y: i32, count: u32) -> Res<()> {
        self.fg_move(x, y)?;
        sleep_ms(40);
        for press in 1..=count {
            if press > 1 {
                sleep_ms(if count == 3 { 60 } else { 80 });
            }
            self.assert_cursor_at(x, y)?;
            self.fg_button(button, true, x, y, press)?;
            self.fg_button(button, false, x, y, press)?;
        }
        Ok(())
    }

    pub(super) fn fg_key(&self, key: crate::keys::Key, down: bool) -> Res<()> {
        self.assert_continue()?;
        self.mark_own();
        self.desktop.key(key, down)
    }

    pub(super) fn fg_text(&self, text: &str) -> Res<()> {
        let mut glyph = [0u8; 4];
        for character in text.chars() {
            self.assert_continue()?;
            self.mark_own();
            self.desktop.text(character.encode_utf8(&mut glyph))?;
        }
        Ok(())
    }

    pub(super) fn foreground_refusal(&self, action: &str, target: Wid) -> Option<Obj> {
        let holder = self.desktop.foreground();
        if holder == target || !self.is_window(holder) {
            return None;
        }
        let level = self.desktop.integrity(holder).filter(|level| level.known() && level.higher())?;
        let title = self.desktop.info(holder).map(|info| info.title).unwrap_or_default();
        let message = format!(
            "the foreground belongs to '{title}', which runs at {} integrity above this host ({}); Windows lets a lower process neither take the foreground from it nor type into it, so no input was sent. Ask the user to switch away from that window.",
            level.target_name, level.own_name
        );
        Some(self.action_result(ActionResult {
            action,
            path: "foreground",
            effect: "suspected_noop",
            verified: false,
            message: &message,
            code: Some("foreground_unavailable"),
            delivery: "foreground",
            window: Some(window_id(target)),
        }))
    }

    pub(super) fn record_restore_point(&self, target: Wid, previous: Wid) -> Option<Value> {
        let original = self.session(|session| session.restore_point.is_none().then_some(session.original_focus))?;
        let restore = if self.is_window(original) { original } else { previous };
        let (cursor_x, cursor_y) = self.desktop.cursor();
        let point = RestorePoint { target, restore: if self.is_window(restore) { restore } else { 0 }, cursor_x, cursor_y };
        self.session(|session| session.restore_point = Some(point));
        let restore_id = if point.restore != 0 { window_id(point.restore) } else { String::new() };
        Some(json!({
            "target_window_id": window_id(point.target),
            "restore_window_id": restore_id,
            "cursor_x": point.cursor_x,
            "cursor_y": point.cursor_y,
        }))
    }

    /// Runs `body` with the pointer modifiers held, releasing them however it ends.
    pub(super) fn with_modifiers(&self, modifiers: &[Mod], body: impl FnOnce() -> Res<()>) -> Res<()> {
        let mut pressed = Vec::new();
        let mut outcome = Ok(());
        for modifier in modifiers {
            match self.fg_key(crate::keys::Key::Mod(*modifier), true) {
                Ok(()) => pressed.push(*modifier),
                Err(error) => {
                    outcome = Err(error);
                    break;
                }
            }
        }
        if outcome.is_ok() {
            outcome = body();
        }
        let mut release_failed = false;
        for modifier in pressed.iter().rev() {
            self.mark_own();
            if self.desktop.key(crate::keys::Key::Mod(*modifier), false).is_err() {
                release_failed = true;
            }
        }
        if release_failed {
            return Err("input_cleanup_unconfirmed: pointer modifier release failed".into());
        }
        outcome
    }

    /// The whole foreground protocol around one input body: wait for the user
    /// to pause, bring the exact target forward, dispatch under observation,
    /// and report what can and cannot be known about the result.
    pub(super) fn foreground_input(&self, target: Wid, action: &str, pointer_may_activate: bool, body: &mut dyn FnMut() -> Res<()>) -> Res<Obj> {
        if !self.is_window(target) {
            let message = format!("{action} target window is invalid");
            return Ok(self.action_result(ActionResult {
                action,
                path: "foreground",
                effect: "suspected_noop",
                verified: false,
                message: &message,
                code: Some("target_required"),
                delivery: "foreground",
                window: None,
            }));
        }
        if let Some(refusal) = self.foreground_refusal(action, target) {
            return Ok(refusal);
        }
        self.authorize_current(target)?;
        let previous = self.desktop.foreground();
        self.remember_focus_origin(previous, target);
        self.scope.borrow_mut().begin(&self.observer)?;
        let restore_point = self.record_restore_point(target, previous);
        let prior_dispatch = self.dispatch.replace(Some(Dispatch { target, ready: false, holder: None }));
        let mut theme = ThemeRun::default();
        let mut outcome = self.foreground_body(target, action, pointer_may_activate, previous, &mut theme, body);
        self.theme_finish(&theme, &mut outcome);
        // Ends the pointer activation with the action that began it
        // (EndPointerActivation).
        self.dispatch.set(prior_dispatch);
        self.scope.borrow_mut().end();
        self.report_restore_point(restore_point, &mut outcome);
        outcome
    }

    /// Puts a restore point this action recorded on its reply. A failed first
    /// input moved the desktop too: its reply carries the point under
    /// `result` like any other.
    pub(super) fn report_restore_point(&self, point: Option<Value>, outcome: &mut Res<Obj>) {
        let Some(point) = point else { return };
        match outcome {
            Ok(result) => {
                result.insert("restore_point".into(), point);
            }
            Err(_) => {
                self.error_result.borrow_mut().get_or_insert_with(Obj::new).insert("restore_point".into(), point);
            }
        }
    }

    fn foreground_body(
        &self,
        target: Wid,
        action: &str,
        pointer_may_activate: bool,
        previous: Wid,
        theme: &mut ThemeRun,
        body: &mut dyn FnMut() -> Res<()>,
    ) -> Res<Obj> {
        let id = Some(window_id(target));
        let input_continues = self.current_request().bool_true("input_continues");
        let mut phase_clock = now_ms();
        let mut phases = obj! {};
        let mut mark = |name: &str, phases: &mut Obj| {
            let now = now_ms();
            phases.insert(name.into(), json!(now - phase_clock));
            phase_clock = now;
        };
        self.assert_continue()?;
        // The watchdog takes a moment to start; it runs alongside activation
        // and the focus settle instead of after them, and a refused action
        // drops it unused (input-guard.ps1:114-118).
        theme.held_before = self.desktop.cursor_theme_reserve()?;
        let focused = self.desktop.focus(target);
        if !focused && !pointer_may_activate {
            // The refusal names the Windows cause there (input-guard.ps1:137).
            let refused = if self.desktop.name() == "windows" {
                "Windows foreground lock prevented target activation; no input was sent"
            } else {
                "the target window could not be activated; no input was sent"
            };
            return Ok(self.action_result(ActionResult {
                action,
                path: "foreground",
                effect: "suspected_noop",
                verified: false,
                message: refused,
                code: Some("foreground_unavailable"),
                delivery: "foreground",
                window: id,
            }));
        }
        if focused && previous != target {
            sleep_ms(120);
        }
        if focused && !self.target_or_owned_in_front(target) {
            return Ok(self.action_result(ActionResult {
                action,
                path: "foreground",
                effect: "suspected_noop",
                verified: false,
                message: "foreground changed before input dispatch; no input was sent",
                code: Some("foreground_changed"),
                delivery: "foreground",
                window: id,
            }));
        }
        self.dispatch.set(Some(Dispatch { target, ready: focused, holder: (!focused).then(|| self.desktop.foreground()) }));
        mark("activation_ms", &mut phases);
        self.assert_continue()?;
        self.authorize_current(target)?;
        self.theme_acquire(theme, action)?;
        self.assert_continue()?;
        mark("cursor_theme_ms", &mut phases);
        let mut cursor_feedback = obj! { "system_theme_applied" => theme.applied, "system_theme_restored" => false, "pointer_moved" => false };
        if matches!(action, "key" | "type" | "key_down" | "key_up") {
            let masked = self.desktop.accessibility().is_none_or(|a11y| a11y.focused_masked());
            cursor_feedback.insert("focus_masked".into(), json!(masked));
        }
        let before = self.desktop.cursor();
        self.assert_continue()?;
        body()?;
        theme.body_completed = true;
        mark("dispatch_ms", &mut phases);
        let after = self.desktop.cursor();
        cursor_feedback.insert("pointer_moved".into(), json!(before != after));
        self.mark_own();
        if !input_continues {
            sleep_ms(240);
        }
        mark("settle_ms", &mut phases);
        let current = self.desktop.foreground();
        self.session(|session| {
            if current != previous && current != 0 {
                session.last_focus = current;
            } else if current == target {
                session.last_focus = target;
            }
        });
        let path = if focused { "foreground_sendinput" } else { "foreground_pointer_activation" };
        let message = format!("{action} input dispatched; inspect the fresh capture before treating it as complete");
        let mut result = self.action_result(ActionResult {
            action,
            path,
            effect: "unverifiable",
            verified: false,
            message: &message,
            code: None,
            delivery: "foreground",
            window: id,
        });
        result.insert("injection_tick".into(), json!(self.observer.read().own_tick));
        result.insert("cursor_feedback".into(), Value::Object(cursor_feedback));
        result.insert("foreground_phase_ms".into(), Value::Object(phases));
        Ok(result)
    }
}
