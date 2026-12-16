//! Mapping between turn outcomes, usage and search backend results and errors.

use easyhub_core_api::domain::provider::Usage;
use easyhub_core_api::domain::provider::UsdTicks;
use easyhub_tools::web::AcpSearchError;
use easyhub_tools::web::AcpSearchReply;
use easyhub_tools::web::NativeSource;
use easyhub_tools::web::SearchCall;
use serde_json::Value;

use crate::agents::AUTH_REQUIRED;
use crate::agents::Readiness;
use crate::agents::Refusal;
use crate::connection::Fault;
use crate::connection::RpcError;
use crate::preset::AgentPreset;
use crate::preset::Quirks;
use crate::session::ContextUse;
use crate::surface::TurnUsage;
use crate::turn::TurnEnd;

pub(super) fn usage_of(
    answer: &Value,
    reported: Option<ContextUse>,
    cost: Option<UsdTicks>,
    model: &str,
    started_at_ms: i64,
    run_ms: u64,
    tool_calls: u64,
) -> Option<TurnUsage> {
    let usage = answer.get("usage").filter(|usage| usage.is_object());
    if usage.is_none() && reported.is_none() && cost.is_none() {
        return None;
    }
    let count = |key: &str| usage.and_then(|usage| usage.get(key)).and_then(Value::as_u64);
    Some(TurnUsage {
        input_tokens: count("inputTokens").unwrap_or(0),
        output_tokens: count("outputTokens").unwrap_or(0),
        cached_read_tokens: count("cachedReadTokens").unwrap_or(0),
        cached_write_tokens: count("cachedWriteTokens").unwrap_or(0),
        thought_tokens: count("thoughtTokens"),
        total_tokens: count("totalTokens"),
        context: reported,
        model: model.to_owned(),
        tool_calls,
        started_at_ms,
        request_ms: run_ms,
        run_ms,
        cost,
    })
}

pub(super) fn rpc_error_to_turn_end(quirks: &Quirks, error: RpcError) -> TurnEnd {
    let data = match &error.data {
        Value::String(text) if !text.trim().is_empty() => Some(text.trim().to_owned()),
        Value::Object(map) => {
            map.get("details").or_else(|| map.get("message")).and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned)
        }
        _ => None,
    };
    classify_reported_failure(quirks, error.message, data, Some(error.code))
}

pub(super) fn classify_reported_failure(quirks: &Quirks, message: String, data: Option<String>, code: Option<i64>) -> TurnEnd {
    let says = |markers: &[String]| {
        markers.iter().any(|marker| message.contains(marker.as_str()) || data.as_deref().is_some_and(|detail| detail.contains(marker.as_str())))
    };
    let refused = says(&quirks.account_refusals);
    let signed_out = says(&quirks.signed_out_failures);
    let full = match data {
        Some(detail) if !detail.is_empty() && !message.contains(&detail) => format!("{message}: {detail}"),
        _ => message,
    };
    if refused {
        return TurnEnd::Refused { message: full };
    }
    let code = if signed_out { Some(AUTH_REQUIRED) } else { code };
    TurnEnd::Failed { message: full, code, reported: true }
}

