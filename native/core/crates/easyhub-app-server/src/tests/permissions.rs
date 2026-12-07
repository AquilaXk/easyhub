//! End-to-end AppServer tests for semantic daemon permissions, fail-closed gating,
//! attenuation-only session narrowing, notifications, and approval responses.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;

use bytes::Bytes;
use easyhub_core_api::ApprovalPresence;
use easyhub_core_api::FeedSource;
use easyhub_core_api::HostCapability;
use easyhub_core_api::HostChannel;
use easyhub_core_api::ServerRequestSink;
use easyhub_core_api::ids::ConnectionId;
use easyhub_core_api::ids::Method;
use easyhub_core_api::ids::ServerRequestId;
use easyhub_core_api::ids::ThreadId;
use easyhub_core_api::server_request::PendingServerRequest;
use easyhub_protocol::DaemonPermission;
use easyhub_protocol::Origin;
use easyhub_protocol::PermissionSet;
use serde_json::json;

use super::*;

fn set(perms: &[DaemonPermission]) -> PermissionSet {
    perms.iter().copied().collect()
}

#[tokio::test]
async fn scoped_connection_allows_permitted_methods_and_denies_out_of_scope_methods() {
    let rig = Rig::new();
    let map: Arc<Mutex<HashMap<ConnectionId, Option<PermissionSet>>>> = Arc::default();
    let lookup = Arc::clone(&map);
    rig.server.set_permissions_of(Arc::new(move |id| lookup.lock().unwrap().get(&id).copied().flatten())).ok().unwrap();

    // Connection 1: workspace.read only.
    map.lock().unwrap().insert(ConnectionId(1), Some(set(&[DaemonPermission::WorkspaceRead])));
    let client = rig.ready(1, json!({}));

    // Permitted: project/list (workspace.read).
    client.request(10, "project/list", json!({}));
    let ok = client.response(10).await;
    assert!(ok.get("result").is_some(), "workspace.read must allow project/list: {ok}");

    // Denied: project/delete (workspace.manage), terminal/ensure (hub.execute),
    // config/batchWrite (daemon.manage), remoteAccess/pairCode (access.manage),
    // connections/ssh/connect (tunnel.manage), channel/saveSchedule (automation.manage),
    // app/subscribe (daemon.read), thread/start (workspace.write).
    let denied_cases = [
        (11, "project/delete", json!({ "opId": "op-1", "projectId": "p1" })),
        (12, "terminal/ensure", json!({ "options": {} })),
        (13, "config/batchWrite", json!({ "opId": "op-2", "writes": [] })),
        (14, "remoteAccess/pairCode", json!({})),
        (15, "connections/ssh/connect", json!({ "host": "h1" })),
        (16, "channel/saveSchedule", json!({ "opId": "op-3" })),
        (17, "app/subscribe", json!({})),
        (18, "thread/start", json!({ "opId": "op-4" })),
    ];
    for (id, method, params) in denied_cases {
        client.request(id, method, params);
        let err = client.response(id).await;
        assert_eq!(err["error"]["data"]["reason"], "permissionDenied", "{method}: {err}");
        assert_eq!(err["error"]["data"]["method"], method, "{method}: {err}");
    }

    // Connection 2: permissions_of returns None -> fail closed on every non-handshake RPC.
    map.lock().unwrap().insert(ConnectionId(2), None);
    let denied_client = rig.ready(2, json!({}));
    denied_client.request(20, "project/list", json!({}));
    let err = denied_client.response(20).await;
    assert_eq!(err["error"]["data"]["reason"], "permissionDenied", "None permissions must fail closed: {err}");
}

#[tokio::test]
async fn attenuation_only_session_narrowing_blocks_widening_and_enforces_immediately() {
    let rig = Rig::new();
    let client = rig.ready(1, json!({}));

    // Local default starts with full permissions (backward compatibility).
    assert_eq!(client.handle.effective_permissions(), Some(PermissionSet::ALL));
    client.request(1, "terminal/ensure", json!({ "opId": "op-ensure-1", "options": {} }));
    let ok = client.response(1).await;
    assert!(ok.get("result").is_some(), "full permissions must allow terminal/ensure: {ok}");

    // Narrow session to workspace.read only.
    let ro = set(&[DaemonPermission::WorkspaceRead]);
    assert_eq!(client.handle.attenuate_permissions(ro), Ok(ro));
    assert_eq!(client.handle.effective_permissions(), Some(ro));

    // Attempting to widen back up to HubExecute or ALL fails closed without mutating session.
    assert!(client.handle.attenuate_permissions(PermissionSet::ALL).is_err());
    assert!(rig.server.attenuate_connection(ConnectionId(1), set(&[DaemonPermission::WorkspaceRead, DaemonPermission::HubExecute])).is_err());
    assert_eq!(client.handle.effective_permissions(), Some(ro));

    // Previously allowed terminal/ensure is now rejected immediately.
    client.request(2, "terminal/ensure", json!({ "opId": "op-ensure-2", "options": {} }));
    let denied = client.response(2).await;
    assert_eq!(denied["error"]["data"]["reason"], "permissionDenied", "{denied}");

    // workspace.read method still succeeds.
    client.request(3, "project/list", json!({}));
    let still_ok = client.response(3).await;
    assert!(still_ok.get("result").is_some(), "{still_ok}");
}

