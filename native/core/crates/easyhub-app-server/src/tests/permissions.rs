//! End-to-end AppServer tests for semantic daemon permissions, fail-closed gating,
//! attenuation-only session narrowing, notifications, and approval responses.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;

use bytes::Bytes;
use easyhub_core_api::ServerRequestSink;
use easyhub_core_api::ids::ConnectionId;
use easyhub_core_api::ids::Method;
use easyhub_core_api::ids::ServerRequestId;
use easyhub_core_api::ids::ThreadId;
use easyhub_core_api::server_request::PendingServerRequest;
use easyhub_protocol::DaemonPermission;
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
