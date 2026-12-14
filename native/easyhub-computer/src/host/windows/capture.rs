//! Window surface capture planning, quality checks, region cropping, fitting, and OCR delivery.

use std::time::Instant;

use serde_json::{Value, json};

use crate::host::frame::{Pixels, capture_size, local_region, map_ocr};
use crate::host::frame_quality::{Issue, Region, decode_png, frame_quality_issue, png_quality_issue};
use crate::host::{Host, Res};
use crate::obj;
use crate::platform::{CaptureFailure, Cleanup, Surface, UNKNOWN_CAPTURE_BACKEND, WindowInfo};
use crate::protocol::{Obj, Req};

/// The work one capture attempt may spend: NATIVE_CAPTURE_TIMEOUT_MS less
/// 500 ms to cancel and release (shared/capture-attempts.ts:22-24).
const CAPTURE_WORK_MS: u32 = 1500;

/// The window-owned surfaces, in the order a request that names none tries them.
pub(super) const CAPTURE_PLAN: [&str; 2] = ["print_window", "wgc"];

/// A window that once needed the compositor capture asks it first, so the
/// PrintWindow attempts that failed before are not paid again.
pub(super) const REMEMBERED_PLAN: [&str; 2] = ["wgc", "print_window"];

/// Windows remembered at most; a closed window leaves its entry behind.
const REMEMBERED_WINDOWS: usize = 64;

impl Host {
    pub(in crate::host) fn window_capture(&self, req: &Req) -> Res<Obj> {
        let info = self.resolve_window(req)?;
        let output = Output::of(req)?;
        let (mut capture, mut delivery) = self.capture_surface(req, &info, &output)?;
        let mut served = info.clone();
        let mut through_owner = false;
        if let Some((owner, owner_delivery)) = self.capture_through_owner(req, &info, &output, &mut capture)? {
            through_owner = true;
            served = owner;
            delivery = owner_delivery;
        }
        if delivery.is_none() {
            if let Ok(surface) = capture.surface.as_mut() {
                if surface.png.is_empty() && surface.width > 0 && surface.height > 0 {
                    if let Some(rgba) = &surface.rgba {
                        if let (Ok(w), Ok(h)) = (u32::try_from(surface.width), u32::try_from(surface.height)) {
                            if let Some((_, bytes)) = self.desktop.encode_image(rgba, w, h, None) {
                                surface.png = bytes;
                            }
                        }
                    }
                }
            }
        }
        let mut reply = capture_reply(&served, capture);
        if let (Ok(result), Some(delivery)) = (reply.result.as_mut(), delivery) {
            delivery.apply(result);
        }
        if let (true, Ok(result)) = (through_owner, reply.result.as_mut()) {
            result.insert("requested_window_id".into(), json!(info.id()));
            let text = result.get("text").and_then(Value::as_str).unwrap_or_default().to_string();
            result.insert("text".into(), json!(format!("{text}; requested child window {} was captured through owner {}", info.id(), served.id())));
        }
        if let Some(result) = reply.error_result {
            self.error_result.borrow_mut().get_or_insert_with(Obj::new).extend(result);
        }
        if reply.retire {
            self.retire_after_reply.set(true);
        }
        reply.result
    }

    fn capture_through_owner(&self, req: &Req, info: &WindowInfo, output: &Output, capture: &mut Capture) -> Res<Option<(WindowInfo, Option<Delivery>)>> {
        if capture.surface.is_ok() || capture.terminal || info.owner == 0 || info.owner == info.handle {
            return Ok(None);
        }
        let owner = self.desktop.info(info.owner).filter(|owner| owner.handle != 0 && self.authorize(req, owner.handle).is_ok());
        let Some(owner) = owner else { return Ok(None) };
        let (owner_capture, owner_delivery) = self.capture_surface(req, &owner, output)?;
        let mut attempts = std::mem::take(&mut capture.attempts);
        attempts.extend(owner_capture.attempts.into_iter().map(|mut row| {
            if let Value::Object(fields) = &mut row {
                fields.insert("scope".into(), json!("owner"));
            }
            row
        }));
        let cleanup = worse(capture.cleanup, owner_capture.cleanup);
        if owner_capture.surface.is_ok() {
            *capture = Capture { surface: owner_capture.surface, attempts, cleanup, terminal: false };
            Ok(Some((owner, owner_delivery)))
        } else {
            capture.attempts = attempts;
            capture.cleanup = cleanup;
            Ok(None)
        }
    }