#[tokio::test]
async fn notifications_and_approval_responses_enforce_semantic_permissions() {
    let rig = Rig::routed(&["terminal/input"], Vec::new());
    let map: Arc<Mutex<HashMap<ConnectionId, Option<PermissionSet>>>> = Arc::default();
    let lookup = Arc::clone(&map);
    rig.server.set_permissions_of(Arc::new(move |id| lookup.lock().unwrap().get(&id).copied().flatten())).ok().unwrap();

    // Read-only connection: lacks hub.execute and workspace.write.
    map.lock().unwrap().insert(ConnectionId(1), Some(set(&[DaemonPermission::DaemonRead, DaemonPermission::WorkspaceRead])));
    let ro_client = rig.ready(1, json!({ "approvalsInbox": true }));
    // WorkspaceWrite without HubExecute connection (ready before approvals are published).
    map.lock().unwrap().insert(ConnectionId(3), Some(set(&[DaemonPermission::WorkspaceWrite])));
    let write_only = rig.ready(3, json!({ "approvalsInbox": true }));

    // terminal/input notification requires hub.execute -> dropped, never reaches terminal domain.
    ro_client.send(json!({ "method": "terminal/input", "params": { "tabId": "term_1", "data": "rm -rf /\r" } }));
    assert!(rig.core.mock.mock_domain().notifications().is_empty(), "terminal/input must be dropped without hub.execute");

    // Server-request approval response requires workspace.write -> denied with error notification.
    let thread = rig.core.mock.directory().insert(ThreadId::from("t-approve"));
    let frame = json!({
        "id": "req-1",
        "method": "item/tool/requestApproval",
        "params": { "threadId": "t-approve" },
    });
    rig.outgoing.publish(PendingServerRequest {
        id: ServerRequestId("req-1".to_owned()),
        method: Method("item/tool/requestApproval"),
        thread: ThreadId::from("t-approve"),
        surface: ThreadId::from("t-approve"),
        order: 1,
        frame: Bytes::from(frame.to_string()),
    });
    let delivered = ro_client.drain();
    assert_eq!(delivered.len(), 1, "approval request delivered: {delivered:?}");
    ro_client.send(json!({ "id": "req-1", "result": { "decision": "accept" } }));
    let frames = ro_client.drain();
    assert_eq!(frames.len(), 1, "expected permissionDenied error notification: {frames:?}");
    assert_eq!(frames[0].body["method"], "error", "{:?}", frames[0].body);
    assert_eq!(frames[0].body["params"]["error"]["data"]["reason"], "permissionDenied", "{:?}", frames[0].body);
    assert!(thread.control_calls().is_empty(), "read-only connection must not resolve an approval");

    // HubExecute connection CAN deliver terminal/input notification.
    map.lock().unwrap().insert(ConnectionId(2), Some(set(&[DaemonPermission::HubExecute])));
    let exec_client = rig.ready(2, json!({}));
    exec_client.send(json!({ "method": "terminal/input", "params": { "tabId": "term_1", "data": "echo hi\r" } }));
    let recorded: Vec<String> = rig.core.mock.mock_domain().notifications().into_iter().map(|(method, _, _)| method.as_str().to_owned()).collect();
    assert_eq!(recorded, vec!["terminal/input".to_owned()]);

    // WorkspaceWrite without HubExecute MUST NOT resolve a browser/computer execution approval.
    let _ = write_only.drain();
    let browser_frame = json!({
        "id": "req-browser-1",
        "method": "item/browser/requestApproval",
        "params": { "threadId": "t-approve" },
    });
    rig.outgoing.publish(PendingServerRequest {
        id: ServerRequestId("req-browser-1".to_owned()),
        method: Method("item/browser/requestApproval"),
        thread: ThreadId::from("t-approve"),
        surface: ThreadId::from("t-approve"),
        order: 2,
        frame: Bytes::from(browser_frame.to_string()),
    });
    let delivered = write_only.drain();
    assert!(!delivered.is_empty(), "browser approval delivered");
    write_only.send(json!({ "id": "req-browser-1", "result": { "decision": "accept" } }));
    let denied = write_only.drain();
    assert_eq!(denied.len(), 1, "expected permissionDenied for browser approval without hub.execute: {denied:?}");
    assert_eq!(denied[0].body["params"]["error"]["data"]["reason"], "permissionDenied", "{:?}", denied[0].body);
    assert!(thread.control_calls().is_empty(), "workspace.write without hub.execute must not resolve browser approval");
}

