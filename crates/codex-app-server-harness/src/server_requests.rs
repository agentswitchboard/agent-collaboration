//! A reader spans socket repairs. A repeated JSON id addresses its original wait.
use super::*;
use crate::{
    live_session::Reader,
    machines::{RequestEvent, RequestState},
    reply_slots::{Admission, NativeReply},
};
use switchboard_approval_ports::{ApprovalToolCallId, WaitingRequestId};
use switchboard_harness_approval_custody::approval_response_barrier::ResponseCommitDisposition;
use vendor_protocol::codex::{
    CommandExecutionRequestApprovalParams as Command,
    FileChangeRequestApprovalParams as FileChange,
    McpServerElicitationRequestParams as Elicitation,
    PermissionsRequestApprovalParams as Permissions, ToolRequestUserInputParams as Input,
};

struct Pending {
    state: RequestState,
    wait: Option<WaitingRequestId>,
    withdrawn: CancellationToken,
    method: &'static str,
    params: Value,
}
pub(crate) struct Requests {
    entries: BTreeMap<String, Pending>,
    sender: mpsc::UnboundedSender<NativeReply>,
    pub answers: mpsc::UnboundedReceiver<NativeReply>,
}
impl Default for Requests {
    fn default() -> Self {
        let (sender, answers) = mpsc::unbounded_channel();
        Self {
            entries: BTreeMap::new(),
            sender,
            answers,
        }
    }
}

fn method_of(method: &str, params: &Value) -> Option<&'static str> {
    let wire = params.to_string();
    match method {
        Command::METHOD => serde_json::from_str::<Command>(&wire)
            .ok()
            .map(|_| Command::METHOD),
        FileChange::METHOD => serde_json::from_str::<FileChange>(&wire)
            .ok()
            .map(|_| FileChange::METHOD),
        Permissions::METHOD => serde_json::from_str::<Permissions>(&wire)
            .ok()
            .map(|_| Permissions::METHOD),
        Input::METHOD => serde_json::from_str::<Input>(&wire)
            .ok()
            .map(|_| Input::METHOD),
        Elicitation::METHOD => serde_json::from_str::<Elicitation>(&wire)
            .ok()
            .map(|_| Elicitation::METHOD),
        _ => None,
    }
}
fn refusal(method: &str) -> Value {
    match method {
        Command::METHOD | FileChange::METHOD => json!({"decision":"decline"}),
        Permissions::METHOD => json!({"permissions":{},"scope":"turn"}),
        Input::METHOD => json!({"answers":{}}),
        Elicitation::METHOD => json!({"action":"decline"}),
        _ => Value::Null,
    }
}
impl<P: HarnessRequestPayloads> Reader<P> {
    pub(crate) fn resolved(&mut self, id: &Value) {
        if let Some(slot) = self.requests.entries.get_mut(&id.to_string())
            && slot.state.advance(RequestEvent::Other)
        {
            slot.withdrawn.cancel();
            if let Some(wait) = slot.wait.take()
                && let Some(scope) = self.approvals.approval_custody()
            {
                scope.resolved(wait)
            }
        }
    }
    pub(crate) async fn server_request(&mut self, frame: Value) -> Result<(), Failure> {
        let id = &frame["id"];
        if !(id.is_string() || id.is_i64()) {
            return Err(Failure::Invalid);
        }
        let params = &frame["params"];
        let Some(method) = frame["method"].as_str().and_then(|m| method_of(m, params)) else {
            return self.held.connection.send(json!({"id":id,"error":{"code":-32601,"message":"Unsupported or invalid server request"}})).await;
        };
        if params["threadId"] != self.held.session.0 {
            return self
                .held
                .connection
                .send(json!({"id":id,"result":refusal(method)}))
                .await;
        }
        let key = id.to_string();
        if let Some(prior) = self.requests.entries.get(&key) {
            if prior.method == method && prior.params == *params {
                return Ok(());
            }
            self.resolved(id);
            return self
                .held
                .connection
                .send(json!({"id":id,"error":{"code":-32600,"message":"Changed request content"}}))
                .await;
        }
        let mut slot = Pending {
            state: RequestState::Pending,
            wait: None,
            withdrawn: CancellationToken::new(),
            method,
            params: params.clone(),
        };
        let current = params["turnId"]
            .as_str()
            .is_some_and(|id| Some(id) == self.native.as_deref() && !self.finished.contains(id));
        let context = lock(&self.approvals.active)
            .get(&self.held.session.0)
            .cloned()
            .filter(|context| {
                current
                    && context.exact_turn().is_some_and(|exact| {
                        exact.run == self.run
                            && self.prompt.as_ref().is_some_and(|p| p.turn == exact.turn)
                    })
            });
        let item = params["itemId"].as_str();
        let changes = item
            .and_then(|id| self.items.file_changes(id))
            .and_then(|changes| {
                serde_json::from_value::<Vec<crate::permission_translation::FileChange>>(
                    changes.clone(),
                )
                .ok()
            })
            .unwrap_or_default();
        let scope = self.approvals.approval_custody();
        if let (Some(context), Some(scope)) = (&context, scope.as_ref())
            && let Some(turn) = context.exact_turn()
            && let Ok(table) = crate::permission_translation::translate(method, params, &changes)
            && let Ok(nonce) = (self.held.connection.inputs.next_id)().to_string().parse()
            && let Some(guard) = context.track_peer_response(
                method,
                key.clone(),
                switchboard_harness_approval_custody::observe_cancellation(slot.withdrawn.clone()),
            )
        {
            slot.wait = scope.admit(Admission {
                session: self.held.session.0.clone(),
                turn,
                id: id.clone(),
                nonce,
                table,
                tool: item.and_then(ApprovalToolCallId::from_agent),
                guard,
                sender: self.requests.sender.clone(),
            });
        }
        let waiting = slot.wait.is_some();
        if !waiting {
            slot.state.advance(if current {
                RequestEvent::Refuse
            } else {
                RequestEvent::Mismatch
            });
        }
        self.requests.entries.insert(key, slot);
        if waiting {
            return Ok(());
        }
        self.held
            .connection
            .send(json!({"id":id,"result":refusal(method)}))
            .await?;
        if scope.is_none()
            && let Some(context) = context
            && let Some(reason) = context.managed_refusal(self.policy.as_ref())
        {
            context
                .cancel_after_refusal(self.policy.clone(), reason)
                .await;
        }
        Ok(())
    }
    pub(crate) async fn reply(&mut self, answer: NativeReply) -> Result<(), Failure> {
        let Some(slot) = self.requests.entries.get_mut(&answer.id.to_string()) else {
            return Ok(());
        };
        if slot.state != RequestState::Pending {
            return Ok(());
        }
        // A late answer can never grant a command after its turn has ended.
        let active = answer.guard.scope_is_active()
            && self.native.is_some()
            && self.native.as_deref() == slot.params["turnId"].as_str();
        let result = answer.guard.commit(|disposition| match disposition {
            ResponseCommitDisposition::Open if active => answer.result,
            ResponseCommitDisposition::Open
            | ResponseCommitDisposition::ScopeClosed
            | ResponseCommitDisposition::PeerWithdrawn => None,
        });
        let event = if result.is_some() {
            RequestEvent::Answer
        } else {
            RequestEvent::Refuse
        };
        if !slot.state.advance(event) {
            return Ok(());
        }
        let frame = json!({"id":answer.id,"result":result.unwrap_or_else(||refusal(slot.method))});
        self.held.connection.send(frame).await
    }
}

#[cfg(test)]
#[path = "server_requests_test.rs"]
mod tests;
