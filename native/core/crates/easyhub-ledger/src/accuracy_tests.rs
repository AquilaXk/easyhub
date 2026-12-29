//! Clean-room tests for Track 3 ledger accuracy:
//! shared-meter providers counted together, compaction summary separation from chat usage and
//! conversation cache-hit rate, strict 100% cache-hit reporting, one-time idempotent historical
//! ledger correction, full-period 1% plan value, and incremental reads of newly appended records.

use std::collections::BTreeMap;

use serde_json::json;

use crate::append::UsageRecord;
use crate::append::append_batch;
use crate::db::Connection;
use crate::measure::cache_hit_rate;
use crate::measure::is_conversation_source;
use crate::quota::QuotaHistoryQuery;
use crate::quota::QuotaReading;
use crate::quota::QuotaSample;
use crate::quota::read_quota_history;
use crate::quota::record_quota_samples;
use crate::quota::shared_meter_providers;
use crate::repair::Priced;
use crate::repair::run_historical_correction;
use crate::requests::read_events_after;
use crate::rollup::RollupQuery;
use crate::rollup::rollup_usage;
use crate::schema::prepare;
use crate::stats::UsageStatsOptions;
use crate::stats::session_usage_snapshot;
use crate::stats::usage_stats_snapshot;
use crate::sums::read_session_usage;

fn make_record(id: &str, ts: i64, provider: &str, model: &str, source_type: &str, input: f64, output: f64, cache_read: f64, cost: Option<f64>) -> UsageRecord {
    serde_json::from_value(json!({
        "id": id,
        "ts": ts,
        "day": "2026-11-05",
        "provider": provider,
        "model": model,
        "kind": if provider.ends_with("-oauth") || provider.starts_with("acp-") { "oauth" } else { "api" },
        "sessionId": "sess-1",
        "sourceType": source_type,
        "input": input,
        "output": output,
        "cacheRead": cache_read,
        "cacheWrite": 0,
        "costUsd": cost,
        "costSource": if cost.is_some() { "catalog" } else { "unpriced" },
        "origin": "live",
        "durationMs": 500
    }))
    .unwrap()
}

#[test]
fn compaction_excluded_from_conversation_cache_hit_and_100_percent_only_when_full_prompt_hits() {
    assert!(!is_conversation_source(Some("compaction")));
    assert!(is_conversation_source(Some("user")));

    // Strict 100% rule: 999,999 / 1,000,000 must NOT round up to 1.0.
    assert_eq!(cache_hit_rate(1_000_000.0, 1_000_000.0), 1.0);
    assert_eq!(cache_hit_rate(999_999.0, 1_000_000.0), 0.9999);
    assert_eq!(cache_hit_rate(999_950.0, 1_000_000.0), 0.9999);
    assert_eq!(cache_hit_rate(500.0, 1_000.0), 0.5);

    let dir = tempfile::tempdir().unwrap();
    let mut conn = Connection::open(dir.path().join("ledger.sqlite")).unwrap();
    prepare(&mut conn).unwrap();
    let ts = easyhub_js::time::local_to_utc_ms(2026, 11, 5, 12, 0, 0, 0) as i64;
    append_batch(
        &mut conn,
        &[
            // Chat turn: 100% cache hit (0 uncached input, 1000 cache read)
            make_record("chat-1", ts, "anthropic", "claude-sonnet-4-6", "user", 0.0, 100.0, 1000.0, Some(0.05)),
            // Compaction turn on same session: 0% cache hit (5000 uncached input, 0 cache read)
            make_record("comp-1", ts + 1000, "anthropic", "claude-sonnet-4-6", "compaction", 5000.0, 500.0, 0.0, Some(0.02)),
        ],
    )
    .unwrap();

    let rollup = rollup_usage(&conn, &RollupQuery::days("2026-11-05", "2026-11-05")).unwrap().to_value();
    let conv_stats = usage_stats_snapshot(
        &rollup,
        None,
        &UsageStatsOptions { days: json!(7), source: Some("conversation".into()), ..UsageStatsOptions::default() },
        None,
        ts + 60_000,
    );
    let all_stats = usage_stats_snapshot(&rollup, None, &UsageStatsOptions { days: json!(7), ..UsageStatsOptions::default() }, None, ts + 60_000);

    assert_eq!(conv_stats["totals"]["turns"], json!(1), "compaction excluded from conversation turns");
    assert_eq!(conv_stats["totals"]["cacheHitRate"].as_f64(), Some(1.0), "conversation cache hit rate excludes compaction");
    assert_eq!(all_stats["totals"]["turns"], json!(2), "all totals still include compaction");
    assert!(all_stats["totals"]["cacheHitRate"].as_f64().unwrap() < 0.25);

    // Session snapshot also separates compaction and excludes it from conversation cacheHitRate.
    let session = read_session_usage(&conn, &["sess-1".into()], &[]).unwrap();
    assert_eq!(session["compaction"]["turns"], json!(1));
    let snap = session_usage_snapshot(&session);
    assert_eq!(snap["cacheHitRate"].as_f64(), Some(1.0));
}

