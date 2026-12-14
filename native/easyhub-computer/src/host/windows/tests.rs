use std::cell::RefCell;

use serde_json::{Value, json};

use super::capture::{CAPTURE_PLAN, Capture, Delivery, Output, REMEMBERED_PLAN, capture_reply, captured_by, code_of, fit, run_plan, worse};
use crate::host::frame::Pixels;
use crate::host::frame_quality::{Issue, Region};
use crate::obj;
use crate::platform::{CaptureFailure, Cleanup, Surface, UNKNOWN_CAPTURE_BACKEND, WindowInfo};
use crate::protocol::Req;

fn request(value: Value) -> Req {
    Req(value)
}

#[test]
fn the_image_request_has_the_screenshot_defaults() {
    assert_eq!(Output::of(&request(json!({}))), Ok(Output { max_width: 1280, quality: 55, region: None, preserve_resolution: false, ocr: None }));
}

#[test]
fn the_image_request_is_read_and_bounded() {
    let output = Output::of(&request(json!({
        "max_width": 800, "quality": 0, "include_ocr": true, "max_ocr_words": 20, "ocr_language": " ko ",
        "preserve_resolution": true, "region": { "x": -5, "y": 6, "width": 70, "height": 80 },
    })))
    .expect("read");
    assert_eq!(output.max_width, 800);
    assert_eq!(output.quality, 0);
    assert_eq!(output.ocr, Some(("ko".to_string(), 20)));
    assert_eq!(output.region, Some(Region { x: -5, y: 6, width: 70, height: 80 }));
    assert!(output.preserve_resolution);
    for (field, value, message) in [
        ("max_width", json!(255), "max_width must be an integer from 256 to 3840"),
        ("max_width", json!(1280.5), "max_width must be an integer from 256 to 3840"),
        ("quality", json!(101), "quality must be an integer from 0 to 100"),
        ("max_ocr_words", json!(0), "max_ocr_words must be an integer from 1 to 1000"),
    ] {
        let mut body = json!({ "include_ocr": true });
        body[field] = value;
        assert_eq!(Output::of(&request(body)), Err(message.to_string()));
    }
    assert!(Output::of(&request(json!({ "region": { "x": 1 } }))).is_err());
}

fn flat(width: usize, height: usize) -> Pixels {
    Pixels { width, height, data: [9, 8, 7, 255].repeat(width * height) }
}

fn output(region: Option<Region>, preserve: bool) -> Output {
    Output { max_width: 256, quality: 55, region, preserve_resolution: preserve, ocr: None }
}

#[test]
fn a_wide_frame_is_fitted_and_keeps_its_screen_position() {
    let frame = fit(flat(1024, 512), (30, 40), &output(None, false)).expect("fit");
    assert_eq!((frame.fitted.width, frame.fitted.height), (256, 128));
    assert_eq!((frame.unfitted.width, frame.origin), (1024, (30, 40)));
}

#[test]
fn a_region_is_cut_in_physical_pixels_and_kept_sharp_on_request() {
    let wanted = Region { x: 130, y: 90, width: 600, height: 300 };
    let sharp = fit(flat(1024, 512), (30, 40), &output(Some(wanted), true)).expect("fit");
    assert_eq!(sharp.origin, (130, 90));
    assert_eq!((sharp.fitted.width, sharp.fitted.height), (600, 300));
    let fitted = fit(flat(1024, 512), (30, 40), &output(Some(wanted), false)).expect("fit");
    assert_eq!((fitted.unfitted.width, fitted.fitted.width), (600, 256));
}

#[test]
fn a_region_off_the_surface_is_a_capture_refusal() {
    let away = Region { x: 5000, y: 0, width: 10, height: 10 };
    let error = fit(flat(100, 100), (0, 0), &output(Some(away), false)).err().expect("refused");
    assert!(error.starts_with("capture_region_invalid"), "{error}");
}

