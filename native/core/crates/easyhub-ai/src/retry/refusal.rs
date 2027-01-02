//! Unified provider refusal classification: one pure judgment capturing error kind,
//! blast-radius scope ([`RefusalScope`]), retryability, and aligned retry/reset timing.

use std::time::Duration;
use std::time::SystemTime;

use easyhub_core_api::domain::provider::ErrorKind;
use easyhub_core_api::domain::provider::ProviderError;
use easyhub_core_api::domain::provider::QuotaScope;

use super::classify;
use super::classify::Facts;

/// Blast radius of a provider refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalScope {
    /// Only the single request failed (malformed payload, policy, overflow, transient blip).
    Request,
    /// Only the requested model (or its model-specific bucket) is refused; unrelated models on the
    /// same account remain usable.
    Model,
    /// The entire account/credential is refused (auth expired, suspended, billing disabled, plan-wide quota).
    Account,
}

/// Single unified judgment of a provider refusal, combining classification, scope, retryability,
/// and consistent retry/reset timing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefusalJudgment {
    pub kind: ErrorKind,
    pub scope: RefusalScope,
    pub retryable: bool,
    pub retry_after: Option<Duration>,
    pub reset_at: Option<SystemTime>,
    pub quota_scope: Option<QuotaScope>,
}

fn normalized_code(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    Some(lower.strip_prefix("error_").unwrap_or(&lower).to_owned())
}

/// Error codes proving an account-wide block or credential invalidation across every model.
pub fn is_account_wide_code(code: &str) -> bool {
    matches!(
        code,
        "api_key_service_blocked"
            | "api_key_invalid"
            | "api_key_expired"
            | "api_key_http_referrer_blocked"
            | "api_key_ip_address_blocked"
            | "service_disabled"
            | "validation_required"
            | "suspicious_usage_blocked"
            | "account_closed"
            | "account_blocked"
            | "account_disabled"
            | "account_suspended"
            | "consumer_suspended"
            | "consumer_invalid"
            | "project_deleted"
            | "tos_violation"
            | "organization_disabled"
            | "workspace_disabled"
            | "subscription_required"
            | "subscription_inactive"
            | "billing_disabled"
            | "billing_not_active"
            | "billing_hard_limit_reached"
            | "insufficient_g1_credits_balance"
            | "user_project_denied"
            | "iam_permission_denied"
    )
}

/// Error codes proving a model-specific entitlement or availability refusal.
pub fn is_model_entitlement_code(code: &str) -> bool {
    matches!(
        code,
        "not_high_enough_permissions"
            | "pro_user_only"
            | "model_blocked"
            | "usage_not_included"
            | "model_access_denied"
            | "model_not_allowed"
            | "model_not_found"
            | "model_not_supported"
            | "vertex_model_not_enabled"
            | "location_not_supported"
            | "plan_required"
            | "tier_required"
            | "entitlement_required"
            | "insufficient_tier"
    )
}

/// Aligns `retry_after` and `reset_at` around `now` so callers reading either field see consistent timing.
fn align_timing(retry_after: Option<Duration>, reset_at: Option<SystemTime>, now: SystemTime) -> (Option<Duration>, Option<SystemTime>) {
    let retry_after = retry_after.filter(|d| !d.is_zero());
    let reset_at = reset_at.filter(|at| *at > now);
    match (retry_after, reset_at) {
        (Some(delay), Some(at)) => (Some(delay), Some(at)),
        (Some(delay), None) => (Some(delay), now.checked_add(delay)),
        (None, Some(at)) => (at.duration_since(now).ok().filter(|d| !d.is_zero()), Some(at)),
        (None, None) => (None, None),
    }
}

fn determine_scope(
    kind: ErrorKind,
    status: Option<u16>,
    code: Option<&str>,
    quota_scope: Option<QuotaScope>,
    reauth_required: bool,
    account_blocked: bool,
    account_quota_exhausted: bool,
) -> RefusalScope {
    if reauth_required || account_blocked || account_quota_exhausted {
        return RefusalScope::Account;
    }
    if let Some(code) = code {
        if is_account_wide_code(code) {
            return RefusalScope::Account;
        }
        if is_model_entitlement_code(code) {
            return RefusalScope::Model;
        }
    }
    match kind {
        ErrorKind::Auth | ErrorKind::Billing => RefusalScope::Account,
        ErrorKind::Permission => {
            if status == Some(401) {
                RefusalScope::Account
            } else {
                RefusalScope::Model
            }
        }
        ErrorKind::Entitlement => RefusalScope::Model,
        ErrorKind::QuotaExhausted => match quota_scope {
            Some(QuotaScope::Plan) => RefusalScope::Account,
            Some(QuotaScope::Day | QuotaScope::Minute) | None => RefusalScope::Model,
        },
        ErrorKind::RateLimited | ErrorKind::Overloaded | ErrorKind::ServiceTierUnavailable => RefusalScope::Model,
        ErrorKind::InvalidRequest
        | ErrorKind::ContextOverflow
        | ErrorKind::RequestTooLarge
        | ErrorKind::ImageRejected
        | ErrorKind::Policy
        | ErrorKind::ReplayRejected
        | ErrorKind::ToolSchemaRejected
        | ErrorKind::Transient
        | ErrorKind::Unknown => {
            if status == Some(401) {
                RefusalScope::Account
            } else {
                RefusalScope::Request
            }
        }
    }
}

