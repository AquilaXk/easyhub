//! A repair may change only a record's route and cost; a difference in anything else, hashed before and after the
//! writes ([`integrity`]), aborts the transaction.
//!
//! A repair keeps no copy of what it replaces. The automatic repair (`only_unpriced`) touches only records that have no
//! cost, under a route marked unpriced: the state it replaces is "not priced yet", which the record's own tokens, model
//! and route let the next pass reproduce, so there is nothing to restore. (Only a provider correction by operator
//! evidence, `provider_overrides`, replaces something the record cannot give back, the route's provider; its note
//! names every `from → to / model` it moved, and nothing in the product calls it.)

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;
use sha2::Digest;
use sha2::Sha256;

use crate::append::UsageRecord;
use crate::append::index_event;
use crate::db::Connection;
use crate::db::ConnectionRef;
use crate::db::OptionalExtension;
use crate::db::Transaction;
use crate::db::TransactionBehavior;
use crate::db::params;
use crate::error::LedgerError;
use crate::error::Result;
use crate::measure::is_unmeasuring_provider;
use crate::measure::js_number;

/// What the integrity hash covers: everything a repair must leave untouched.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Integrity {
    pub records: u64,
    pub sha256: String,
}

/// Hash of every record except its route and cost, in id order. The text hashed per record is
/// the JSON object `{id(hex),ts,day,session,input,output,cache_read,cache_write,duration_ms}`.
pub fn integrity(conn: &impl ConnectionRef) -> Result<Integrity> {
    let mut hash = Sha256::new();
    let mut records = 0u64;
    let mut stmt = conn.prepare("SELECT id,ts,day,session,input,output,cache_read,cache_write,duration_ms FROM usage_events ORDER BY id")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id: Vec<u8> = row.get(0)?;
        let number = |i: usize| -> Result<String> { Ok(easyhub_js::json_stringify(&js_number(row.get::<_, f64>(i)?))) };
        let text = format!(
            "{{\"id\":\"{}\",\"ts\":{},\"day\":{},\"session\":{},\"input\":{},\"output\":{},\"cache_read\":{},\"cache_write\":{},\"duration_ms\":{}}}",
            id.iter().map(|b| format!("{b:02x}")).collect::<String>(),
            row.get::<_, i64>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)?,
            number(4)?,
            number(5)?,
            number(6)?,
            number(7)?,
            number(8)?,
        );
        hash.update(text.as_bytes());
        records += 1;
    }
    Ok(Integrity { records, sha256: format!("{:x}", hash.finalize()) })
}

/// One-time metadata marker for [`run_historical_correction`].
pub const HISTORICAL_CORRECTION_KEY: &str = "historicalCorrectionV1";

#[derive(Clone, Debug, Default)]
pub struct RepairOptions {
    pub through_ts: i64,
    pub since_ts: Option<i64>,
    /// Optional record id paired with `since_ts` for strict `(ts, id) > (since_ts, since_id)` incremental scans.
    pub since_id: Option<Vec<u8>>,
    /// `from provider -> to provider`, on operator evidence only.
    pub provider_overrides: BTreeMap<String, String>,
    pub only_unpriced: bool,
}

impl RepairOptions {
    fn validate(&self) -> Result<()> {
        if self.through_ts <= 0 {
            return Err(LedgerError::Invalid("an explicit timestamp bound"));
        }
        if self.provider_overrides.iter().any(|(from, to)| from.is_empty() || to.is_empty()) {
            return Err(LedgerError::Invalid("a provider correction"));
        }
        if self.only_unpriced && !self.provider_overrides.is_empty() {
            return Err(LedgerError::Invalid("automatic repricing that does not change providers"));
        }
        Ok(())
    }
}

/// One price lookup: the record's tokens and the route it is priced under.
#[derive(Clone, Debug)]
pub struct PriceRequest {
    pub provider: String,
    pub model: String,
    pub pricing_model: Option<String>,
    pub requested_model: Option<String>,
    /// `Some(false)` when the provider reported no input usage.
    pub input_tokens_known: Option<bool>,
    pub uncached_input_tokens: f64,
    pub output_tokens: f64,
    pub cache_read_tokens: f64,
    pub cache_write_tokens: f64,
    pub cache_write_1h_tokens: Option<f64>,
    pub request_service_tier: Option<String>,
    pub service_tier: Option<String>,
    pub kind: String,
    pub ts: i64,
    /// Imports are priced at their day, live records at their exact request time.
    pub historical: bool,
}

