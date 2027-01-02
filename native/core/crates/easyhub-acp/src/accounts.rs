//! Multi-account Google `agy acp` management, isolated file token storage, per-account quota
//! tracking (separating specialized 7-day buckets such as 7D Argon from general 7-day windows),
//! automatic switching policies (`switch_at_limit`, `most_headroom_first`, `manual`), per-model
//! account pins, per-account usage caps, and live quota refill unblocking.

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;

use easyhub_core_api::domain::common::AbsPath;
use serde_json::Value;
use serde_json::json;

use crate::files::TextFiles;

// WHY: Force file-backed token storage for `agy acp` and `agy_acp_server` instead of macOS login Keychain to prevent Keychain prompt loops and cross-account collisions.
pub const FORCE_FILE_STORAGE_ENV: &str = "AGY_ACP_FORCE_FILE_STORAGE";
// WHY: Isolated home directory environment variable honored by Antigravity ACP binaries.
pub const GEMINI_HOME_ENV: &str = "GEMINI_HOME";
// WHY: Per-account CLI configuration directory override so accounts never share config files.
pub const AGY_CONFIG_DIR_ENV: &str = "AGY_CONFIG_DIR";
// WHY: Per-account token file override keeping credentials isolated on disk per account.
pub const AGY_TOKEN_FILE_ENV: &str = "AGY_TOKEN_FILE";
// WHY: Cap the number of configured ACP accounts per preset (Fail-Closed).
pub const MAX_ACP_ACCOUNTS: usize = 32;
// WHY: Cap serialized multi-account store JSON at 512 KiB before parsing (Fail-Closed).
pub const MAX_ACCOUNT_JSON_BYTES: usize = 512 * 1024;
// WHY: Bound account identifiers so they stay safe as directory names without path traversal.
const MAX_ACCOUNT_ID_LEN: usize = 64;
// WHY: Bound stored quota windows per account reading.
const MAX_WINDOWS_PER_ACCOUNT: usize = 64;
// WHY: Bound active blocks retained per account.
const MAX_BLOCKS_PER_ACCOUNT: usize = 64;

/// Automatic switching strategy across multiple ACP accounts of a preset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SwitchingPolicy {
    /// Stay on the current account until it reaches its quota limit or configured usage cap, then switch.
    #[default]
    SwitchAtLimit,
    /// Prefer whichever eligible account currently has the most remaining headroom for the requested model.
    MostHeadroomFirst,
    /// Stay strictly on the manually selected account; stop at its cap or limit without auto-switching.
    Manual,
}

impl SwitchingPolicy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SwitchAtLimit => "switch_at_limit",
            Self::MostHeadroomFirst => "most_headroom_first",
            Self::Manual => "manual",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "switch_at_limit" => Some(Self::SwitchAtLimit),
            "most_headroom_first" => Some(Self::MostHeadroomFirst),
            "manual" => Some(Self::Manual),
            _ => None,
        }
    }
}

