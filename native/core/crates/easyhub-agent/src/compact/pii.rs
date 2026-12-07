//! Opt-in deterministic HMAC PII masking for model-bound wire messages and compaction boundaries.
//!
//! Design reference: DeerFlow `pii_redaction_middleware.py` (MIT; see `NOTICE.md`).
//! Clean-room Rust implementation preserving EasyHub's live transcript immutability invariant:
//! raw past turns stay untouched in storage while wire projections and compaction inputs
//! receive stateless, value-derived 128-bit HMAC-SHA256 base-26 placeholders so consecutive
//! requests share identical prompt prefixes (Prefix Cache preservation).

use std::sync::LazyLock;

use easyhub_core_api::domain::provider::{Content, ContentPart, DocumentSource, Message, Role};
use hmac::{Hmac, Mac};
use regex::Regex;
use serde_json::Value as JsonValue;
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

// WHY: 26^27 > 2^128 > 26^26, so 27 base-26 lowercase letters encode a full 128-bit digest
// without digits, preventing later digit-anchored detectors from matching inside placeholders.
const BASE26_LEN: usize = 27;

// WHY: 16 bytes = 128 bits keeps distinct PII identities collision-free at realistic volume.
const DIGEST_PREFIX_BYTES: usize = 16;

// WHY: Bounds recursive JSON traversal against stack-overflow payloads from untrusted tool outputs.
pub const MAX_PII_JSON_DEPTH: usize = 64;

// WHY: Hard byte ceiling per scan keeps pathological single payloads bounded in memory and CPU.
pub const MAX_PII_SCAN_BYTES: usize = 4 * 1024 * 1024;

// WHY: Reject trivial HMAC keys when PII redaction is explicitly opted in.
pub const MIN_PII_SECRET_BYTES: usize = 8;

// WHY: GB 11643-1999 fixed positional weights for 18-digit CN resident ID verification.
const CN_ID_WEIGHTS: [u32; 17] = [7, 9, 10, 5, 8, 4, 2, 1, 6, 3, 7, 9, 10, 5, 8, 4, 2];
const CN_ID_CHECK_DIGITS: &[u8; 11] = b"10X98765432";

// WHY: Standard Korean RRN positional weights for the first 12 digits before mod-11 check digit.
const KR_RRN_WEIGHTS: [u32; 12] = [2, 3, 4, 5, 6, 7, 8, 9, 2, 3, 4, 5];

/// Fixed PII detector categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PiiCategory {
    Email,
    ApiKey,
    NationalId,
    CreditCard,
    Phone,
}

// COUPLING: Pinned order `email -> api_key -> national_id -> credit_card -> phone`.
// Checksum-gated national IDs run before credit cards so a 13..18 digit national ID that also
// satisfies Luhn is never consumed as a card; phones run last on remaining unclaimed digit runs.
pub const PINNED_DETECTOR_ORDER: [PiiCategory; 5] =
    [PiiCategory::Email, PiiCategory::ApiKey, PiiCategory::NationalId, PiiCategory::CreditCard, PiiCategory::Phone];

impl PiiCategory {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Email => "email",
            Self::ApiKey => "api_key",
            Self::NationalId => "national_id",
            Self::CreditCard => "credit_card",
            Self::Phone => "phone",
        }
    }

    pub const fn tag_prefix(self) -> &'static str {
        match self {
            Self::Email => "EMAIL",
            Self::ApiKey => "API_KEY",
            Self::NationalId => "NATIONAL_ID",
            Self::CreditCard => "CREDIT_CARD",
            Self::Phone => "PHONE",
        }
    }
}

/// Configuration validation or scan failure for deterministic PII redaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PiiError {
    EmptySecret,
    SecretTooShort { len: usize, min_bytes: usize },
    InputTooLarge { bytes: usize, max_bytes: usize },
    JsonDepthExceeded { max_depth: usize },
}

impl std::fmt::Display for PiiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptySecret => f.write_str("PII redaction requires a non-empty token_secret when enabled"),
            Self::SecretTooShort { len, min_bytes } => {
                write!(f, "PII redaction token_secret length {len} is shorter than minimum {min_bytes} bytes")
            }
            Self::InputTooLarge { bytes, max_bytes } => {
                write!(f, "PII redaction input size {bytes} exceeds limit {max_bytes}")
            }
            Self::JsonDepthExceeded { max_depth } => {
                write!(f, "PII redaction JSON nesting depth exceeds limit {max_depth}")
            }
        }
    }
}

impl std::error::Error for PiiError {}

/// Opt-in configuration for deterministic HMAC PII masking.
///
/// Defaults to `enabled: false` so existing sessions and transcripts remain byte-identical
/// unless explicitly opted in with a deployment-scoped `token_secret`.
#[derive(Clone, PartialEq, Eq)]
pub struct PiiRedactionConfig {
    pub enabled: bool,
    pub token_secret: String,
    pub redact_email: bool,
    pub redact_api_key: bool,
    pub redact_national_id: bool,
    pub redact_credit_card: bool,
    pub redact_phone: bool,
}