#[derive(Clone, Debug)]
pub struct Priced {
    pub cost_usd: Option<f64>,
    /// The price snapshot, serialized once (its field order is part of the route signature).
    pub rates: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub id: Vec<u8>,
    pub ts: i64,
    pub route: i64,
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub cost_usd: Option<f64>,
    pub signature: String,
    /// The record's 1-hour cache-write count (`usage_event_cache_1h`).
    pub cache_write_1h: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct Change {
    pub row: Candidate,
    pub encoded: String,
    pub cost: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairReport {
    pub reattributed: u64,
    pub repriced: u64,
    pub still_unpriced: u64,
    pub changes: BTreeMap<String, u64>,
    pub integrity: Option<Integrity>,
    /// A planned row changed before the plan was applied; nothing was written.
    pub conflict: bool,
}

/// `easyhub-local` is free, `*-oauth` and an ACP agent's route (`acp-*`, run on the account its CLI signed in with) are
/// subscriptions, anything else bills by API.
pub fn route_kind(provider: &str) -> &'static str {
    if provider == "easyhub-local" {
        "local"
    } else if provider.ends_with("-oauth") || is_agent_route(provider) {
        "oauth"
    } else {
        "api"
    }
}

/// A route of an ACP agent: its kind comes from the provider, whatever kind the record was written with.
fn is_agent_route(provider: &str) -> bool {
    provider.starts_with("acp-")
}

pub fn cost_source(kind: &str, cost: Option<f64>, subscription: bool) -> &'static str {
    if kind == "local" {
        "local"
    } else if cost.is_none() {
        "unpriced"
    } else if subscription {
        "subscription"
    } else {
        "catalog"
    }
}

/// The rows a repair examines, with their route signatures.
pub fn select_candidates(conn: &impl ConnectionRef, options: &RepairOptions) -> Result<Vec<Candidate>> {
    let since = match (&options.since_ts, &options.since_id) {
        (Some(_), Some(_)) => "AND (e.ts>?2 OR (e.ts=?2 AND e.id>?3))",
        (Some(_), None) => "AND e.ts>?2",
        (None, _) => "",
    };
    let sql = if options.only_unpriced {
        format!(
            "SELECT e.id,e.ts,e.route,e.input,e.output,e.cache_read,e.cache_write,e.cost_usd,r.signature,c.tokens
             FROM usage_routes r CROSS JOIN usage_events e ON e.route=r.id LEFT JOIN usage_event_cache_1h c ON c.id=e.id
             WHERE json_extract(r.signature,'$[4]')='unpriced' AND e.cost_usd IS NULL AND e.ts<=?1 {since}
             ORDER BY e.ts,e.id"
        )
    } else {
        format!(
            "SELECT e.id,e.ts,e.route,e.input,e.output,e.cache_read,e.cache_write,e.cost_usd,r.signature,c.tokens
             FROM usage_events e JOIN usage_routes r ON r.id=e.route LEFT JOIN usage_event_cache_1h c ON c.id=e.id
             WHERE +e.ts<=?1 {}",
            since.replace("e.ts", "+e.ts")
        )
    };
    let mut stmt = conn.prepare(&sql)?;
    let map = |row: &rusqlite::Row<'_>| {
        Ok(Candidate {
            id: row.get(0)?,
            ts: row.get(1)?,
            route: row.get(2)?,
            input: row.get(3)?,
            output: row.get(4)?,
            cache_read: row.get(5)?,
            cache_write: row.get(6)?,
            cost_usd: row.get(7)?,
            signature: row.get(8)?,
            cache_write_1h: row.get(9)?,
        })
    };
    let rows = match (options.since_ts, options.since_id.as_deref()) {
        (Some(since), Some(since_id)) => stmt.query_map(params![options.through_ts, since, since_id], map)?.collect::<std::result::Result<_, _>>()?,
        (Some(since), None) => stmt.query_map(params![options.through_ts, since], map)?.collect::<std::result::Result<_, _>>()?,
        (None, _) => stmt.query_map(params![options.through_ts], map)?.collect::<std::result::Result<_, _>>()?,
    };
    Ok(rows)
}

