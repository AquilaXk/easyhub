use std::time::{Duration, SystemTime, UNIX_EPOCH};

use easyhub_core_api::domain::provider::{DeliveryState, ErrorResponse, ProviderError};
use easyhub_protocol::JsonValue;

use crate::retry::advice;
use crate::retry::classify::{Facts, OPENROUTER_IN_FLIGHT_BUDGET, kind_from_code, kind_of};

use super::profile::{CompatProfile, CredentialKind, ReauthText};

/// A gateway's canonical `error_type` (OpenRouter), mapped onto the typed
/// codes of the shared vocabulary. It replaces the lossy native code beside it.
const GATEWAY_ERROR_TYPES: &[(&str, &str)] = &[
    ("authentication", "authentication_error"),
    ("permission_denied", "permission_denied"),
    ("payment_required", "payment_required"),
    ("context_length_exceeded", "context_length_exceeded"),
    ("payload_too_large", "payload_too_large"),
    ("image_too_large", "request_too_large"),
    ("rate_limit_exceeded", "rate_limit_exceeded"),
    ("provider_overloaded", "overloaded"),
    ("provider_unavailable", "service_unavailable"),
    ("timeout", "timeout"),
    ("server", "server_error"),
    ("content_policy_violation", "content_policy_violation"),
    ("refusal", "content_policy_violation"),
    ("invalid_request", "invalid_request"),
    ("invalid_prompt", "invalid_request"),
    ("unprocessable", "invalid_request"),
    ("not_found", "not_found"),
    ("precondition_failed", "failed_precondition"),
];

