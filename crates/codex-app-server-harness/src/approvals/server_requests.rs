//! Admit only current, leased callbacks and retain the decision through a socket repair.
use super::live_session::Reader;
use crate::approvals::{
    permission_translation,
    reply_slots::{Admission, AwaitingLease, CodexScope, NativeRequest, REQUEST_LIMIT, RequestKey},
};
use crate::session::{connection::Failure, session_machines::TurnState};
use serde_json::{Value, json};
use session_event_model::HarnessRequestPayloads;
use switchboard_approval_ports::ApprovalToolCallId;
use tokio_util::sync::CancellationToken;
use vendor_protocol::codex::{
    CommandExecutionRequestApprovalParams as Command,
    FileChangeRequestApprovalParams as FileChange,
    McpServerElicitationRequestParams as Elicitation,
    PermissionsRequestApprovalParams as Permissions, ToolRequestUserInputParams as Input,
};

// On resume the server can repeat a callback before Running reaches the owner.
// Give the owner five seconds to bind the observed turn without blocking reads.
const OBSERVED_LEASE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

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
pub(crate) fn refusal(method: &str) -> Value {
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
    pub(crate) fn resolved(&mut self, id: &Value) {
        self.awaiting_lease
            .retain(|held| &held.request.key.id != id);
        if let Some(scope) = self.approvals.approval_custody() {
            scope.resolved(&self.key(id))
        }
    }
    pub(crate) async fn server_request(
        &mut self,
        frame: Value,
        received_at: router_clock::ClockInstant,
    ) -> Result<(), Failure> {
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
        if let Some(legacy_owns) = &self.held.connection.inputs.legacy_turn_owned
            && let Some(turn) = params["turnId"].as_str()
            && legacy_owns(&self.held.session.0, turn)
        {
            // A legacy reader already bound this turn. Even a decline would settle its request.
            return Ok(());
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
        if let Some(index) = self
            .awaiting_lease
            .iter()
            .position(|held| held.request.key == request.key)
        {
            if self
                .awaiting_lease
                .get(index)
                .is_some_and(|held| held.request.method == method && held.request.params == *params)
            {
                return Ok(());
            }
            self.awaiting_lease.remove(index);
        }
        let capacity = scope.as_ref().and_then(CodexScope::reserve_request);
        // A callback buffered during resume cannot use up the owner's lease
        // window before the owner has even received Running.
        let start = self
            .running_reported_at
            .map_or(received_at, |at| at.max(received_at));
        self.route_request(
            AwaitingLease {
                request,
                capacity,
                deadline: start.after(OBSERVED_LEASE_WAIT),
            },
            true,
        )
        .await
    }

    pub(crate) async fn service_held_request(&mut self) -> Result<(), Failure> {
        if let Some(held) = self.awaiting_lease.pop_front() {
            self.route_request(held, false).await?;
        }
        Ok(())
    }

    async fn route_request(&mut self, held: AwaitingLease, can_wait: bool) -> Result<(), Failure> {
        let AwaitingLease {
            request,
            capacity,
            deadline,
        } = held;
        let method = request.method;
        let id = request.key.id.clone();
        let params = &request.params;
        let scope = self.approvals.approval_custody();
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
                                TurnState::PairedClientTurn => self
                                    .observed_lease
                                    .current()
                                    .is_some_and(|(turn, at)| turn == exact && at < deadline),
                                TurnState::Idle => false,
                            }
                    })
            });
        let capacity_full = scope.is_some() && capacity.is_none();
        if current
            && self.turn == TurnState::PairedClientTurn
            && context.is_none()
            && can_wait
            && self.awaiting_lease.len() < REQUEST_LIMIT
            && !capacity_full
        {
            self.awaiting_lease.push_back(AwaitingLease {
                request,
                capacity,
                deadline,
            });
            return Ok(());
        }
        let withdrawn = CancellationToken::new();
        let item = params["itemId"].as_str();
        let changes = item
            .and_then(|id| self.items.file_changes(id))
            .and_then(|changes| {
                serde_json::from_value::<Vec<permission_translation::FileChange>>(changes.clone())
                    .ok()
            })
            .unwrap_or_default();

        let tool = item.and_then(ApprovalToolCallId::from_agent);
        if let (Some(context), Some(scope), Some(capacity)) = (&context, scope.as_ref(), capacity)
            && let Some(turn) = context.exact_turn()
            && let Ok(table) = permission_translation::translate(method, params, &changes)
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
                        tool,
                        guard,
                        withdrawn,
                        wake: self.answers.clone(),
                    },
                    capacity,
                )
                .is_some()
        {
            return Ok(());
        }
        self.held
            .connection
            .send(json!({"id":id,"result":refusal(method)}))
            .await?;
        if current && (capacity_full || context.is_none()) {
            let (reason, text) = if capacity_full {
                (
                    "capacity",
                    "Codex request declined because approval capacity is full.",
                )
            } else {
                (
                    "unleased",
                    "Codex request declined because this turn has no approval lease.",
                )
            };
            let notice = session_event_model::TypedItemFact::Drafted {
                correlation: session_event_model::ItemCorrelation {
                    family: session_event_model::ItemFamily::SessionNote,
                    source_key: session_event_model::SourceItemKey::AgentNamed(format!(
                        "{reason}-{id}"
                    )),
                },
                body: session_event_model::DraftItemBody::Session(
                    switchboard_session_payloads::SessionBody::Notice { text: text.into() },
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