pub(crate) fn map_turn_outcome(
    end: TurnEnd,
    provider: &str,
    model: Option<String>,
    citations: Vec<NativeSource>,
    calls: Vec<SearchCall>,
    usage: Option<Usage>,
    input_excludes_cache: bool,
) -> Result<AcpSearchReply, AcpSearchError> {
    match end {
        TurnEnd::Completed { text, stop_reason, .. } => {
            if let Some(reason) = stop_reason.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
                let lower = reason.to_ascii_lowercase();
                if matches!(lower.as_str(), "cancelled" | "canceled" | "aborted") {
                    return Err(
                        AcpSearchError::cancelled(format!("ACP web search on \"{provider}\" was cancelled ({reason})")).with_usage(usage, input_excludes_cache)
                    );
                }
                if matches!(lower.as_str(), "refusal" | "refused" | "safety" | "content_filter") {
                    return Err(
                        AcpSearchError::refusal(format!("ACP web search on \"{provider}\" was refused ({reason})")).with_usage(usage, input_excludes_cache)
                    );
                }
            }
            if calls.is_empty() {
                return Err(AcpSearchError::refusal(format!("ACP web search on \"{provider}\" completed without a successful search_web call"))
                    .with_usage(usage, input_excludes_cache));
            }
            Ok(AcpSearchReply { answer: text, model, citations, calls, usage, input_excludes_cache })
        }
        TurnEnd::Interrupted => Err(AcpSearchError::cancelled("This operation was aborted").with_usage(usage, input_excludes_cache)),
        TurnEnd::CompactNeeded { .. } => {
            Err(AcpSearchError::failed("ACP web search unexpectedly requested mid-turn compaction").with_usage(usage, input_excludes_cache))
        }
        TurnEnd::Refused { message } => Err(AcpSearchError::refusal(message).with_usage(usage, input_excludes_cache)),
        TurnEnd::Failed { message, code, .. } => {
            if code == Some(AUTH_REQUIRED) {
                return Err(AcpSearchError::sign_in(message).with_usage(usage, input_excludes_cache));
            }
            if is_capacity_failure(&message, code) {
                return Err(AcpSearchError::capacity(message).with_usage(usage, input_excludes_cache));
            }
            Err(AcpSearchError::failed(message).with_usage(usage, input_excludes_cache))
        }
    }
}

pub(super) fn is_capacity_failure(message: &str, code: Option<i64>) -> bool {
    if matches!(code, Some(429 | 503)) {
        return true;
    }
    let lower = message.to_ascii_lowercase();
    lower.contains("resource_exhausted")
        || lower.contains("rate limit")
        || lower.contains("rate_limit")
        || lower.contains("too many requests")
        || lower.contains("quota exceeded")
        || lower.contains("capacity")
        || lower.contains("(code 429)")
        || lower.contains("status 429")
        || lower.contains("http 429")
}

pub(super) fn fault_code(fault: &Fault) -> Option<i64> {
    match fault {
        Fault::Rpc(error) => Some(error.code),
        _ => None,
    }
}

pub(super) fn fault_to_error(preset: &AgentPreset, fault: &Fault) -> AcpSearchError {
    match fault {
        Fault::NotFound => AcpSearchError::not_installed(format!("{} is not installed: `{}` was not found.", preset.label, preset.command)),
        Fault::Rpc(error) if error.code == AUTH_REQUIRED => AcpSearchError::sign_in(format!("{} is signed out. Sign in to it in Settings.", preset.label)),
        Fault::Rpc(error) if preset.quirks.signed_out_failures.iter().any(|m| error.message.contains(m.as_str())) => {
            AcpSearchError::sign_in(error.message.clone())
        }
        Fault::Rpc(error) if is_capacity_failure(&error.message, Some(error.code)) => AcpSearchError::capacity(error.message.clone()),
        Fault::Rpc(error) => AcpSearchError::failed(error.message.clone()),
        other => AcpSearchError::failed(format!("{}: {other}", preset.label)),
    }
}

pub(super) fn refusal_to_error(preset: &AgentPreset, refusal: &Refusal) -> AcpSearchError {
    let message = refusal.message(preset);
    match refusal {
        Refusal::Off | Refusal::NotReady(Readiness::NotInstalled | Readiness::Unsupported | Readiness::VersionTooOld { .. } | Readiness::VersionUnknown) => {
            AcpSearchError::not_installed(message)
        }
        Refusal::NotReady(Readiness::SignedOut { .. }) => AcpSearchError::sign_in(message),
        Refusal::Fault(Fault::Rpc(error)) if error.code == AUTH_REQUIRED => AcpSearchError::sign_in(message),
        Refusal::NotReady(Readiness::Failed { message: detail, .. })
            if preset.quirks.account_refusals.iter().any(|marker| detail.contains(marker.as_str())) =>
        {
            AcpSearchError::refusal(detail.clone())
        }
        Refusal::Fault(fault) => fault_to_error(preset, fault),
        Refusal::NotReady(_) | Refusal::Closed => AcpSearchError::failed(message),
    }
}