fn optional_text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

fn text_at(signature: &[Value], index: usize) -> String {
    signature.get(index).and_then(Value::as_str).unwrap_or("").to_string()
}

/// Prices a moved or unpriced route again and rewrites its cost source and rates in signature; the new cost.
fn reprice_signature(
    row: &Candidate,
    signature: &mut [Value],
    provider: &str,
    kind: &str,
    model: &str,
    old_rates: Option<&Value>,
    price: &mut dyn FnMut(&PriceRequest) -> Result<Priced>,
) -> Result<Option<f64>> {
    let rate = |key: &str| old_rates.and_then(|r| r.get(key));
    let unmeasured = rate("inputTokensKnown") == Some(&Value::Bool(false)) || is_unmeasuring_provider(provider);
    let priced = if kind == "local" {
        Priced { cost_usd: Some(0.0), rates: None }
    } else {
        let fast_tier = rate("fast").is_some_and(|f| !matches!(f, Value::Null | Value::Bool(false)));
        price(&PriceRequest {
            provider: provider.to_owned(),
            model: model.to_owned(),
            pricing_model: old_rates.and_then(|r| optional_text(r, "pricingModel")),
            requested_model: old_rates.and_then(|r| optional_text(r, "requestedModel")),
            input_tokens_known: unmeasured.then_some(false),
            uncached_input_tokens: row.input,
            output_tokens: row.output,
            cache_read_tokens: row.cache_read,
            cache_write_tokens: row.cache_write,
            // A route written before v4 still names it in its rates.
            cache_write_1h_tokens: row.cache_write_1h.or_else(|| rate("cacheWrite1hTokens").and_then(Value::as_f64)),
            request_service_tier: old_rates.and_then(|r| optional_text(r, "requestServiceTier")).or_else(|| fast_tier.then(|| "fast".to_string())),
            service_tier: old_rates.and_then(|r| optional_text(r, "serviceTier")),
            kind: kind.to_owned(),
            ts: row.ts,
            historical: text_at(signature, 6) != "live",
        })?
    };
    let cost = priced.cost_usd;
    if cost.is_some_and(|c| !c.is_finite() || c < 0.0) {
        return Err(LedgerError::RepairPrice);
    }
    let subscription = kind == "oauth" || kind == "quota-api";
    signature[4] = Value::from(cost_source(kind, cost, subscription));
    // The count stays the record's own (`usage_event_cache_1h`), never part of the route.
    // The dispatched speed tier and missing output evidence cannot be rederived by the pricer.
    let sent_speed = old_rates.and_then(|r| optional_text(r, "sentSpeedTier"));
    let output_unknown = rate("outputTokensKnown") == Some(&Value::Bool(false));
    let preserved_extras: Vec<(&str, Value)> =
        ["inputAudioTokens", "webSearches", "outputImageTokens", "images"].into_iter().filter_map(|key| rate(key).cloned().map(|val| (key, val))).collect();
    let mut rates = priced.rates;
    if sent_speed.is_some() || output_unknown || !preserved_extras.is_empty() {
        let parsed = rates.as_deref().and_then(|text| serde_json::from_str::<serde_json::Map<String, Value>>(text).ok());
        if let Some(mut object) = parsed.or_else(|| output_unknown.then(serde_json::Map::new)) {
            if let Some(tier) = sent_speed {
                object.insert("sentSpeedTier".to_string(), Value::from(tier));
            }
            if output_unknown {
                object.insert("outputTokensKnown".to_string(), Value::Bool(false));
            }
            for (key, val) in preserved_extras {
                object.entry(key.to_string()).or_insert(val);
            }
            rates = Some(easyhub_js::json_stringify(&Value::Object(object)));
        }
    }
    signature[5] = rates.map_or(Value::Null, |rates| Value::from(crate::append::split_cache_1h(&rates).0.as_ref()));
    Ok(cost)
}
/// Decides every change without writing. `price` is called only for a record that moves to
/// another provider or is unpriced.
pub fn plan_repair(
    rows: Vec<Candidate>,
    options: &RepairOptions,
    price: &mut dyn FnMut(&PriceRequest) -> Result<Priced>,
) -> Result<(RepairReport, Vec<Change>)> {
    let mut report = RepairReport::default();
    let mut changes = Vec::new();
    for row in rows {
        let mut signature: Vec<Value> = serde_json::from_str(&row.signature)?;
        let original_provider = text_at(&signature, 0);
        let provider = options.provider_overrides.get(&original_provider).cloned().unwrap_or_else(|| original_provider.clone());
        let moved = provider != original_provider;
        let stored_kind = text_at(&signature, 2);
        let kind = if moved || is_agent_route(&provider) { route_kind(&provider).to_string() } else { stored_kind.clone() };
        let rekinded = kind != stored_kind;
        let model = text_at(&signature, 1);
        let mut cost = row.cost_usd;
        let old_rates: Option<Value> = match signature.get(5).and_then(Value::as_str) {
            Some(rates) => Some(serde_json::from_str(rates)?),
            None => None,
        };
        if moved || rekinded || text_at(&signature, 4) == "unpriced" {
            cost = reprice_signature(&row, &mut signature, &provider, &kind, &model, old_rates.as_ref(), price)?;
            if row.cost_usd.is_none() && cost.is_some() {
                report.repriced += 1;
            }
        }
        signature[0] = Value::from(provider.as_str());
        signature[2] = Value::from(kind.as_str());
        if moved {
            report.reattributed += 1;
        }
        if cost.is_none() {
            report.still_unpriced += 1;
        }
        let encoded = easyhub_js::json_stringify(&Value::Array(signature));
        if encoded == row.signature && cost == row.cost_usd {
            continue;
        }
        *report.changes.entry(format!("{original_provider} \u{2192} {provider} / {model}")).or_insert(0) += 1;
        changes.push(Change { row, encoded, cost });
    }
    Ok((report, changes))
}

