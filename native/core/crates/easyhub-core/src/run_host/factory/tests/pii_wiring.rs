use std::sync::Arc;
use std::sync::Mutex;

use async_trait::async_trait;
use easyhub_agent::compact::pii::PiiRedactionConfig;
use easyhub_core_api::domain::provider::{Content, Message};
use easyhub_core_session::session::turn_ops::ask_side_question;
use serde_json::json;

use crate::run_host::{assemble, compaction_world, compose_parts, host_seams};

use super::*;

struct PiiTestSeams {
    pii: Arc<Mutex<Option<PiiRedactionConfig>>>,
}

impl PiiTestSeams {
    fn new(pii: Option<PiiRedactionConfig>) -> Self {
        Self { pii: Arc::new(Mutex::new(pii)) }
    }

    fn set(&self, pii: Option<PiiRedactionConfig>) {
        *lock(&self.pii) = pii;
    }
}

#[async_trait]
impl host_seams::ConfigSeams for PiiTestSeams {
    fn hidden_agent(&self, agent: Option<&str>) -> bool {
        host_seams::ConfigSeams::hidden_agent(&Config, agent)
    }
    fn synced_compaction(&self, header: &easyhub_store::schema::record::Header, install: bool) -> Option<Value> {
        host_seams::ConfigSeams::synced_compaction(&Config, header, install)
    }
    fn route_config(&self, header: &easyhub_store::schema::record::Header) -> easyhub_app_protocol::v2::thread::ThreadRoute {
        host_seams::ConfigSeams::route_config(&Config, header)
    }
    fn settings_changes(&self, _: &ThreadId) -> Option<easyhub_core_session::session::turn_ops::SettingsFeed> {
        None
    }
    fn run_settings(&self, thread: &ThreadId, header: &easyhub_store::schema::record::Header) -> assemble::RunSettings {
        let mut settings = host_seams::ConfigSeams::run_settings(&Config, thread, header);
        settings.compact = Some(easyhub_agent::boundary::CompactSettings {
            auto: false,
            agent_owner: compaction_world::is_agent_owner(header),
            context_window: Some(100_000),
            target_tokens: Some(200),
            token_calibration: 1.0,
            last_context_tokens: header.get("lastContextTokens").and_then(Value::as_u64),
            ..Default::default()
        });
        settings.pii_redaction = lock(&self.pii).clone();
        settings
    }
    fn stored_instruction_files(&self) -> Option<Value> {
        None
    }
    fn response_language(&self) -> Option<(String, String)> {
        None
    }
}

