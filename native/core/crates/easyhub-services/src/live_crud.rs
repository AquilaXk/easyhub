//! Cross-client live CRUD broadcast bus for Projects, Bots, Schedules, Webhooks, and Skills.
//! Both desktop (PC) and mobile (phone) clients subscribe to receive ordered CRUD updates.

use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::broadcast;

use crate::media::store::now_ms;

// WHY: retains enough in-flight CRUD notifications for lagging desktop and mobile clients without unbounded growth.
const LIVE_CRUD_CHANNEL_CAPACITY: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CrudEntityKind {
    Project,
    Bot,
    Schedule,
    Webhook,
    Skill,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CrudAction {
    Created,
    Updated,
    Deleted,
    Paused,
    Resumed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrudEvent {
    pub seq: u64,
    pub entity: CrudEntityKind,
    pub action: CrudAction,
    pub id: String,
    pub payload: Option<Value>,
    pub timestamp_ms: i64,
}

/// Fan-out broadcast channel delivering live CRUD events across connected PC and phone clients.
pub struct LiveCrudBus {
    seq: AtomicU64,
    tx: broadcast::Sender<CrudEvent>,
}

impl Default for LiveCrudBus {
    fn default() -> Self {
        Self::new()
    }
}

impl LiveCrudBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(LIVE_CRUD_CHANNEL_CAPACITY);
        Self { seq: AtomicU64::new(0), tx }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<CrudEvent> {
        self.tx.subscribe()
    }

    pub fn publish(&self, entity: CrudEntityKind, action: CrudAction, id: impl Into<String>, payload: Option<Value>) -> CrudEvent {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let event = CrudEvent { seq, entity, action, id: id.into(), payload, timestamp_ms: now_ms() };
        let _ = self.tx.send(event.clone());
        event
    }

    pub fn broadcast_project(&self, action: CrudAction, id: impl Into<String>, payload: Option<Value>) -> CrudEvent {
        self.publish(CrudEntityKind::Project, action, id, payload)
    }

    pub fn broadcast_bot(&self, action: CrudAction, id: impl Into<String>, payload: Option<Value>) -> CrudEvent {
        self.publish(CrudEntityKind::Bot, action, id, payload)
    }

    pub fn broadcast_schedule(&self, action: CrudAction, id: impl Into<String>, payload: Option<Value>) -> CrudEvent {
        self.publish(CrudEntityKind::Schedule, action, id, payload)
    }

    pub fn broadcast_webhook(&self, action: CrudAction, id: impl Into<String>, payload: Option<Value>) -> CrudEvent {
        self.publish(CrudEntityKind::Webhook, action, id, payload)
    }

    pub fn broadcast_skill(&self, action: CrudAction, id: impl Into<String>, payload: Option<Value>) -> CrudEvent {
        self.publish(CrudEntityKind::Skill, action, id, payload)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[tokio::test]
    async fn broadcasts_all_five_entity_kinds_to_pc_and_phone_subscribers() {
        let bus = LiveCrudBus::new();
        let mut pc = bus.subscribe();
        let mut phone = bus.subscribe();

        bus.broadcast_project(CrudAction::Created, "proj-1", Some(json!({"name": "Alpha"})));
        bus.broadcast_bot(CrudAction::Updated, "bot-1", None);
        bus.broadcast_schedule(CrudAction::Resumed, "sched-1", Some(json!({"nextFireAt": "2026-01-01T00:00:00Z"})));
        bus.broadcast_webhook(CrudAction::Deleted, "wh-1", None);
        bus.broadcast_skill(CrudAction::Created, "skill-1", None);

        let expected = [
            (1, CrudEntityKind::Project, CrudAction::Created, "proj-1"),
            (2, CrudEntityKind::Bot, CrudAction::Updated, "bot-1"),
            (3, CrudEntityKind::Schedule, CrudAction::Resumed, "sched-1"),
            (4, CrudEntityKind::Webhook, CrudAction::Deleted, "wh-1"),
            (5, CrudEntityKind::Skill, CrudAction::Created, "skill-1"),
        ];

        for (seq, entity, action, id) in expected {
            let e_pc = pc.recv().await.unwrap();
            let e_phone = phone.recv().await.unwrap();
            assert_eq!(e_pc, e_phone);
            assert_eq!((e_pc.seq, e_pc.entity, e_pc.action, e_pc.id.as_str()), (seq, entity, action, id));
        }
    }
}