fn is_retryable_kind(kind: ErrorKind, should_retry: Option<bool>) -> bool {
    if should_retry == Some(false) {
        return false;
    }
    matches!(kind, ErrorKind::RateLimited | ErrorKind::Overloaded | ErrorKind::Transient)
}

/// Classifies raw response facts into a single [`RefusalJudgment`] capturing kind, scope,
/// retryability, and aligned retry/reset timing.
pub fn classify_refusal(facts: &Facts<'_>, reset_at: Option<SystemTime>, now: SystemTime) -> RefusalJudgment {
    let kind = classify::kind_of(facts);
    let code = normalized_code(facts.gateway_error_type.or(facts.code));
    let scope = determine_scope(kind, facts.status, code.as_deref(), facts.quota_scope, facts.reauth_required, false, facts.account_quota_exhausted);
    let retryable = is_retryable_kind(kind, None);
    let (retry_after, reset_at) = align_timing(facts.retry_after, reset_at, now);
    RefusalJudgment { kind, scope, retryable, retry_after, reset_at, quota_scope: facts.quota_scope }
}

/// Produces the unified [`RefusalJudgment`] for an already-constructed [`ProviderError`].
pub fn judge_provider_error(error: &ProviderError, now: SystemTime) -> RefusalJudgment {
    let code = normalized_code(error.code.as_deref());
    let account_blocked = error.account_blocked || error.verification_url.is_some();
    let scope = determine_scope(error.kind, error.status, code.as_deref(), error.quota_scope, error.reauth_required, account_blocked, false);
    let retryable = is_retryable_kind(error.kind, error.should_retry);
    let (retry_after, reset_at) = align_timing(error.retry_after, error.reset_at, now);
    RefusalJudgment { kind: error.kind, scope, retryable, retry_after, reset_at, quota_scope: error.quota_scope }
}

#[cfg(test)]
mod tests {
    use easyhub_core_api::domain::provider::DeliveryState;

    use super::*;

    #[test]
    fn unified_refusal_classifies_scope_retryability_and_aligned_timing() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);

        // Per-model rate limit with retry_after derives reset_at and scopes strictly to Model.
        let rl = classify_refusal(
            &Facts { status: Some(429), code: Some("rate_limit_exceeded"), retry_after: Some(Duration::from_secs(12)), ..Facts::default() },
            None,
            now,
        );
        assert_eq!(rl.kind, ErrorKind::RateLimited);
        assert_eq!(rl.scope, RefusalScope::Model);
        assert!(rl.retryable);
        assert_eq!(rl.retry_after, Some(Duration::from_secs(12)));
        assert_eq!(rl.reset_at, Some(now + Duration::from_secs(12)));

        // Non-retryable account-wide Google rejection fails fast with Account scope.
        let suspended = classify_refusal(&Facts { status: Some(403), code: Some("CONSUMER_SUSPENDED"), ..Facts::default() }, None, now);
        assert_eq!(suspended.kind, ErrorKind::Permission);
        assert_eq!(suspended.scope, RefusalScope::Account);
        assert!(!suspended.retryable);

        // Model entitlement refusal scopes to Model without blocking unrelated models on the account.
        let mut ent = ProviderError::new(ErrorKind::Permission, DeliveryState::Accepted);
        ent.status = Some(403);
        ent.code = Some("model_not_allowed".into());
        let ent_j = judge_provider_error(&ent, now);
        assert_eq!(ent_j.scope, RefusalScope::Model);
        assert!(!ent_j.retryable);

        // ProviderError with reset_at only derives retry_after relative to now.
        let mut quota = ProviderError::new(ErrorKind::QuotaExhausted, DeliveryState::Accepted);
        quota.status = Some(429);
        quota.quota_scope = Some(QuotaScope::Day);
        quota.reset_at = Some(now + Duration::from_secs(3_600));
        let qj = judge_provider_error(&quota, now);
        assert_eq!(qj.scope, RefusalScope::Model);
        assert!(!qj.retryable);
        assert_eq!(qj.retry_after, Some(Duration::from_secs(3_600)));
        assert_eq!(qj.reset_at, Some(now + Duration::from_secs(3_600)));
    }
}