fn lowered(value: Option<&JsonValue>) -> Option<String> {
    let text = match value? {
        JsonValue::String(s) => easyhub_js::js_trim(s).to_lowercase(),
        JsonValue::Number(n) => n.to_string(),
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}

/// `resets_in_seconds` (relative), else `resets_at`/`reset_at` as epoch
/// seconds, epoch milliseconds or an ISO date.
fn reset_at(detail: &JsonValue, now: SystemTime) -> Option<SystemTime> {
    if let Some(relative) = advice::resets_in(detail) {
        return Some(now + relative);
    }
    let raw = detail.get("resets_at").or_else(|| detail.get("reset_at")).or_else(|| detail.get("metadata").and_then(|m| m.get("resets_at")))?;
    if let Some(n) = raw.as_f64().or_else(|| raw.as_str().and_then(|s| s.parse().ok())) {
        if n <= 0.0 {
            return None;
        }
        let ms = if n < 1e12 { n * 1000.0 } else { n };
        return Some(UNIX_EPOCH + Duration::from_millis(ms.round() as u64));
    }
    let when = easyhub_js::time::date_parse(raw.as_str()?);
    if !when.is_finite() {
        return None;
    }
    Some(UNIX_EPOCH + Duration::from_millis(u64::try_from(when as i64).ok()?))
}

// WHY: bounds recursive unwrapping of nested gateway error envelopes/JSON strings against hostile payloads.
const MAX_ERROR_UNWRAP_DEPTH: usize = 8;
// WHY: bounds raw HTML error body scanning when extracting a `<title>` fallback from proxy error pages.
const MAX_HTML_TITLE_SCAN_BYTES: usize = 64 * 1024;
// WHY: caps extracted HTML `<title>` length to avoid dumping huge pages into user-visible error text.
const MAX_HTML_TITLE_CHARS: usize = 300;

/// The wire error object of a body: `{error:{…}}`, `{error:"text"}` or a bare
/// `{code,message,type}`. Unwraps nested `{error:{error:{…}}}` envelopes up to [`MAX_ERROR_UNWRAP_DEPTH`].
fn detail_of(body: &JsonValue) -> Option<&JsonValue> {
    let mut current = body;
    let mut saw_error_key = false;
    for _ in 0..MAX_ERROR_UNWRAP_DEPTH {
        match current.get("error") {
            Some(inner) if inner.is_object() => {
                saw_error_key = true;
                current = inner;
            }
            Some(_) => return Some(current),
            None => break,
        }
    }
    if saw_error_key {
        return Some(current);
    }
    current.as_object().filter(|o| o.contains_key("code") || o.contains_key("message") || o.contains_key("type")).map(|_| current)
}

#[derive(Default)]
struct UnwrappedError {
    message: Option<String>,
    code: Option<String>,
    kind_type: Option<String>,
}

/// Recursively unwraps JSON error envelopes embedded inside a gateway error message string
/// (e.g. LiteLLM wrapping upstream `{ "error": { "message": "...", "type": "..." } }`).
fn unwrap_embedded_json_error(raw: &str) -> UnwrappedError {
    let mut result = UnwrappedError::default();
    let mut current = raw.to_owned();
    for _ in 0..MAX_ERROR_UNWRAP_DEPTH {
        let Some(start) = current.find('{') else { break };
        let Some(end) = current.rfind('}') else { break };
        if end <= start {
            break;
        }
        let Ok(parsed) = serde_json::from_str::<JsonValue>(&current[start..=end]) else {
            break;
        };
        let Some(detail) = detail_of(&parsed) else {
            break;
        };
        let inner_code = lowered(detail.get("code"));
        let inner_type = lowered(detail.get("type"));
        let inner_msg = detail
            .get("message")
            .and_then(JsonValue::as_str)
            .or_else(|| parsed.get("error").and_then(JsonValue::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if inner_code.is_some() {
            result.code = inner_code;
        }
        if inner_type.is_some() {
            result.kind_type = inner_type;
        }
        match inner_msg {
            Some(msg) if msg != current => {
                result.message = Some(msg.clone());
                current = msg;
            }
            _ => break,
        }
    }
    result
}

/// Extracts a concise `<title>` fallback from an HTML gateway/proxy error response (e.g. 502 Bad Gateway).
pub(crate) fn extract_html_title(body: &[u8]) -> Option<String> {
    let slice = &body[..body.len().min(MAX_HTML_TITLE_SCAN_BYTES)];
    let text = String::from_utf8_lossy(slice);
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut search_from = 0;
    let content_start = loop {
        let rel = lower[search_from..].find("<title")?;
        let open = search_from + rel;
        let after_open = open + "<title".len();
        if bytes.get(after_open).is_some_and(|b| *b == b'>' || b.is_ascii_whitespace()) {
            let tag_end_rel = lower[after_open..].find('>')?;
            break after_open + tag_end_rel + 1;
        }
        search_from = after_open;
    };
    let close_rel = lower[content_start..].find("</title>")?;
    let raw_title = &text[content_start..content_start + close_rel];
    let decoded = raw_title.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'");
    let collapsed: String = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    Some(collapsed.chars().take(MAX_HTML_TITLE_CHARS).collect())
}

/// A numeric status the payload itself states (`status` or a numeric `code`).
fn typed_status(detail: Option<&JsonValue>) -> Option<u16> {
    let detail = detail?;
    ["status", "code"].iter().find_map(|key| {
        let n = match detail.get(key)? {
            JsonValue::Number(n) => n.as_u64()?,
            JsonValue::String(s) => {
                let n = easyhub_js::string_to_number(s);
                if n.is_finite() && n >= 0.0 && n.fract() == 0.0 { n as u64 } else { return None }
            }
            _ => return None,
        };
        (100..600).contains(&n).then_some(n as u16)
    })
}

fn openrouter_budget(body: &JsonValue) -> bool {
    let marker =
        |value: Option<&JsonValue>| value.and_then(JsonValue::as_str).is_some_and(|value| value.trim().eq_ignore_ascii_case(OPENROUTER_IN_FLIGHT_BUDGET));
    let mut current = Some(body);
    while let Some(detail) = current {
        if ["code", "type"].iter().any(|name| marker(detail.get(*name)))
            || detail.get("metadata").is_some_and(|metadata| ["code", "type", "reason", "limit_source"].iter().any(|name| marker(metadata.get(*name))))
        {
            return true;
        }
        current = detail.get("error").filter(|value| value.is_object());
    }
    false
}

/// Classifies a failed response or in-band error payload. The delivery state
/// is `Accepted`: a status or an event arrived.
pub fn classify_parts(profile: &CompatProfile, status: Option<u16>, headers: &[(String, String)], body: &JsonValue, now: SystemTime) -> ProviderError {
    let detail = detail_of(body);
    let status = status.or_else(|| typed_status(detail));
    let code = lowered(detail.and_then(|d| d.get("code")));
    let kind_type = lowered(detail.and_then(|d| d.get("type")));
    // The specific `code` outranks the envelope `type` beside it.
    let typed = [code.as_deref(), kind_type.as_deref()].into_iter().flatten().find(|c| kind_from_code(c).is_some());
    let gateway = detail
        .and_then(|d| d.get("error_type").or_else(|| d.get("metadata").and_then(|m| m.get("error_type"))))
        .or_else(|| body.get("error_type"))
        .and_then(|v| lowered(Some(v)))
        .and_then(|key| GATEWAY_ERROR_TYPES.iter().find(|(k, _)| *k == key).map(|(_, mapped)| *mapped));
    let budget = profile.id == "openrouter" && status == Some(402) && openrouter_budget(body);
    let retry_after = advice::from_headers(headers, now).or_else(|| {
        // Zero is explicit advice for this refusal, not an absent header.
        (budget
            && ["retry-after-ms", "retry-after"]
                .into_iter()
                .any(|name| advice::header(headers, name).is_some_and(|value| !value.is_empty() && easyhub_js::string_to_number(value) == 0.0)))
        .then_some(Duration::ZERO)
    });
    let message =
        detail.and_then(|d| d.get("message")).and_then(JsonValue::as_str).or_else(|| body.get("error").and_then(JsonValue::as_str)).unwrap_or_default();
    let unwrapped = unwrap_embedded_json_error(message);
    let effective_message = unwrapped.message.as_deref().unwrap_or(message);
    let inner_typed = [unwrapped.code.as_deref(), unwrapped.kind_type.as_deref()].into_iter().flatten().find(|c| kind_from_code(c).is_some());
    let is_generic_outer = |code: &str| {
        matches!(
            kind_from_code(code),
            Some(
                easyhub_core_api::domain::provider::ErrorKind::InvalidRequest
                    | easyhub_core_api::domain::provider::ErrorKind::Transient
                    | easyhub_core_api::domain::provider::ErrorKind::Unknown
            )
        )
    };
    let prefer_inner = inner_typed.is_some() && typed.is_none_or(is_generic_outer);
    let facts_code = if budget {
        Some(OPENROUTER_IN_FLIGHT_BUDGET)
    } else if prefer_inner {
        inner_typed
    } else {
        typed.or(inner_typed)
    };
    let kind = kind_of(&Facts {
        status,
        code: facts_code,
        text: Some(effective_message),
        gateway_error_type: gateway,
        retry_after,
        wire_error_without_code: status.is_none() && typed.is_none() && inner_typed.is_none(),
        ..Facts::default()
    });

    let mut err = ProviderError::new(kind, DeliveryState::Accepted);
    err.status = status;
    err.code = if prefer_inner {
        unwrapped.code.or(unwrapped.kind_type).or(code).or(kind_type)
    } else {
        code.or(kind_type).or(unwrapped.code).or(unwrapped.kind_type)
    };
    err.retry_after = retry_after;
    err.reset_at = detail.and_then(|d| reset_at(d, now));
    let rejected_key = status == Some(401) && matches!(profile.credential, CredentialKind::StaticKey { reauth_on_401: true });
    let signed_out = status == Some(401) && profile.chat.reauth == ReauthText::SignInExpired && !super::login::opencode_go::gateway_owns_auth_recovery();
    err.reauth_required = rejected_key || signed_out;
    let mut text = friendly_message(profile, detail, effective_message);
    // The OpenAI SDK words an HTTP refusal `<status> <message>`.
    if profile.chat.status_in_message
        && let Some(code) = status
    {
        text = format!("{code} {text}");
    }
    err.message = if err.reauth_required { reauth_message(profile, &text) } else { text };
    err
}

const SIGN_IN_HINT: &str = "sign in again in Providers";

pub(crate) fn opencode_inference_reauth(mut error: ProviderError) -> ProviderError {
    if error.status == Some(401) && error.kind == easyhub_core_api::domain::provider::ErrorKind::Auth && !error.reauth_required {
        error.kind = easyhub_core_api::domain::provider::ErrorKind::Auth;
        error.code = Some("invalid_grant".into());
        error.reauth_required = true;
        error.message = reauth_message(&CompatProfile::opencode_go(), "");
    }
    error
}

/// A refusal that needs a new sign-in, worded as the provider words it.
fn reauth_message(profile: &CompatProfile, refusal: &str) -> String {
    let name = crate::service::error_text::provider_display_name(profile.id);
    let refusal = easyhub_js::js_trim(refusal);
    match profile.chat.reauth {
        ReauthText::Plain => refusal.to_owned(),
        ReauthText::KeyRejected if refusal.is_empty() => {
            format!("{name} API key rejected (401) — {SIGN_IN_HINT}")
        }
        ReauthText::KeyRejected => format!("{name} API key rejected (401) — {SIGN_IN_HINT}: {refusal}"),
        ReauthText::ModelKeyRejected => {
            let detail = easyhub_js::slice_utf16(refusal, 300);
            let detail = easyhub_js::js_trim(&detail);
            if detail.is_empty() {
                format!("{name} Model API key rejected — {SIGN_IN_HINT}")
            } else {
                format!("{name} Model API key rejected ({detail}) — {SIGN_IN_HINT}")
            }
        }
        ReauthText::SignInExpired => {
            format!("{name} sign-in expired (inference 401) — {SIGN_IN_HINT}")
        }
    }
}

/// A gateway's block codes read better than their raw text; the gateway's own
/// `param` follows when it carries the real reason.
fn friendly_message(profile: &CompatProfile, detail: Option<&JsonValue>, message: &str) -> String {
    let code = detail.and_then(|d| lowered(d.get("code")));
    let base = code.as_deref().and_then(|code| profile.chat.friendly_codes.iter().find(|(c, _)| *c == code).map(|(_, text)| *text)).unwrap_or(message);
    match detail.and_then(|d| d.get("param")).and_then(JsonValue::as_str) {
        Some(param) if !param.is_empty() && param != base && !base.is_empty() => {
            format!("{base}: {param}")
        }
        _ => base.to_owned(),
    }
}

/// `WireCodec::classify` for the family.
pub fn classify(profile: &CompatProfile, response: &ErrorResponse) -> ProviderError {
    // A body that is not JSON falls back to an HTML `<title>` if present; otherwise the status classifies alone.
    let body = serde_json::from_slice::<JsonValue>(&response.body).unwrap_or_else(|_| match extract_html_title(&response.body) {
        Some(title) => serde_json::json!({ "error": { "message": title } }),
        None => JsonValue::Null,
    });
    classify_parts(profile, response.status, &response.headers, &body, SystemTime::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use easyhub_core_api::domain::provider::ErrorKind;
    use serde_json::json;

    fn run(profile: &CompatProfile, status: u16, headers: &[(&str, &str)], body: JsonValue) -> ProviderError {
        let headers: Vec<(String, String)> = headers.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        classify_parts(profile, Some(status), &headers, &body, UNIX_EPOCH + Duration::from_secs(1_000))
    }

    #[test]
    fn typed_code_outranks_status_and_envelope_type() {
        let p = CompatProfile::mimo_oauth();
        let err = run(&p, 429, &[], json!({"error":{"code":"insufficient_quota","type":"rate_limit_error"}}));
        assert_eq!(err.kind, ErrorKind::Billing);
        assert_eq!(err.code.as_deref(), Some("insufficient_quota"));
        assert_eq!(err.delivery, DeliveryState::Accepted);
    }

    #[test]
    fn envelope_type_decides_when_the_code_is_not_typed() {
        let p = CompatProfile::deepseek();
        let err = run(&p, 400, &[], json!({"error":{"code":"weird","type":"context_length_exceeded"}}));
        assert_eq!(err.kind, ErrorKind::ContextOverflow);
    }

    #[test]
    fn status_classifies_without_a_code() {
        let p = CompatProfile::deepseek();
        for (status, kind) in [
            (401, ErrorKind::Auth),
            (402, ErrorKind::Billing),
            (413, ErrorKind::RequestTooLarge),
            (429, ErrorKind::RateLimited),
            (503, ErrorKind::Transient),
            (404, ErrorKind::InvalidRequest),
            (526, ErrorKind::Unknown),
        ] {
            assert_eq!(run(&p, status, &[], JsonValue::Null).kind, kind, "{status}");
        }
    }

    #[test]
    fn in_flight_budget_is_a_wait_not_a_bill() {
        let p = CompatProfile::openrouter();
        let body = json!({"error":{"code":"openrouter_in_flight_budget"}});
        let waited = run(&p, 402, &[("retry-after", "5")], body.clone());
        assert_eq!(waited.kind, ErrorKind::Transient);
        assert_eq!(waited.retry_after, Some(Duration::from_secs(5)));
        assert_eq!(run(&p, 402, &[], body.clone()).kind, ErrorKind::Billing);
        assert_eq!(run(&p, 402, &[("retry-after", "61")], body).kind, ErrorKind::Billing);
        let nested = json!({"error":{"code":402,"metadata":{"limit_source":"openrouter_in_flight_budget"}}});
        for seconds in ["0", "60"] {
            assert_eq!(run(&p, 402, &[("retry-after", seconds)], nested.clone()).kind, ErrorKind::Transient);
        }
        assert_eq!(run(&p, 429, &[("retry-after", "5")], JsonValue::Null).kind, ErrorKind::RateLimited);
    }

    #[test]
    fn gateway_error_type_supersedes_the_native_code() {
        let p = CompatProfile::openrouter();
        let body = json!({"error":{"code":"server_error","metadata":{"error_type":"authentication"}}});
        assert_eq!(run(&p, 500, &[], body).kind, ErrorKind::Auth);
    }

    #[test]
    fn resets_and_friendly_codes() {
        let p = CompatProfile::mimo_oauth();
        let err = run(&p, 400, &[], json!({"error":{"code":421,"message":"raw","param":"prompt"}}));
        assert_eq!(err.message, "Request blocked by content moderation: prompt");
        let err = run(&p, 429, &[], json!({"error":{"code":"rate_limit_exceeded","resets_in_seconds":12}}));
        assert_eq!(err.reset_at, Some(UNIX_EPOCH + Duration::from_secs(1_012)));
        assert_eq!(err.kind, ErrorKind::RateLimited);
    }

    #[test]
    fn credential_rejection_asks_for_a_new_login_only_where_nothing_refreshes() {
        assert!(run(&CompatProfile::mimo_oauth(), 401, &[], JsonValue::Null).reauth_required);
        assert!(!run(&CompatProfile::xai(), 401, &[], JsonValue::Null).reauth_required);
    }

    #[test]
    fn an_in_band_error_without_any_evidence_is_transient() {
        let p = CompatProfile::xai();
        let err = classify_parts(&p, None, &[], &json!({"error":{"message":"boom"}}), SystemTime::now());
        assert_eq!(err.kind, ErrorKind::Transient);
    }

    #[test]
    fn nested_gateway_json_errors_unwrap_to_innermost_reason_and_kind() {
        let p = CompatProfile::openrouter();
        let body = json!({
            "error": {
                "message": "litellm.BadRequestError: upstream - {\"error\":{\"code\":\"context_length_exceeded\",\"message\":\"prompt is too long: 210000 tokens\"}}"
            }
        });
        let err = run(&p, 400, &[], body);
        assert_eq!(err.kind, ErrorKind::ContextOverflow);
        assert!(err.message.contains("prompt is too long: 210000 tokens"), "{}", err.message);

        // Generic outer gateway type (`api_error` / `invalid_request_error`) must not mask a more specific
        // upstream typed code extracted from the embedded JSON error.
        let wrapped_overflow = json!({
            "error": {
                "type": "api_error",
                "message": "litellm.APIError: upstream - {\"error\":{\"code\":\"context_length_exceeded\",\"message\":\"too many tokens\"}}"
            }
        });
        let err = run(&p, 500, &[], wrapped_overflow);
        assert_eq!(err.kind, ErrorKind::ContextOverflow);
        assert_eq!(err.code.as_deref(), Some("context_length_exceeded"));

        let wrapped_billing = json!({
            "error": {
                "type": "invalid_request_error",
                "message": "proxy failed: {\"error\":{\"code\":\"insufficient_quota\",\"message\":\"account empty\"}}"
            }
        });
        let err = run(&p, 400, &[], wrapped_billing);
        assert_eq!(err.kind, ErrorKind::Billing);
        assert_eq!(err.code.as_deref(), Some("insufficient_quota"));
    }

    #[test]
    fn html_error_pages_fall_back_to_extracted_title() {
        let p = CompatProfile::deepseek();
        let response = ErrorResponse {
            status: Some(502),
            headers: Vec::new(),
            body: b"<!doctype html><html><head><titlebar>ignore</titlebar><TITLE lang=\"en\">  502 Bad Gateway &amp; Proxy Error </TITLE></head><body>oops</body></html>"
                .to_vec(),
        };
        let err = classify(&p, &response);
        assert_eq!(err.kind, ErrorKind::Transient);
        assert!(err.message.contains("502 Bad Gateway & Proxy Error"), "{}", err.message);
        assert!(!err.message.contains("ignore"), "{}", err.message);
    }
}