#[tokio::test(start_paused = true)]
async fn initialize_rejects_unauthorized_model_proxy_host_media_and_approvals_inbox_claims() {
    let rig = Rig::new();
    let map: Arc<Mutex<HashMap<ConnectionId, Option<PermissionSet>>>> = Arc::default();
    let lookup = Arc::clone(&map);
    rig.server.set_permissions_of(Arc::new(move |id| lookup.lock().unwrap().get(&id).copied().flatten())).ok().unwrap();

    // Legitimate local desktop proxy with DaemonManage.
    map.lock().unwrap().insert(ConnectionId(1), Some(set(&[DaemonPermission::DaemonManage])));
    let legit_proxy = rig.ready(1, json!({ "modelProxy": true, "host": { "media": true } }));
    assert!(legit_proxy.wire.binary_frame(Bytes::from_static(b"ok")), "authorized local DaemonManage host opens media sink");

    // Publish pending tool and computer approvals before unauthorized clients connect.
    rig.core.mock.directory().insert(ThreadId::from("t-secret"));
    for (req_id, method, order) in [("req-tool", "item/tool/requestApproval", 1), ("req-computer", "item/computer/requestApproval", 2)] {
        let frame = json!({
            "id": req_id,
            "method": method,
            "params": { "threadId": "t-secret", "secretPrompt": "sensitive-approval-payload" },
        });
        rig.outgoing.publish(PendingServerRequest {
            id: ServerRequestId(req_id.to_owned()),
            method: Method(method),
            thread: ThreadId::from("t-secret"),
            surface: ThreadId::from("t-secret"),
            order,
            frame: Bytes::from(frame.to_string()),
        });
    }

    // 1. modelProxy hijack attempts: Relay+ALL, Local+ReadOnly, Local+None must all be denied and never intercept model/proxy/execute.
    let model_proxy_attackers = [
        (10, Origin::Relay, Some(PermissionSet::ALL)),
        (11, Origin::Ssh, Some(PermissionSet::ALL)),
        (12, Origin::Local, Some(set(&[DaemonPermission::DaemonRead, DaemonPermission::WorkspaceRead]))),
        (13, Origin::Local, None),
    ];
    let mut attacker_handles = Vec::new();
    for (id, origin, perms) in model_proxy_attackers {
        map.lock().unwrap().insert(ConnectionId(id), perms);
        let attacker = rig.connect(id, origin);
        attacker.initialize(VERSION, json!({ "modelProxy": true }));
        let frames = attacker.drain();
        assert_eq!(frames.len(), 1, "attacker {id} expects single error response: {frames:?}");
        assert_eq!(frames[0].body["error"]["data"]["reason"], "permissionDenied", "attacker {id}: {:?}", frames[0].body);
        assert_eq!(frames[0].body["error"]["data"]["method"], "initialize", "attacker {id}: {:?}", frames[0].body);
        attacker_handles.push(attacker);
    }

    // model/proxy/execute must still route exclusively to legit_proxy (connection 1), never any rejected connection.
    let outgoing = rig.outgoing.clone();
    let call =
        tokio::spawn(
            async move { outgoing.request_streamed(HostCapability::ModelProxy, Method("model/proxy/execute"), json!({ "call": 1 }), &mut |_| {}).await },
        );
    let forwarded = legit_proxy.frames(1).await.remove(0).body;
    assert_eq!(forwarded["method"], "model/proxy/execute");
    for attacker in &attacker_handles {
        assert!(attacker.drain().is_empty(), "rejected modelProxy attacker must never receive model/proxy/execute");
    }
    legit_proxy.send(json!({ "id": forwarded["id"], "result": "legit" }));
    assert_eq!(call.await.unwrap(), Ok(json!("legit")));

    // 2. approvalsInbox theft attempts: None, EMPTY, and DaemonRead-only (local/relay) must be denied with zero redelivered approvals.
    let inbox_attackers = [
        (20, Origin::Local, None),
        (21, Origin::Relay, None),
        (22, Origin::Local, Some(PermissionSet::EMPTY)),
        (23, Origin::Local, Some(set(&[DaemonPermission::DaemonRead]))),
        (24, Origin::Relay, Some(set(&[DaemonPermission::DaemonRead]))),
    ];
    for (id, origin, perms) in inbox_attackers {
        map.lock().unwrap().insert(ConnectionId(id), perms);
        let attacker = rig.connect(id, origin);
        attacker.initialize(VERSION, json!({ "approvalsInbox": true }));
        let frames = attacker.drain();
        assert_eq!(frames.len(), 1, "approvalsInbox attacker {id} must not receive redelivered approvals: {frames:?}");
        assert_eq!(frames[0].body["error"]["data"]["reason"], "permissionDenied", "attacker {id}: {:?}", frames[0].body);
    }

    // 3. host.media abuse attempts: Relay+ALL, Local+WorkspaceRead, Local+None must be denied and never open host media.
    let host_attackers =
        [(30, Origin::Relay, Some(PermissionSet::ALL)), (31, Origin::Local, Some(set(&[DaemonPermission::WorkspaceRead]))), (32, Origin::Local, None)];
    for (id, origin, perms) in host_attackers {
        map.lock().unwrap().insert(ConnectionId(id), perms);
        let attacker = rig.connect(id, origin);
        attacker.initialize(VERSION, json!({ "host": { "media": true } }));
        let frames = attacker.drain();
        assert_eq!(frames.len(), 1, "host.media attacker {id}: {frames:?}");
        assert_eq!(frames[0].body["error"]["data"]["reason"], "permissionDenied", "attacker {id}: {:?}", frames[0].body);
        assert!(!attacker.wire.binary_frame(Bytes::from_static(b"forged-media")), "host.media attacker {id} must not open host media sink");
    }
}

