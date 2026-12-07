//! The API-key balance lookups against Node's own module (`record-api-usage.mjs`): every request each
//! lookup puts on the wire, what it makes of the answer, the cache file it keeps and its 5-minute /
//! 1-hour freshness, over the same scripted network, environment, keychain and clock.

use std::collections::HashMap;
use std::sync::atomic::AtomicI64;
use std::sync::atomic::Ordering;

use async_trait::async_trait;
use bytes::Bytes;
use easyhub_core_api::domain::provider::DeliveryState;
use easyhub_core_api::domain::provider::ErrorKind;
use easyhub_core_api::domain::provider::ProviderError;
use easyhub_core_api::domain::provider::WireRequest;

use super::super::usage_ports::RoutedUsageHttp;
use super::*;
use crate::registry::keys::MemoryVault;
use crate::transport::Exchange;
use crate::transport::http::HttpResponse;
use crate::transport::http::HttpSend;
use crate::transport::testing::Once;
use serde_json::json;

struct Reply {
    url: String,
    status: u16,
    text: String,
    fail: bool,
    used: bool,
}

/// The scripted network: a request is answered by the first unused reply for its URL; anything else
/// is a connection that never opens. Replies stay consumed across a flow's operations.
struct Net {
    replies: Mutex<Vec<Reply>>,
    seen: Mutex<Vec<(WireRequest, Exchange)>>,
}

#[async_trait]
impl HttpSend for Net {
    async fn send(&self, request: WireRequest, exchange: Exchange) -> Result<HttpResponse, ProviderError> {
        let url = request.url.clone();
        self.seen.lock().unwrap().push((request, exchange));
        let mut replies = self.replies.lock().unwrap();
        match replies.iter_mut().find(|r| r.url == url && !r.used) {
            Some(reply) => {
                reply.used = true;
                if reply.fail {
                    return Err(ProviderError::new(ErrorKind::Transient, DeliveryState::NotSent));
                }
                Ok(HttpResponse { status: reply.status, headers: Vec::new(), body: Box::new(Once(Some(Bytes::from(reply.text.clone())))) })
            }
            None => Err(ProviderError::new(ErrorKind::Transient, DeliveryState::NotSent)),
        }
    }
}

struct Env(HashMap<String, String>);

impl Environment for Env {
    fn var(&self, name: &str) -> Option<String> {
        self.0.get(name).cloned()
    }
}

#[test]
fn money_reads_text_numbers_and_nested_forms() {
    let money = |v: Value| money_number(Some(&v));
    assert_eq!(money(serde_json::json!("$1,234.50")), Some(1234.5));
    assert_eq!(money(serde_json::json!({ "cents": 250 })), Some(2.5));
    assert_eq!(money(serde_json::json!({ "balance": { "usd": " 7.5 " } })), Some(7.5));
    assert_eq!(money(serde_json::json!({ "usd": 0, "cents": 5 })), Some(0.0));
    assert_eq!(money(serde_json::json!("many")), None);
    assert_eq!(money(serde_json::json!(true)), None);
}

// Test files go through the durability lane and `easyhub_statefile`, as the tree's other tests do.

/// An API-key lookup that outlives its timer ends 6.5 s in, with the text of an aborted request.
#[tokio::test(start_paused = true)]
async fn a_lookup_that_is_never_answered_ends_after_six_and_a_half_seconds() {
    use crate::transport::site_probe::TimingOut;

    let dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(MemoryVault::default());
    let env: Arc<dyn Environment> =
        Arc::new(Env(HashMap::from([("XAI_MANAGEMENT_API_KEY".to_owned(), "k".to_owned()), ("XAI_TEAM_ID".to_owned(), "t".to_owned())])));
    let tokens = easyhub_rt::testing::tokens();
    let transport = TimingOut::new();
    let service = ApiUsageService::new(
        Arc::new(RoutedUsageHttp::following(transport.clone())),
        ApiKeyStore::new(vault.clone(), env.clone(), false),
        vault,
        env,
        CredentialIo { read: tokens.interactive_io, write: tokens.durability_io },
        dir.path().to_path_buf(),
        Arc::new(|| 0),
    );
    let error = service.fetch("xai", true).await.err().expect("never answers");
    let seen = transport.seen();
    assert_eq!(seen[0].after, std::time::Duration::from_millis(6500));
    assert_eq!((seen[0].text.as_str(), error.message.as_str()), ("This operation was aborted", "This operation was aborted"));
}

// the lookups over a scripted network

const DEEPSEEK_URL: &str = "https://api.deepseek.com/user/balance";
const BALANCE: &str = r#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"1.00"},{"currency":"USD","total_balance":"12.34567"}]}"#;

fn reply(status: u16, text: &str) -> Reply {
    Reply { url: DEEPSEEK_URL.to_owned(), status, text: text.to_owned(), fail: false, used: false }
}

struct Lookups {
    service: ApiUsageService,
    net: Arc<Net>,
    now: Arc<AtomicI64>,
    vault: Arc<MemoryVault>,
    _dir: tempfile::TempDir,
}

fn lookups(replies: Vec<Reply>, env: &[(&str, &str)]) -> Lookups {
    let dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(MemoryVault::default());
    let env: Arc<dyn Environment> = Arc::new(Env(env.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()));
    let net = Arc::new(Net { replies: Mutex::new(replies), seen: Mutex::default() });
    let tokens = easyhub_rt::testing::tokens();
    let now = Arc::new(AtomicI64::new(1_700_000_000_000));
    let clock = now.clone();
    let service = ApiUsageService::new(
        Arc::new(RoutedUsageHttp::following(net.clone())),
        ApiKeyStore::new(vault.clone(), env.clone(), false),
        vault.clone(),
        env,
        CredentialIo { read: tokens.interactive_io, write: tokens.durability_io },
        dir.path().to_path_buf(),
        Arc::new(move || clock.load(Ordering::SeqCst)),
    );
    Lookups { service, net, now, vault, _dir: dir }
}