#[test]
fn the_delivery_replaces_the_png_with_the_fitted_image() {
    let frame = fit(flat(1024, 512), (30, 40), &output(None, false)).expect("fit");
    let ocr = json!({ "words": [], "image_width": 256, "image_height": 128 });
    let mut result = obj! { "image_base64" => "AAAA", "width" => 1024 };
    Delivery { mime: "image/jpeg", bytes: vec![0xff, 0xd8], frame, ocr: Some(ocr) }.apply(&mut result);
    assert!(!result.contains_key("image_base64"));
    assert_eq!(result["image"], json!({ "mimeType": "image/jpeg", "data": "/9g=" }));
    assert_eq!((result["image_width"].clone(), result["image_height"].clone()), (json!(256), json!(128)));
    assert_eq!(result["scale"], json!(0.25));
    assert_eq!((result["x"].clone(), result["y"].clone()), (json!(30), json!(40)));
    assert_eq!((result["width"].clone(), result["height"].clone()), (json!(1024), json!(512)));
    assert_eq!(result["ocr"]["image_width"], 256);
}

#[test]
fn a_cropped_delivery_keeps_the_whole_surface_beside_the_region() {
    let wanted = Region { x: 130, y: 90, width: 600, height: 300 };
    let frame = fit(flat(1024, 512), (30, 40), &output(Some(wanted), true)).expect("fit");
    let mut result = obj! { "x" => 30, "y" => 40, "width" => 1024, "height" => 512 };
    Delivery { mime: "image/jpeg", bytes: vec![0xff, 0xd8], frame, ocr: None }.apply(&mut result);
    assert_eq!(result["surface"], json!({ "x": 30, "y": 40, "width": 1024, "height": 512 }));
    assert_eq!((result["x"].clone(), result["y"].clone()), (json!(130), json!(90)));
    assert_eq!((result["width"].clone(), result["height"].clone()), (json!(600), json!(300)));
}

fn surface(flags: Option<&'static str>) -> Surface {
    Surface { png: vec![1, 2, 3], rgba: None, x: 10, y: 20, width: 300, height: 200, print_window_flags: flags }
}

fn refusal(text: &str) -> CaptureFailure {
    CaptureFailure::from(text.to_string())
}

fn info() -> WindowInfo {
    WindowInfo {
        handle: 0x2a,
        title: "Fixture".into(),
        class_name: String::new(),
        app: String::new(),
        pid: 1,
        parent_pid: 0,
        owner: 0,
        focused: false,
        minimized: false,
        maximized: false,
        x: 10,
        y: 20,
        width: 300,
        height: 200,
        client: (10, 20, 300, 200),
        content_pid: 0,
    }
}

/// Runs the plan with scripted answers per backend; returns what it asked.
fn run(backends: &[&str], mut answers: Vec<Result<Surface, CaptureFailure>>, issue: impl Fn(&Surface) -> Option<Issue>) -> (Capture, Vec<String>) {
    answers.reverse();
    let asked = RefCell::new(Vec::new());
    let capture = run_plan(
        backends,
        |backend| {
            asked.borrow_mut().push(backend.to_string());
            answers.pop().expect("an answer per attempt")
        },
        issue,
    );
    (capture, asked.into_inner())
}

fn black(_: &Surface) -> Option<Issue> {
    Some(Issue { reason: "blank_black_frame", message: "capture is effectively all black; no coordinate frame was issued" })
}

fn usable(_: &Surface) -> Option<Issue> {
    None
}

fn rows(capture: &Capture) -> Vec<(String, String, Option<String>)> {
    capture
        .attempts
        .iter()
        .map(|row| {
            (
                row["backend"].as_str().unwrap_or_default().to_string(),
                row["status"].as_str().unwrap_or_default().to_string(),
                row["code"].as_str().map(str::to_string),
            )
        })
        .collect()
}

#[test]
fn the_backend_of_a_captured_frame_is_the_last_attempt() {
    let (fell, _) = run(&CAPTURE_PLAN, vec![Err(refusal("capture_timeout|window is not responding")), Ok(surface(None))], usable);
    assert_eq!(captured_by(&fell), Some("wgc"));
    let (direct, _) = run(&CAPTURE_PLAN, vec![Ok(surface(Some("2")))], usable);
    assert_eq!(captured_by(&direct), Some("print_window"));
    let (failed, _) = run(&CAPTURE_PLAN, vec![Err(refusal("capture_minimized|minimized"))], usable);
    assert_eq!(captured_by(&failed), None);
}