fn wire_messages_text(req: &ModelRequest) -> String {
    fn part_text(msg: &Message) -> String {
        match &msg.content {
            Content::Text(s) => s.to_string(),
            Content::Parts(parts) => parts
                .iter()
                .filter_map(|p| match p {
                    easyhub_core_api::domain::provider::ContentPart::Text(t, _) => Some(t.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
    req.messages.iter().map(part_text).collect::<Vec<_>>().join("\n")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pii_redaction_wires_into_run_rebuild_request_side_question_and_manual_compaction() {
    let provider = scripted(&[
        // Turn 1 answer
        "Noted cleanly.",
        // Side question answer
        "Side checked.",
        // compact_for_heir summary response
        "Summary: [EMAIL_x]",
        // manual thread/compact/start summary response
        "Manual summary: [EMAIL_y]",
    ]);
    let seams = Arc::new(PiiTestSeams::new(Some(PiiRedactionConfig::enabled("run-host-pii-secret").unwrap())));
    let world = turn_world_at(
        provider.clone(),
        Arc::new(NoMcp),
        Vec::new(),
        false,
        None,
        None,
        Arc::new(MockFileService::default()),
        false,
        Arc::new(Fixed),
        seams.clone(),
        true,
        None,
    )
    .await;

    let (id, handle) = started_thread(&world, json!({ "provider": "scripted", "model": "m" })).await;
    let covered_before = handle.header_snapshot().get("turnCoverage").cloned();
    let turn1_prompt = format!("Reach alice@example.com at 010-1234-5678 {}", "context ".repeat(900));
    let started = handle
        .request(request("turn/start", json!({ "threadId": id, "opId": "op-pii-1", "input": { "prompt": turn1_prompt } }), "op-pii-1"))
        .await
        .expect("turn/start");
    assert!(matches!(started, Reply::Value(_)));
    settled_turns(&world, &id, &handle, 1, covered_before).await;

    // 1. Live turn wire request had PII redacted while stored transcript keeps raw PII.
    {
        let reqs = lock(&provider.requests);
        assert_eq!(reqs.len(), 1);
        let text = wire_messages_text(&reqs[0]);
        assert!(!text.contains("alice@example.com"), "raw email leaked to turn wire request");
        assert!(!text.contains("010-1234-5678"), "raw phone leaked to turn wire request");
        assert!(text.contains("[EMAIL_"), "expected masked email placeholder");
        assert!(text.contains("[PHONE_"), "expected masked phone placeholder");
    }
    let stored_rows = easyhub_core_ports::ports::memory_source::ThreadMessages::messages(
        &compose_parts::LateThreads(Arc::new({
            let late = compose_parts::LateDirectory::default();
            late.bind(&world.directory);
            late
        })),
        &id,
    )
    .await
    .unwrap();
    assert!(stored_rows.iter().any(|r| r.to_string().contains("alice@example.com")));

    // 2. HostRunParts::rebuild_request (snapshot_call) masks PII cleanly.
    let status = snapshot_call(&tools_status(&world), &id, "Also check dave@corp.org").await;
    let snap_str = status["requestSnapshot"].to_string();
    assert!(!snap_str.contains("alice@example.com"), "snapshot leaked history PII: {snap_str}");
    assert!(!snap_str.contains("dave@corp.org"), "snapshot leaked prompt PII: {snap_str}");
    assert!(snap_str.contains("[EMAIL_"), "snapshot missing masked PII");

    // 3. SideQuestionService::send redacts side-question prompt + history.
    let side = ask_side_question(&*world.directory.deps().side, &id, "Did carol@acme.org reply?", true).await.expect("side question");
    assert_eq!(side, "Side checked.");
    {
        let reqs = lock(&provider.requests);
        assert_eq!(reqs.len(), 2);
        let side_text = wire_messages_text(&reqs[1]);
        assert!(!side_text.contains("carol@acme.org"), "raw side-question email leaked: {side_text}");
        assert!(!side_text.contains("alice@example.com"), "raw history email leaked in side request");
        assert!(side_text.contains("[EMAIL_"));
    }

    // 4. HostManualCompaction::compact_for_heir receives settings.pii_redaction and redacts summary prompt.
    let filler = "note ".repeat(800);
    let rows_for_heir = vec![
        json!({ "role": "user", "content": format!("Heir task for bob@vendor.io {filler}") }),
        json!({ "role": "assistant", "content": format!("Checking {filler}") }),
        json!({ "role": "user", "content": "Proceed" }),
    ];
    let compacted_heir = world.directory.deps().compaction.compact_for_heir(&id, &rows_for_heir, 500, true).await.expect("compact_for_heir");
    assert!(compacted_heir.is_some());
    {
        let reqs = lock(&provider.requests);
        assert_eq!(reqs.len(), 3, "compact_for_heir must invoke summary provider");
        let heir_summary_prompt = wire_messages_text(&reqs[2]);
        assert!(!heir_summary_prompt.contains("bob@vendor.io"), "raw PII leaked to compact_for_heir summary");
        assert!(heir_summary_prompt.contains("[EMAIL_"));
    }

    // 5. Invalid/empty secret when enabled MUST fail closed in rebuild_request, side question, compact_for_heir, and manual pass!
    seams.set(Some(PiiRedactionConfig { enabled: true, token_secret: String::new(), ..PiiRedactionConfig::default() }));
    let sent_before_fail = lock(&provider.requests).len();

    let bad_snap = snapshot_call(&tools_status(&world), &id, "alice@example.com").await;
    assert_eq!(bad_snap["requestSnapshot"], Value::Null, "rebuild_request must fail closed to None/null on invalid secret");

    let side_err =
        ask_side_question(&*world.directory.deps().side, &id, "secret check", true).await.expect_err("side question must fail closed on invalid PII secret");
    assert!(format!("{side_err:?}").contains("PII redaction failed closed"), "{side_err:?}");

    let heir_err = world
        .directory
        .deps()
        .compaction
        .compact_for_heir(&id, &rows_for_heir, 500, true)
        .await
        .expect_err("compact_for_heir must fail closed on invalid PII secret");
    assert!(heir_err.to_string().contains("PII redaction failed closed"), "{heir_err:?}");

    // Also trigger manual compaction (`HostManualCompaction::pass`) via `thread/compact/start` while history is compactable,
    // seeding stale `durableContext*` header keys to prove compaction unsets them cleanly.
    let big_turn = handle
        .request(CoreRequest {
            method: Method("thread/header/patch"),
            params: json!({
                "threadId": id,
                "set": {
                    "contextWindow": 100_000,
                    "compactBoundaryTokens": 800,
                    "lastContextTokens": 99_000,
                    "compaction": { "conversationThresholdTokens": 100 },
                    "durableContextSnapshot": { "content": "stale", "sectionDigests": {} },
                    "durableContextPrefix": { "authorityContract": "stale", "leadingAnchor": "stale", "contractInTail": false },
                    "durableContextHistoryStart": 7
                }
            }),
            op: None,
            ctx: CallContext::internal("test"),
        })
        .await;
    assert!(big_turn.is_ok(), "{big_turn:?}");
    let manual_res = handle.request(request("thread/compact/start", json!({ "threadId": id, "opId": "op-manual-bad" }), "op-manual-bad")).await;
    // Manual pass validates PII secret fail-closed before calling provider (no provider calls added).
    assert_eq!(lock(&provider.requests).len(), sent_before_fail, "provider must NOT be contacted when PII redaction fails closed; manual_res={manual_res:?}");
    assert!(manual_res.is_err(), "manual compaction must fail closed on invalid PII secret: {manual_res:?}");

    // 5b. Regression: NextRequestSource::redact_fork MUST fail closed (and redact when valid) even when directory.handle(thread) is None.
    use crate::run_host::side_question_store::NextMainRequest as _;
    let unloaded = ThreadId::from("unloaded-missing-thread");
    assert!(world.directory.handle(&unloaded).is_none());
    let mut fork_req = ModelRequest {
        model: "m".into(),
        messages: vec![Message::new(easyhub_core_api::domain::provider::Role::User, Content::Text("Reach missing@example.com".into()))],
        tools: Vec::new(),
        options: Default::default(),
    };
    let fork_err = world.next.redact_fork(&unloaded, &mut fork_req).expect_err("redact_fork must fail closed when handle is None");
    assert!(fork_err.contains("PII redaction failed closed"), "{fork_err}");

    seams.set(Some(PiiRedactionConfig::enabled("run-host-pii-secret").unwrap()));
    world.next.redact_fork(&unloaded, &mut fork_req).expect("redact_fork must redact even when handle is None");
    let fork_wire = wire_messages_text(&fork_req);
    assert!(!fork_wire.contains("missing@example.com"), "redact_fork leaked raw PII with None handle: {fork_wire}");
    assert!(fork_wire.contains("[EMAIL_"), "expected masked email in redact_fork with None handle: {fork_wire}");

    // 6. Prove HostManualCompaction::pass executes, redacts summary prompt, and unsets stale durableContext* keys.
    // Add a short Turn 2 so Turn 1 (long) is summarized and committed cleanly.
    let short_prompt = "Escalate erin@client.io";
    let covered_before_2 = handle.header_snapshot().get("turnCoverage").cloned();
    // Script one more response for Turn 2 + one for manual compaction summary!
    {
        let mut s = lock(&provider.script);
        s.push_front(vec![
            StreamEvent::TextDelta("Manual summary ok.".into()),
            StreamEvent::Completed { stop: Some(StopReason::EndTurn), pricing_model: None, request_ms: None },
        ]);
        s.push_front(vec![
            StreamEvent::TextDelta("Escalated.".into()),
            StreamEvent::Completed { stop: Some(StopReason::EndTurn), pricing_model: None, request_ms: None },
        ]);
    }
    let started_2 = handle
        .request(request("turn/start", json!({ "threadId": id, "opId": "op-pii-2", "input": { "prompt": short_prompt } }), "op-pii-2"))
        .await
        .expect("turn/start 2");
    assert!(matches!(started_2, Reply::Value(_)));
    settled_turns(&world, &id, &handle, 2, covered_before_2).await;

    let manual_ok =
        handle.request(request("thread/compact/start", json!({ "threadId": id, "opId": "op-manual-ok" }), "op-manual-ok")).await.expect("manual compact");
    assert!(matches!(&manual_ok, Reply::Value(v) if v["changed"] == json!(true)), "manual compaction must commit change: {manual_ok:?}");
    let reqs = lock(&provider.requests);
    let last_req = reqs.last().expect("manual compaction request");
    let manual_text = wire_messages_text(last_req);
    assert!(!manual_text.contains("alice@example.com"), "raw email leaked into manual compaction");
    assert!(manual_text.contains("[EMAIL_"), "expected masked email in manual compaction");
    let after_header = handle.header_snapshot();
    assert_eq!(after_header.get("durableContextSnapshot"), None, "manual compaction must unset durableContextSnapshot");
    assert_eq!(after_header.get("durableContextPrefix"), None, "manual compaction must unset durableContextPrefix");
    assert_eq!(after_header.get("durableContextHistoryStart"), None, "manual compaction must unset durableContextHistoryStart");
}