    /// One window's capture through the plan its request names, the frame
    /// cut and fitted for delivery.
    fn capture_surface(&self, req: &Req, info: &WindowInfo, output: &Output) -> Res<(Capture, Option<Delivery>)> {
        let remembered = self.wgc_windows.borrow().get(&info.handle) == Some(&info.pid);
        let (plan, judged): (&[&str], bool) = match req.str("capture_backend").as_deref() {
            None if remembered => (&REMEMBERED_PLAN, true),
            None => (&CAPTURE_PLAN, true),
            Some("print_window") => (&CAPTURE_PLAN[..1], false),
            Some("wgc") => (&CAPTURE_PLAN[1..], false),
            Some(_) => return Err(UNKNOWN_CAPTURE_BACKEND.into()),
        };
        let mut capture = run_plan(
            plan,
            |backend| self.desktop.window_surface_backend(info.handle, backend, CAPTURE_WORK_MS),
            |surface| {
                if !judged {
                    return None;
                }
                let (x, y, width, height) = info.client;
                let content = (width > 0 && height > 0).then_some(Region { x: x - surface.x, y: y - surface.y, width, height });
                if let Some(rgba) = &surface.rgba {
                    frame_quality_issue(rgba, (surface.width.max(0) as usize, surface.height.max(0) as usize), (surface.width, surface.height), content)
                } else {
                    png_quality_issue(&surface.png, (surface.width, surface.height), content)
                }
            },
        );
        if judged {
            self.remember_backend(info, &capture);
        }
        let mut delivery = None;
        let mut refused = None;
        if let Ok(surface) = &capture.surface {
            match self.deliver(output, surface) {
                Ok(None) if output.region.is_some() => {
                    // A crop that cannot be made is refused, never answered
                    // with the whole surface under the region's geometry.
                    refused = Some("capture_region_invalid: the frame could not be decoded or encoded for the region".into())
                }
                Ok(delivered) => delivery = delivered,
                Err(error) => refused = Some(error),
            }
        }
        if let Some(error) = refused {
            capture.surface = Err(error);
            capture.terminal = true;
        }
        Ok((capture, delivery))
    }

    /// Keeps the window as one that needs the compositor capture when that
    /// backend produced its frame, and forgets it when another one did or
    /// the capture failed.
    fn remember_backend(&self, info: &WindowInfo, capture: &Capture) {
        let mut windows = self.wgc_windows.borrow_mut();
        if captured_by(capture) == Some("wgc") {
            if windows.len() >= REMEMBERED_WINDOWS {
                windows.clear();
            }
            windows.insert(info.handle, info.pid);
        } else {
            windows.remove(&info.handle);
        }
    }

