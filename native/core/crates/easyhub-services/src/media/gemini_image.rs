//! Gemini image adapter, API-key lane (`adapters/gemini-image.mjs`): the Generative Language
//! `generateContent` route, the final non-thought inline image part of the candidate. Explicit
//! output modalities prevent image-capable models from ending with text only. A requested output
//! setting is never silently discarded and a paid request is never retried.

use std::time::Duration;

use easyhub_js::{slice_utf16, value_to_string};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::adapter_http::JsonPost;
use super::download::{AdapterError, parse_json_body};
use super::image_api::{GeneratedImage, truthy};
use super::lanes::LaneError;
use super::references::{ImageReference, References, Target, key_account};
use super::upstream::{Headers, decode_base64_media, upstream_error_with_headers};
use super::usage::{gemini_usage, reported_usage};

const BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta/models";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(180);

const SAFETY_FINISH_REASONS: [&str; 8] =
    ["IMAGE_SAFETY", "IMAGE_PROHIBITED_CONTENT", "IMAGE_RECITATION", "SAFETY", "PROHIBITED_CONTENT", "BLOCKLIST", "SPII", "RECITATION"];

pub(super) fn is_safety_finish_reason(reason: &str) -> bool {
    let trimmed = easyhub_js::js_trim(reason);
    let normalized = if trimmed.get(.."FINISH_REASON_".len()).is_some_and(|p| p.eq_ignore_ascii_case("FINISH_REASON_")) {
        &trimmed["FINISH_REASON_".len()..]
    } else if trimmed.get(.."BLOCK_REASON_".len()).is_some_and(|p| p.eq_ignore_ascii_case("BLOCK_REASON_")) {
        &trimmed["BLOCK_REASON_".len()..]
    } else {
        trimmed
    };
    SAFETY_FINISH_REASONS.iter().any(|candidate| candidate.eq_ignore_ascii_case(normalized))
}

fn is_thought_part(part: &Value) -> bool {
    part.get("thought").and_then(Value::as_bool) == Some(true)
}

fn inline_data_of(part: &Value) -> Option<&Value> {
    part.get("inlineData").or_else(|| part.get("inline_data")).filter(|v| v.is_object())
}

fn inline_mime_of(inline: &Value) -> String {
    inline.get("mimeType").or_else(|| inline.get("mime_type")).filter(|v| truthy(Some(v))).map(value_to_string).unwrap_or_else(|| "image/png".to_owned())
}