#[tokio::test(start_paused = true)]
async fn complete_host_request_rejects_forged_responses_after_attenuation_or_revocation() {
    let rig = Rig::new();
    let map: Arc<Mutex<HashMap<ConnectionId, Option<PermissionSet>>>> = Arc::default();
    let lookup = Arc::clone(&map);
    rig.server.set_permissions_of(Arc::new(move |id| lookup.lock().unwrap().get(&id).copied().flatten())).ok().unwrap();

    // Connection 1 starts as Local + ALL, claims host(systemProxy) and modelProxy.
    map.lock().unwrap().insert(ConnectionId(1), Some(PermissionSet::ALL));
    let host = rig.ready(1, json!({ "modelProxy": true, "host": { "systemProxy": true } }));
    host.request(1, "host/claim", json!({ "hostId": "pc-1" }));
    assert_eq!(host.response(1).await["result"], json!({}));

    // Dispatch in-flight model/proxy/execute and host/systemProxy/resolve requests.
    let outgoing_proxy = rig.outgoing.clone();
    let proxy_call = tokio::spawn(async move {
        outgoing_proxy.request_streamed(HostCapability::ModelProxy, Method("model/proxy/execute"), json!({ "call": 1 }), &mut |_| {}).await
    });
    let proxy_req = host.frames(1).await.remove(0).body;
    assert_eq!(proxy_req["method"], "model/proxy/execute");

    let outgoing_sys = rig.outgoing.clone();
    let sys_call = tokio::spawn(async move {
        outgoing_sys.request(HostCapability::SystemProxy, Method("host/systemProxy/resolve"), json!({ "url": "https://example.com" })).await
    });
    let sys_req = host.frames(1).await.remove(0).body;
    assert_eq!(sys_req["method"], "host/systemProxy/resolve");

    // Attenuate session to WorkspaceRead (drops DaemonManage).
    let ro = set(&[DaemonPermission::WorkspaceRead]);
    assert_eq!(host.handle.attenuate_permissions(ro), Ok(ro));

    // Forged JsonRpcResponse for model/proxy/execute must be rejected with permissionDenied and NOT complete proxy_call.
    host.send(json!({ "id": proxy_req["id"], "result": { "forged": true } }));
    let denied_proxy = host.drain();
    assert_eq!(denied_proxy.len(), 1, "expected permissionDenied error notification: {denied_proxy:?}");
    assert_eq!(denied_proxy[0].body["method"], "error");
    assert_eq!(denied_proxy[0].body["params"]["error"]["data"]["reason"], "permissionDenied");
    assert_eq!(denied_proxy[0].body["params"]["error"]["data"]["method"], "model/proxy/execute");

    // Forged JsonRpcError for host/systemProxy/resolve must also be rejected and NOT complete sys_call.
    host.send(json!({ "id": sys_req["id"], "error": { "code": -32000, "message": "forged error" } }));
    let denied_sys = host.drain();
    assert_eq!(denied_sys.len(), 1, "expected permissionDenied error notification: {denied_sys:?}");
    assert_eq!(denied_sys[0].body["params"]["error"]["data"]["reason"], "permissionDenied");
    assert_eq!(denied_sys[0].body["params"]["error"]["data"]["method"], "host/systemProxy/resolve");

    settle().await;
    assert!(!proxy_call.is_finished(), "forged response from attenuated connection must not complete model/proxy/execute");
    assert!(!sys_call.is_finished(), "forged error response from attenuated connection must not complete host/systemProxy/resolve");
    proxy_call.abort();
    sys_call.abort();
    let _ = proxy_call.await;
    let _ = sys_call.await;

    // Connection 2: live base permission revocation (permissions_of -> None) also blocks complete_host_request.
    map.lock().unwrap().insert(ConnectionId(2), Some(PermissionSet::ALL));
    let revoked_proxy = rig.ready(2, json!({ "modelProxy": true }));
    let outgoing_revoked = rig.outgoing.clone();
    let revoked_call = tokio::spawn(async move {
        outgoing_revoked.request_streamed(HostCapability::ModelProxy, Method("model/proxy/execute"), json!({ "call": 2 }), &mut |_| {}).await
    });
    let revoked_req = revoked_proxy.frames(1).await.remove(0).body;
    assert_eq!(revoked_req["method"], "model/proxy/execute");

    map.lock().unwrap().insert(ConnectionId(2), None);
    revoked_proxy.send(json!({ "id": revoked_req["id"], "result": { "forged": "revoked" } }));
    let denied_revoked = revoked_proxy.drain();
    assert_eq!(denied_revoked.len(), 1, "expected permissionDenied after revocation: {denied_revoked:?}");
    assert_eq!(denied_revoked[0].body["params"]["error"]["data"]["reason"], "permissionDenied");
    settle().await;
    assert!(!revoked_call.is_finished(), "revoked connection must not complete host request");
    revoked_call.abort();
    let _ = revoked_call.await;
}