/// Replaces `daily`/`day_sessions` with what the records say.
pub fn rebuild_indexes(tx: &Transaction) -> Result<()> {
    tx.execute_batch("DELETE FROM daily; DELETE FROM day_sessions;")?;
    let mut stmt = tx.prepare("SELECT * FROM events")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let rank: i64 = row.get("rank")?;
        let record = UsageRecord {
            id: row.get("id")?,
            ts: row.get("ts")?,
            day: row.get("day")?,
            provider: row.get("provider")?,
            model: row.get("model")?,
            kind: row.get("kind")?,
            session_id: row.get("session_id")?,
            owner_session_id: None,
            source_type: row.get::<_, Option<String>>("source_type")?.unwrap_or_default(),
            input: row.get("input")?,
            output: row.get("output")?,
            cache_read: row.get("cache_read")?,
            cache_write: row.get("cache_write")?,
            cost_usd: row.get("cost_usd")?,
            cost_source: row.get("cost_source")?,
            rates: None,
            origin: row.get("origin")?,
            duration_ms: row.get("duration_ms")?,
            account: String::new(),
            requested_model: String::new(),
            requested_provider: String::new(),
            status: "completed".to_string(),
            attempts: 1,
            ttft_ms: None,
            elapsed_ms: 0.0,
        };
        index_event(tx, &record, rank)?;
    }
    Ok(())
}

/// Inside the caller's write transaction: every change, the index rebuild, the immutability
/// check, the repair note.
fn apply_planned(tx: &Transaction, mut report: RepairReport, changes: &[Change], options: &RepairOptions, now_ms: i64) -> Result<RepairReport> {
    // Nothing is verified without a write: the whole-ledger hash is only taken around real ones.
    if changes.is_empty() {
        return Ok(report);
    }
    let before = integrity(tx)?;
    for change in changes {
        tx.prepare_cached("INSERT OR IGNORE INTO usage_routes(signature) VALUES (?1)")?.execute([&change.encoded])?;
        let route: i64 = tx.prepare_cached("SELECT id FROM usage_routes WHERE signature=?1")?.query_row([&change.encoded], |r| r.get(0))?;
        tx.prepare_cached("UPDATE usage_events SET route=?1,cost_usd=?2 WHERE id=?3")?.execute(params![route, change.cost, change.row.id])?;
    }
    rebuild_indexes(tx)?;
    let after = integrity(tx)?;
    if before != after {
        return Err(LedgerError::RepairIntegrity);
    }
    let note = serde_json::json!({
        "at": now_ms,
        "throughTs": options.through_ts,
        "providerOverrides": options.provider_overrides,
        "reattributed": report.reattributed,
        "repriced": report.repriced,
        "stillUnpriced": report.still_unpriced,
        "changes": report.changes,
        "integrity": after,
    });
    tx.prepare_cached("INSERT INTO metadata VALUES ('lastUsageRepair', ?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value")?
        .execute([note.to_string()])?;
    report.integrity = Some(after);
    Ok(report)
}