#[test]
fn shared_meter_providers_counted_together_and_full_period_plan_value_ignores_single_small_step() {
    assert!(shared_meter_providers("openai-oauth").contains(&"acp-codex"));
    assert!(shared_meter_providers("anthropic-oauth").contains(&"acp-claude"));

    let dir = tempfile::tempdir().unwrap();
    let mut conn = Connection::open(dir.path().join("ledger.sqlite")).unwrap();
    prepare(&mut conn).unwrap();
    let t0 = easyhub_js::time::local_to_utc_ms(2026, 11, 5, 10, 0, 0, 0) as i64;
    let reset = t0 + 5 * 3_600_000;

    // 6 records via openai-oauth ($1 each) + 6 records via acp-codex ($1 each) = 12 records, $12 across 12% rise.
    let mut rows = Vec::new();
    let mut samples = Vec::new();
    for i in 0..12_i64 {
        let ts = t0 + (i + 1) * 60_000;
        let provider = if i % 2 == 0 { "openai-oauth" } else { "acp-codex" };
        let mut r = make_record(&format!("sm-{i}"), ts, provider, "gpt-6.2-astra", "user", 100.0, 50.0, 0.0, Some(1.0));
        r.account = if provider == "openai-oauth" { "acct-1".into() } else { String::new() };
        rows.push(r);
        samples.push(QuotaReading {
            provider: "openai-oauth".into(),
            account: "acct-1".into(),
            label: "5H".into(),
            rolling: false,
            sample: QuotaSample { ts, used_pct: (i + 1) as f64, reset_at: Some(reset) },
        });
    }
    append_batch(&mut conn, &rows).unwrap();
    record_quota_samples(&mut conn, &samples).unwrap();

    let history = read_quota_history(
        &conn,
        &QuotaHistoryQuery { provider: "openai-oauth".into(), account: "acct-1".into(), label: "5H".into(), in_use: BTreeMap::new(), ..Default::default() },
        t0 + 20 * 60_000,
    )
    .unwrap();
    assert_eq!(history["totals"]["turns"], json!(12), "both openai-oauth and acp-codex counted together");
    assert_eq!(history["summary"]["costPerPercent"].as_f64(), Some(1.0), "full period $12 / 12% = $1.00 per 1%");

    // A single small 1% step (even with 10 tiny records) must NOT fabricate a noisy 1% plan value.
    let dir2 = tempfile::tempdir().unwrap();
    let mut conn2 = Connection::open(dir2.path().join("ledger.sqlite")).unwrap();
    prepare(&mut conn2).unwrap();
    let tiny: Vec<UsageRecord> = (0..10_i64)
        .map(|i| {
            let mut r = make_record(&format!("tiny-{i}"), t0 + (i + 1) * 1000, "openai-oauth", "gpt-6.2-astra", "user", 10.0, 5.0, 0.0, Some(0.01));
            r.account = "acct-1".into();
            r
        })
        .collect();
    append_batch(&mut conn2, &tiny).unwrap();
    record_quota_samples(
        &mut conn2,
        &[QuotaReading {
            provider: "openai-oauth".into(),
            account: "acct-1".into(),
            label: "5H".into(),
            rolling: false,
            sample: QuotaSample { ts: t0 + 15_000, used_pct: 1.0, reset_at: Some(reset) },
        }],
    )
    .unwrap();
    let small = read_quota_history(
        &conn2,
        &QuotaHistoryQuery { provider: "openai-oauth".into(), account: "acct-1".into(), label: "5H".into(), in_use: BTreeMap::new(), ..Default::default() },
        t0 + 60_000,
    )
    .unwrap();
    assert!(small["summary"]["costPerPercent"].is_null(), "single 1% step must not emit noisy 1% plan value: {small}");
}