    /// The surface fitted, encoded and read as `output` asks. None where the
    /// frame cannot be decoded or encoded here: the PNG stays as captured.
    fn deliver(&self, output: &Output, surface: &Surface) -> Res<Option<Delivery>> {
        let Some((data, (width, height))) = surface
            .rgba
            .as_ref()
            .and_then(|rgba| {
                let (w, h) = (usize::try_from(surface.width).ok()?, usize::try_from(surface.height).ok()?);
                (w > 0 && h > 0 && rgba.len() == w.checked_mul(h)?.checked_mul(4)?).then(|| (rgba.clone(), (w, h)))
            })
            .or_else(|| decode_png(&surface.png))
        else {
            return Ok(None);
        };
        let frame = fit(Pixels { width, height, data }, (surface.x, surface.y), output)?;
        let (fitted, unfitted) = (&frame.fitted, &frame.unfitted);
        let Some((mime, bytes)) = self.desktop.encode_image(&fitted.data, fitted.width as u32, fitted.height as u32, Some(output.quality)) else {
            return Ok(None);
        };
        let ocr = output.ocr.as_ref().map(|(language, words)| {
            let png = match output.region {
                None if !surface.png.is_empty() => Some(surface.png.clone()),
                _ => self.desktop.encode_image(&unfitted.data, unfitted.width as u32, unfitted.height as u32, None).map(|(_, bytes)| bytes),
            };
            let read = png.ok_or_else(|| "ocr_failed: the frame could not be encoded".to_string()).and_then(|png| self.desktop.ocr(&png, language, *words));
            match read {
                Ok(mut ocr) => {
                    let from = |key: &str, fallback: usize| ocr.get(key).and_then(Value::as_f64).filter(|size| *size > 0.0).unwrap_or(fallback as f64);
                    let size = (from("image_width", unfitted.width), from("image_height", unfitted.height));
                    map_ocr(&mut ocr, size, (fitted.width, fitted.height));
                    ocr
                }
                // Unreadable text is a reason to keep the pixels, never to fail the capture.
                Err(error) => json!({ "available": false, "error": error }),
            }
        });
        Ok(Some(Delivery { mime, bytes, frame, ocr }))
    }
}

/// What the capture plan left: the surface or the last refusal, one row per
/// attempt, and the worst of what became of the resources.
pub(super) struct Capture {
    pub(super) surface: Result<Surface, String>,
    pub(super) attempts: Vec<Value>,
    pub(super) cleanup: Cleanup,
    /// The plan ended on a failure no other source recovers from (or on a
    /// platform without the backend): the owner is not asked.
    pub(super) terminal: bool,
}

pub(super) fn code_of(text: &str) -> &str {
    let text = text.trim();
    let end = text.find(['|', ':']).unwrap_or(0);
    let code = &text[..end];
    let coded = code.len() <= 80 && code.starts_with(|c: char| c.is_ascii_alphabetic()) && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if coded { code } else { "capture_source_unavailable" }
}

fn falls_through(failure: &CaptureFailure) -> bool {
    let code = code_of(&failure.text);
    let capture_code = code.starts_with("capture_") && !matches!(code, "capture_minimized" | "capture_cloaked");
    let frame_code = matches!(code, "empty_frame" | "blank_black_frame" | "blank_white_frame" | "coordinate_mismatch");
    failure.cleanup.status == "confirmed" && (capture_code || frame_code)
}

/// The more severe of two cleanups (`failed`, then `unconfirmed`); the first on a tie.
pub(super) fn worse(first: Cleanup, second: Cleanup) -> Cleanup {
    let rank = |cleanup: &Cleanup| match cleanup.status {
        "failed" => 2,
        "unconfirmed" => 1,
        _ => 0,
    };
    if rank(&second) > rank(&first) { second } else { first }
}

fn cleanup_json(cleanup: &Cleanup) -> Value {
    match cleanup.cancellation {
        Some(cancellation) => json!({ "status": cleanup.status, "cancellation": cancellation }),
        None => json!({ "status": cleanup.status }),
    }
}

