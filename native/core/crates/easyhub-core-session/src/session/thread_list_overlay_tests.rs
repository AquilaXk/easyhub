//! The list rows' live overlay over the hosted threads (`LiveListOverlay`, Node
//! `withRuntimeActivity` + `withApprovalWaits`).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use easyhub_core_api::ThreadHandle;
use easyhub_core_api::call::CallContext;
use easyhub_core_api::call::CoreRequest;
use easyhub_core_api::domain::approval::ApprovalAsk;
use easyhub_core_api::domain::approval::ApprovalGate;
use easyhub_core_api::domain::approval::ApprovalKind;
use easyhub_core_api::ids::ItemId;
use easyhub_core_api::ids::Method;
use easyhub_core_api::ids::ThreadId;
use easyhub_protocol::PromptContent;
use easyhub_services::task_reports::host::BotWork;
use serde_json::json;

use super::ItemCommit;
use super::SessionDirectory;
use super::seams::RunOutcome;
use super::testing::Rig;
use super::tests::start_thread;
use super::tests::turn;
use super::thread_list::ListOverlay;
use super::thread_list::LiveListOverlay;
use super::thread_list::PageOverlay;
use super::thread_list::RowOverlay;
use crate::eventually_on;

/// A Lead whose turn waits on `ask_user`, a worker of that Lead whose turn runs, and a bot's work
/// in the Lead: the Lead's row is working, waits on a question, has an agent working and is the
/// bot's; the worker's row is working only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_overlay_carries_the_hosted_threads_live_facts() {
    let rig = Rig::new();
    rig.set_script(Arc::new(|run| {
        Box::pin(async move {
            run.port.input_durable().await.expect("input durable");
            // Opt-in by prompt rather than negative-matching headers so newly added agent/owner
            // shapes never trigger unexpected background approval waits that race with snapshots.
            match &run.input.prompt {
                PromptContent::Text(prompt) if prompt == "ask me" => {
                    let _ = run
                        .port
                        .request(ApprovalAsk {
                            kind: ApprovalKind::UserInput,
                            call_id: None,
                            tool: Some("ask_user".into()),
                            action_kind: None,
                            reason: None,
                            payload: json!({ "questions": [{ "question": "Which one?" }] }),
                            remember: Vec::new(),
                            expires_after: None,
                        })
                        .await;
                }
                PromptContent::Text(prompt) if prompt == "approve me" => {
                    let _ = run
                        .port
                        .request(ApprovalAsk {
                            kind: ApprovalKind::Tool,
                            call_id: None,
                            tool: Some("bash".into()),
                            action_kind: None,
                            reason: None,
                            payload: json!({ "command": "echo hi" }),
                            remember: Vec::new(),
                            expires_after: None,
                        })
                        .await;
                }
                PromptContent::Text(prompt) if prompt == "commit mid-turn" => {
                    run.port
                        .commit_item(ItemCommit {
                            iid: ItemId::from(format!("mid-{}", run.turn)),
                            role: Some("assistant".into()),
                            model: true,
                            visible: true,
                            body: json!({ "text": "in progress" }),
                            prompt: None,
                        })
                        .await
                        .expect("commit mid-turn");
                }
                _ => {}
            }
            run.cancel.cancelled().await;
            RunOutcome::Interrupted
        })
    }));
    let directory = Arc::new(SessionDirectory::new(rig.deps()));
    let lead = start_thread(&directory).await;
    let worker = start_thread(&directory).await;
    let patch = json!({ "threadId": worker.id, "set": { "ownerSessionId": lead.id, "agent": "worker" }, "unset": [] });
    worker.request(CoreRequest { method: Method("thread/header/patch"), params: patch, op: None, ctx: CallContext::internal("test") }).await.expect("patch");
    let bots = Arc::new(BotWork::new(Arc::new(|_: &str| {})));
    bots.note("run-1", lead.id.as_str(), "bot1");
    let overlay = LiveListOverlay::new(directory.clone(), bots.clone());

    assert_eq!(overlay.of(&lead.id), RowOverlay { handed_by: Some(vec!["bot1".into()]), ..RowOverlay::default() }, "nothing runs yet");
    turn(&lead, "ask me", "op-1").await;
    turn(&worker, "work", "op-2").await;
    eventually_on!(&[&lead.cell.stepped, &worker.cell.stepped], || {
        (lead.cell.shown_approval.load().is_some() && worker.cell.run.load().is_some()).then_some(())
    })
    .await;
    assert_eq!(
        overlay.of(&lead.id),
        RowOverlay {
            working: Some(true),
            agent_working: Some(true),
            awaiting_approval: Some(true),
            awaiting_question: Some(true),
            handed_by: Some(vec!["bot1".into()]),
            ..RowOverlay::default()
        }
    );
    assert_eq!(overlay.of(&worker.id), RowOverlay { working: Some(true), ..RowOverlay::default() });

    // Precomputed per-page snapshot matches `of()` across loaded, unloaded-owner, owner-agent,
    // self-owned, unowned-agent, non-question approval, and idle threads.
    let worker_for_unloaded = start_thread(&directory).await;
    let patch_unloaded = json!({ "threadId": worker_for_unloaded.id, "set": { "parentSessionId": "unloaded_lead", "agent": "worker" }, "unset": [] });
    worker_for_unloaded
        .request(CoreRequest { method: Method("thread/header/patch"), params: patch_unloaded, op: None, ctx: CallContext::internal("test") })
        .await
        .expect("patch");
    let owner_agent = start_thread(&directory).await;
    let patch_owner_agent = json!({ "threadId": owner_agent.id, "set": { "ownerSessionId": "unloaded_agent_owner", "owner": "agent" }, "unset": [] });
    owner_agent
        .request(CoreRequest { method: Method("thread/header/patch"), params: patch_owner_agent, op: None, ctx: CallContext::internal("test") })
        .await
        .expect("patch");
    bots.note("run-2", "unloaded_agent_owner", "bot2");
    let self_owned = start_thread(&directory).await;
    let patch_self = json!({ "threadId": self_owned.id, "set": { "ownerSessionId": self_owned.id, "owner": "agent" }, "unset": [] });
    self_owned
        .request(CoreRequest { method: Method("thread/header/patch"), params: patch_self, op: None, ctx: CallContext::internal("test") })
        .await
        .expect("patch");
    let orphan_agent = start_thread(&directory).await;
    let patch_orphan = json!({ "threadId": orphan_agent.id, "set": { "owner": "agent" }, "unset": [] });
    orphan_agent
        .request(CoreRequest { method: Method("thread/header/patch"), params: patch_orphan, op: None, ctx: CallContext::internal("test") })
        .await
        .expect("patch");
    let tool_waiter = start_thread(&directory).await;
    let committing_lead = start_thread(&directory).await;
    let worker_for_committing = start_thread(&directory).await;
    let patch_committing = json!({ "threadId": worker_for_committing.id, "set": { "ownerSessionId": committing_lead.id, "agent": "worker" }, "unset": [] });
    worker_for_committing
        .request(CoreRequest { method: Method("thread/header/patch"), params: patch_committing, op: None, ctx: CallContext::internal("test") })
        .await
        .expect("patch");
    let idle = start_thread(&directory).await;
    turn(&worker_for_unloaded, "work unloaded", "op-3").await;
    turn(&owner_agent, "work agent", "op-4").await;
    turn(&self_owned, "work self", "op-5").await;
    turn(&orphan_agent, "work orphan", "op-6").await;
    turn(&tool_waiter, "approve me", "op-7").await;
    turn(&committing_lead, "commit mid-turn", "op-8").await;
    turn(&worker_for_committing, "work committing", "op-9").await;
    eventually_on!(
        &[
            &worker_for_unloaded.cell.stepped,
            &owner_agent.cell.stepped,
            &self_owned.cell.stepped,
            &orphan_agent.cell.stepped,
            &tool_waiter.cell.stepped,
            &committing_lead.cell.stepped,
            &worker_for_committing.cell.stepped,
        ],
        || {
            (worker_for_unloaded.cell.run.load().is_some()
                && owner_agent.cell.run.load().is_some()
                && self_owned.cell.run.load().is_some()
                && orphan_agent.cell.run.load().is_some()
                && tool_waiter.cell.shown_approval.load().is_some()
                && committing_lead.cell.run.load().as_ref().is_some_and(|run| run.unsaved_messages.load(Ordering::SeqCst) == 1)
                && worker_for_committing.cell.run.load().is_some())
            .then_some(())
        }
    )
    .await;

    let snap = PageOverlay::new(&overlay);
    for id in [
        lead.id.clone(),
        worker.id.clone(),
        worker_for_unloaded.id.clone(),
        owner_agent.id.clone(),
        self_owned.id.clone(),
        orphan_agent.id.clone(),
        tool_waiter.id.clone(),
        committing_lead.id.clone(),
        worker_for_committing.id.clone(),
        idle.id.clone(),
        ThreadId::from("unloaded_lead".to_owned()),
        ThreadId::from("unloaded_agent_owner".to_owned()),
        ThreadId::from("unknown_thread".to_owned()),
        ThreadId::from(String::new()),
    ] {
        assert_eq!(snap.of(&id), overlay.of(&id), "snapshot parity mismatch for {}", id.as_str());
    }
    assert_eq!(snap.of(&ThreadId::from("unloaded_lead".to_owned())), RowOverlay { agent_working: Some(true), ..RowOverlay::default() });
    assert_eq!(
        snap.of(&ThreadId::from("unloaded_agent_owner".to_owned())),
        RowOverlay { agent_working: Some(true), handed_by: Some(vec!["bot2".into()]), ..RowOverlay::default() }
    );
    assert_eq!(snap.of(&self_owned.id), RowOverlay { working: Some(true), ..RowOverlay::default() });
    assert_eq!(snap.of(&orphan_agent.id), RowOverlay { working: Some(true), ..RowOverlay::default() });
    assert_eq!(snap.of(&tool_waiter.id), RowOverlay { working: Some(true), awaiting_approval: Some(true), ..RowOverlay::default() });
    assert_eq!(snap.of(&committing_lead.id), RowOverlay { working: Some(true), agent_working: Some(true), unsaved_messages: 1, ..RowOverlay::default() });
    assert_eq!(snap.of(&ThreadId::from(String::new())), RowOverlay::default());

    let (in_flight_working, in_flight_agents) = directory.in_flight();
    assert!(!in_flight_working.contains(&idle.id));
    assert!(in_flight_working.contains(&committing_lead.id));
    assert!(!in_flight_agents.iter().any(String::is_empty));
    assert!(!in_flight_agents.iter().any(|owner| owner == self_owned.id.as_str()));
    for expected in [lead.id.as_str(), committing_lead.id.as_str(), "unloaded_lead", "unloaded_agent_owner"] {
        assert!(in_flight_agents.iter().any(|owner| owner == expected), "missing in_flight agent owner {expected}");
    }

    let live = overlay.live_work();
    assert!(!live.own.contains(&idle.id));
    assert!(live.own.contains(&committing_lead.id));
    assert!(!live.agents.iter().any(|owner| owner.as_str().is_empty()));
    for expected in [lead.id.as_str(), committing_lead.id.as_str(), self_owned.id.as_str(), "unloaded_lead", "unloaded_agent_owner"] {
        assert!(live.agents.iter().any(|owner| owner.as_str() == expected), "missing live_work agent owner {expected}");
    }
}