/// Validates an account id for safe use in isolated directory paths (`[a-z0-9_-]`, 1..=64 bytes).
pub fn is_valid_account_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    (1..=MAX_ACCOUNT_ID_LEN).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes.iter().all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Isolated on-disk directory layout for one ACP account under `<data_dir>/accounts/<preset_id>/<account_id>/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountStoragePaths {
    pub home_dir: PathBuf,
    pub config_dir: PathBuf,
    pub config_file: PathBuf,
    pub token_file: PathBuf,
}

impl AccountStoragePaths {
    /// Computes isolated file paths for `account_id` under `data_dir` for `preset_id`.
    /// Returns `None` if either identifier fails path-safety validation.
    pub fn for_account(data_dir: &Path, preset_id: &str, account_id: &str) -> Option<Self> {
        if !is_valid_account_id(preset_id) || !is_valid_account_id(account_id) {
            return None;
        }
        let home_dir = data_dir.join("accounts").join(preset_id).join(account_id);
        let config_dir = home_dir.join("antigravity-acp");
        let config_file = config_dir.join("settings.json");
        let token_file = config_dir.join("acp_token.json");
        Some(Self { home_dir, config_dir, config_file, token_file })
    }

    /// Pre-creates `home_dir` and `config_dir` with owner-only (`0o700` on Unix) permissions so
    /// per-account token/config files are never stored in world-readable directories.
    pub async fn ensure_private_dirs(&self, files: &dyn TextFiles) -> Result<(), String> {
        let Some(home) = AbsPath::new(self.home_dir.clone()) else {
            return Err("invalid ACP account home path".to_owned());
        };
        let Some(config) = AbsPath::new(self.config_dir.clone()) else {
            return Err("invalid ACP account config path".to_owned());
        };
        files.make_private_folder(home).await?;
        files.make_private_folder(config).await?;
        Ok(())
    }

    /// Writes `token_json` to the isolated per-account token file with owner-only (`0o600`) permissions.
    pub async fn write_token_file(&self, files: &dyn TextFiles, token_json: String) -> Result<(), String> {
        self.ensure_private_dirs(files).await?;
        let Some(token) = AbsPath::new(self.token_file.clone()) else {
            return Err("invalid ACP token file path".to_owned());
        };
        files.replace_private(token, token_json).await
    }

    /// Environment overrides forcing isolated file-based token storage (never macOS login Keychain).
    pub fn env_vars(&self) -> Vec<(String, String)> {
        vec![
            (FORCE_FILE_STORAGE_ENV.to_owned(), "1".to_owned()),
            (GEMINI_HOME_ENV.to_owned(), self.home_dir.to_string_lossy().into_owned()),
            (AGY_CONFIG_DIR_ENV.to_owned(), self.config_dir.to_string_lossy().into_owned()),
            (AGY_TOKEN_FILE_ENV.to_owned(), self.token_file.to_string_lossy().into_owned()),
        ]
    }
}

/// One normalized quota window for an account, preserving model inclusion/exclusion scopes
/// (e.g., `7D Argon` scoped to `["argon"]`, general `7D` scoped to `["gemini"]` except `["argon"]`).
#[derive(Clone, Debug, PartialEq)]
pub struct QuotaBucketWindow {
    pub label: String,
    pub used_pct: f64,
    pub reset_at_ms: Option<i64>,
    pub models: Option<Vec<String>>,
    pub except: Option<Vec<String>>,
    pub bucket_id: Option<String>,
}

impl QuotaBucketWindow {
    /// Whether this quota window applies to `model` (separator-bounded token matching).
    pub fn applies_to_model(&self, model: &str) -> bool {
        let model = model.trim();
        if self.models.is_none() && self.except.is_none() {
            return true;
        }
        if model.is_empty() {
            return false;
        }
        if let Some(models) = &self.models {
            if models.is_empty() {
                return false;
            }
            if !names_any_token(model, models) {
                return false;
            }
        }
        if let Some(except) = &self.except
            && !except.is_empty()
            && names_any_token(model, except)
        {
            return false;
        }
        true
    }

    pub fn from_report_window(value: &Value) -> Option<Self> {
        let label = value.get("label")?.as_str()?.trim().to_owned();
        if label.is_empty() {
            return None;
        }
        let used_pct = value.get("usedPct")?.as_f64().filter(|v| v.is_finite())?.clamp(0.0, 100.0);
        let reset_at_ms = value.get("resetAt").and_then(Value::as_f64).filter(|v| v.is_finite() && *v > 0.0).map(|v| v.round() as i64);
        let str_list =
            |key: &str| value.get(key).and_then(Value::as_array).map(|items| items.iter().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>());
        let bucket_id = value.get("bucketId").or_else(|| value.get("limit")).and_then(Value::as_str).map(str::to_owned);
        Some(Self { label, used_pct, reset_at_ms, models: str_list("models"), except: str_list("except"), bucket_id })
    }

    pub fn to_json(&self) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("label".into(), json!(self.label));
        obj.insert("usedPct".into(), json!(self.used_pct));
        if let Some(reset) = self.reset_at_ms {
            obj.insert("resetAt".into(), json!(reset));
        }
        if let Some(models) = &self.models {
            obj.insert("models".into(), json!(models));
        }
        if let Some(except) = &self.except {
            obj.insert("except".into(), json!(except));
        }
        if let Some(bucket_id) = &self.bucket_id {
            obj.insert("bucketId".into(), json!(bucket_id));
        }
        Value::Object(obj)
    }
}

fn strip_effort_tier(model: &str) -> &str {
    for tier in ["-low", "-medium", "-high", "-xhigh"] {
        if let Some(base) = model.strip_suffix(tier)
            && !base.is_empty()
        {
            return base;
        }
    }
    model
}

fn same_base_model(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || strip_effort_tier(a).eq_ignore_ascii_case(strip_effort_tier(b))
}

fn is_token_separator(c: char) -> bool {
    matches!(c, '-' | '_' | '/' | '.' | '@')
}

fn names_any_token(model: &str, tokens: &[String]) -> bool {
    let id = model.to_ascii_lowercase();
    tokens.iter().any(|token| {
        let token = token.to_ascii_lowercase();
        if token.is_empty() {
            return false;
        }
        id.char_indices().any(|(at, _)| {
            id[at..].starts_with(&token) && {
                let before = id[..at].chars().next_back();
                let after = id[at + token.len()..].chars().next();
                before.is_none_or(is_token_separator) && after.is_none_or(is_token_separator)
            }
        })
    })
}

/// Latest usage reading captured for an account.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccountUsage {
    pub windows: Vec<QuotaBucketWindow>,
    pub checked_at_ms: i64,
}

/// Active refusal/quota block held on an account (optionally scoped to a model or quota bucket).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelBlock {
    pub model: Option<String>,
    pub bucket_label: Option<String>,
    pub blocked_at_ms: i64,
    pub blocked_until_ms: i64,
    pub is_auth: bool,
    pub reason: String,
}

impl ModelBlock {
    pub fn quota(model: Option<String>, bucket_label: Option<String>, blocked_at_ms: i64, blocked_until_ms: i64, reason: impl Into<String>) -> Self {
        Self { model, bucket_label, blocked_at_ms, blocked_until_ms, is_auth: false, reason: reason.into() }
    }

    /// Creates a per-model rate-limit cooldown block resting ONLY `model` (never unrelated models
    /// on the same account).
    pub fn rate_limit(model: impl Into<String>, blocked_at_ms: i64, blocked_until_ms: i64, reason: impl Into<String>) -> Self {
        Self { model: Some(model.into()), bucket_label: None, blocked_at_ms, blocked_until_ms, is_auth: false, reason: reason.into() }
    }

    pub fn auth(model: Option<String>, blocked_at_ms: i64, blocked_until_ms: i64, reason: impl Into<String>) -> Self {
        Self { model, bucket_label: None, blocked_at_ms, blocked_until_ms, is_auth: true, reason: reason.into() }
    }

    pub fn is_active(&self, now_ms: i64) -> bool {
        self.blocked_until_ms > now_ms
    }

    /// Whether this block applies to `model` given the account's latest known windows.
    ///
    /// - Account-wide blocks (`model == None`, `bucket_label == None`) apply to every model.
    /// - Bucket-labeled blocks (`bucket_label == Some(...)`) apply to models governed by that bucket.
    /// - Model-scoped blocks (`model == Some(m)`, `bucket_label == None`) rest ONLY that model
    ///   (matching base model ignoring effort tier suffix) rather than globally idling unrelated models.
    pub fn applies_to_model(&self, usage: Option<&AccountUsage>, model: &str) -> bool {
        let model = model.trim();
        if model.is_empty() {
            return true;
        }
        if let Some(label) = self.bucket_label.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(usage) = usage
                && let Some(win) = usage.windows.iter().find(|w| w.label.eq_ignore_ascii_case(label))
            {
                return win.applies_to_model(model);
            }
            if let Some(blocked_model) = self.model.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                return same_base_model(blocked_model, model);
            }
            return true;
        }
        match self.model.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            None => true,
            Some(blocked_model) => same_base_model(blocked_model, model),
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "model": self.model,
            "bucketLabel": self.bucket_label,
            "blockedAtMs": self.blocked_at_ms,
            "blockedUntilMs": self.blocked_until_ms,
            "isAuth": self.is_auth,
            "reason": self.reason,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        Some(Self {
            model: value.get("model").and_then(Value::as_str).map(str::to_owned),
            bucket_label: value.get("bucketLabel").and_then(Value::as_str).map(str::to_owned),
            blocked_at_ms: value.get("blockedAtMs").and_then(Value::as_i64).unwrap_or(0),
            blocked_until_ms: value.get("blockedUntilMs")?.as_i64()?,
            is_auth: value.get("isAuth").and_then(Value::as_bool).unwrap_or(false),
            reason: value.get("reason").and_then(Value::as_str).unwrap_or_default().to_owned(),
        })
    }
}

/// One configured ACP account in a preset's pool.
#[derive(Clone, Debug, PartialEq)]
pub struct AccountProfile {
    pub id: String,
    pub label: String,
    pub email: Option<String>,
    pub enabled: bool,
    /// Optional usage ceiling in percent (`0.0..=100.0`). When any applicable quota window reaches
    /// `>= usage_cap_pct`, the account has reached its cap.
    pub usage_cap_pct: Option<f64>,
    pub usage: Option<AccountUsage>,
    pub blocks: Vec<ModelBlock>,
}

impl AccountProfile {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self { id: id.into(), label: label.into(), email: None, enabled: true, usage_cap_pct: None, usage: None, blocks: Vec::new() }
    }

    /// Maximum `used_pct` across all active quota windows applicable to `model`.
    pub fn max_used_pct_for(&self, model: &str, now_ms: i64) -> Option<f64> {
        let usage = self.usage.as_ref()?;
        usage
            .windows
            .iter()
            .filter(|w| w.applies_to_model(model))
            .filter(|w| w.reset_at_ms.is_none_or(|reset| reset > now_ms))
            .map(|w| w.used_pct)
            .fold(None, |acc: Option<f64>, used| Some(acc.map_or(used, |m| m.max(used))))
    }

    /// Effective ceiling for `model`: `min(100.0, usage_cap_pct)` if a cap is configured, else `100.0`.
    pub fn effective_cap_pct(&self) -> f64 {
        self.usage_cap_pct.filter(|v| v.is_finite()).map_or(100.0, |cap| cap.clamp(0.0, 100.0))
    }

    /// Remaining headroom below the account's effective cap for `model`, or `None` if unmeasured.
    pub fn headroom_pct_for(&self, model: &str, now_ms: i64) -> Option<f64> {
        let used = self.max_used_pct_for(model, now_ms)?;
        Some((self.effective_cap_pct() - used).max(0.0))
    }

    /// Returns `Some((cap_pct, used_pct))` if the account has reached its configured usage cap (< 100%).
    pub fn cap_reached_for(&self, model: &str, now_ms: i64) -> Option<(f64, f64)> {
        let cap = self.usage_cap_pct.filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 100.0))?;
        let used = self.max_used_pct_for(model, now_ms)?;
        (used >= cap).then_some((cap, used))
    }

    /// Returns the active block holding `model`, if any.
    pub fn active_block_for(&self, model: &str, now_ms: i64) -> Option<&ModelBlock> {
        self.blocks.iter().filter(|b| b.is_active(now_ms) && b.applies_to_model(self.usage.as_ref(), model)).max_by_key(|b| b.blocked_until_ms)
    }

    /// Whether any applicable quota window is at 100% with a future (or unspecified) reset.
    pub fn quota_window_exhausted_for(&self, model: &str, now_ms: i64) -> Option<Option<i64>> {
        let usage = self.usage.as_ref()?;
        let exhausted: Vec<&QuotaBucketWindow> =
            usage.windows.iter().filter(|w| w.applies_to_model(model) && w.used_pct >= 100.0 && w.reset_at_ms.is_none_or(|reset| reset > now_ms)).collect();
        if exhausted.is_empty() {
            return None;
        }
        let latest_reset = exhausted.iter().filter_map(|w| w.reset_at_ms).max();
        Some(latest_reset)
    }

    /// Whether this account can currently serve `model` (enabled, unblocked, not exhausted, below cap).
    pub fn is_eligible_for(&self, model: &str, now_ms: i64) -> bool {
        self.enabled
            && self.active_block_for(model, now_ms).is_none()
            && self.quota_window_exhausted_for(model, now_ms).is_none()
            && self.cap_reached_for(model, now_ms).is_none()
    }

    /// Earliest known reset timestamp for `model` when blocked or exhausted.
    pub fn reset_at_for(&self, model: &str, now_ms: i64) -> Option<i64> {
        let block_reset = self.active_block_for(model, now_ms).map(|b| b.blocked_until_ms);
        let window_reset = self.quota_window_exhausted_for(model, now_ms).flatten();
        match (block_reset, window_reset) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        }
    }
}

/// Outcome of reconciling live usage readings against active blocks (Quota Refill Unblocking).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RefillUnblockResult {
    pub cleared_blocks: Vec<ModelBlock>,
    pub remaining_blocks: Vec<ModelBlock>,
}

/// Result of selecting an account for a turn on a model.
#[derive(Clone, Debug, PartialEq)]
pub enum AccountSelection {
    Selected {
        account_id: String,
        pinned: bool,
        switched_from: Option<String>,
        headroom_pct: Option<f64>,
    },
    /// A pinned or manually selected account hit its usage cap and MUST NOT silently auto-switch.
    StoppedAtCap {
        account_id: String,
        cap_pct: f64,
        used_pct: f64,
        pinned_or_manual: bool,
    },
    /// A pinned or manually selected account is currently blocked or quota-exhausted.
    Blocked {
        account_id: String,
        reset_at_ms: Option<i64>,
        reason: String,
    },
    /// Every enabled account in the pool is blocked, exhausted, or at its usage cap.
    AllExhausted {
        reset_at_ms: Option<i64>,
    },
    /// No enabled accounts are configured in the pool.
    NoAccounts,
}

/// Multi-account pool for one ACP preset (e.g., `antigravity-cli` or `antigravity`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccountPool {
    pub policy: SwitchingPolicy,
    pub selected_account_id: Option<String>,
    /// Per-model account pins (`model_id` -> `account_id`). Pinned models never silently auto-switch.
    pub model_pins: HashMap<String, String>,
    pub accounts: Vec<AccountProfile>,
}

impl AccountPool {
    pub fn account(&self, id: &str) -> Option<&AccountProfile> {
        self.accounts.iter().find(|a| a.id == id)
    }

    pub fn account_mut(&mut self, id: &str) -> Option<&mut AccountProfile> {
        self.accounts.iter_mut().find(|a| a.id == id)
    }

    /// Adds or replaces an account profile, enforcing [`is_valid_account_id`] and [`MAX_ACP_ACCOUNTS`].
    pub fn upsert_account(&mut self, profile: AccountProfile) -> Result<(), String> {
        if !is_valid_account_id(&profile.id) {
            return Err(format!("invalid ACP account id {:?}", profile.id));
        }
        if let Some(existing) = self.account_mut(&profile.id) {
            *existing = profile;
            return Ok(());
        }
        if self.accounts.len() >= MAX_ACP_ACCOUNTS {
            return Err(format!("ACP account pool exceeds maximum of {MAX_ACP_ACCOUNTS} accounts"));
        }
        if self.selected_account_id.is_none() {
            self.selected_account_id = Some(profile.id.clone());
        }
        self.accounts.push(profile);
        Ok(())
    }

    /// Pins `model` to `account_id` (passing `None` removes the pin).
    pub fn pin_model(&mut self, model: impl Into<String>, account_id: Option<String>) -> Result<(), String> {
        let model = model.into().trim().to_owned();
        if model.is_empty() {
            return Err("model id must not be empty".to_owned());
        }
        match account_id {
            Some(id) => {
                if !is_valid_account_id(&id) || self.account(&id).is_none() {
                    return Err(format!("cannot pin {model} to unknown account {id:?}"));
                }
                self.model_pins.insert(model, id);
            }
            None => {
                self.model_pins.remove(&model);
            }
        }
        Ok(())
    }

    /// Resolves a per-model pin for `model`, checking both exact id and base model without effort tier suffix.
    pub fn pinned_account_for(&self, model: &str) -> Option<&str> {
        if let Some(id) = self.model_pins.get(model) {
            return Some(id.as_str());
        }
        for tier in ["-low", "-medium", "-high", "-xhigh"] {
            if let Some(base) = model.strip_suffix(tier)
                && let Some(id) = self.model_pins.get(base)
            {
                return Some(id.as_str());
            }
        }
        None
    }

    /// Records a refusal/quota block on `account_id`.
    pub fn record_block(&mut self, account_id: &str, block: ModelBlock) -> bool {
        let Some(account) = self.account_mut(account_id) else {
            return false;
        };
        if account.blocks.len() >= MAX_BLOCKS_PER_ACCOUNT {
            account.blocks.remove(0);
        }
        account.blocks.push(block);
        true
    }

    /// Applies a unified [`easyhub_ai::retry::RefusalJudgment`] to `account_id`:
    /// - [`easyhub_ai::retry::RefusalScope::Account`] rests the whole account (auth or quota).
    /// - [`easyhub_ai::retry::RefusalScope::Model`] rests ONLY `model` (per-model cooldown).
    /// - [`easyhub_ai::retry::RefusalScope::Request`] records no account/model block.
    pub fn record_refusal_judgment(
        &mut self,
        account_id: &str,
        model: &str,
        judgment: easyhub_ai::retry::RefusalJudgment,
        now_ms: i64,
        default_cooldown_ms: i64,
        reason: impl Into<String>,
    ) -> bool {
        use easyhub_ai::retry::RefusalScope;
        let blocked_until_ms = judgment
            .reset_at
            .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .filter(|&at| at > now_ms)
            .or_else(|| judgment.retry_after.map(|d| now_ms.saturating_add(d.as_millis() as i64)))
            .unwrap_or_else(|| now_ms.saturating_add(default_cooldown_ms.max(1_000)));
        let is_auth = matches!(judgment.kind, easyhub_core_api::domain::provider::ErrorKind::Auth | easyhub_core_api::domain::provider::ErrorKind::Permission);
        let block = match judgment.scope {
            RefusalScope::Request => return false,
            RefusalScope::Model => {
                if is_auth {
                    ModelBlock::auth(Some(model.to_owned()), now_ms, blocked_until_ms, reason)
                } else {
                    ModelBlock::rate_limit(model, now_ms, blocked_until_ms, reason)
                }
            }
            RefusalScope::Account => {
                if is_auth {
                    ModelBlock::auth(None, now_ms, blocked_until_ms, reason)
                } else {
                    ModelBlock::quota(None, None, now_ms, blocked_until_ms, reason)
                }
            }
        };
        self.record_block(account_id, block)
    }

    /// Updates `account_id` with a live `/usage` report (`command.data` or gateway summary) and
    /// immediately clears any quota block whose refusing window has refilled inside its cycle
    /// (instead of staying blocked until a stale multi-day reset timestamp).
    pub fn record_live_usage_report(&mut self, account_id: &str, report: &Value, now_ms: i64) -> Option<RefillUnblockResult> {
        let windows: Vec<QuotaBucketWindow> =
            crate::agents::report_windows(report).iter().filter_map(QuotaBucketWindow::from_report_window).take(MAX_WINDOWS_PER_ACCOUNT).collect();
        self.record_live_usage_windows(account_id, windows, now_ms)
    }

    /// Updates `account_id` with parsed live quota windows and unblocks any quota blocks whose
    /// applicable live window(s) now show refilled headroom below both 100% and `usage_cap_pct`.
    pub fn record_live_usage_windows(&mut self, account_id: &str, windows: Vec<QuotaBucketWindow>, now_ms: i64) -> Option<RefillUnblockResult> {
        let account = self.account_mut(account_id)?;
        let cap = account.effective_cap_pct();
        let new_usage = AccountUsage { windows, checked_at_ms: now_ms };
        let prior_blocks = std::mem::take(&mut account.blocks);
        let mut cleared_blocks = Vec::new();
        let mut remaining_blocks = Vec::new();

        for block in prior_blocks {
            // Drop naturally expired blocks.
            if !block.is_active(now_ms) {
                cleared_blocks.push(block);
                continue;
            }
            // Auth blocks are never cleared by quota usage readings.
            if block.is_auth {
                remaining_blocks.push(block);
                continue;
            }
            let matching_windows: Vec<&QuotaBucketWindow> = if let Some(label) = block.bucket_label.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                new_usage
                    .windows
                    .iter()
                    .filter(|w| w.label.eq_ignore_ascii_case(label) || w.bucket_id.as_deref().is_some_and(|id| id.eq_ignore_ascii_case(label)))
                    .collect()
            } else if let Some(model) = block.model.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                new_usage.windows.iter().filter(|w| w.applies_to_model(model)).collect()
            } else {
                new_usage.windows.iter().collect()
            };
            // Live reading shows the refusing window(s) refilled inside the cycle: every applicable
            // window has room (< 100.0 and < account cap) and the reading was taken at or after the block.
            let refilled =
                !matching_windows.is_empty() && now_ms >= block.blocked_at_ms && matching_windows.iter().all(|w| w.used_pct < 100.0 && w.used_pct < cap);
            if refilled {
                cleared_blocks.push(block);
            } else {
                remaining_blocks.push(block);
            }
        }

        account.usage = Some(new_usage);
        account.blocks = remaining_blocks.clone();
        Some(RefillUnblockResult { cleared_blocks, remaining_blocks })
    }

    /// Chooses the account to serve `model` at `now_ms`, honoring pins, manual selection, usage caps,
    /// and the active switching policy (`switch_at_limit` vs `most_headroom_first`).
    pub fn select(&self, model: &str, session_account_id: Option<&str>, now_ms: i64) -> AccountSelection {
        let enabled: Vec<&AccountProfile> = self.accounts.iter().filter(|a| a.enabled).collect();
        if enabled.is_empty() {
            return AccountSelection::NoAccounts;
        }

        // 1. Per-model pin takes absolute precedence and must never silently auto-switch.
        if let Some(pinned_id) = self.pinned_account_for(model) {
            let Some(account) = enabled.iter().copied().find(|a| a.id == pinned_id) else {
                return AccountSelection::Blocked {
                    account_id: pinned_id.to_owned(),
                    reset_at_ms: None,
                    reason: format!("Pinned account \"{pinned_id}\" is disabled or missing."),
                };
            };
            return Self::select_pinned_or_manual(account, model, now_ms, true);
        }

        // 2. Manual policy stays strictly on the manually selected account and stops at its cap.
        match self.policy {
            SwitchingPolicy::Manual => {
                let selected =
                    self.selected_account_id.as_deref().and_then(|id| enabled.iter().copied().find(|a| a.id == id)).or_else(|| enabled.first().copied());
                match selected {
                    Some(account) => Self::select_pinned_or_manual(account, model, now_ms, false),
                    None => AccountSelection::NoAccounts,
                }
            }
            SwitchingPolicy::SwitchAtLimit => {
                let preferred_id = session_account_id.or(self.selected_account_id.as_deref());
                if let Some(pref) = preferred_id.and_then(|id| enabled.iter().copied().find(|a| a.id == id))
                    && pref.is_eligible_for(model, now_ms)
                {
                    return AccountSelection::Selected {
                        account_id: pref.id.clone(),
                        pinned: false,
                        switched_from: None,
                        headroom_pct: pref.headroom_pct_for(model, now_ms),
                    };
                }
                let eligible: Vec<&AccountProfile> = enabled.iter().copied().filter(|a| a.is_eligible_for(model, now_ms)).collect();
                if let Some(best) = Self::pick_most_headroom(&eligible, model, now_ms) {
                    let switched_from = preferred_id.filter(|id| *id != best.id.as_str()).map(str::to_owned);
                    return AccountSelection::Selected {
                        account_id: best.id.clone(),
                        pinned: false,
                        switched_from,
                        headroom_pct: best.headroom_pct_for(model, now_ms),
                    };
                }
                let earliest_reset = enabled.iter().filter_map(|a| a.reset_at_for(model, now_ms)).min();
                AccountSelection::AllExhausted { reset_at_ms: earliest_reset }
            }
            SwitchingPolicy::MostHeadroomFirst => {
                let eligible: Vec<&AccountProfile> = enabled.iter().copied().filter(|a| a.is_eligible_for(model, now_ms)).collect();
                if let Some(best) = Self::pick_most_headroom(&eligible, model, now_ms) {
                    let previous = session_account_id.or(self.selected_account_id.as_deref());
                    let switched_from = previous.filter(|id| *id != best.id.as_str()).map(str::to_owned);
                    return AccountSelection::Selected {
                        account_id: best.id.clone(),
                        pinned: false,
                        switched_from,
                        headroom_pct: best.headroom_pct_for(model, now_ms),
                    };
                }
                let earliest_reset = enabled.iter().filter_map(|a| a.reset_at_for(model, now_ms)).min();
                AccountSelection::AllExhausted { reset_at_ms: earliest_reset }
            }
        }
    }

    fn select_pinned_or_manual(account: &AccountProfile, model: &str, now_ms: i64, pinned: bool) -> AccountSelection {
        if let Some(block) = account.active_block_for(model, now_ms) {
            return AccountSelection::Blocked { account_id: account.id.clone(), reset_at_ms: Some(block.blocked_until_ms), reason: block.reason.clone() };
        }
        if let Some(reset_at_ms) = account.quota_window_exhausted_for(model, now_ms) {
            return AccountSelection::Blocked {
                account_id: account.id.clone(),
                reset_at_ms,
                reason: format!("Account \"{}\" exhausted quota for {model}.", account.label),
            };
        }
        if let Some((cap_pct, used_pct)) = account.cap_reached_for(model, now_ms) {
            return AccountSelection::StoppedAtCap { account_id: account.id.clone(), cap_pct, used_pct, pinned_or_manual: true };
        }
        AccountSelection::Selected { account_id: account.id.clone(), pinned, switched_from: None, headroom_pct: account.headroom_pct_for(model, now_ms) }
    }

    fn pick_most_headroom<'a>(eligible: &[&'a AccountProfile], model: &str, now_ms: i64) -> Option<&'a AccountProfile> {
        if eligible.is_empty() {
            return None;
        }
        if eligible.len() == 1 {
            return Some(eligible[0]);
        }
        let mut best_measured: Option<(usize, f64)> = None;
        for (idx, account) in eligible.iter().enumerate() {
            if let Some(headroom) = account.headroom_pct_for(model, now_ms)
                && best_measured.is_none_or(|(_, best)| headroom > best)
            {
                best_measured = Some((idx, headroom));
            }
        }
        match best_measured {
            Some((idx, _)) => Some(eligible[idx]),
            None => Some(eligible[0]),
        }
    }

    pub fn to_json(&self) -> Value {
        let accounts: Vec<Value> = self
            .accounts
            .iter()
            .map(|a| {
                let usage = a.usage.as_ref().map(|u| {
                    json!({
                        "checkedAtMs": u.checked_at_ms,
                        "windows": u.windows.iter().map(QuotaBucketWindow::to_json).collect::<Vec<_>>(),
                    })
                });
                let blocks: Vec<Value> = a.blocks.iter().map(ModelBlock::to_json).collect();
                json!({
                    "id": a.id,
                    "label": a.label,
                    "email": a.email,
                    "enabled": a.enabled,
                    "usageCapPct": a.usage_cap_pct,
                    "usage": usage,
                    "blocks": blocks,
                })
            })
            .collect();
        json!({
            "policy": self.policy.as_str(),
            "selectedAccountId": self.selected_account_id,
            "modelPins": self.model_pins,
            "accounts": accounts,
        })
    }

    pub fn from_json_bytes(raw: &[u8]) -> Result<Self, String> {
        if raw.len() > MAX_ACCOUNT_JSON_BYTES {
            return Err(format!("ACP account pool exceeds {MAX_ACCOUNT_JSON_BYTES} byte limit"));
        }
        let value: Value = serde_json::from_slice(raw).map_err(|err| format!("invalid ACP account pool JSON: {err}"))?;
        let obj = value.as_object().ok_or_else(|| "ACP account pool JSON must be an object".to_owned())?;
        let policy = obj.get("policy").and_then(Value::as_str).and_then(SwitchingPolicy::parse).unwrap_or_default();
        let selected_account_id = obj.get("selectedAccountId").and_then(Value::as_str).filter(|id| is_valid_account_id(id)).map(str::to_owned);
        let mut model_pins = HashMap::new();
        if let Some(pins) = obj.get("modelPins").and_then(Value::as_object) {
            for (model, acct) in pins {
                if let Some(id) = acct.as_str().filter(|id| is_valid_account_id(id)) {
                    model_pins.insert(model.clone(), id.to_owned());
                }
            }
        }
        let mut accounts = Vec::new();
        if let Some(items) = obj.get("accounts").and_then(Value::as_array) {
            for item in items.iter().take(MAX_ACP_ACCOUNTS) {
                let Some(id) = item.get("id").and_then(Value::as_str).filter(|id| is_valid_account_id(id)) else { continue };
                let label = item.get("label").and_then(Value::as_str).unwrap_or(id).to_owned();
                let email = item.get("email").and_then(Value::as_str).map(str::to_owned);
                let enabled = item.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                let usage_cap_pct = item.get("usageCapPct").and_then(Value::as_f64).filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 100.0));
                let usage = item.get("usage").and_then(Value::as_object).map(|u| AccountUsage {
                    checked_at_ms: u.get("checkedAtMs").and_then(Value::as_i64).unwrap_or(0),
                    windows: u
                        .get("windows")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(QuotaBucketWindow::from_report_window)
                        .take(MAX_WINDOWS_PER_ACCOUNT)
                        .collect(),
                });
                let blocks =
                    item.get("blocks").and_then(Value::as_array).into_iter().flatten().filter_map(ModelBlock::from_json).take(MAX_BLOCKS_PER_ACCOUNT).collect();
                accounts.push(AccountProfile { id: id.to_owned(), label, email, enabled, usage_cap_pct, usage, blocks });
            }
        }
        Ok(Self { policy, selected_account_id, model_pins, accounts })
    }

    pub async fn load_from_files(files: &dyn TextFiles, data_dir: &Path, preset_id: &str) -> Result<Self, String> {
        if !is_valid_account_id(preset_id) {
            return Err(format!("invalid ACP preset id {preset_id:?}"));
        }
        let Some(path) = AbsPath::new(data_dir.join("accounts").join(format!("{preset_id}.json"))) else {
            return Err("invalid accounts path".to_owned());
        };
        let text = files.read(path).await?;
        Self::from_json_bytes(text.as_bytes())
    }

    pub async fn save_to_files(&self, files: &dyn TextFiles, data_dir: &Path, preset_id: &str) -> Result<(), String> {
        if !is_valid_account_id(preset_id) {
            return Err(format!("invalid ACP preset id {preset_id:?}"));
        }
        let Some(path) = AbsPath::new(data_dir.join("accounts").join(format!("{preset_id}.json"))) else {
            return Err("invalid accounts path".to_owned());
        };
        let encoded = self.to_json().to_string();
        if encoded.len() > MAX_ACCOUNT_JSON_BYTES {
            return Err(format!("ACP account pool exceeds {MAX_ACCOUNT_JSON_BYTES} byte limit"));
        }
        files.replace_private(path, encoded).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_700_000_000_000;
    const RESET_LATER: i64 = NOW + 3 * 24 * 60 * 60 * 1000;

    fn report_with_argon(gemini_weekly_left: f64, argon_weekly_left: f64, third_party_left: f64) -> Value {
        json!({
            "groups": [
                {
                    "name": "Gemini Models",
                    "buckets": [
                        { "id": "gemini-5h", "window": "5h", "remaining_fraction": 0.9, "reset_time": "2030-01-01T05:00:00Z" },
                        { "id": "gemini-weekly", "window": "weekly", "remaining_fraction": gemini_weekly_left, "reset_time": "2030-01-08T00:00:00Z" },
                        { "id": "gemini-argon-wtu-weekly", "window": "weekly", "remaining_fraction": argon_weekly_left, "reset_time": "2030-01-08T00:00:00Z" }
                    ]
                },
                {
                    "name": "Claude and GPT models",
                    "buckets": [
                        { "id": "3p-weekly", "window": "weekly", "remaining_fraction": third_party_left, "reset_time": "2030-01-08T00:00:00Z" }
                    ]
                }
            ]
        })
    }

    #[test]
    fn account_storage_forces_file_token_storage_and_isolates_paths() {
        let root = std::env::temp_dir().join("easyhub-acp-test-accounts");
        let a = AccountStoragePaths::for_account(&root, "antigravity-cli", "work").expect("valid account paths");
        let b = AccountStoragePaths::for_account(&root, "antigravity-cli", "personal").expect("valid account paths");
        assert_ne!(a.home_dir, b.home_dir);
        assert_ne!(a.token_file, b.token_file);
        assert_ne!(a.config_file, b.config_file);
        let env_a = a.env_vars();
        assert!(env_a.contains(&(FORCE_FILE_STORAGE_ENV.to_owned(), "1".to_owned())));
        assert!(env_a.iter().any(|(k, v)| k == GEMINI_HOME_ENV && v.contains("work")));
        assert!(env_a.iter().any(|(k, v)| k == AGY_TOKEN_FILE_ENV && v.ends_with("acp_token.json")));
        // Traversal and invalid identifiers fail closed.
        assert!(AccountStoragePaths::for_account(&root, "antigravity-cli", "../escape").is_none());
        assert!(AccountStoragePaths::for_account(&root, "antigravity-cli", "UPPER").is_none());
        assert!(AccountStoragePaths::for_account(&root, "antigravity-cli", "").is_none());
    }

    #[test]
    fn specialized_7d_argon_bucket_is_isolated_from_general_7d_gemini_window() {
        let mut pool = AccountPool::default();
        pool.upsert_account(AccountProfile::new("acct-a", "Account A")).unwrap();
        pool.upsert_account(AccountProfile::new("acct-b", "Account B")).unwrap();

        // Account A exhausted 7D Argon (0% left) while general 7D Gemini still has 80% left.
        pool.record_live_usage_report("acct-a", &report_with_argon(0.8, 0.0, 0.9), NOW);
        // Account B has 70% left on Argon and 40% left on general 7D.
        pool.record_live_usage_report("acct-b", &report_with_argon(0.4, 0.7, 0.9), NOW);

        // Argon model switches to acct-b because acct-a's 7D Argon bucket is exhausted.
        assert_eq!(
            pool.select("gemini-4-argon", Some("acct-a"), NOW),
            AccountSelection::Selected { account_id: "acct-b".into(), pinned: false, switched_from: Some("acct-a".into()), headroom_pct: Some(70.0) }
        );
        // Non-Argon Gemini model stays on acct-a because general 7D still has 80% headroom.
        assert_eq!(
            pool.select("gemini-4-neon", Some("acct-a"), NOW),
            AccountSelection::Selected { account_id: "acct-a".into(), pinned: false, switched_from: None, headroom_pct: Some(80.0) }
        );
    }

    #[test]
    fn switch_at_limit_vs_most_headroom_first_policies_and_pinned_cap_stop() {
        let mut pool = AccountPool { policy: SwitchingPolicy::SwitchAtLimit, selected_account_id: Some("acct-a".into()), ..AccountPool::default() };
        let mut a = AccountProfile::new("acct-a", "A");
        a.usage_cap_pct = Some(80.0);
        let b = AccountProfile::new("acct-b", "B");
        pool.upsert_account(a).unwrap();
        pool.upsert_account(b).unwrap();

        // A at 50% used (below 80% cap), B at 10% used (90% headroom).
        pool.record_live_usage_report("acct-a", &report_with_argon(0.5, 0.5, 0.5), NOW);
        pool.record_live_usage_report("acct-b", &report_with_argon(0.9, 0.9, 0.9), NOW);

        // switch_at_limit stays on acct-a while below its cap.
        assert_eq!(
            pool.select("gemini-4-neon", Some("acct-a"), NOW),
            AccountSelection::Selected { account_id: "acct-a".into(), pinned: false, switched_from: None, headroom_pct: Some(30.0) }
        );

        // most_headroom_first immediately prefers acct-b (90% headroom > 30% headroom).
        pool.policy = SwitchingPolicy::MostHeadroomFirst;
        assert_eq!(
            pool.select("gemini-4-neon", Some("acct-a"), NOW),
            AccountSelection::Selected { account_id: "acct-b".into(), pinned: false, switched_from: Some("acct-a".into()), headroom_pct: Some(90.0) }
        );

        // A reaches its 80% usage cap (20% remaining => 80% used).
        pool.record_live_usage_report("acct-a", &report_with_argon(0.2, 0.2, 0.2), NOW);
        pool.policy = SwitchingPolicy::SwitchAtLimit;
        // Unpinned switch_at_limit switches to acct-b.
        assert_eq!(
            pool.select("gemini-4-neon", Some("acct-a"), NOW),
            AccountSelection::Selected { account_id: "acct-b".into(), pinned: false, switched_from: Some("acct-a".into()), headroom_pct: Some(90.0) }
        );

        // Pin gemini-4-neon to acct-a: MUST stop at its 80% cap without silently auto-switching to acct-b!
        pool.pin_model("gemini-4-neon", Some("acct-a".into())).unwrap();
        assert_eq!(
            pool.select("gemini-4-neon-high", Some("acct-a"), NOW),
            AccountSelection::StoppedAtCap { account_id: "acct-a".into(), cap_pct: 80.0, used_pct: 80.0, pinned_or_manual: true }
        );

        // Manual policy without pin also stops at selected account's cap without silently auto-switching.
        pool.pin_model("gemini-4-neon", None).unwrap();
        pool.policy = SwitchingPolicy::Manual;
        assert_eq!(
            pool.select("gemini-4-neon", None, NOW),
            AccountSelection::StoppedAtCap { account_id: "acct-a".into(), cap_pct: 80.0, used_pct: 80.0, pinned_or_manual: true }
        );
    }

    #[test]
    fn live_usage_refill_unblocks_stale_multi_day_block_immediately_without_clearing_auth_blocks() {
        let mut pool = AccountPool::default();
        pool.upsert_account(AccountProfile::new("acct-a", "A")).unwrap();

        // Record a stale 3-day quota block on gemini-4-neon and an auth block on claude-opus-5-5.
        pool.record_block("acct-a", ModelBlock::quota(Some("gemini-4-neon".into()), Some("7D".into()), NOW, RESET_LATER, "7D quota exhausted"));
        pool.record_block("acct-a", ModelBlock::quota(Some("gemini-4-argon".into()), Some("7D Argon".into()), NOW, RESET_LATER, "7D Argon exhausted"));
        pool.record_block("acct-a", ModelBlock::auth(Some("claude-opus-5-5".into()), NOW, RESET_LATER, "account entitlement disabled"));

        assert!(matches!(pool.select("gemini-4-neon", None, NOW + 1_000), AccountSelection::AllExhausted { .. }));

        // Live usage reading arrives 60s later: general 7D refilled to 40% used (60% left),
        // while 7D Argon is still 100% used (0% left).
        let result = pool.record_live_usage_report("acct-a", &report_with_argon(0.6, 0.0, 0.8), NOW + 60_000).expect("reconciled");
        assert_eq!(result.cleared_blocks.len(), 1);
        assert_eq!(result.cleared_blocks[0].model.as_deref(), Some("gemini-4-neon"));
        // 7D Argon quota block and Claude auth block remain active.
        assert_eq!(result.remaining_blocks.len(), 2);

        // gemini-4-neon is immediately unblocked despite the 3-day reset timestamp!
        assert!(matches!(
            pool.select("gemini-4-neon", None, NOW + 60_000),
            AccountSelection::Selected { ref account_id, .. } if account_id == "acct-a"
        ));
        // gemini-4-argon and claude-opus-5-5 remain blocked.
        assert!(matches!(pool.select("gemini-4-argon", None, NOW + 60_000), AccountSelection::AllExhausted { .. }));
        assert!(matches!(pool.select("claude-opus-5-5", None, NOW + 60_000), AccountSelection::AllExhausted { .. }));
    }

    #[test]
    fn json_roundtrip_and_oversized_payload_fail_closed() {
        let mut pool = AccountPool { policy: SwitchingPolicy::MostHeadroomFirst, selected_account_id: Some("a1".into()), ..AccountPool::default() };
        let mut a1 = AccountProfile::new("a1", "Work");
        a1.usage_cap_pct = Some(75.0);
        pool.upsert_account(a1).unwrap();
        pool.pin_model("gemini-4-neon", Some("a1".into())).unwrap();
        let bytes = pool.to_json().to_string().into_bytes();
        let decoded = AccountPool::from_json_bytes(&bytes).expect("roundtrip");
        assert_eq!(decoded.policy, SwitchingPolicy::MostHeadroomFirst);
        assert_eq!(decoded.pinned_account_for("gemini-4-neon"), Some("a1"));
        assert_eq!(decoded.account("a1").and_then(|a| a.usage_cap_pct), Some(75.0));

        let huge = vec![b' '; MAX_ACCOUNT_JSON_BYTES + 1];
        assert!(AccountPool::from_json_bytes(&huge).is_err());
    }

    #[test]
    fn rate_limited_account_rests_per_model_instead_of_globally_across_unrelated_models() {
        let mut pool = AccountPool::default();
        pool.upsert_account(AccountProfile::new("acct-a", "Account A")).unwrap();
        pool.upsert_account(AccountProfile::new("acct-b", "Account B")).unwrap();

        // Rate-limit acct-a on gemini-4-neon-high without any usage windows yet.
        let cooldown_until = NOW + 60_000;
        assert!(pool.record_block("acct-a", ModelBlock::rate_limit("gemini-4-neon-high", NOW, cooldown_until, "HTTP 429 rate limited")));

        // Same model family/tiers on acct-a rest and route to acct-b.
        assert_eq!(
            pool.select("gemini-4-neon-low", Some("acct-a"), NOW + 5_000),
            AccountSelection::Selected { account_id: "acct-b".into(), pinned: false, switched_from: Some("acct-a".into()), headroom_pct: None }
        );
        // Unrelated models on acct-a remain immediately usable (NOT globally rested)!
        assert_eq!(
            pool.select("claude-sonnet-5-5-high", Some("acct-a"), NOW + 5_000),
            AccountSelection::Selected { account_id: "acct-a".into(), pinned: false, switched_from: None, headroom_pct: None }
        );
        assert_eq!(
            pool.select("gpt-oss-120b", Some("acct-a"), NOW + 5_000),
            AccountSelection::Selected { account_id: "acct-a".into(), pinned: false, switched_from: None, headroom_pct: None }
        );
    }
}