/// Tries `backends` in order, each surface judged by `judge`; one
/// capture_attempts row per attempt (shared/capture-attempts.ts:9-60).
pub(super) fn run_plan(
    backends: &[&str],
    mut acquire: impl FnMut(&str) -> Result<Surface, CaptureFailure>,
    judge: impl Fn(&Surface) -> Option<Issue>,
) -> Capture {
    let mut attempts = Vec::new();
    let mut cleanup = Cleanup::CONFIRMED;
    let mut flags = None;
    let mut previous = String::new();
    let mut terminal = false;
    for (index, backend) in backends.iter().enumerate() {
        let started = Instant::now();
        let outcome = match acquire(backend) {
            Ok(surface) => {
                flags = surface.print_window_flags.or(flags);
                match judge(&surface) {
                    None => Ok(surface),
                    Some(issue) => Err((CaptureFailure::from(issue.text()), "unavailable")),
                }
            }
            Err(failure) => Err((failure, "failed")),
        };
        let mut row = obj! {
            "backend" => *backend,
            "scope" => "target",
            "status" => "captured",
            "elapsed_ms" => started.elapsed().as_millis() as u64,
        };
        match outcome {
            Ok(mut surface) => {
                attempts.push(Value::Object(row));
                surface.print_window_flags = flags;
                return Capture { surface: Ok(surface), attempts, cleanup, terminal: false };
            }
            Err((failure, status)) => {
                // A backend this desktop lacks was never an attempt.
                if failure.text == UNKNOWN_CAPTURE_BACKEND && index > 0 {
                    return Capture { surface: Err(previous), attempts, cleanup, terminal: true };
                }
                row.insert("status".into(), json!(status));
                row.insert("code".into(), json!(code_of(&failure.text)));
                row.insert("cleanup".into(), cleanup_json(&failure.cleanup));
                attempts.push(Value::Object(row));
                cleanup = worse(cleanup, failure.cleanup);
                let recoverable = falls_through(&failure);
                previous = failure.text;
                if !recoverable {
                    terminal = true;
                    break;
                }
            }
        }
    }
    Capture { surface: Err(previous), attempts, cleanup, terminal }
}

/// The backend that produced the frame of a successful capture.
pub(super) fn captured_by(capture: &Capture) -> Option<&str> {
    capture.surface.as_ref().ok()?;
    capture.attempts.last()?["backend"].as_str()
}

pub(super) struct CaptureReply {
    pub(super) result: Res<Obj>,
    pub(super) error_result: Option<Obj>,
    pub(super) retire: bool,
}

pub(super) fn capture_reply(info: &WindowInfo, capture: Capture) -> CaptureReply {
    use base64::Engine;
    let retire = capture.cleanup.status != "confirmed";
    let cleanup = cleanup_json(&capture.cleanup);
    match capture.surface {
        Ok(surface) => {
            let mut result = obj! {
                "text" => format!("native window capture: {}", info.title),
                "title" => info.title.as_str(),
                "window_id" => info.id(),
                "x" => surface.x,
                "y" => surface.y,
                "width" => surface.width,
                "height" => surface.height,
                "capture_source" => "window_surface",
                "capture_cleanup" => cleanup,
                "capture_attempts" => capture.attempts,
                "image_base64" => base64::engine::general_purpose::STANDARD.encode(&surface.png),
            };
            if let Some(flags) = surface.print_window_flags {
                result.insert("print_window_flags".into(), json!(flags));
            }
            CaptureReply { result: Ok(result), error_result: None, retire }
        }
        Err(text) => CaptureReply {
            result: Err(text),
            error_result: Some(obj! {
                "capture_cleanup" => cleanup,
                "capture_attempts" => capture.attempts,
            }),
            retire,
        },
    }
}

/// The image half of a window capture request (screenshotEncoding,
/// screenshot-target.ts; zoomRegionOf, zoom-region.ts; max_ocr_words,
/// capture-ocr.ts).
#[derive(Debug, PartialEq)]
pub(super) struct Output {
    pub(super) max_width: u32,
    pub(super) quality: u8,
    /// A physical screen rectangle to cut out of the surface (zoom).
    pub(super) region: Option<Region>,
    /// Keep the pixels of the region as they are instead of fitting them.
    pub(super) preserve_resolution: bool,
    /// Read the unfitted frame: its language and word limit.
    pub(super) ocr: Option<(String, usize)>,
}

const DEFAULT_MAX_WIDTH: i64 = 1280;
const DEFAULT_QUALITY: i64 = 55;
const DEFAULT_OCR_WORDS: i64 = 300;

/// The integer in `key` within `low..=high`, `default` when absent
/// (screenshotInteger, observation/analysis.ts).
fn bounded(req: &Req, key: &str, default: i64, low: i64, high: i64) -> Res<i64> {
    match req.f64(key) {
        None => Ok(default),
        Some(value) if value.fract() == 0.0 && (low as f64..=high as f64).contains(&value) => Ok(value as i64),
        Some(_) => Err(format!("{key} must be an integer from {low} to {high}")),
    }
}