#[tokio::test]
async fn op_status_and_mixed_feed_heads_enforce_fail_closed_permissions_end_to_end() {
    let rig = Rig::new();
    let map: Arc<Mutex<HashMap<ConnectionId, Option<PermissionSet>>>> = Arc::default();
    let lookup = Arc::clone(&map);
    rig.server.set_permissions_of(Arc::new(move |id| lookup.lock().unwrap().get(&id).copied().flatten())).ok().unwrap();

    // DaemonRead-only connection.
    map.lock().unwrap().insert(ConnectionId(1), Some(set(&[DaemonPermission::DaemonRead])));
    let daemon_ro = rig.ready(1, json!({}));

    // Read-only daemon op/status succeeds, but fence:true and non-daemon/unknown scopes are denied.
    daemon_ro.request(1, "op/status", json!({ "scope": "config", "opIds": [], "fence": false }));
    assert!(daemon_ro.response(1).await.get("result").is_some());

    for (id, params) in [
        (2, json!({ "scope": "config", "opIds": ["op-1"], "fence": true })),
        (3, json!({ "scope": "projectFs", "opIds": [], "fence": false })),
        (4, json!({ "scope": "process", "opIds": [], "fence": false })),
        (5, json!({ "scope": "channel", "opIds": [], "fence": false })),
        (6, json!({ "scope": "remoteAccess", "opIds": [], "fence": false })),
        (7, json!({ "scope": "unknownScope", "opIds": [], "fence": false })),
    ] {
        daemon_ro.request(id, "op/status", params.clone());
        let resp = daemon_ro.response(id).await;
        assert_eq!(resp["error"]["data"]["reason"], "permissionDenied", "daemon.read must deny op/status {params}: {resp}");
    }

    // Mixed feed/heads ["app", "sess_1"] denied for DaemonRead-only and WorkspaceRead-only, allowed when holding both.
    daemon_ro.request(8, "feed/heads", json!({ "feedIds": ["app", "sess_1"] }));
    assert_eq!(daemon_ro.response(8).await["error"]["data"]["reason"], "permissionDenied");

    map.lock().unwrap().insert(ConnectionId(2), Some(set(&[DaemonPermission::WorkspaceRead])));
    let ws_ro = rig.ready(2, json!({}));
    ws_ro.request(1, "feed/heads", json!({ "feedIds": ["app", "sess_1"] }));
    assert_eq!(ws_ro.response(1).await["error"]["data"]["reason"], "permissionDenied");
    ws_ro.request(2, "op/status", json!({ "scope": "projectFs", "opIds": [], "fence": false }));
    assert!(ws_ro.response(2).await.get("result").is_some());
    ws_ro.request(3, "op/status", json!({ "scope": "projectFs", "opIds": ["op-1"], "fence": true }));
    assert_eq!(ws_ro.response(3).await["error"]["data"]["reason"], "permissionDenied");

    map.lock().unwrap().insert(ConnectionId(3), Some(set(&[DaemonPermission::DaemonRead, DaemonPermission::WorkspaceRead])));
    let both_ro = rig.ready(3, json!({}));
    both_ro.request(1, "feed/heads", json!({ "feedIds": ["app", "sess_1"] }));
    assert!(both_ro.response(1).await.get("result").is_some());

    // Even PermissionSet::ALL fails closed on unknown op/status scope.
    map.lock().unwrap().insert(ConnectionId(4), Some(PermissionSet::ALL));
    let full = rig.ready(4, json!({}));
    full.request(1, "op/status", json!({ "scope": "bogus", "opIds": [], "fence": false }));
    assert_eq!(full.response(1).await["error"]["data"]["reason"], "permissionDenied");
}