impl std::fmt::Debug for PiiRedactionConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PiiRedactionConfig")
            .field("enabled", &self.enabled)
            .field("token_secret", &"[REDACTED]")
            .field("redact_email", &self.redact_email)
            .field("redact_api_key", &self.redact_api_key)
            .field("redact_national_id", &self.redact_national_id)
            .field("redact_credit_card", &self.redact_credit_card)
            .field("redact_phone", &self.redact_phone)
            .finish()
    }
}

impl Default for PiiRedactionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            token_secret: String::new(),
            redact_email: true,
            redact_api_key: true,
            redact_national_id: true,
            redact_credit_card: true,
            redact_phone: true,
        }
    }
}

impl PiiRedactionConfig {
    /// Builds an enabled config with all five detectors active under `token_secret`.
    pub fn enabled(token_secret: impl Into<String>) -> Result<Self, PiiError> {
        let cfg = Self { enabled: true, token_secret: token_secret.into(), ..Self::default() };
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<(), PiiError> {
        if !self.enabled {
            return Ok(());
        }
        if self.token_secret.trim().is_empty() {
            return Err(PiiError::EmptySecret);
        }
        if self.token_secret.len() < MIN_PII_SECRET_BYTES {
            return Err(PiiError::SecretTooShort { len: self.token_secret.len(), min_bytes: MIN_PII_SECRET_BYTES });
        }
        Ok(())
    }

    pub fn is_category_enabled(&self, category: PiiCategory) -> bool {
        if !self.enabled {
            return false;
        }
        match category {
            PiiCategory::Email => self.redact_email,
            PiiCategory::ApiKey => self.redact_api_key,
            PiiCategory::NationalId => self.redact_national_id,
            PiiCategory::CreditCard => self.redact_credit_card,
            PiiCategory::Phone => self.redact_phone,
        }
    }
}

static EMAIL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}").expect("static email pattern"));

static API_KEY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?-u:\b)(?:sk-ant-[A-Za-z0-9._-]{8,}|sk-[A-Za-z0-9_-]{20,}|(?:AKIA|ASIA)[0-9A-Z]{16}|gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9-]{10,}|AIza[0-9A-Za-z_-]{35})(?-u:\b)",
    )
    .expect("static api key pattern")
});

static NATIONAL_ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\d{17}[\dXx]|\d{3}\.\d{3}\.\d{3}-\d{2}|\d{6}-[1-8]\d{6}|\d{6}[1-8]\d{6}").expect("static national id pattern"));

static CREDIT_CARD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:\d{4}[ -]){3}\d{1,7}|\d{4}[ -]\d{6}[ -]\d{5}|\d{13,19}").expect("static credit card pattern"));

static PHONE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\+82[ .-]?10[ .-]?\d{3,4}[ .-]?\d{4}|\+\d{1,3}(?:[ -]?\d{1,4}){3,6}|010[ .-]?\d{3,4}[ .-]?\d{4}|1[3-9]\d{9}|\(\d{3}\) ?\d{3}[-.]?\d{4}")
        .expect("static phone pattern")
});

/// Stateless deterministic HMAC PII redactor.
#[derive(Clone, Debug)]
pub struct PiiRedactor {
    config: PiiRedactionConfig,
    active: Vec<PiiCategory>,
}

impl PiiRedactor {
    pub fn new(config: PiiRedactionConfig) -> Result<Self, PiiError> {
        config.validate()?;
        let active = PINNED_DETECTOR_ORDER.iter().copied().filter(|cat| config.is_category_enabled(*cat)).collect();
        Ok(Self { config, active })
    }

    pub fn is_enabled(&self) -> bool {
        self.config.enabled && !self.active.is_empty()
    }

    pub fn active_categories(&self) -> &[PiiCategory] {
        &self.active
    }

    /// Computes the deterministic 128-bit HMAC base-26 placeholder for `(category, value)`.
    pub fn placeholder(&self, category: PiiCategory, value: &str) -> Result<String, PiiError> {
        placeholder_token(category, value, &self.config.token_secret)
    }

    /// Redacts PII from `text` in pinned category order without storing any mapping table.
    pub fn redact_text(&self, text: &str) -> Result<String, PiiError> {
        if !self.is_enabled() || text.is_empty() {
            return Ok(text.to_owned());
        }
        if text.len() > MAX_PII_SCAN_BYTES {
            return Err(PiiError::InputTooLarge { bytes: text.len(), max_bytes: MAX_PII_SCAN_BYTES });
        }
        let mut current = text.to_owned();
        for &category in &self.active {
            current = self.apply_category(category, &current)?;
        }
        Ok(current)
    }