impl Lookups {
    fn asked(&self) -> usize {
        self.net.seen.lock().unwrap().len()
    }
}

const KEY: [(&str, &str); 1] = [("DEEPSEEK_API_KEY", "deepseek-test-key")];

#[tokio::test]
async fn a_deepseek_lookup_sends_the_key_and_reports_the_dollar_balance_to_four_places() {
    let l = lookups(vec![reply(200, BALANCE)], &KEY);
    let snapshot = l.service.fetch("deepseek", false).await.unwrap().expect("a snapshot");
    assert_eq!(snapshot["balance"]["remainingUsd"], 12.3457);
    assert_eq!((snapshot["balance"]["currency"].clone(), snapshot["available"].clone()), (json!("USD"), json!(true)));
    let seen = l.net.seen.lock().unwrap();
    let (request, exchange) = &seen[0];
    let bearer = request.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("authorization")).map(|(_, v)| v.as_str());
    assert_eq!(bearer, Some("Bearer deepseek-test-key"));
    assert_eq!(exchange.liveness.total_deadline(), Some(Duration::from_millis(6_500)));
}

#[tokio::test]
async fn a_provider_without_a_key_has_no_snapshot_and_asks_nobody() {
    let l = lookups(vec![reply(200, BALANCE)], &[]);
    assert_eq!(l.service.fetch("deepseek", false).await.unwrap(), None);
    assert_eq!(l.asked(), 0);
}

#[tokio::test]
async fn a_snapshot_is_served_from_the_cache_for_five_minutes_and_a_forced_lookup_asks_again() {
    let l = lookups(vec![reply(200, BALANCE), reply(200, BALANCE), reply(200, BALANCE)], &KEY);
    l.service.fetch("deepseek", false).await.unwrap();
    l.now.fetch_add(5 * 60_000, Ordering::SeqCst);
    l.service.fetch("deepseek", false).await.unwrap();
    assert_eq!(l.asked(), 1, "exactly five minutes old is still live");
    l.now.fetch_add(1, Ordering::SeqCst);
    l.service.fetch("deepseek", false).await.unwrap();
    assert_eq!(l.asked(), 2, "a millisecond older is asked again");
    l.service.fetch("deepseek", true).await.unwrap();
    assert_eq!(l.asked(), 3, "force skips the cache");
}

#[tokio::test]
async fn a_stale_snapshot_is_still_offered_for_an_hour_when_staleness_is_allowed() {
    let l = lookups(vec![reply(200, BALANCE)], &KEY);
    l.service.fetch("deepseek", false).await.unwrap();
    l.now.fetch_add(30 * 60_000, Ordering::SeqCst);
    assert!(l.service.cached("deepseek", false).await.is_none());
    assert!(l.service.cached("deepseek", true).await.is_some());
    l.now.fetch_add(31 * 60_000, Ordering::SeqCst);
    assert!(l.service.cached("deepseek", true).await.is_none(), "an hour is the limit");
}

#[tokio::test]
async fn a_snapshot_measured_under_another_key_is_not_served_after_the_key_changes() {
    let l = lookups(vec![reply(200, BALANCE), reply(200, BALANCE)], &[]);
    l.vault.set("agent.deepseek.apiKey", "old-key").await.unwrap();
    l.service.fetch("deepseek", false).await.unwrap().expect("a snapshot");
    assert!(l.service.cached("deepseek", true).await.is_some());
    l.vault.set("agent.deepseek.apiKey", "new-key").await.unwrap();
    assert!(l.service.cached("deepseek", true).await.is_none(), "the old key's reading is not the new key's");
    l.service.fetch("deepseek", false).await.unwrap().expect("a snapshot");
    assert_eq!(l.asked(), 2, "the new key is asked, not served from the cache");
    assert!(l.service.cached("deepseek", true).await.is_some());
}