#[test]
fn a_remembered_window_asks_the_compositor_first() {
    let (capture, asked) = run(&REMEMBERED_PLAN, vec![Ok(surface(None))], usable);
    assert_eq!(asked, ["wgc"]);
    assert_eq!(captured_by(&capture), Some("wgc"));
}

#[test]
fn a_usable_print_window_frame_ends_the_plan() {
    let (capture, asked) = run(&CAPTURE_PLAN, vec![Ok(surface(Some("2")))], usable);
    assert_eq!(asked, ["print_window"]);
    assert_eq!(rows(&capture), [("print_window".into(), "captured".into(), None)]);
    assert_eq!(capture.surface.map(|s| s.print_window_flags), Ok(Some("2")));
    assert_eq!(capture.cleanup, Cleanup::CONFIRMED);
}

#[test]
fn a_black_print_window_frame_falls_to_wgc() {
    let (capture, asked) =
        run(
            &CAPTURE_PLAN,
            vec![Ok(surface(Some("2,0"))), Ok(surface(None))],
            |surface| if surface.print_window_flags.is_some() { black(surface) } else { None },
        );
    assert_eq!(asked, ["print_window", "wgc"]);
    assert_eq!(rows(&capture), [("print_window".into(), "unavailable".into(), Some("blank_black_frame".into())), ("wgc".into(), "captured".into(), None)]);
    // The flags of the PrintWindow attempt are kept on the wgc frame.
    assert_eq!(capture.surface.map(|s| s.print_window_flags), Ok(Some("2,0")));
}

#[test]
fn a_hung_window_and_a_failed_print_window_fall_to_wgc() {
    for text in [
        "capture_timeout|window is not responding",
        "capture_source_unavailable|window-owned rendering is unavailable",
        "capture_geometry_changed|native window changed during capture",
    ] {
        let (capture, asked) = run(&CAPTURE_PLAN, vec![Err(refusal(text)), Ok(surface(None))], usable);
        assert_eq!(asked, ["print_window", "wgc"], "{text}");
        assert!(capture.surface.is_ok(), "{text}");
    }
}

#[test]
fn a_minimized_or_cloaked_window_never_reaches_wgc() {
    for text in ["capture_minimized|minimized native window has no rendered surface", "capture_cloaked|native window is cloaked and has no available surface"] {
        let (capture, asked) = run(&CAPTURE_PLAN, vec![Err(refusal(text))], usable);
        assert_eq!(asked, ["print_window"], "{text}");
        assert_eq!(capture.attempts.len(), 1);
        assert_eq!(capture.surface.err().as_deref(), Some(text));
    }
}

#[test]
fn a_failure_with_unconfirmed_resources_ends_the_plan() {
    let unconfirmed = CaptureFailure {
        text: "capture_timeout|GPU copy exceeded the remaining capture budget".into(),
        cleanup: Cleanup { status: "unconfirmed", cancellation: Some("unconfirmed") },
    };
    let (capture, asked) = run(&CAPTURE_PLAN, vec![Err(unconfirmed)], usable);
    assert_eq!(asked, ["print_window"]);
    assert_eq!(capture.cleanup.status, "unconfirmed");
}

#[test]
fn both_backends_failing_reports_the_last_refusal_and_each_attempt() {
    let (capture, _) = run(
        &CAPTURE_PLAN,
        vec![Err(refusal("capture_timeout|window is not responding")), Err(refusal("capture_denied|Windows denied capture of the selected window"))],
        usable,
    );
    assert_eq!(
        rows(&capture),
        [("print_window".into(), "failed".into(), Some("capture_timeout".into())), ("wgc".into(), "failed".into(), Some("capture_denied".into()))]
    );
    assert_eq!(capture.surface.err().as_deref(), Some("capture_denied|Windows denied capture of the selected window"));
}