    /// Redacts string leaves and keys inside a JSON value without mutating the caller's copy.
    /// Fails closed if nesting exceeds [`MAX_PII_JSON_DEPTH`] or cumulative string bytes exceed
    /// [`MAX_PII_SCAN_BYTES`].
    pub fn redact_json(&self, value: &JsonValue) -> Result<(JsonValue, bool), PiiError> {
        if !self.is_enabled() {
            return Ok((value.clone(), false));
        }
        let mut scanned_bytes = 0usize;
        self.redact_json_depth(value, 0, &mut scanned_bytes)
    }

    fn redact_json_depth(&self, value: &JsonValue, depth: usize, scanned_bytes: &mut usize) -> Result<(JsonValue, bool), PiiError> {
        if depth > MAX_PII_JSON_DEPTH {
            return Err(PiiError::JsonDepthExceeded { max_depth: MAX_PII_JSON_DEPTH });
        }
        match value {
            JsonValue::String(s) => {
                *scanned_bytes = scanned_bytes.saturating_add(s.len());
                if *scanned_bytes > MAX_PII_SCAN_BYTES {
                    return Err(PiiError::InputTooLarge { bytes: *scanned_bytes, max_bytes: MAX_PII_SCAN_BYTES });
                }
                let redacted = self.redact_text(s)?;
                let changed = redacted != *s;
                Ok((JsonValue::String(redacted), changed))
            }
            JsonValue::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                let mut changed = false;
                for item in items {
                    let (next, item_changed) = self.redact_json_depth(item, depth + 1, scanned_bytes)?;
                    changed |= item_changed;
                    out.push(next);
                }
                Ok((JsonValue::Array(out), changed))
            }
            JsonValue::Object(map) => {
                let mut out = serde_json::Map::with_capacity(map.len());
                let mut changed = false;
                for (k, v) in map {
                    *scanned_bytes = scanned_bytes.saturating_add(k.len());
                    if *scanned_bytes > MAX_PII_SCAN_BYTES {
                        return Err(PiiError::InputTooLarge { bytes: *scanned_bytes, max_bytes: MAX_PII_SCAN_BYTES });
                    }
                    let next_k = self.redact_text(k)?;
                    let (next_v, val_changed) = self.redact_json_depth(v, depth + 1, scanned_bytes)?;
                    changed |= val_changed || next_k != *k;
                    out.insert(next_k, next_v);
                }
                Ok((JsonValue::Object(out), changed))
            }
            JsonValue::Null | JsonValue::Bool(_) | JsonValue::Number(_) => Ok((value.clone(), false)),
        }
    }

    /// Redacts text and structured JSON inside a single [`Content`] value in place while
    /// leaving binary media parts (`Image`, `File`, `DocumentSource::Base64`) untouched.
    pub fn redact_content_in_place(&self, content: &mut Content) -> Result<bool, PiiError> {
        if !self.is_enabled() {
            return Ok(false);
        }
        let mut changed = false;
        let mut scanned_bytes = 0usize;
        match content {
            Content::Text(text) => {
                let redacted = self.redact_text(text)?;
                if redacted != text.as_ref() {
                    *text = redacted.into();
                    changed = true;
                }
            }
            Content::Parts(parts) => {
                for part in parts.iter_mut() {
                    match part {
                        ContentPart::Text(text, _) => {
                            scanned_bytes = scanned_bytes.saturating_add(text.len());
                            if scanned_bytes > MAX_PII_SCAN_BYTES {
                                return Err(PiiError::InputTooLarge { bytes: scanned_bytes, max_bytes: MAX_PII_SCAN_BYTES });
                            }
                            let redacted = self.redact_text(text)?;
                            if redacted != *text {
                                *text = redacted;
                                changed = true;
                            }
                        }
                        ContentPart::Document { source, title } => {
                            if let Some(title_text) = title.as_mut() {
                                scanned_bytes = scanned_bytes.saturating_add(title_text.len());
                                if scanned_bytes > MAX_PII_SCAN_BYTES {
                                    return Err(PiiError::InputTooLarge { bytes: scanned_bytes, max_bytes: MAX_PII_SCAN_BYTES });
                                }
                                let redacted = self.redact_text(title_text)?;
                                if redacted != *title_text {
                                    *title_text = redacted;
                                    changed = true;
                                }
                            }
                            match source {
                                DocumentSource::Text { data, .. } => {
                                    scanned_bytes = scanned_bytes.saturating_add(data.len());
                                    if scanned_bytes > MAX_PII_SCAN_BYTES {
                                        return Err(PiiError::InputTooLarge { bytes: scanned_bytes, max_bytes: MAX_PII_SCAN_BYTES });
                                    }
                                    let redacted = self.redact_text(data)?;
                                    if redacted != *data {
                                        *data = redacted;
                                        changed = true;
                                    }
                                }
                                DocumentSource::Content(value) => {
                                    let (next, doc_changed) = self.redact_json_depth(value, 0, &mut scanned_bytes)?;
                                    if doc_changed {
                                        *value = next;
                                        changed = true;
                                    }
                                }
                                DocumentSource::Base64 { .. } => {}
                            }
                        }
                        ContentPart::File { filename, .. } => {
                            if let Some(name) = filename.as_mut() {
                                scanned_bytes = scanned_bytes.saturating_add(name.len());
                                if scanned_bytes > MAX_PII_SCAN_BYTES {
                                    return Err(PiiError::InputTooLarge { bytes: scanned_bytes, max_bytes: MAX_PII_SCAN_BYTES });
                                }
                                let redacted = self.redact_text(name)?;
                                if redacted != *name {
                                    *name = redacted;
                                    changed = true;
                                }
                            }
                        }
                        ContentPart::Image(_) => {}
                    }
                }
            }
        }
        Ok(changed)
    }

    /// Projects model-bound wire messages (user & tool result text and text/JSON documents)
    /// through PII masking. Leaves binary media parts untouched and never mutates stored transcripts.
    pub fn redact_wire_messages(&self, messages: &mut [Message]) -> Result<bool, PiiError> {
        if !self.is_enabled() {
            return Ok(false);
        }
        let mut any_changed = false;
        for msg in messages {
            if !matches!(msg.role, Role::User | Role::Tool) {
                continue;
            }
            any_changed |= self.redact_content_in_place(&mut msg.content)?;
        }
        Ok(any_changed)
    }

    fn apply_category(&self, category: PiiCategory, text: &str) -> Result<String, PiiError> {
        let pattern: &Regex = match category {
            PiiCategory::Email => &EMAIL_RE,
            PiiCategory::ApiKey => &API_KEY_RE,
            PiiCategory::NationalId => &NATIONAL_ID_RE,
            PiiCategory::CreditCard => &CREDIT_CARD_RE,
            PiiCategory::Phone => &PHONE_RE,
        };
        let bytes = text.as_bytes();
        let mut out: Option<String> = None;
        let mut last = 0usize;

        for m in pattern.find_iter(text) {
            let start = m.start();
            let end = m.end();
            let matched = m.as_str();
            if !boundary_and_checksum_ok(category, bytes, start, end, matched) {
                continue;
            }
            let token = placeholder_token(category, matched, &self.config.token_secret)?;
            let buf = out.get_or_insert_with(|| String::with_capacity(text.len()));
            buf.push_str(&text[last..start]);
            buf.push_str(&token);
            last = end;
        }

        match out {
            Some(mut buf) => {
                buf.push_str(&text[last..]);
                Ok(buf)
            }
            None => Ok(text.to_owned()),
        }
    }
}