/// Bounded correction in one write transaction. Without changes nothing is written.
pub fn repair_usage_ledger(
    conn: &mut Connection,
    options: &RepairOptions,
    now_ms: i64,
    price: &mut dyn FnMut(&PriceRequest) -> Result<Priced>,
) -> Result<RepairReport> {
    options.validate()?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let rows = select_candidates(&tx, options)?;
    let (report, changes) = plan_repair(rows, options, price)?;
    let report = apply_planned(&tx, report, &changes, options, now_ms)?;
    tx.commit()?;
    Ok(report)
}

/// Applies a plan priced outside the write transaction, if every planned row still has the
/// route and cost it was priced from; otherwise writes nothing and reports `conflict`.
pub fn apply_repair_if_unchanged(
    conn: &mut Connection,
    report: RepairReport,
    changes: &[Change],
    options: &RepairOptions,
    now_ms: i64,
) -> Result<RepairReport> {
    options.validate()?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for change in changes {
        let now: Option<(i64, Option<f64>)> =
            tx.prepare_cached("SELECT route,cost_usd FROM usage_events WHERE id=?1")?.query_row([&change.row.id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        if now != Some((change.row.route, change.row.cost_usd)) {
            return Ok(RepairReport { conflict: true, integrity: None, ..report });
        }
    }
    let report = apply_planned(&tx, report, changes, options, now_ms)?;
    tx.commit()?;
    Ok(report)
}

/// Outcome of the one-time idempotent historical ledger correction pass.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoricalCorrectionReport {
    pub already_applied: bool,
    pub repriced: u64,
    pub reindexed_compaction: u64,
    pub integrity: Option<Integrity>,
}

/// One-time idempotent historical ledger correction:
/// 1. Reprices historical routes affected by served-tier, long Grok Fast, audio input, web-search,
///    and ChatGPT subscription image pricing fixes (preserving the whole-ledger immutability hash).
/// 2. Re-indexes historical `compaction` rows out of `daily.conversation = 1` / `day_sessions` and
///    drops stale `rollup_days` entries.
///
/// Guarded by `metadata.key = 'historicalCorrectionV1'` so re-runs are O(1) no-ops.
pub fn run_historical_correction(
    conn: &mut Connection,
    now_ms: i64,
    price: &mut dyn FnMut(&PriceRequest) -> Result<Priced>,
) -> Result<HistoricalCorrectionReport> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let existing: Option<String> =
        tx.prepare_cached("SELECT value FROM metadata WHERE key=?1")?.query_row([HISTORICAL_CORRECTION_KEY], |r| r.get(0)).optional()?;
    if existing.is_some() {
        return Ok(HistoricalCorrectionReport { already_applied: true, ..HistoricalCorrectionReport::default() });
    }

    let compaction_rows: i64 = tx.query_row(
        "SELECT COUNT(*) FROM usage_routes r CROSS JOIN usage_events e ON e.route=r.id
         WHERE lower(COALESCE(json_extract(r.signature,'$[3]'),''))='compaction'",
        [],
        |r| r.get(0),
    )?;

    let mut stmt = tx.prepare(
        "SELECT e.id,e.ts,e.route,e.input,e.output,e.cache_read,e.cache_write,e.cost_usd,r.signature,c.tokens
         FROM usage_routes r CROSS JOIN usage_events e ON e.route=r.id LEFT JOIN usage_event_cache_1h c ON c.id=e.id
         WHERE json_extract(r.signature,'$[4]') NOT IN ('none','local','provider','unpriced')
           AND (
             json_extract(json_extract(r.signature,'$[5]'),'$.serviceTier') IS NOT NULL
             OR json_extract(json_extract(r.signature,'$[5]'),'$.requestServiceTier') IS NOT NULL
             OR json_extract(json_extract(r.signature,'$[5]'),'$.sentSpeedTier') IS NOT NULL
             OR json_extract(json_extract(r.signature,'$[5]'),'$.inputAudioTokens') IS NOT NULL
             OR json_extract(json_extract(r.signature,'$[5]'),'$.webSearches') IS NOT NULL
             OR json_extract(json_extract(r.signature,'$[5]'),'$.outputImageTokens') IS NOT NULL
             OR json_extract(json_extract(r.signature,'$[5]'),'$.images') IS NOT NULL
             OR lower(COALESCE(json_extract(r.signature,'$[1]'),'')) LIKE 'grok-4%'
             OR lower(COALESCE(json_extract(r.signature,'$[1]'),'')) LIKE 'gpt-image-%'
             OR lower(COALESCE(json_extract(r.signature,'$[1]'),''))='chatgpt-image-latest'
           )
         ORDER BY e.ts,e.id",
    )?;
    let candidates: Vec<Candidate> = stmt
        .query_map([], |row| {
            Ok(Candidate {
                id: row.get(0)?,
                ts: row.get(1)?,
                route: row.get(2)?,
                input: row.get(3)?,
                output: row.get(4)?,
                cache_read: row.get(5)?,
                cache_write: row.get(6)?,
                cost_usd: row.get(7)?,
                signature: row.get(8)?,
                cache_write_1h: row.get(9)?,
            })
        })?
        .collect::<std::result::Result<_, _>>()?;
    drop(stmt);

    let mut changes: Vec<Change> = Vec::new();
    for row in candidates {
        let mut signature: Vec<Value> = serde_json::from_str(&row.signature)?;
        let provider = text_at(&signature, 0);
        let model = text_at(&signature, 1);
        let kind = if is_agent_route(&provider) { route_kind(&provider).to_string() } else { text_at(&signature, 2) };
        let old_rates: Option<Value> = match signature.get(5).and_then(Value::as_str) {
            Some(rates) => Some(serde_json::from_str(rates)?),
            None => None,
        };
        let cost = reprice_signature(&row, &mut signature, &provider, &kind, &model, old_rates.as_ref(), price)?;
        signature[2] = Value::from(kind.as_str());
        let encoded = easyhub_js::json_stringify(&Value::Array(signature));
        if encoded != row.signature || cost != row.cost_usd {
            changes.push(Change { row, encoded, cost });
        }
    }

    let mut report = HistoricalCorrectionReport {
        already_applied: false,
        repriced: changes.len() as u64,
        reindexed_compaction: u64::try_from(compaction_rows.max(0)).unwrap_or(0),
        integrity: None,
    };

    if !changes.is_empty() || compaction_rows > 0 {
        let before = integrity(&tx)?;
        for change in &changes {
            tx.prepare_cached("INSERT OR IGNORE INTO usage_routes(signature) VALUES (?1)")?.execute([&change.encoded])?;
            let route: i64 = tx.prepare_cached("SELECT id FROM usage_routes WHERE signature=?1")?.query_row([&change.encoded], |r| r.get(0))?;
            tx.prepare_cached("UPDATE usage_events SET route=?1,cost_usd=?2 WHERE id=?3")?.execute(params![route, change.cost, change.row.id])?;
        }
        rebuild_indexes(&tx)?;
        tx.execute_batch("DELETE FROM rollup_days;")?;
        let after = integrity(&tx)?;
        if before != after {
            return Err(LedgerError::RepairIntegrity);
        }
        report.integrity = Some(after);
    }

    let note = serde_json::json!({
        "at": now_ms,
        "repriced": report.repriced,
        "reindexedCompaction": report.reindexed_compaction,
    });
    tx.prepare_cached("INSERT INTO metadata VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value")?
        .execute(params![HISTORICAL_CORRECTION_KEY, note.to_string()])?;
    tx.commit()?;
    Ok(report)
}
