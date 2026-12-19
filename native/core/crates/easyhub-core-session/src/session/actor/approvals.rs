//! Approval request creation.

use super::*;

impl SessionActor {
    /// The id comes from the durable allocator off the actor, and a sub-agent's surface (`approvalSurface`, read by the
    /// queue's `delegationSurface`) from its record and the agents' names; the request continues in [`Self::approval_id`].
    /// Only a request of a delegated kind looks its surface up: a question's card never carries one, so it does not wait on it.
    pub(super) fn request_approval(&mut self, turn: TurnId, ask: ApprovalAsk, reply: oneshot::Sender<ApprovalResolution>) {
        let ids = self.deps.approval_ids.clone();
        let jobs = self.jobs_tx.clone();
        let lookup = super::super::room_approval::is_delegated(&ask).then(|| (self.ch.directory.clone(), self.deps.agent_names.clone(), self.id.clone()));
        tokio::spawn(async move {
            let result = ids.next().await;
            let lookup = lookup.and_then(|(directory, names, thread)| Some((directory.upgrade()?.outer()?, names, thread)));
            let surface = match lookup {
                Some((directory, names, thread)) => super::super::delegation::approval_surface(thread.as_str(), &directory, &*names).await,
                None => None,
            };
            let _ = jobs.send(JobDone::ApprovalId { turn, ask, reply, result, surface });
        });
    }

    /// An allocator failure fails the ask like a cancelled one: no request was shown.
    pub(super) fn approval_id(
        &mut self,
        turn: TurnId,
        ask: ApprovalAsk,
        reply: oneshot::Sender<ApprovalResolution>,
        result: Result<ApprovalId, CoreError>,
        surface: Option<super::super::delegation::ApprovalSurface>,
    ) {
        let aid = match result {
            Ok(aid) if self.asks_for(&turn, &ask) => aid,
            _ => {
                let _ = reply.send(ApprovalResolution::Cancelled { at: self.deps.clock.now_ms() });
                return;
            }
        };
        // A sub-agent's request is shown where Node's `approvalSurface` puts it, the delegation's root (its own surface, a room
        // seat's log), however many of the ancestors between are loaded: `lineage` reaches only the loaded parents.
        let lineage = match &surface {
            Some(root) => Lineage {
                surface: super::super::delegation::room_log_surface(&root.session_id).unwrap_or_else(|| ThreadId::from(root.session_id.as_str())),
                chain: self.lineage.chain.clone(),
            },
            None => self.lineage.clone(),
        };
        let request = ApprovalBook::request(aid, &self.id, &lineage, ask, self.deps.clock.now_ms());
        let mut params = request_params(&request, &turn);
        // Browser approvals use their own PC-only card (`params.request`, `BrowserApprovalHost`) and carry no tool card.
        if request.ask.kind != ApprovalKind::Browser {
            // Node's card of the request (`state.toolApproval`, `normalizeToolApprovalRequest` of the hook request:
            // `room_approval.rs` `tool_approval`), which the phone shows as Node's did.
            params["card"] = super::super::room_approval::tool_approval(&request);
            params["card"]["id"] = json!(super::super::room_approval::card_id(&request.id.0.to_string()));
            if let Some(surface) = &surface {
                super::super::room_approval::delegate_card(&mut params["card"], surface);
            }
        }
        let method = request.ask.kind.method();
        let pending = PendingServerRequest {
            id: aid.request_id(),
            method,
            thread: self.id.clone(),
            surface: lineage.surface.clone(),
            order: aid.0,
            frame: request_frame(&request, params.clone()),
        };
        let record = Record::Approval(ApprovalRecord {
            aid: id(&aid.0.to_string()),
            rid: id(turn.as_str()),
            phase: ApprovalPhase::Requested,
            by_client: None,
            at: self.deps.clock.now_ms(),
            op: None,
            body: Some(Slot::Inline(json!({ "method": method.as_str(), "params": params }))),
        });
        self.book.insert(request, turn, Some(reply));
        self.accept_record(record, Class::Control, Display::None, Vec::new(), vec![Effect::PublishApproval(pending)]);
    }
}