/// Computes a stateless 128-bit HMAC-SHA256 base-26 placeholder (`[CATEGORY_<27 a-z>]`).
pub fn placeholder_token(category: PiiCategory, value: &str, token_secret: &str) -> Result<String, PiiError> {
    if token_secret.is_empty() {
        return Err(PiiError::EmptySecret);
    }
    let mut mac = HmacSha256::new_from_slice(token_secret.as_bytes()).map_err(|_| PiiError::EmptySecret)?;
    mac.update(category.as_str().as_bytes());
    mac.update(&[0u8]);
    mac.update(value.as_bytes());
    let digest = mac.finalize().into_bytes();

    let mut prefix = [0u8; DIGEST_PREFIX_BYTES];
    prefix.copy_from_slice(&digest[..DIGEST_PREFIX_BYTES]);
    let mut number = u128::from_be_bytes(prefix);

    let mut letters = [0u8; BASE26_LEN];
    for slot in &mut letters {
        let rem = (number % 26) as u8;
        number /= 26;
        *slot = b'a' + rem;
    }
    let encoded = std::str::from_utf8(&letters).expect("ascii lowercase letters");
    Ok(format!("[{}_{encoded}]", category.tag_prefix()))
}

fn boundary_and_checksum_ok(category: PiiCategory, bytes: &[u8], start: usize, end: usize, matched: &str) -> bool {
    let prev = start.checked_sub(1).map(|i| bytes[i]);
    let next = bytes.get(end).copied();
    match category {
        // Exclude URL authority userinfo immediately after `://` (e.g. `ssh://git@github.com/org/repo`).
        PiiCategory::Email => !(start >= 3 && &bytes[start - 3..start] == b"://"),
        PiiCategory::ApiKey => true,
        PiiCategory::NationalId => national_id_boundary_and_valid(prev, next, matched),
        PiiCategory::CreditCard => {
            if is_ascii_alphanumeric_opt(prev) || is_ascii_alphanumeric_opt(next) {
                return false;
            }
            // Reject a 16-digit prefix of a longer separator-joined numeric ID (e.g. 4532-0151-1283-0366-9999).
            if matches!(prev, Some(b'-' | b' ')) && start >= 2 && bytes[start - 2].is_ascii_digit() {
                return false;
            }
            if matches!(next, Some(b'-' | b' ')) && bytes.get(end + 1).is_some_and(u8::is_ascii_digit) {
                return false;
            }
            luhn_valid(matched)
        }
        PiiCategory::Phone => {
            if is_ascii_alphanumeric_opt(prev) || is_ascii_alphanumeric_opt(next) {
                return false;
            }
            if (prev == Some(b'.') && start >= 2 && bytes[start - 2].is_ascii_digit())
                || (next == Some(b'.') && bytes.get(end + 1).is_some_and(u8::is_ascii_digit))
            {
                return false;
            }
            let digits = matched.bytes().filter(u8::is_ascii_digit).count();
            (8..=15).contains(&digits)
        }
    }
}