impl Output {
    pub(super) fn of(req: &Req) -> Res<Output> {
        let region = match req.child("region") {
            None => None,
            Some(region) => {
                let edge = |key: &str| region.f64(key).filter(|value| value.fract() == 0.0 && value.abs() < f64::from(i32::MAX)).map(|value| value as i32);
                match (edge("x"), edge("y"), edge("width"), edge("height")) {
                    (Some(x), Some(y), Some(width), Some(height)) => Some(Region { x, y, width, height }),
                    _ => return Err("region requires integer x, y, width and height".into()),
                }
            }
        };
        let ocr = match req.truthy("include_ocr") {
            true => {
                let words = bounded(req, "max_ocr_words", DEFAULT_OCR_WORDS, 1, 1000)?;
                Some((req.text("ocr_language").trim().to_string(), words as usize))
            }
            false => None,
        };
        Ok(Output {
            max_width: bounded(req, "max_width", DEFAULT_MAX_WIDTH, 256, 3840)? as u32,
            quality: bounded(req, "quality", DEFAULT_QUALITY, 0, 100)? as u8,
            region,
            preserve_resolution: req.truthy("preserve_resolution"),
            ocr,
        })
    }
}

/// The frame as it is delivered: the unfitted pixels (what OCR reads), the
/// fitted ones, and where the unfitted ones sit on the screen.
pub(super) struct Fitted {
    pub(super) unfitted: Pixels,
    pub(super) fitted: Pixels,
    pub(super) origin: (i32, i32),
}

/// Cuts the region out of the surface at `surface` and fits it to the
/// budget, unless the caller keeps the resolution (cropZoom).
pub(super) fn fit(pixels: Pixels, surface: (i32, i32), output: &Output) -> Res<Fitted> {
    let (mut origin, mut unfitted) = (surface, pixels);
    if let Some(wanted) = output.region {
        let local = local_region((surface.0, surface.1, unfitted.width as i32, unfitted.height as i32), wanted)?;
        origin = (surface.0 + local.x, surface.1 + local.y);
        unfitted = unfitted.crop(local);
    }
    let fitted = if output.preserve_resolution {
        unfitted.clone()
    } else {
        let (width, height) = capture_size(unfitted.width as u32, unfitted.height as u32, output.max_width)?;
        unfitted.resize(width as usize, height as usize)
    };
    Ok(Fitted { unfitted, fitted, origin })
}

/// What a window capture answers in place of the surface's PNG.
pub(super) struct Delivery {
    pub(super) mime: &'static str,
    pub(super) bytes: Vec<u8>,
    pub(super) frame: Fitted,
    pub(super) ocr: Option<Value>,
}

impl Delivery {
    /// Replaces the full-resolution PNG with the fitted image, its size and
    /// scale, the physical rectangle it shows, and the words read from it.
    pub(super) fn apply(self, result: &mut Obj) {
        use base64::Engine;
        let (fitted, unfitted) = (&self.frame.fitted, &self.frame.unfitted);
        result.remove("image_base64");
        result.insert("image".into(), json!({ "mimeType": self.mime, "data": base64::engine::general_purpose::STANDARD.encode(&self.bytes) }));
        result.insert("image_width".into(), json!(fitted.width));
        result.insert("image_height".into(), json!(fitted.height));
        result.insert("scale".into(), json!(fitted.width as f64 / unfitted.width as f64));
        // The whole surface the image was cut from, so a zoom can tell a
        // moved or resized window from the region it asked for (zoom-shot.ts).
        let edge = |key: &str| result.get(key).cloned().unwrap_or(Value::Null);
        let surface = json!({ "x": edge("x"), "y": edge("y"), "width": edge("width"), "height": edge("height") });
        result.insert("surface".into(), surface);
        result.insert("x".into(), json!(self.frame.origin.0));
        result.insert("y".into(), json!(self.frame.origin.1));
        result.insert("width".into(), json!(unfitted.width));
        result.insert("height".into(), json!(unfitted.height));
        if let Some(ocr) = self.ocr {
            result.insert("ocr".into(), ocr);
        }
    }
}