#[tokio::test]
async fn a_refusal_reads_as_an_unavailable_snapshot_that_is_not_cached() {
    let l = lookups(vec![reply(401, r#"{"error":{"message":"bad key"}}"#), reply(401, r#"{"error":{"message":"bad key"}}"#)], &KEY);
    let snapshot = l.service.fetch("deepseek", false).await.unwrap().expect("a snapshot");
    assert_eq!(snapshot["unavailable"]["status"], 401);
    assert_eq!(snapshot["unavailable"]["message"], "bad key");
    l.service.fetch("deepseek", false).await.unwrap();
    assert_eq!(l.asked(), 2, "an unavailable answer is asked again");
}

#[tokio::test]
async fn any_other_failure_is_the_callers_error() {
    let l = lookups(vec![reply(500, "{}")], &KEY);
    let error = l.service.fetch("deepseek", false).await.expect_err("a server error");
    assert_eq!((error.message.as_str(), error.status), ("usage fetch failed (500)", Some(500)));
}

#[tokio::test]
async fn openrouter_fetches_key_and_credits_and_handles_partial_refusal_and_oversized_body() {
    let env = [("OPENROUTER_API_KEY", "or-test-key")];
    let l = lookups(
        vec![
            Reply {
                url: "https://openrouter.ai/api/v1/key".into(),
                status: 200,
                text: r#"{"data":{"usage":12.5,"limit":50.0,"limit_remaining":37.5,"is_free_tier":false}}"#.into(),
                fail: false,
                used: false,
            },
            Reply {
                url: "https://openrouter.ai/api/v1/credits".into(),
                status: 200,
                text: r#"{"data":{"total_credits":100.0,"total_usage":20.0}}"#.into(),
                fail: false,
                used: false,
            },
        ],
        &env,
    );
    let snap = l.service.fetch("openrouter", false).await.unwrap().expect("openrouter snapshot");
    assert_eq!(snap["provider"], "openrouter");
    assert_eq!(snap["source"], "openrouter-api");
    assert_eq!(snap["balance"]["remainingUsd"], 37.5);
    assert_eq!(snap["balance"]["usedUsd"], 12.5);
    assert_eq!(snap["balance"]["limitUsd"], 50.0);
    assert_eq!(snap["isFreeTier"], false);

    // Partial refusal: /credits returns 403 while /key succeeds -> still produces snapshot.
    let partial = lookups(
        vec![
            Reply {
                url: "https://openrouter.ai/api/v1/key".into(),
                status: 200,
                text: r#"{"data":{"usage":4.25,"limit":10.0,"limit_remaining":5.75}}"#.into(),
                fail: false,
                used: false,
            },
            Reply {
                url: "https://openrouter.ai/api/v1/credits".into(),
                status: 403,
                text: r#"{"error":{"message":"provisioning key required"}}"#.into(),
                fail: false,
                used: false,
            },
        ],
        &env,
    );
    let snap = partial.service.fetch("openrouter", false).await.unwrap().expect("partial openrouter snapshot");
    assert_eq!(snap["balance"]["remainingUsd"], 5.75);

    // Oversized response fails closed.
    let oversized = lookups(
        vec![
            Reply { url: "https://openrouter.ai/api/v1/key".into(), status: 200, text: " ".repeat(MAX_USAGE_RESPONSE_BYTES + 1), fail: false, used: false },
            Reply { url: "https://openrouter.ai/api/v1/credits".into(), status: 200, text: " ".repeat(MAX_USAGE_RESPONSE_BYTES + 1), fail: false, used: false },
        ],
        &env,
    );
    assert!(oversized.service.fetch("openrouter", true).await.is_err());
}

#[tokio::test]
async fn retry_backoff_last_successful_fallback_and_passive_observe_usage() {
    let l = lookups(vec![reply(200, BALANCE), reply(429, "{}"), reply(200, BALANCE)], &KEY);
    // Initial success populates lastSuccessful.
    let first = l.service.fetch("deepseek", false).await.unwrap().expect("first reading");
    assert_eq!(first["balance"]["remainingUsd"], 12.3457);
    assert_eq!(l.asked(), 1);

    // Expire live TTL (5 min + 1 ms), next fetch hits 429 -> sets retryAt backoff and returns lastSuccessful.
    l.now.fetch_add(5 * 60_000 + 1, Ordering::SeqCst);
    let fallback = l.service.fetch("deepseek", false).await.unwrap().expect("fallback to lastSuccessful");
    assert_eq!(fallback["balance"]["remainingUsd"], 12.3457);
    assert_eq!(l.asked(), 2);
    assert!(l.service.retry_at("deepseek").is_some());

    // Inside retryAt backoff window, non-forced fetch does not hit the network and serves lastSuccessful.
    let during_backoff = l.service.fetch("deepseek", false).await.unwrap().expect("served during backoff");
    assert_eq!(during_backoff["balance"]["remainingUsd"], 12.3457);
    assert_eq!(l.asked(), 2);

    // Passive header observation updates quotaWindows without any network call.
    let observed = l
        .service
        .observe_usage("deepseek", &[("x-ratelimit-limit-requests".into(), "100".into()), ("x-ratelimit-remaining-requests".into(), "40".into())])
        .await
        .expect("observed snapshot");
    assert_eq!(observed["quotaWindows"][0]["label"], "Requests");
    assert_eq!(observed["quotaWindows"][0]["usedPct"], 60.0);
    assert_eq!(l.asked(), 2);

    // After backoff expires, a non-forced fetch queries the network again and clears backoff.
    l.now.fetch_add(60_000, Ordering::SeqCst);
    let recovered = l.service.fetch("deepseek", false).await.unwrap().expect("recovered");
    assert_eq!(recovered["balance"]["remainingUsd"], 12.3457);
    assert_eq!(l.asked(), 3);
    assert_eq!(l.service.retry_at("deepseek"), None);
}

#[tokio::test]
async fn concurrent_fetches_are_deduplicated_into_a_single_flight() {
    use std::sync::atomic::AtomicUsize;

    struct GatedHttp {
        calls: AtomicUsize,
        gate: Arc<tokio::sync::Notify>,
        started: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl UsageHttp for GatedHttp {
        async fn get(&self, _url: &str, _headers: &[(String, String)], _timeout: Duration) -> Result<super::super::oauth_usage::UsageResponse, UsageError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.started.notify_one();
            self.gate.notified().await;
            Ok(super::super::oauth_usage::UsageResponse { status: 200, body: BALANCE.into(), headers: Vec::new() })
        }

        async fn post_json(&self, _: &str, _: &[(String, String)], _: &Value, _: Duration) -> Result<super::super::oauth_usage::UsageResponse, UsageError> {
            Err(UsageError::new("unused"))
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(MemoryVault::default());
    let env: Arc<dyn Environment> = Arc::new(Env(HashMap::from([("DEEPSEEK_API_KEY".into(), "k".into())])));
    let tokens = easyhub_rt::testing::tokens();
    let gate = Arc::new(tokio::sync::Notify::new());
    let started = Arc::new(tokio::sync::Notify::new());
    let http = Arc::new(GatedHttp { calls: AtomicUsize::new(0), gate: gate.clone(), started: started.clone() });
    let service = Arc::new(ApiUsageService::new(
        http.clone(),
        ApiKeyStore::new(vault.clone(), env.clone(), false),
        vault,
        env,
        CredentialIo { read: tokens.interactive_io, write: tokens.durability_io },
        dir.path().to_path_buf(),
        Arc::new(|| 1_700_000_000_000),
    ));

    let s1 = service.clone();
    let s2 = service.clone();
    let t1 = tokio::spawn(async move { s1.fetch("deepseek", false).await });
    started.notified().await;
    let t2 = tokio::spawn(async move { s2.fetch("deepseek", false).await });
    tokio::task::yield_now().await;
    gate.notify_waiters();

    let r1 = t1.await.unwrap().unwrap().expect("r1");
    let r2 = t2.await.unwrap().unwrap().expect("r2");
    assert_eq!(r1["balance"]["remainingUsd"], 12.3457);
    assert_eq!(r2["balance"]["remainingUsd"], 12.3457);
    assert_eq!(http.calls.load(Ordering::SeqCst), 1, "concurrent fetches must share one flight");
}

#[tokio::test]
async fn openrouter_keeps_key_and_account_credit_scopes_coherent_and_propagates_partial_errors() {
    let env = [("OPENROUTER_API_KEY", "sk-or-test")];

    // Unlimited key (limit: null, usage: 0.0) + account credits (20.0 total, 5.0 used) must use account totals coherently.
    let unlimited = lookups(
        vec![
            Reply {
                url: "https://openrouter.ai/api/v1/key".into(),
                status: 200,
                text: r#"{"data":{"usage":0.0,"limit":null,"limit_remaining":null,"is_free_tier":false}}"#.into(),
                fail: false,
                used: false,
            },
            Reply {
                url: "https://openrouter.ai/api/v1/credits".into(),
                status: 200,
                text: r#"{"data":{"total_credits":20.0,"total_usage":5.0}}"#.into(),
                fail: false,
                used: false,
            },
        ],
        &env,
    );
    let snap = unlimited.service.fetch("openrouter", false).await.unwrap().expect("unlimited key snapshot");
    assert_eq!(snap["balance"]["limitUsd"], 20.0);
    assert_eq!(snap["balance"]["usedUsd"], 5.0);
    assert_eq!(snap["balance"]["remainingUsd"], 15.0);

    // Key with explicit cap (limit: 10.0, usage: 3.0, no limit_remaining) derives remaining 7.0 rather than leaking account's 45.0.
    let capped = lookups(
        vec![
            Reply {
                url: "https://openrouter.ai/api/v1/key".into(),
                status: 200,
                text: r#"{"data":{"usage":3.0,"limit":10.0}}"#.into(),
                fail: false,
                used: false,
            },
            Reply {
                url: "https://openrouter.ai/api/v1/credits".into(),
                status: 200,
                text: r#"{"data":{"total_credits":50.0,"total_usage":5.0}}"#.into(),
                fail: false,
                used: false,
            },
        ],
        &env,
    );
    let snap = capped.service.fetch("openrouter", false).await.unwrap().expect("capped key snapshot");
    assert_eq!(snap["balance"]["limitUsd"], 10.0);
    assert_eq!(snap["balance"]["usedUsd"], 3.0);
    assert_eq!(snap["balance"]["remainingUsd"], 7.0);

    // Empty /key 200 + 429 /credits must propagate the 429 error instead of returning Ok(None).
    let partial_err = lookups(
        vec![
            Reply { url: "https://openrouter.ai/api/v1/key".into(), status: 200, text: r#"{"data":{}}"#.into(), fail: false, used: false },
            Reply { url: "https://openrouter.ai/api/v1/credits".into(), status: 429, text: "{}".into(), fail: false, used: false },
        ],
        &env,
    );
    let err = partial_err.service.fetch("openrouter", false).await.unwrap_err();
    assert_eq!(err.status, Some(429));
    assert!(partial_err.service.retry_at("openrouter").is_some());
}

#[tokio::test]
async fn routed_usage_http_aborts_streaming_body_past_byte_cap_without_reading_trailing_chunks() {
    use std::sync::atomic::AtomicUsize;

    use crate::transport::http::BodyStream;

    struct BombStream {
        polls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl BodyStream for BombStream {
        async fn next(&mut self) -> Option<Result<Bytes, easyhub_core_api::domain::provider::TransportFault>> {
            let idx = self.polls.fetch_add(1, Ordering::SeqCst);
            if idx < 10 { Some(Ok(Bytes::from(vec![b'x'; 256 * 1024]))) } else { None }
        }
    }

    struct BombNet {
        polls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl HttpSend for BombNet {
        async fn send(&self, _: WireRequest, _: Exchange) -> Result<HttpResponse, ProviderError> {
            Ok(HttpResponse { status: 200, headers: Vec::new(), body: Box::new(BombStream { polls: self.polls.clone() }) })
        }
    }

    let polls = Arc::new(AtomicUsize::new(0));
    let http = RoutedUsageHttp::following(Arc::new(BombNet { polls: polls.clone() }));
    let err = http.get("https://openrouter.ai/api/v1/credits", &[], Duration::from_secs(5)).await.err().expect("must reject oversized stream");
    assert!(err.message.contains("exceeded"), "{err:?}");
    // 4 chunks == 1 MiB, 5th chunk tips over MAX_USAGE_RESPONSE_BYTES; chunks 6..10 must never be polled.
    assert_eq!(polls.load(Ordering::SeqCst), 5);
}

#[tokio::test]
async fn forced_flight_is_not_evicted_by_earlier_flight_and_cancelled_leader_does_not_stampede() {
    use std::sync::atomic::AtomicUsize;

    struct PerCallGatedHttp {
        calls: AtomicUsize,
        gates: Mutex<Vec<watch::Receiver<bool>>>,
        started: watch::Sender<usize>,
    }

    #[async_trait]
    impl UsageHttp for PerCallGatedHttp {
        async fn get(&self, _: &str, _: &[(String, String)], _: Duration) -> Result<super::super::oauth_usage::UsageResponse, UsageError> {
            let idx = self.calls.fetch_add(1, Ordering::SeqCst);
            let mut gate = self.gates.lock().unwrap()[idx].clone();
            self.started.send_replace(idx + 1);
            let _ = gate.wait_for(|open| *open).await;
            Ok(super::super::oauth_usage::UsageResponse { status: 200, body: BALANCE.into(), headers: Vec::new() })
        }

        async fn post_json(&self, _: &str, _: &[(String, String)], _: &Value, _: Duration) -> Result<super::super::oauth_usage::UsageResponse, UsageError> {
            Err(UsageError::new("unused"))
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(MemoryVault::default());
    let env: Arc<dyn Environment> = Arc::new(Env(HashMap::from([("DEEPSEEK_API_KEY".into(), "k".into())])));
    let tokens = easyhub_rt::testing::tokens();
    let (g0_tx, g0_rx) = watch::channel(false);
    let (g1_tx, g1_rx) = watch::channel(false);
    let (g2_tx, g2_rx) = watch::channel(false);
    let (g3_tx, g3_rx) = watch::channel(false);
    let (started_tx, mut started_rx) = watch::channel(0usize);
    let http = Arc::new(PerCallGatedHttp { calls: AtomicUsize::new(0), gates: Mutex::new(vec![g0_rx, g1_rx, g2_rx, g3_rx]), started: started_tx });
    let now = Arc::new(AtomicI64::new(1_700_000_000_000));
    let clock = now.clone();
    let service = Arc::new(ApiUsageService::new(
        http.clone(),
        ApiKeyStore::new(vault.clone(), env.clone(), false),
        vault,
        env,
        CredentialIo { read: tokens.interactive_io, write: tokens.durability_io },
        dir.path().to_path_buf(),
        Arc::new(move || clock.load(Ordering::SeqCst)),
    ));

    // Flight 0 (non-forced) starts, then Flight 1 (forced) starts and supersedes the slot.
    let f0 = tokio::spawn({
        let s = service.clone();
        async move { s.fetch("deepseek", false).await }
    });
    started_rx.wait_for(|n| *n >= 1).await.unwrap();
    let f1 = tokio::spawn({
        let s = service.clone();
        async move { s.fetch("deepseek", true).await }
    });
    started_rx.wait_for(|n| *n >= 2).await.unwrap();

    // Flight 0 finishes first; Flight 1's inflight entry must stay registered (and we expire cache so f2 tests single-flight).
    g0_tx.send_replace(true);
    assert!(f0.await.unwrap().unwrap().is_some());
    now.fetch_add(10 * 60_000, Ordering::SeqCst);

    let f2 = tokio::spawn({
        let s = service.clone();
        async move { s.fetch("deepseek", false).await }
    });
    tokio::task::yield_now().await;
    g1_tx.send_replace(true);
    assert!(f1.await.unwrap().unwrap().is_some());
    assert!(f2.await.unwrap().unwrap().is_some());
    assert_eq!(http.calls.load(Ordering::SeqCst), 2, "f2 must join forced flight f1 instead of starting a 3rd HTTP request");

    // Expire cache, start a leader (call index 2) + two followers, then abort the leader mid-flight:
    // the two followers must coalesce into one single replacement HTTP call (call index 3) rather than stampeding.
    now.fetch_add(10 * 60_000, Ordering::SeqCst);
    let leader = tokio::spawn({
        let s = service.clone();
        async move { s.fetch("deepseek", false).await }
    });
    started_rx.wait_for(|n| *n >= 3).await.unwrap();
    let w1 = tokio::spawn({
        let s = service.clone();
        async move { s.fetch("deepseek", false).await }
    });
    let w2 = tokio::spawn({
        let s = service.clone();
        async move { s.fetch("deepseek", false).await }
    });
    tokio::task::yield_now().await;
    leader.abort();
    let _ = leader.await;

    // Wait for the replacement leader (call index 3, count == 4) to start, then release it.
    started_rx.wait_for(|n| *n >= 4).await.unwrap();
    let _ = g2_tx;
    g3_tx.send_replace(true);
    assert!(w1.await.unwrap().unwrap().is_some());
    assert!(w2.await.unwrap().unwrap().is_some());
    assert_eq!(http.calls.load(Ordering::SeqCst), 4, "aborted leader must elect a single replacement flight for waiting followers");
}

fn balance_body(usd: &str) -> String {
    format!(r#"{{"is_available":true,"balance_infos":[{{"currency":"USD","total_balance":"{usd}"}}]}}"#)
}

struct GatedResponse {
    gate: watch::Receiver<bool>,
    status: u16,
    body: String,
    headers: Vec<(String, String)>,
}

struct ScriptedGatedHttp {
    calls: std::sync::atomic::AtomicUsize,
    responses: Mutex<Vec<GatedResponse>>,
    seen_auth: Mutex<Vec<Option<String>>>,
    started: watch::Sender<usize>,
}

#[async_trait]
impl UsageHttp for ScriptedGatedHttp {
    async fn get(&self, _url: &str, headers: &[(String, String)], _timeout: Duration) -> Result<super::super::oauth_usage::UsageResponse, UsageError> {
        let idx = self.calls.fetch_add(1, Ordering::SeqCst);
        let auth = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("authorization")).map(|(_, v)| v.clone());
        self.seen_auth.lock().unwrap().push(auth);
        let (mut gate, status, body, resp_headers) = {
            let responses = self.responses.lock().unwrap();
            let entry = &responses[idx];
            (entry.gate.clone(), entry.status, entry.body.clone(), entry.headers.clone())
        };
        self.started.send_replace(idx + 1);
        let _ = gate.wait_for(|open| *open).await;
        Ok(super::super::oauth_usage::UsageResponse { status, body, headers: resp_headers })
    }

    async fn post_json(&self, _: &str, _: &[(String, String)], _: &Value, _: Duration) -> Result<super::super::oauth_usage::UsageResponse, UsageError> {
        Err(UsageError::new("unused"))
    }
}

fn gated_service(
    responses: Vec<GatedResponse>,
    started: watch::Sender<usize>,
) -> (Arc<ApiUsageService>, Arc<ScriptedGatedHttp>, Arc<MemoryVault>, Arc<AtomicI64>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(MemoryVault::default());
    let env: Arc<dyn Environment> = Arc::new(Env(HashMap::new()));
    let tokens = easyhub_rt::testing::tokens();
    let http = Arc::new(ScriptedGatedHttp {
        calls: std::sync::atomic::AtomicUsize::new(0),
        responses: Mutex::new(responses),
        seen_auth: Mutex::new(Vec::new()),
        started,
    });
    let now = Arc::new(AtomicI64::new(1_700_000_000_000));
    let clock = now.clone();
    let service = Arc::new(ApiUsageService::new(
        http.clone(),
        ApiKeyStore::new(vault.clone(), env.clone(), false),
        vault.clone(),
        env,
        CredentialIo { read: tokens.interactive_io, write: tokens.durability_io },
        dir.path().to_path_buf(),
        Arc::new(move || clock.load(Ordering::SeqCst)),
    ));
    (service, http, vault, now, dir)
}

#[tokio::test]
async fn in_flight_key_rotation_starts_new_flight_instead_of_joining_stale_credentials() {
    let (g0_tx, g0_rx) = watch::channel(false);
    let (g1_tx, g1_rx) = watch::channel(false);
    let (started_tx, mut started_rx) = watch::channel(0usize);
    let (service, http, vault, _now, _dir) = gated_service(
        vec![
            GatedResponse { gate: g0_rx, status: 200, body: balance_body("10.00"), headers: Vec::new() },
            GatedResponse { gate: g1_rx, status: 200, body: balance_body("20.00"), headers: Vec::new() },
        ],
        started_tx,
    );

    vault.set("agent.deepseek.apiKey", "key-1").await.unwrap();
    let f1 = tokio::spawn({
        let s = service.clone();
        async move { s.fetch("deepseek", false).await }
    });
    started_rx.wait_for(|n| *n >= 1).await.unwrap();

    // Rotate key while Flight 1 is still in progress: a non-forced fetch must NOT join Flight 1.
    vault.set("agent.deepseek.apiKey", "key-2").await.unwrap();
    let f2 = tokio::spawn({
        let s = service.clone();
        async move { s.fetch("deepseek", false).await }
    });
    started_rx.wait_for(|n| *n >= 2).await.unwrap();

    // A third caller with the same rotated key-2 still coalesces onto Flight 2.
    let f3 = tokio::spawn({
        let s = service.clone();
        async move { s.fetch("deepseek", false).await }
    });
    for _ in 0..200 {
        if service.runtime().inflight.get("deepseek").is_some_and(|e| e.joined == 1) {
            break;
        }
        easyhub_rt::time::sleep(Duration::from_millis(1)).await;
    }
    assert_eq!(service.runtime().inflight.get("deepseek").map(|e| e.joined), Some(1), "f3 must join Flight 2 before Flight 2 completes");

    g1_tx.send_replace(true);
    let r2 = f2.await.unwrap().unwrap().expect("f2 snapshot");
    let r3 = f3.await.unwrap().unwrap().expect("f3 snapshot");
    assert_eq!(r2["balance"]["remainingUsd"], 20.0);
    assert_eq!(r3["balance"]["remainingUsd"], 20.0);

    // Late completion of Flight 1 must not clobber Flight 2's cached snapshot.
    g0_tx.send_replace(true);
    let r1 = f1.await.unwrap().unwrap().expect("f1 snapshot");
    assert_eq!(r1["balance"]["remainingUsd"], 10.0);
    assert_eq!(http.calls.load(Ordering::SeqCst), 2);
    assert_eq!(*http.seen_auth.lock().unwrap(), vec![Some("Bearer key-1".into()), Some("Bearer key-2".into())]);

    let cached = service.cached("deepseek", false).await.expect("key-2 cached snapshot");
    assert_eq!(cached["balance"]["remainingUsd"], 20.0);
}

#[tokio::test]
async fn stale_overtaken_flight_does_not_overwrite_success_or_clear_on_401_or_backoff_on_429() {
    // (1) Overtaken stale 200 (forced refresh under same key) must not overwrite disk cache or lastSuccessful.
    {
        let (g0_tx, g0_rx) = watch::channel(false);
        let (g1_tx, g1_rx) = watch::channel(false);
        let (_g2_tx, g2_rx) = watch::channel(true);
        let (started_tx, mut started_rx) = watch::channel(0usize);
        let (service, _http, vault, now, _dir) = gated_service(
            vec![
                GatedResponse { gate: g0_rx, status: 200, body: balance_body("10.00"), headers: Vec::new() },
                GatedResponse { gate: g1_rx, status: 200, body: balance_body("25.00"), headers: Vec::new() },
                GatedResponse { gate: g2_rx, status: 503, body: "{}".into(), headers: Vec::new() },
            ],
            started_tx,
        );
        vault.set("agent.deepseek.apiKey", "key-same").await.unwrap();
        let f1 = tokio::spawn({
            let s = service.clone();
            async move { s.fetch("deepseek", false).await }
        });
        started_rx.wait_for(|n| *n >= 1).await.unwrap();
        let f2 = tokio::spawn({
            let s = service.clone();
            async move { s.fetch("deepseek", true).await }
        });
        started_rx.wait_for(|n| *n >= 2).await.unwrap();

        g1_tx.send_replace(true);
        assert_eq!(f2.await.unwrap().unwrap().expect("f2")["balance"]["remainingUsd"], 25.0);
        g0_tx.send_replace(true);
        assert_eq!(f1.await.unwrap().unwrap().expect("f1")["balance"]["remainingUsd"], 10.0);

        let cached = service.cached("deepseek", false).await.expect("cached snapshot");
        assert_eq!(cached["balance"]["remainingUsd"], 25.0, "stale flight must not overwrite disk cache/memo");

        // Expire cache and trigger a 503 to verify lastSuccessful stayed at 25.0.
        now.fetch_add(5 * 60_000 + 1, Ordering::SeqCst);
        let fallback = service.fetch("deepseek", false).await.unwrap().expect("fallback to f2 lastSuccessful");
        assert_eq!(fallback["balance"]["remainingUsd"], 25.0, "stale flight must not overwrite lastSuccessful");
    }

    // (2) Overtaken stale 401 refusal must not clear the newer flight's lastSuccessful snapshot.
    {
        let (g0_tx, g0_rx) = watch::channel(false);
        let (g1_tx, g1_rx) = watch::channel(false);
        let (_g2_tx, g2_rx) = watch::channel(true);
        let (started_tx, mut started_rx) = watch::channel(0usize);
        let (service, _http, vault, now, _dir) = gated_service(
            vec![
                GatedResponse { gate: g0_rx, status: 401, body: r#"{"error":{"message":"revoked"}}"#.into(), headers: Vec::new() },
                GatedResponse { gate: g1_rx, status: 200, body: balance_body("30.00"), headers: Vec::new() },
                GatedResponse { gate: g2_rx, status: 503, body: "{}".into(), headers: Vec::new() },
            ],
            started_tx,
        );
        vault.set("agent.deepseek.apiKey", "old-bad-key").await.unwrap();
        let f1 = tokio::spawn({
            let s = service.clone();
            async move { s.fetch("deepseek", false).await }
        });
        started_rx.wait_for(|n| *n >= 1).await.unwrap();

        vault.set("agent.deepseek.apiKey", "new-good-key").await.unwrap();
        let f2 = tokio::spawn({
            let s = service.clone();
            async move { s.fetch("deepseek", false).await }
        });
        started_rx.wait_for(|n| *n >= 2).await.unwrap();

        g1_tx.send_replace(true);
        assert_eq!(f2.await.unwrap().unwrap().expect("f2")["balance"]["remainingUsd"], 30.0);
        g0_tx.send_replace(true);
        let r1 = f1.await.unwrap().unwrap().expect("f1 unavailable");
        assert_eq!(r1["unavailable"]["status"], 401);

        assert_eq!(service.cached("deepseek", false).await.expect("cache intact")["balance"]["remainingUsd"], 30.0);
        now.fetch_add(5 * 60_000 + 1, Ordering::SeqCst);
        let fallback = service.fetch("deepseek", false).await.unwrap().expect("lastSuccessful intact after stale 401");
        assert_eq!(fallback["balance"]["remainingUsd"], 30.0);
    }

    // (3) Overtaken stale 429 must not set backoff on the provider.
    {
        let (g0_tx, g0_rx) = watch::channel(false);
        let (g1_tx, g1_rx) = watch::channel(false);
        let (_g2_tx, g2_rx) = watch::channel(true);
        let (started_tx, mut started_rx) = watch::channel(0usize);
        let (service, http, vault, now, _dir) = gated_service(
            vec![
                GatedResponse { gate: g0_rx, status: 429, body: "{}".into(), headers: vec![("retry-after".into(), "120".into())] },
                GatedResponse { gate: g1_rx, status: 200, body: balance_body("40.00"), headers: Vec::new() },
                GatedResponse { gate: g2_rx, status: 200, body: balance_body("45.00"), headers: Vec::new() },
            ],
            started_tx,
        );
        vault.set("agent.deepseek.apiKey", "key-rate").await.unwrap();
        let f1 = tokio::spawn({
            let s = service.clone();
            async move { s.fetch("deepseek", false).await }
        });
        started_rx.wait_for(|n| *n >= 1).await.unwrap();

        let f2 = tokio::spawn({
            let s = service.clone();
            async move { s.fetch("deepseek", true).await }
        });
        started_rx.wait_for(|n| *n >= 2).await.unwrap();

        g1_tx.send_replace(true);
        assert_eq!(f2.await.unwrap().unwrap().expect("f2")["balance"]["remainingUsd"], 40.0);
        g0_tx.send_replace(true);
        let _ = f1.await.unwrap();
        assert_eq!(service.retry_at("deepseek"), None, "stale 429 must not poison backoff");

        // After live TTL expires, a non-forced fetch must hit the network rather than backing off.
        now.fetch_add(5 * 60_000 + 1, Ordering::SeqCst);
        let fresh = service.fetch("deepseek", false).await.unwrap().expect("unblocked fetch");
        assert_eq!(fresh["balance"]["remainingUsd"], 45.0);
        assert_eq!(http.calls.load(Ordering::SeqCst), 3);
    }

    // (4) Key rotated mid-flight with no replacement flight yet: stale 429/200 must still be fenced by digest mismatch.
    {
        let (g0_tx, g0_rx) = watch::channel(false);
        let (g1_tx, g1_rx) = watch::channel(false);
        let (started_tx, mut started_rx) = watch::channel(0usize);
        let (service, _http, vault, _now, _dir) = gated_service(
            vec![
                GatedResponse { gate: g0_rx, status: 429, body: "{}".into(), headers: vec![("retry-after".into(), "120".into())] },
                GatedResponse { gate: g1_rx, status: 200, body: balance_body("99.00"), headers: Vec::new() },
            ],
            started_tx,
        );
        vault.set("agent.deepseek.apiKey", "k-a").await.unwrap();
        let f_err = tokio::spawn({
            let s = service.clone();
            async move { s.fetch("deepseek", false).await }
        });
        started_rx.wait_for(|n| *n >= 1).await.unwrap();
        vault.set("agent.deepseek.apiKey", "k-b").await.unwrap();
        g0_tx.send_replace(true);
        assert_eq!(f_err.await.unwrap().unwrap_err().status, Some(429));
        assert_eq!(service.retry_at("deepseek"), None, "credential mismatch must fence backoff even without a newer flight");

        let f_ok = tokio::spawn({
            let s = service.clone();
            async move { s.fetch("deepseek", false).await }
        });
        started_rx.wait_for(|n| *n >= 2).await.unwrap();
        vault.set("agent.deepseek.apiKey", "k-c").await.unwrap();
        g1_tx.send_replace(true);
        assert_eq!(f_ok.await.unwrap().unwrap().expect("f_ok")["balance"]["remainingUsd"], 99.0);
        assert!(service.cached("deepseek", true).await.is_none(), "credential mismatch must fence cache writes");
    }

    // (5) Same-key forced refresh overtaken stale 401: only `is_latest_flight` protects `lastSuccessful`.
    {
        let (g0_tx, g0_rx) = watch::channel(false);
        let (g1_tx, g1_rx) = watch::channel(false);
        let (_g2_tx, g2_rx) = watch::channel(true);
        let (started_tx, mut started_rx) = watch::channel(0usize);
        let (service, _http, vault, now, _dir) = gated_service(
            vec![
                GatedResponse { gate: g0_rx, status: 401, body: r#"{"error":{"message":"stale transient auth"}}"#.into(), headers: Vec::new() },
                GatedResponse { gate: g1_rx, status: 200, body: balance_body("55.00"), headers: Vec::new() },
                GatedResponse { gate: g2_rx, status: 503, body: "{}".into(), headers: Vec::new() },
            ],
            started_tx,
        );
        vault.set("agent.deepseek.apiKey", "key-same-401").await.unwrap();
        let f1 = tokio::spawn({
            let s = service.clone();
            async move { s.fetch("deepseek", false).await }
        });
        started_rx.wait_for(|n| *n >= 1).await.unwrap();

        let f2 = tokio::spawn({
            let s = service.clone();
            async move { s.fetch("deepseek", true).await }
        });
        started_rx.wait_for(|n| *n >= 2).await.unwrap();

        g1_tx.send_replace(true);
        assert_eq!(f2.await.unwrap().unwrap().expect("f2")["balance"]["remainingUsd"], 55.0);
        g0_tx.send_replace(true);
        assert_eq!(f1.await.unwrap().unwrap().expect("f1 unavailable")["unavailable"]["status"], 401);

        now.fetch_add(5 * 60_000 + 1, Ordering::SeqCst);
        let fallback = service.fetch("deepseek", false).await.unwrap().expect("same-key stale 401 must not clear lastSuccessful");
        assert_eq!(fallback["balance"]["remainingUsd"], 55.0);
    }
}

#[tokio::test]
async fn key_rotation_clears_stale_backoff_and_fenced_write_cache_preserves_monotonic_memo() {
    let (_g0_tx, g0_rx) = watch::channel(true);
    let (_g1_tx, g1_rx) = watch::channel(true);
    let (started_tx, _started_rx) = watch::channel(0usize);
    let (service, http, vault, _now, _dir) = gated_service(
        vec![
            GatedResponse { gate: g0_rx, status: 429, body: "{}".into(), headers: vec![("retry-after".into(), "120".into())] },
            // Rotated key returns empty balance_infos -> Ok(None), which must still clear key-1's stale retry_at.
            GatedResponse { gate: g1_rx, status: 200, body: r#"{"is_available":true,"balance_infos":[]}"#.into(), headers: Vec::new() },
        ],
        started_tx,
    );

    vault.set("agent.deepseek.apiKey", "key-rate-1").await.unwrap();
    assert_eq!(service.fetch("deepseek", false).await.unwrap_err().status, Some(429));
    assert!(service.retry_at("deepseek").is_some(), "key-1 429 should arm backoff");

    vault.set("agent.deepseek.apiKey", "key-rate-2").await.unwrap();
    assert_eq!(service.fetch("deepseek", false).await.unwrap(), None);
    assert_eq!(http.calls.load(Ordering::SeqCst), 2, "rotated key must not be blocked by previous key's backoff");
    assert_eq!(service.retry_at("deepseek"), None, "rotated key fetch returning Ok(None) must clear stale backoff");

    // Verify file-lock flight_id fencing rejects an overtaken write_cache and concurrent providers preserve memo entries.
    vault.set("agent.openrouter.apiKey", "or-key-1").await.unwrap();
    let ds_digest = service.credential_digest("deepseek").await;
    let or_digest = service.credential_digest("openrouter").await;
    {
        let mut runtime = service.runtime();
        runtime.latest_flight_id.insert("deepseek".into(), 20);
        runtime.latest_flight_id.insert("openrouter".into(), 30);
    }
    let ds_new = json!({ "provider": "deepseek", "balance": { "remainingUsd": 77.0 }, "cachedAt": 1_700_000_000_000i64 });
    let ds_stale = json!({ "provider": "deepseek", "balance": { "remainingUsd": 1.0 }, "cachedAt": 1_700_000_000_000i64 });
    let or_snap = json!({ "provider": "openrouter", "balance": { "remainingUsd": 42.0 }, "cachedAt": 1_700_000_000_000i64 });

    service.write_cache("deepseek", &ds_new, ds_digest.clone(), 20).await;
    service.write_cache("deepseek", &ds_stale, ds_digest, 19).await;
    service.write_cache("openrouter", &or_snap, or_digest, 30).await;

    assert_eq!(service.cached("deepseek", false).await.expect("deepseek cached")["balance"]["remainingUsd"], 77.0);
    assert_eq!(service.cached("openrouter", false).await.expect("openrouter cached")["balance"]["remainingUsd"], 42.0);
}