fn non_thought_text(parts: &[Value]) -> Option<String> {
    let mut joined = String::new();
    for part in parts {
        if is_thought_part(part) {
            continue;
        }
        if let Some(text) = part.get("text").and_then(Value::as_str) {
            joined.push_str(text);
        }
    }
    let trimmed = easyhub_js::js_trim(&joined);
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// `encodeURIComponent`: everything but letters, digits and `-_.!~*'()`.
pub(super) fn encode_uri_component(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Whether options request transparent-background image output.
pub fn wants_transparent_background(options: &Value) -> bool {
    options.get("transparentBackground").and_then(Value::as_bool) == Some(true)
        || options.get("background").and_then(Value::as_str).is_some_and(|b| b.eq_ignore_ascii_case("transparent"))
}

/// Result of attempting post-generation background removal for transparent output.
#[derive(Debug, Clone)]
pub enum TransparentOutcome {
    Transparent { png_bytes: Vec<u8> },
    Fallback { reason: String },
}

/// Flood-fills a uniform solid border backdrop to alpha=0, returning a transparent RGBA PNG.
/// If the image cannot be decoded or the border is not a uniform removable backdrop, returns
/// `TransparentOutcome::Fallback` with a reason so the caller returns the original image without losing it.
pub fn remove_solid_background_png(bytes: &[u8]) -> TransparentOutcome {
    let Ok(decoded) = image::load_from_memory(bytes) else {
        return TransparentOutcome::Fallback { reason: "generated image could not be decoded for background removal".to_owned() };
    };
    let mut rgba = decoded.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w < 2 || h < 2 {
        return TransparentOutcome::Fallback { reason: "image is too small for background removal".to_owned() };
    }
    let corners = [rgba.get_pixel(0, 0), rgba.get_pixel(w - 1, 0), rgba.get_pixel(0, h - 1), rgba.get_pixel(w - 1, h - 1)];
    let ref_px = *corners[0];
    let color_dist = |a: [u8; 4], b: [u8; 4]| -> u16 {
        (i16::from(a[0]) - i16::from(b[0])).unsigned_abs()
            + (i16::from(a[1]) - i16::from(b[1])).unsigned_abs()
            + (i16::from(a[2]) - i16::from(b[2])).unsigned_abs()
    };
    const BORDER_TOLERANCE: u16 = 45;
    if !corners.iter().all(|c| color_dist(c.0, ref_px.0) <= BORDER_TOLERANCE) {
        return TransparentOutcome::Fallback { reason: "generated image border is not a uniform solid backdrop; returning original image".to_owned() };
    }
    let total_pixels = (w as usize) * (h as usize);
    let mut visited = vec![false; total_pixels];
    let mut queue = std::collections::VecDeque::new();
    for x in 0..w {
        for y in [0, h - 1] {
            let idx = (y as usize) * (w as usize) + (x as usize);
            if !visited[idx] && color_dist(rgba.get_pixel(x, y).0, ref_px.0) <= BORDER_TOLERANCE {
                visited[idx] = true;
                queue.push_back((x, y));
            }
        }
    }
    for y in 0..h {
        for x in [0, w - 1] {
            let idx = (y as usize) * (w as usize) + (x as usize);
            if !visited[idx] && color_dist(rgba.get_pixel(x, y).0, ref_px.0) <= BORDER_TOLERANCE {
                visited[idx] = true;
                queue.push_back((x, y));
            }
        }
    }
    let mut removed = 0usize;
    while let Some((x, y)) = queue.pop_front() {
        rgba.get_pixel_mut(x, y).0[3] = 0;
        removed += 1;
        for (nx, ny) in [
            (x.checked_sub(1), Some(y)),
            (x.checked_add(1).filter(|&v| v < w), Some(y)),
            (Some(x), y.checked_sub(1)),
            (Some(x), y.checked_add(1).filter(|&v| v < h)),
        ] {
            if let (Some(nx), Some(ny)) = (nx, ny) {
                let idx = (ny as usize) * (w as usize) + (nx as usize);
                if !visited[idx] && color_dist(rgba.get_pixel(nx, ny).0, ref_px.0) <= BORDER_TOLERANCE {
                    visited[idx] = true;
                    queue.push_back((nx, ny));
                }
            }
        }
    }
    if removed == 0 || removed >= total_pixels {
        return TransparentOutcome::Fallback { reason: "background removal could not separate foreground from backdrop; returning original image".to_owned() };
    }
    let mut out = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut out);
    if image::DynamicImage::ImageRgba8(rgba).write_to(&mut cursor, image::ImageFormat::Png).is_err() {
        return TransparentOutcome::Fallback { reason: "failed to encode transparent PNG; returning original image".to_owned() };
    }
    TransparentOutcome::Transparent { png_bytes: out }
}

/// `geminiImageRequestBody(prompt, options, references)`.
pub fn gemini_image_request_body(prompt: &str, options: &Value, references: &[ImageReference]) -> Value {
    let mut parts: Vec<Value> = references.iter().map(|r| json!({ "inlineData": { "mimeType": r.mime(), "data": r.base64() } })).collect();
    let effective_prompt = if wants_transparent_background(options) {
        format!("{prompt}\nRender the subject cleanly isolated on a flat uniform solid #00FF00 chroma-key background with no drop shadow.")
    } else {
        prompt.to_owned()
    };
    parts.push(json!({ "text": effective_prompt }));
    let mut config = Map::new();
    config.insert("responseModalities".into(), json!(["TEXT", "IMAGE"]));
    let chosen = |key: &str| options.get(key).filter(|value| truthy(Some(value))).map(value_to_string).filter(|value| value != "auto");
    let mut image = Map::new();
    if let Some(aspect) = chosen("aspectRatio") {
        image.insert("aspectRatio".into(), json!(aspect));
    }
    if let Some(size) = chosen("resolution") {
        image.insert("imageSize".into(), json!(size));
    }
    if !image.is_empty() {
        config.insert("imageConfig".into(), Value::Object(image));
    }
    if let Some(level) = chosen("thinking") {
        config.insert("thinkingConfig".into(), json!({ "thinkingLevel": level.to_uppercase() }));
    }
    let mut body = json!({ "generationConfig": Value::Object(config), "contents": [{ "role": "user", "parts": parts }] });
    // Grounding in Google Search: the web's facts, and with image search its pictures as well.
    match chosen("search").as_deref() {
        Some("web") => body["tools"] = json!([{ "googleSearch": {} }]),
        Some("image") => body["tools"] = json!([{ "googleSearch": { "searchTypes": { "webSearch": {}, "imageSearch": {} } } }]),
        _ => {}
    }
    body
}

/// Last non-thought inline image among a candidate's parts, with non-thought text kept as
/// `revised_prompt`. A safety finish reason or text-only refusal surfaces as such and is never
/// retried.
pub(super) fn pick_gemini_image_part_with_finish(
    parts: &[Value],
    label: &str,
    failure: Option<String>,
    finish_reason: Option<&str>,
    usage: Option<Value>,
) -> Result<GeneratedImage, AdapterError> {
    let inline = parts.iter().rev().find_map(|part| (!is_thought_part(part)).then(|| inline_data_of(part)).flatten().filter(|d| truthy(d.get("data"))));
    let Some(inline) = inline else {
        let non_thought = non_thought_text(parts);
        if let Some(reason) = finish_reason.map(easyhub_js::js_trim).filter(|r| is_safety_finish_reason(r)) {
            let suffix = non_thought.map_or_else(String::new, |text| format!(": {}", slice_utf16(&text, 200)));
            let mut error: AdapterError = LaneError {
                message: format!("{label}: image generation blocked by safety filter ({reason}){suffix}"),
                code: "MEDIA_SAFETY_BLOCKED",
                status: 422,
            }
            .into();
            error.usage = reported_usage(usage).map(Box::new);
            return Err(error);
        }
        let refusal = failure.filter(|f| !f.is_empty()).or(non_thought).unwrap_or_default();
        let suffix = if refusal.is_empty() { String::new() } else { format!(": {}", slice_utf16(&refusal, 200)) };
        let mut error: AdapterError = LaneError { message: format!("{label} returned no image data{suffix}"), code: "MEDIA_EMPTY_RESULT", status: 502 }.into();
        error.usage = reported_usage(usage).map(Box::new);
        return Err(error);
    };
    let bytes = decode_base64_media(&inline["data"], &format!("{label} image"))?;
    let mime = inline_mime_of(inline);
    let revised_prompt = non_thought_text(parts);
    // Without reported tokens the one image is priced per image, if the catalog lists it.
    Ok(GeneratedImage { bytes, mime, revised_prompt, usage: Some(usage.unwrap_or_else(|| json!({ "images": 1 }))) })
}

/// Last non-thought inline image among a candidate's parts.
pub fn pick_gemini_image_part(parts: &[Value], label: &str, failure: Option<String>, usage: Option<Value>) -> Result<GeneratedImage, AdapterError> {
    pick_gemini_image_part_with_finish(parts, label, failure, None, usage)
}

/// `generateImage({ model, prompt, options, references, signal })`; `key` is the Gemini API key. A
/// picture grounded in Google Search comes with the search suggestions Google requires to be shown
/// beside it (`searchEntryPoint.renderedContent`).
pub async fn generate_image(
    http: &dyn JsonPost,
    key: &str,
    model: &str,
    prompt: &str,
    options: &Value,
    references: &References,
    cancel: &CancellationToken,
) -> Result<(GeneratedImage, Option<String>), AdapterError> {
    let url = format!("{BASE_URL}/{}:generateContent", encode_uri_component(model));
    let account = key_account(key);
    let references = references.prepare(&Target { endpoint: &url, account: &account, model, operation: "image-generation" }).await?;
    let headers = [("Content-Type".to_owned(), "application/json".to_owned()), ("x-goog-api-key".to_owned(), key.to_owned())];
    let body = gemini_image_request_body(prompt, options, &references);
    let reply = http.post(&url, &headers, &body, REQUEST_TIMEOUT, cancel).await.map_err(AdapterError::from_http)?;
    if !(200..300).contains(&reply.status) {
        return Err(upstream_error_with_headers("Gemini image", reply.status, &Headers(&reply.headers), &reply.body));
    }
    let data = parse_json_body(&reply.body)?;
    let candidate = data.get("candidates").and_then(|c| c.get(0));
    let parts = candidate.and_then(|c| c.get("content")).and_then(|c| c.get("parts")).and_then(Value::as_array).cloned().unwrap_or_default();
    let finish_reason = candidate.and_then(|c| c.get("finishReason").or_else(|| c.get("finish_reason"))).and_then(Value::as_str);
    let block_reason = data
        .get("promptFeedback")
        .or_else(|| data.get("prompt_feedback"))
        .and_then(|f| f.get("blockReason").or_else(|| f.get("block_reason")))
        .filter(|b| truthy(Some(b)))
        .map(value_to_string);
    let blocked = block_reason.as_deref().map(|reason| format!("prompt blocked ({reason})"));
    let safety_reason = finish_reason.filter(|r| is_safety_finish_reason(r)).or_else(|| block_reason.as_deref().filter(|r| is_safety_finish_reason(r)));
    let suggestions = candidate
        .and_then(|c| c.pointer("/groundingMetadata/searchEntryPoint/renderedContent"))
        .and_then(Value::as_str)
        .filter(|html| !html.trim().is_empty())
        .map(str::to_owned);
    let mut image =
        pick_gemini_image_part_with_finish(&parts, "Gemini", blocked, safety_reason, gemini_usage(data.get("usageMetadata").unwrap_or(&Value::Null)))?;
    if wants_transparent_background(options) {
        match remove_solid_background_png(&image.bytes) {
            TransparentOutcome::Transparent { png_bytes } => {
                image.bytes = png_bytes;
                image.mime = "image/png".to_owned();
            }
            TransparentOutcome::Fallback { reason } => {
                let note = format!("Transparent background removal failed: {reason}");
                image.revised_prompt = match image.revised_prompt.take() {
                    Some(existing) if !existing.is_empty() => Some(format!("{existing}\n{note}")),
                    _ => Some(note),
                };
            }
        }
    }
    Ok((image, suggestions))
}

#[cfg(test)]
mod transparent_tests {
    use super::*;

    #[test]
    fn removes_uniform_backdrop_and_falls_back_with_reason_on_complex_border() {
        // 16x16 image with uniform green border and red center square -> transparent corners, opaque center.
        let mut img = image::RgbaImage::from_pixel(16, 16, image::Rgba([0, 255, 0, 255]));
        for y in 4..12 {
            for x in 4..12 {
                img.put_pixel(x, y, image::Rgba([220, 20, 20, 255]));
            }
        }
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let out = remove_solid_background_png(&png);
        match out {
            TransparentOutcome::Transparent { png_bytes } => {
                let decoded = image::load_from_memory(&png_bytes).unwrap().to_rgba8();
                assert_eq!(decoded.get_pixel(0, 0).0[3], 0);
                assert_eq!(decoded.get_pixel(8, 8).0[3], 255);
            }
            TransparentOutcome::Fallback { reason } => panic!("expected transparent output, got fallback: {reason}"),
        }

        // Non-uniform corners -> graceful fallback with reason (original image preserved by caller).
        let mut complex = image::RgbaImage::from_pixel(8, 8, image::Rgba([10, 10, 10, 255]));
        complex.put_pixel(7, 7, image::Rgba([250, 250, 250, 255]));
        let mut c_png = Vec::new();
        image::DynamicImage::ImageRgba8(complex).write_to(&mut std::io::Cursor::new(&mut c_png), image::ImageFormat::Png).unwrap();
        assert!(matches!(remove_solid_background_png(&c_png), TransparentOutcome::Fallback { .. }));
    }
}
