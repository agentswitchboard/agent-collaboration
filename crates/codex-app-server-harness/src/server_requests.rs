//! Admit only current, leased callbacks and retain the decision through a socket repair.
use super::{CancellationToken, Failure, HarnessRequestPayloads, Value, json};
use crate::{
    live_session::Reader,
    reply_slots::{Admission, NativeRequest, RequestKey},
    session_machines::TurnState,
};
use switchboard_approval_ports::ApprovalToolCallId;
use vendor_protocol::codex::{
    CommandExecutionRequestApprovalParams as Command,
    FileChangeRequestApprovalParams as FileChange,
    McpServerElicitationRequestParams as Elicitation,
    PermissionsRequestApprovalParams as Permissions, ToolRequestUserInputParams as Input,
};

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
    fn key(&self, id: &Value) -> RequestKey {
        RequestKey {
            run: self.run,
            epoch: self.held.connection.server.epoch,
            id: id.clone(),
        }
    }
    pub(crate) fn resolved(&self, id: &Value) {
        if let Some(scope) = self.approvals.approval_custody() {
            scope.resolved(&self.key(id))
        }
    }
    pub(crate) async fn server_request(&mut self, frame: Value) -> Result<(), Failure> {
        let id = frame.get("id").ok_or(Failure::Invalid)?;
        if !(id.is_string() || id.is_i64()) {
            return Err(Failure::Invalid);
        }
        let params = frame.get("params").unwrap_or(&Value::Null);
        let Some(method) = frame
            .get("method")
            .and_then(Value::as_str)
            .and_then(|m| method_of(m, params))
        else {
            return self.held.connection.send(json!({"id":id,"error":{"code":-32601,"message":"Unsupported or invalid server request"}})).await;
        };
        if params["threadId"] != self.held.session.0 {
            return self
                .held
                .connection
                .send(json!({"id":id,"result":refusal(method)}))
                .await;
        }
        let request = NativeRequest {
            key: self.key(id),
            method,
            params: params.clone(),
            refusal: refusal(method),
        };
        let scope = self.approvals.approval_custody();
        if scope.as_ref().is_some_and(|s| s.reoffer(&request)) {
            return Ok(());
        }
        let current = params["turnId"]
            .as_str()
            .is_some_and(|id| Some(id) == self.native.as_deref());
        let context = self
            .approvals
            .active_context(&self.held.session.0)
            .filter(|context| {
                current
                    && context.exact_turn().is_some_and(|exact| {
                        exact.run == self.run
                            && match self.turn {
                                TurnState::RouterTurn => {
                                    self.prompt.as_ref().is_some_and(|p| p.turn == exact.turn)
                                }
                                TurnState::PairedClientTurn => self.observed_lease.matches(exact),
                                TurnState::Idle => false,
                            }
                    })
            });
        let withdrawn = CancellationToken::new();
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

        if let (Some(context), Some(scope)) = (&context, scope.as_ref())
            && let Some(turn) = context.exact_turn()
            && let Ok(table) = crate::permission_translation::translate(method, params, &changes)
            && let Ok(nonce) = (self.held.connection.inputs.next_id)().to_string().parse()
            && let Some(guard) = context.track_peer_response(
                method,
                id.to_string(),
                switchboard_harness_approval_custody::observe_cancellation(withdrawn.clone()),
            )
            && scope
                .admit(
                    request,
                    Admission {
                        turn,
                        nonce,
                        table,
                        tool: item.and_then(ApprovalToolCallId::from_agent),
                        guard,
                        withdrawn,
                        wake: self.answers.clone(),
                    },
                )
                .is_some()
        {
            return Ok(());
        }
        self.held
            .connection
            .send(json!({"id":id,"result":refusal(method)}))
            .await?;
        if current && context.is_none() {
            let notice = session_event_model::TypedItemFact::Drafted {
                correlation: session_event_model::ItemCorrelation {
                    family: session_event_model::ItemFamily::SessionNote,
                    source_key: session_event_model::SourceItemKey::AgentNamed(format!(
                        "unleased-{id}"
                    )),
                },
                body: session_event_model::DraftItemBody::Session(
                    switchboard_session_payloads::SessionBody::Notice {
                        text: "Codex request declined because this turn has no approval lease."
                            .into(),
                    },
                ),
            };
            self.flush(self.native.clone().as_deref(), vec![notice])
                .await?;
        }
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
    pub(crate) async fn send_decisions(&mut self) -> Result<(), Failure> {
        if let Some(scope) = self.approvals.approval_custody() {
            while let Some(frame) = scope.next_answer(self.run, self.native.as_deref()) {
                self.held.connection.send(frame).await?;
            }
        }
        Ok(())
    }
}
#[cfg(test)]
#[path = "server_requests_test.rs"]
mod tests;