#[test]
fn historical_correction_is_one_time_idempotent_and_incremental_reads_skip_seen_records() {
    let dir = tempfile::tempdir().unwrap();
    let mut conn = Connection::open(dir.path().join("ledger.sqlite")).unwrap();
    prepare(&mut conn).unwrap();
    let ts = easyhub_js::time::local_to_utc_ms(2026, 11, 5, 14, 0, 0, 0) as i64;
    let mut grok_fast = make_record("gf-1", ts, "xai", "grok-4.7", "user", 300_000.0, 0.0, 0.0, Some(1.2));
    grok_fast.rates = Some(json!({ "requestServiceTier": "fast", "inputCostPerM": 4.0 }).to_string());
    let comp = make_record("cmp-1", ts + 1000, "anthropic", "claude-sonnet-4-6", "compaction", 1000.0, 200.0, 0.0, Some(0.01));
    append_batch(&mut conn, &[grok_fast, comp]).unwrap();

    // Simulate legacy database where compaction was indexed with conversation = 1.
    conn.execute("UPDATE daily SET conversation = 1 WHERE provider = 'anthropic'", []).unwrap();

    let first = run_historical_correction(&mut conn, ts + 5000, &mut |req| {
        if req.model == "grok-4.7" {
            Ok(Priced { cost_usd: Some(1.8), rates: Some(json!({ "requestServiceTier": "fast", "inputCostPerM": 6.0 }).to_string()) })
        } else {
            Ok(Priced { cost_usd: Some(0.01), rates: None })
        }
    })
    .unwrap();
    assert!(!first.already_applied);
    assert_eq!(first.repriced, 1);
    assert_eq!(first.reindexed_compaction, 1);
    assert!(first.integrity.is_some());

    // Compaction row is now indexed with conversation = 0.
    let conv_flag: i64 = conn.query_row("SELECT conversation FROM daily WHERE provider = 'anthropic'", [], |r| r.get(0)).unwrap();
    assert_eq!(conv_flag, 0);

    // Second run is an immediate O(1) idempotent no-op.
    let second = run_historical_correction(&mut conn, ts + 6000, &mut |_| panic!("must not re-price on second run")).unwrap();
    assert!(second.already_applied);
    assert_eq!(second.repriced, 0);

    // Incremental reads read ONLY newly appended records after the cursor.
    let (batch1, cursor1) = read_events_after(&conn, None, ts + 10_000, 100).unwrap();
    assert_eq!(batch1.len(), 2);
    let cursor1 = cursor1.expect("cursor after batch1");

    // No new records -> empty read.
    let (empty, cursor_same) = read_events_after(&conn, Some(&cursor1), ts + 20_000, 100).unwrap();
    assert!(empty.is_empty());
    assert_eq!(cursor_same, Some(cursor1.clone()));

    // Append one new record at same ms AND one later ms -> incremental read returns ONLY those 2 new records.
    append_batch(
        &mut conn,
        &[
            make_record("zzz-same-ts", ts + 1000, "openai", "gpt-6-sol", "user", 10.0, 5.0, 0.0, Some(0.01)),
            make_record("newer-1", ts + 2000, "openai", "gpt-6-sol", "user", 20.0, 10.0, 0.0, Some(0.02)),
        ],
    )
    .unwrap();
    let (batch2, cursor2) = read_events_after(&conn, Some(&cursor1), ts + 20_000, 100).unwrap();
    assert_eq!(batch2.len(), 2, "must return only the 2 newly appended records");
    assert_eq!(batch2[0].provider, "openai");
    assert_eq!(batch2[1].ts, ts + 2000);
    assert!(cursor2.is_some());
}