fn is_ascii_alphanumeric_opt(b: Option<u8>) -> bool {
    b.is_some_and(|c| c.is_ascii_alphanumeric())
}

fn national_id_boundary_and_valid(prev: Option<u8>, next: Option<u8>, value: &str) -> bool {
    if is_ascii_alphanumeric_opt(prev) || is_ascii_alphanumeric_opt(next) {
        return false;
    }
    if value.contains('.') {
        return cpf_valid(value);
    }
    if value.len() == 18 && value.as_bytes()[..17].iter().all(u8::is_ascii_digit) {
        return cn_resident_id_valid(value);
    }
    korean_rrn_valid(value)
}

fn calendar_days_in_month(year: u32, month: u32) -> u32 {
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Luhn checksum validator for 13..=19 digit payment card numbers (separators ignored).
pub fn luhn_valid(value: &str) -> bool {
    let mut digits = [0u8; 20];
    let mut len = 0usize;
    for b in value.bytes() {
        if b.is_ascii_digit() {
            if len >= 19 {
                return false;
            }
            digits[len] = b - b'0';
            len += 1;
        }
    }
    if !(13..=19).contains(&len) {
        return false;
    }
    let mut checksum = 0u32;
    for (offset, &raw) in digits[..len].iter().rev().enumerate() {
        let mut d = u32::from(raw);
        if offset % 2 == 1 {
            d *= 2;
            if d > 9 {
                d -= 9;
            }
        }
        checksum += d;
    }
    checksum.is_multiple_of(10)
}

/// Validates a Korean Resident Registration Number (주민등록번호) or Foreigner Registration
/// Number (외국인등록번호) with calendar date, gender/century digit, and mod-11 check digit.
pub fn korean_rrn_valid(value: &str) -> bool {
    let mut digits = [0u8; 13];
    let mut len = 0usize;
    for b in value.bytes() {
        if b.is_ascii_digit() {
            if len >= 13 {
                return false;
            }
            digits[len] = b - b'0';
            len += 1;
        } else if b != b'-' {
            return false;
        }
    }
    if len != 13 {
        return false;
    }
    let yy = u32::from(digits[0] * 10 + digits[1]);
    let month = u32::from(digits[2] * 10 + digits[3]);
    let day = u32::from(digits[4] * 10 + digits[5]);
    let gender = digits[6];
    if !(1..=12).contains(&month) || !(1..=8).contains(&gender) {
        return false;
    }
    let century = if matches!(gender, 1 | 2 | 5 | 6) { 1900 } else { 2000 };
    let max_day = calendar_days_in_month(century + yy, month);
    if !(1..=max_day).contains(&day) {
        return false;
    }
    let sum: u32 = digits[..12].iter().zip(KR_RRN_WEIGHTS.iter()).map(|(&d, &w)| u32::from(d) * w).sum();
    let expected = if gender <= 4 { (11 - (sum % 11)) % 10 } else { (13 - (sum % 11)) % 10 };
    u32::from(digits[12]) == expected
}

/// GB 11643 checksum validator for 18-digit CN resident IDs.
pub fn cn_resident_id_valid(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 18 || !bytes[..17].iter().all(u8::is_ascii_digit) {
        return false;
    }
    let parse_u32 = |slice: &[u8]| slice.iter().fold(0u32, |acc, &b| acc * 10 + u32::from(b - b'0'));
    let year = parse_u32(&bytes[6..10]);
    let month = parse_u32(&bytes[10..12]);
    let day = parse_u32(&bytes[12..14]);
    if !(1900..=2100).contains(&year) || !(1..=12).contains(&month) || !(1..=calendar_days_in_month(year, month)).contains(&day) {
        return false;
    }
    let total: u32 = bytes[..17].iter().zip(CN_ID_WEIGHTS.iter()).map(|(&b, &w)| u32::from(b - b'0') * w).sum();
    let expected = CN_ID_CHECK_DIGITS[(total % 11) as usize];
    bytes[17].to_ascii_uppercase() == expected
}

/// Brazilian CPF mod-11 check-digit validator.
pub fn cpf_valid(value: &str) -> bool {
    let mut digits = [0u8; 11];
    let mut len = 0usize;
    for b in value.bytes() {
        if b.is_ascii_digit() {
            if len >= 11 {
                return false;
            }
            digits[len] = b - b'0';
            len += 1;
        }
    }
    if len != 11 || digits.iter().all(|&d| d == digits[0]) {
        return false;
    }
    for boundary in [9usize, 10usize] {
        let mut total = 0u32;
        for (weight, &digit) in (2u32..).zip(digits[..boundary].iter().rev()) {
            total += u32::from(digit) * weight;
        }
        let rest = (total * 10) % 11 % 10;
        if rest != u32::from(digits[boundary]) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_kr_rrn(first12: &str) -> String {
        assert_eq!(first12.len(), 12);
        let digits: Vec<u32> = first12.bytes().map(|b| u32::from(b - b'0')).collect();
        let sum: u32 = digits.iter().zip(KR_RRN_WEIGHTS.iter()).map(|(&d, &w)| d * w).sum();
        let gender = digits[6];
        let check = if gender <= 4 { (11 - (sum % 11)) % 10 } else { (13 - (sum % 11)) % 10 };
        format!("{}-{}{}", &first12[..6], &first12[6..], check)
    }

    #[test]
    fn default_config_is_opt_in_disabled() {
        let cfg = PiiRedactionConfig::default();
        assert!(!cfg.enabled);
        let redactor = PiiRedactor::new(cfg).expect("disabled config is valid without secret");
        assert!(!redactor.is_enabled());
        let raw = "contact alice@example.com or 010-1234-5678";
        assert_eq!(redactor.redact_text(raw).expect("passthrough"), raw);
    }

    #[test]
    fn enabled_without_secret_fails_closed() {
        assert_eq!(PiiRedactionConfig::enabled(""), Err(PiiError::EmptySecret));
        assert_eq!(PiiRedactionConfig::enabled("   "), Err(PiiError::EmptySecret));
        assert_eq!(PiiRedactionConfig::enabled("short"), Err(PiiError::SecretTooShort { len: 5, min_bytes: MIN_PII_SECRET_BYTES }));
        assert_eq!(placeholder_token(PiiCategory::Email, "a@b.com", ""), Err(PiiError::EmptySecret));
    }

    #[test]
    fn pinned_detector_order_is_exact() {
        let cfg = PiiRedactionConfig::enabled("deployment-secret-key").expect("valid");
        let redactor = PiiRedactor::new(cfg).expect("redactor");
        assert_eq!(
            redactor.active_categories(),
            &[PiiCategory::Email, PiiCategory::ApiKey, PiiCategory::NationalId, PiiCategory::CreditCard, PiiCategory::Phone]
        );
    }

    #[test]
    fn deterministic_hmac_tokens_preserve_prefix_cache_and_isolate_deployments() {
        let r1 = PiiRedactor::new(PiiRedactionConfig::enabled("secret-alpha").unwrap()).unwrap();
        let r2 = PiiRedactor::new(PiiRedactionConfig::enabled("secret-alpha").unwrap()).unwrap();
        let r_other = PiiRedactor::new(PiiRedactionConfig::enabled("secret-beta").unwrap()).unwrap();

        let turn1 = "Email alice@example.com about card 4532-0151-1283-0366";
        let turn1_again = "Email alice@example.com about card 4532-0151-1283-0366";
        let a = r1.redact_text(turn1).unwrap();
        let b = r2.redact_text(turn1_again).unwrap();
        let c = r_other.redact_text(turn1).unwrap();

        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(!a.contains("alice@example.com"));
        assert!(!a.contains("4532-0151-1283-0366"));
        assert!(a.contains("[EMAIL_"));
        assert!(a.contains("[CREDIT_CARD_"));

        // Letters-only invariant: token body contains only ASCII lowercase letters (zero digits).
        let tok = r1.placeholder(PiiCategory::Email, "alice@example.com").unwrap();
        assert!(tok.starts_with("[EMAIL_") && tok.ends_with(']'));
        let body = &tok["[EMAIL_".len()..tok.len() - 1];
        assert_eq!(body.len(), BASE26_LEN);
        assert!(body.bytes().all(|b| b.is_ascii_lowercase()));
    }

    #[test]
    fn korean_rrn_check_digit_and_precedence_over_luhn_card() {
        let rrn = make_kr_rrn("900101123456");
        assert!(korean_rrn_valid(&rrn));
        // Mutating check digit invalidates RRN.
        let mut bad_bytes = rrn.as_bytes().to_vec();
        bad_bytes[13] = if bad_bytes[13] == b'0' { b'1' } else { b'0' };
        let bad_rrn = String::from_utf8(bad_bytes).unwrap();
        assert!(!korean_rrn_valid(&bad_rrn));

        // Foreigner registration number (gender digit 5..=8).
        let foreign_rrn = make_kr_rrn("920515512345");
        assert!(korean_rrn_valid(&foreign_rrn));

        let redactor = PiiRedactor::new(PiiRedactionConfig::enabled("kr-secret").unwrap()).unwrap();
        let input = format!("주민번호{rrn} 확인용 {bad_rrn}");
        let redacted = redactor.redact_text(&input).unwrap();
        assert!(redacted.contains("[NATIONAL_ID_"));
        assert!(!redacted.contains(&rrn));
        assert!(redacted.contains(&bad_rrn));

        // Construct a 13-digit unhyphenated Korean RRN that ALSO passes Luhn and confirm
        // national_id runs before credit_card.
        let mut dual_candidate = None;
        for tail in 0u32..10000 {
            let prefix12 = format!("90010110{:04}", tail);
            let with_dash = make_kr_rrn(&prefix12);
            let compact = with_dash.replace('-', "");
            if korean_rrn_valid(&compact) && luhn_valid(&compact) {
                dual_candidate = Some(compact);
                break;
            }
        }
        let dual = dual_candidate.expect("exists a 13-digit RRN that also passes Luhn");
        let masked = redactor.redact_text(&format!("id={dual}")).unwrap();
        assert!(masked.contains("[NATIONAL_ID_"), "expected NATIONAL_ID precedence, got {masked}");
        assert!(!masked.contains("[CREDIT_CARD_"));
    }

    #[test]
    fn korean_010_phones_api_keys_luhn_cards_and_non_luhn_numbers() {
        let redactor = PiiRedactor::new(PiiRedactionConfig::enabled("test-key-42").unwrap()).unwrap();
        let sample = concat!(
            "연락처010-1234-5678 / 01098765432 / +82-10-2222-3333 ",
            "key=sk-1234567890abcdefghijklmnop ",
            "aws=AKIAIOSFODNN7EXAMPLE ",
            "card=4532 0151 1283 0366 ",
            "not_card=4532 0151 1283 0367"
        );
        let out = redactor.redact_text(sample).unwrap();
        assert!(!out.contains("010-1234-5678"));
        assert!(!out.contains("01098765432"));
        assert!(!out.contains("+82-10-2222-3333"));
        assert!(!out.contains("sk-1234567890abcdefghijklmnop"));
        assert!(!out.contains("AKIAIOSFODNN7EXAMPLE"));
        assert!(!out.contains("4532 0151 1283 0366"));
        // Invalid Luhn must remain untouched (16 digits not matching phone pattern either).
        assert!(out.contains("4532 0151 1283 0367"));
        assert!(out.contains("[PHONE_"));
        assert!(out.contains("[API_KEY_"));
        assert!(out.contains("[CREDIT_CARD_"));
    }

    #[test]
    fn wire_projection_redacts_user_and_tool_without_mutating_source() {
        let redactor = PiiRedactor::new(PiiRedactionConfig::enabled("wire-secret").unwrap()).unwrap();
        let original = vec![
            Message::new(Role::User, Content::Text("call 010-5555-6666".into())),
            Message::new(Role::Assistant, Content::Text("sure, checking".into())),
            Message::new(Role::Tool, Content::Parts(vec![ContentPart::Text("owner: bob@corp.io".into(), None)])),
        ];
        let mut wire_turn1 = original.clone();
        assert!(redactor.redact_wire_messages(&mut wire_turn1).unwrap());

        // Original transcript is untouched.
        assert_eq!(original[0].content, Content::Text("call 010-5555-6666".into()));

        // Turn 2 appends a new message; prefix messages stay byte-identical for Prefix Cache.
        let mut wire_turn2 = original.clone();
        wire_turn2.push(Message::new(Role::User, Content::Text("also mail bob@corp.io".into())));
        assert!(redactor.redact_wire_messages(&mut wire_turn2).unwrap());
        assert_eq!(wire_turn1[0].content, wire_turn2[0].content);
        assert_eq!(wire_turn1[1].content, wire_turn2[1].content);
        assert_eq!(wire_turn1[2].content, wire_turn2[2].content);
    }

    #[test]
    fn json_redaction_fails_closed_on_deep_nesting_and_oversized_input() {
        let redactor = PiiRedactor::new(PiiRedactionConfig::enabled("deep-secret").unwrap()).unwrap();
        let mut nested = json!("alice@example.com");
        for _ in 0..=MAX_PII_JSON_DEPTH {
            nested = json!([nested]);
        }
        assert!(matches!(redactor.redact_json(&nested), Err(PiiError::JsonDepthExceeded { .. })));

        let huge = "a".repeat(MAX_PII_SCAN_BYTES + 1);
        assert!(matches!(redactor.redact_text(&huge), Err(PiiError::InputTooLarge { .. })));

        // Many small JSON strings summing past MAX_PII_SCAN_BYTES must fail closed cumulatively.
        let chunk = "b".repeat(16 * 1024);
        let many: Vec<JsonValue> = (0..(MAX_PII_SCAN_BYTES / (16 * 1024) + 2)).map(|_| json!(chunk)).collect();
        assert!(matches!(redactor.redact_json(&JsonValue::Array(many)), Err(PiiError::InputTooLarge { .. })));
    }

    #[test]
    fn redacts_document_parts_amex_dot_phones_and_preserves_urls_and_hex_hashes() {
        let redactor = PiiRedactor::new(PiiRedactionConfig::enabled("edge-secret").unwrap()).unwrap();

        // URLs with `://user@host` and hex digests containing 010/13x digit runs stay intact.
        let safe = "clone ssh://git@github.com/org/repo.git sha=dead01012345678beef id=4532-0151-1283-0366-9999";
        assert_eq!(redactor.redact_text(safe).unwrap(), safe);

        // Non-leap-year Feb 29 Korean RRN is rejected.
        let bad_leap = make_kr_rrn("900229123456");
        assert!(!korean_rrn_valid(&bad_leap));

        // Amex 4-6-5 card and dot-separated Korean 010 phone ARE redacted.
        let sensitive = "amex 3782-822463-10005 tel 010.1234.5678 mailto:alice@example.com";
        let masked = redactor.redact_text(sensitive).unwrap();
        assert!(!masked.contains("3782-822463-10005"));
        assert!(!masked.contains("010.1234.5678"));
        assert!(!masked.contains("alice@example.com"));
        assert!(masked.contains("[CREDIT_CARD_"));
        assert!(masked.contains("[PHONE_"));
        assert!(masked.contains("[EMAIL_"));

        // DocumentSource::Text, DocumentSource::Content, Document.title (including Base64 docs),
        // and ContentPart::File.filename MUST be redacted on wire and compaction messages.
        let mut msgs = vec![Message::new(
            Role::User,
            Content::Parts(vec![
                ContentPart::Document {
                    source: DocumentSource::Text { media_type: Some("text/plain".into()), data: "owner alice@example.com".into() },
                    title: Some("report-for-alice@example.com.txt".into()),
                },
                ContentPart::Document { source: DocumentSource::Content(json!({"phone": "010-1234-5678"})), title: None },
                ContentPart::Document {
                    source: DocumentSource::Base64 { media_type: "application/pdf".into(), data: "JVBERi0xLjQ=".into() },
                    title: Some("invoice-010-9999-8888.pdf".into()),
                },
                ContentPart::File {
                    source: easyhub_core_api::domain::provider::BinarySource::Base64("JVBERi0xLjQ=".into()),
                    mime_type: "application/pdf".into(),
                    filename: Some("statement-bob@corp.io 010-7777-6666.pdf".into()),
                    text: None,
                },
            ]),
        )];
        assert!(redactor.redact_wire_messages(&mut msgs).unwrap());
        let Content::Parts(parts) = &msgs[0].content else {
            panic!("expected parts");
        };
        match &parts[0] {
            ContentPart::Document { source: DocumentSource::Text { data, .. }, title } => {
                assert!(!data.contains("alice@example.com"));
                assert!(data.contains("[EMAIL_"));
                let title = title.as_deref().expect("title");
                assert!(!title.contains("alice@example.com"));
                assert!(title.contains("[EMAIL_"));
            }
            other => panic!("unexpected part: {other:?}"),
        }
        match &parts[1] {
            ContentPart::Document { source: DocumentSource::Content(val), .. } => {
                let s = val["phone"].as_str().unwrap();
                assert!(!s.contains("010-1234-5678"));
                assert!(s.contains("[PHONE_"));
            }
            other => panic!("unexpected part: {other:?}"),
        }
        match &parts[2] {
            ContentPart::Document { source: DocumentSource::Base64 { data, .. }, title } => {
                assert_eq!(data, "JVBERi0xLjQ=", "binary base64 payload must remain untouched");
                let title = title.as_deref().expect("base64 doc title");
                assert!(!title.contains("010-9999-8888"));
                assert!(title.contains("[PHONE_"));
            }
            other => panic!("unexpected part: {other:?}"),
        }
        match &parts[3] {
            ContentPart::File { source: easyhub_core_api::domain::provider::BinarySource::Base64(data), filename, .. } => {
                assert_eq!(data, "JVBERi0xLjQ=", "binary file base64 payload must remain untouched");
                let filename = filename.as_deref().expect("file filename");
                assert!(!filename.contains("bob@corp.io"));
                assert!(!filename.contains("010-7777-6666"));
                assert!(filename.contains("[EMAIL_"));
                assert!(filename.contains("[PHONE_"));
            }
            other => panic!("unexpected part: {other:?}"),
        }

        // Manual Debug must never expose token_secret.
        let cfg = PiiRedactionConfig::enabled("ultra-secret-hmac-key").unwrap();
        let dbg_cfg = format!("{cfg:?}");
        assert!(!dbg_cfg.contains("ultra-secret-hmac-key"));
        assert!(dbg_cfg.contains("[REDACTED]"));
        let dbg_redactor = format!("{:?}", PiiRedactor::new(cfg).unwrap());
        assert!(!dbg_redactor.contains("ultra-secret-hmac-key"));
        assert!(dbg_redactor.contains("[REDACTED]"));
    }
}