#[test]
fn only_a_plan_that_ran_out_of_recoverable_sources_may_ask_the_owner() {
    let (exhausted, _) =
        run(&CAPTURE_PLAN, vec![Err(refusal("capture_timeout|window is not responding")), Err(refusal("capture_source_unavailable|no frame"))], usable);
    assert!(!exhausted.terminal);
    let (cloaked, _) = run(&CAPTURE_PLAN, vec![Err(refusal("capture_cloaked|cloaked"))], usable);
    assert!(cloaked.terminal);
    let (captured, _) = run(&CAPTURE_PLAN, vec![Ok(surface(None))], usable);
    assert!(!captured.terminal);
}

#[test]
fn a_backend_the_desktop_lacks_is_not_an_attempt() {
    let (capture, _) = run(
        &CAPTURE_PLAN,
        vec![Err(refusal("capture_source_unavailable: linux has no native window surface backend")), Err(refusal(UNKNOWN_CAPTURE_BACKEND))],
        usable,
    );
    assert_eq!(rows(&capture).len(), 1);
    assert!(capture.surface.err().is_some_and(|text| text.starts_with("capture_source_unavailable: linux")));
}

#[test]
fn the_worst_cleanup_wins_in_order() {
    let confirmed = Cleanup::CONFIRMED;
    let unconfirmed = Cleanup { status: "unconfirmed", cancellation: Some("unconfirmed") };
    let failed = Cleanup { status: "failed", cancellation: None };
    assert_eq!(worse(confirmed, unconfirmed), unconfirmed);
    assert_eq!(worse(unconfirmed, failed), failed);
    assert_eq!(worse(failed, unconfirmed), failed);
    assert_eq!(worse(unconfirmed, confirmed), unconfirmed);
    assert_eq!(worse(confirmed, confirmed), confirmed);
}

#[test]
fn a_captured_window_replies_with_its_attempts_and_flags() {
    let (capture, _) = run(&CAPTURE_PLAN, vec![Ok(surface(Some("2")))], usable);
    let reply = capture_reply(&info(), capture);
    assert!(!reply.retire);
    assert!(reply.error_result.is_none());
    let result = reply.result.expect("captured");
    assert_eq!(result["capture_source"], "window_surface");
    assert_eq!(result["window_id"], "hwnd:0x2A");
    assert_eq!(result["print_window_flags"], "2");
    assert_eq!(result["capture_cleanup"], json!({ "status": "confirmed" }));
    assert_eq!(result["capture_attempts"][0]["backend"], "print_window");
    assert_eq!(result["capture_attempts"][0]["scope"], "target");
    assert_eq!(result["image_base64"], "AQID");
}

#[test]
fn an_unconfirmed_release_reports_under_result_and_retires_the_host() {
    let unconfirmed = CaptureFailure {
        text: "capture_timeout|GPU copy exceeded the remaining capture budget".into(),
        cleanup: Cleanup { status: "unconfirmed", cancellation: Some("unconfirmed") },
    };
    let (capture, _) = run(&["wgc"], vec![Err(unconfirmed)], usable);
    let reply = capture_reply(&info(), capture);
    assert!(reply.retire);
    assert_eq!(reply.result.err().as_deref(), Some("capture_timeout|GPU copy exceeded the remaining capture budget"));
    let reported = reply.error_result.expect("the cleanup is reported");
    assert_eq!(reported["capture_cleanup"], json!({ "status": "unconfirmed", "cancellation": "unconfirmed" }));
    assert_eq!(reported["capture_attempts"][0]["cleanup"]["status"], "unconfirmed");
}

#[test]
fn a_confirmed_refusal_keeps_the_host() {
    let (capture, _) = run(&CAPTURE_PLAN[..1], vec![Err(refusal("capture_minimized|minimized native window has no rendered surface"))], usable);
    assert!(!capture_reply(&info(), capture).retire);
}

#[test]
fn the_code_is_what_precedes_the_first_separator() {
    assert_eq!(code_of("capture_timeout|window is not responding"), "capture_timeout");
    assert_eq!(code_of("blank_black_frame: capture is all black"), "blank_black_frame");
    assert_eq!(code_of("plain"), "capture_source_unavailable");
    assert_eq!(code_of("could not read: a detail"), "capture_source_unavailable");
}