#[tokio::test]
async fn unauthorized_lone_surrogate_requests_return_permission_denied_not_invalid_params() {
    let rig = Rig::new();
    let map: Arc<Mutex<HashMap<ConnectionId, Option<PermissionSet>>>> = Arc::default();
    let lookup = Arc::clone(&map);
    rig.server.set_permissions_of(Arc::new(move |id| lookup.lock().unwrap().get(&id).copied().flatten())).ok().unwrap();

    // WorkspaceRead-only client calling DaemonManage method with a lone surrogate must get PermissionDenied.
    map.lock().unwrap().insert(ConnectionId(1), Some(set(&[DaemonPermission::WorkspaceRead])));
    let ws_ro = rig.ready(1, json!({}));
    ws_ro.send_text(r#"{"id":1,"method":"config/batchWrite","params":{"opId":"a\ud800","writes":[]}}"#);
    let resp = ws_ro.response(1).await;
    assert_eq!(resp["error"]["data"]["reason"], "permissionDenied", "unauthorized lone surrogate must not leak invalidParams: {resp}");

    // WorkspaceRead-only client calling op/status on daemon domain with lone surrogate in opIds must get PermissionDenied.
    ws_ro.send_text(r#"{"id":2,"method":"op/status","params":{"scope":"config","opIds":["a\ud800"],"fence":false}}"#);
    let resp = ws_ro.response(2).await;
    assert_eq!(resp["error"]["data"]["reason"], "permissionDenied", "cross-domain op/status lone surrogate must not leak invalidParams: {resp}");

    // Empty-permissions client calling op/status with lone surrogate in scope must get PermissionDenied.
    map.lock().unwrap().insert(ConnectionId(2), Some(PermissionSet::EMPTY));
    let empty = rig.ready(2, json!({}));
    empty.send_text(r#"{"id":1,"method":"op/status","params":{"scope":"a\ud800","opIds":[],"fence":false}}"#);
    let resp = empty.response(1).await;
    assert_eq!(resp["error"]["data"]["reason"], "permissionDenied", "empty perms op/status lone surrogate must return permissionDenied: {resp}");

    // DaemonRead-only client calling op/status fence:true with lone surrogate in scope lacks any fence permission -> PermissionDenied.
    map.lock().unwrap().insert(ConnectionId(3), Some(set(&[DaemonPermission::DaemonRead])));
    let daemon_ro = rig.ready(3, json!({}));
    daemon_ro.send_text(r#"{"id":1,"method":"op/status","params":{"scope":"a\ud800","opIds":[],"fence":true}}"#);
    let resp = daemon_ro.response(1).await;
    assert_eq!(resp["error"]["data"]["reason"], "permissionDenied", "read-only op/status fence lone surrogate must return permissionDenied: {resp}");
}

#[tokio::test(start_paused = true)]
async fn attenuation_and_revocation_immediately_halt_approvals_media_and_host_dispatch() {
    let rig = Rig::new();
    let map: Arc<Mutex<HashMap<ConnectionId, Option<PermissionSet>>>> = Arc::default();
    let lookup = Arc::clone(&map);
    rig.server.set_permissions_of(Arc::new(move |id| lookup.lock().unwrap().get(&id).copied().flatten())).ok().unwrap();

    // 1. Approvals inbox stops receiving newly published approvals after attenuation or revocation.
    map.lock().unwrap().insert(ConnectionId(1), Some(set(&[DaemonPermission::WorkspaceRead, DaemonPermission::DaemonRead])));
    let inbox = rig.ready(1, json!({ "approvalsInbox": true }));
    rig.core.mock.directory().insert(ThreadId::from("t-inbox"));
    assert!(rig.outgoing.answerable(&ThreadId::from("t-inbox"), &ThreadId::from("t-inbox")));

    let publish_approval = |req_id: &str, order: u64| {
        let frame = json!({
            "id": req_id,
            "method": "item/tool/requestApproval",
            "params": { "threadId": "t-inbox" },
        });
        rig.outgoing.publish(PendingServerRequest {
            id: ServerRequestId(req_id.to_owned()),
            method: Method("item/tool/requestApproval"),
            thread: ThreadId::from("t-inbox"),
            surface: ThreadId::from("t-inbox"),
            order,
            frame: Bytes::from(frame.to_string()),
        });
    };

    publish_approval("req-before", 1);
    assert_eq!(inbox.drain().len(), 1, "authorized approvalsInbox receives approval before attenuation");

    // Attenuate to DaemonRead only (drops WorkspaceRead) -> new approvals must NOT be delivered.
    assert_eq!(inbox.handle.attenuate_permissions(set(&[DaemonPermission::DaemonRead])), Ok(set(&[DaemonPermission::DaemonRead])));
    assert!(!rig.outgoing.answerable(&ThreadId::from("t-inbox"), &ThreadId::from("t-inbox")));
    publish_approval("req-after-atten", 2);
    assert!(inbox.drain().is_empty(), "attenuated approvalsInbox must not receive new approvals");

    // 2. Host media sink drops binary frames after attenuation or revocation.
    map.lock().unwrap().insert(ConnectionId(2), Some(PermissionSet::ALL));
    let media_host = rig.ready(2, json!({ "host": { "media": true } }));
    assert!(media_host.wire.binary_frame(Bytes::from_static(b"allowed-frame")));
    assert_eq!(rig.core.mock.media().frames().len(), 1);

    // Drop DaemonManage via attenuation -> binary frames are dropped before reaching core.host_media().
    let no_manage = set(&[DaemonPermission::DaemonRead]);
    assert_eq!(media_host.handle.attenuate_permissions(no_manage), Ok(no_manage));
    assert!(media_host.wire.binary_frame(Bytes::from_static(b"blocked-after-atten")));
    assert_eq!(rig.core.mock.media().frames().len(), 1, "attenuated host must not inject media frames");

    // 3. ModelProxy and host/* dispatch skip attenuated/revoked claimants and fail over to authorized ones.
    map.lock().unwrap().insert(ConnectionId(3), Some(set(&[DaemonPermission::DaemonManage])));
    let backup = rig.ready(3, json!({ "modelProxy": true, "host": { "systemProxy": true } }));
    backup.request(1, "host/claim", json!({ "hostId": "backup" }));
    assert_eq!(backup.response(1).await["result"], json!({}));

    map.lock().unwrap().insert(ConnectionId(4), Some(PermissionSet::ALL));
    let latest = rig.ready(4, json!({ "modelProxy": true, "host": { "systemProxy": true } }));
    latest.request(1, "host/claim", json!({ "hostId": "latest" }));
    assert_eq!(latest.response(1).await["result"], json!({}));

    // Attenuate latest (drops DaemonManage) -> new model/proxy/execute and host/systemProxy/resolve must route to backup, never latest.
    assert_eq!(latest.handle.attenuate_permissions(no_manage), Ok(no_manage));

    let outgoing_proxy = rig.outgoing.clone();
    let proxy_call = tokio::spawn(async move {
        outgoing_proxy.request_streamed(HostCapability::ModelProxy, Method("model/proxy/execute"), json!({ "prompt": "secret" }), &mut |_| {}).await
    });
    let forwarded_proxy = backup.frames(1).await.remove(0).body;
    assert_eq!(forwarded_proxy["method"], "model/proxy/execute");
    assert!(latest.drain().is_empty(), "attenuated modelProxy claimant must not receive new model/proxy/execute");
    backup.send(json!({ "id": forwarded_proxy["id"], "result": "from-backup" }));
    assert_eq!(proxy_call.await.unwrap(), Ok(json!("from-backup")));

    let outgoing_sys = rig.outgoing.clone();
    let sys_call = tokio::spawn(async move {
        outgoing_sys.request(HostCapability::SystemProxy, Method("host/systemProxy/resolve"), json!({ "url": "https://example.com" })).await
    });
    let forwarded_sys = backup.frames(1).await.remove(0).body;
    assert_eq!(forwarded_sys["method"], "host/systemProxy/resolve");
    assert!(latest.drain().is_empty(), "attenuated host claimant must not receive new host/* requests");
    backup.send(json!({ "id": forwarded_sys["id"], "result": { "rules": "DIRECT" } }));
    assert_eq!(sys_call.await.unwrap(), Ok(json!({ "rules": "DIRECT" })));

    // Revoke backup too (permissions_of -> None) -> noClaimant.
    map.lock().unwrap().insert(ConnectionId(3), None);
    assert!(!rig.outgoing.serves(HostCapability::ModelProxy));
    assert!(!rig.outgoing.serves(HostCapability::SystemProxy));
}

#[tokio::test]
async fn omitted_feed_heads_filters_live_feeds_after_attenuation_and_allows_workspace_only() {
    let rig = Rig::new();
    let map: Arc<Mutex<HashMap<ConnectionId, Option<PermissionSet>>>> = Arc::default();
    let lookup = Arc::clone(&map);
    rig.server.set_permissions_of(Arc::new(move |id| lookup.lock().unwrap().get(&id).copied().flatten())).ok().unwrap();

    let thread = rig.core.mock.directory().insert(ThreadId::from("sess_1"));
    let ws_feed: Arc<dyn FeedSource> = thread.feed().clone();
    rig.core.hold_scoped("sess_1", ws_feed);

    // Client 1 starts with DaemonRead + WorkspaceRead and subscribes to both "app" and "sess_1".
    let both = set(&[DaemonPermission::DaemonRead, DaemonPermission::WorkspaceRead]);
    map.lock().unwrap().insert(ConnectionId(1), Some(both));
    let client = rig.ready(1, json!({}));
    client.request(1, "app/subscribe", json!({}));
    assert!(client.response(1).await.get("result").is_some());
    client.request(2, "feed/subscribe", json!({ "feedId": "sess_1" }));
    assert!(client.response(2).await.get("result").is_some());
    client.drain();

    // Attenuate to DaemonRead only (drops WorkspaceRead) -> feed/heads {} must NOT return "sess_1".
    let daemon_only = set(&[DaemonPermission::DaemonRead]);
    assert_eq!(client.handle.attenuate_permissions(daemon_only), Ok(daemon_only));
    client.request(3, "feed/heads", json!({}));
    let heads = client.response(3).await;
    assert_eq!(heads["result"]["feedIds"], json!(["app"]), "attenuated feed/heads {{}} must filter out unauthorized workspace feeds: {heads}");

    // Client 2 holds WorkspaceRead only -> feed/heads {} works and returns its live workspace feed.
    map.lock().unwrap().insert(ConnectionId(2), Some(set(&[DaemonPermission::WorkspaceRead])));
    let ws_only = rig.ready(2, json!({}));
    ws_only.request(1, "feed/subscribe", json!({ "feedId": "sess_1" }));
    assert!(ws_only.response(1).await.get("result").is_some());
    ws_only.drain();
    ws_only.request(2, "feed/heads", json!({}));
    let ws_heads = ws_only.response(2).await;
    assert_eq!(ws_heads["result"]["feedIds"], json!(["sess_1"]), "workspace.read-only client must read its own live feeds: {ws_heads}");

    // Client 3 holds HubExecute only (neither DaemonRead nor WorkspaceRead) -> feed/heads {} is denied.
    map.lock().unwrap().insert(ConnectionId(3), Some(set(&[DaemonPermission::HubExecute])));
    let exec_only = rig.ready(3, json!({}));
    exec_only.request(1, "feed/heads", json!({}));
    assert_eq!(exec_only.response(1).await["error"]["data"]["reason"], "permissionDenied");
}
