//! The writer publishes each taken input once. Recovery consults the persisted client id.
use super::live_session::{PendingPrompt, Reader};
use crate::projection::thread_history::History;
use crate::session::{
    connection::Failure,
    session_machines::{TurnEvent, TurnState},
    work_frame::{InputKind, Work},
};
use serde_json::{Value, json};
use session_event_model::HarnessRequestPayloads;
use switchboard_harness_contracts::{
    DispatchResult, PromptCompletion, SteerIdlePolicy, StopReason, TurnId, WireOutcome, WorkReply,
};
use vendor_protocol::codex::{TurnInterruptParams, TurnStartParams, TurnSteerParams};

impl PendingPrompt {
    fn settle(self, outcome: WireOutcome<PromptCompletion>) {
        self.reply
            .send(WorkReply::Dispatch(DispatchResult::PromptFinished {
                authorization: self.auth,
                outcome,
            }))
    }
}

impl<P: HarnessRequestPayloads> Reader<P> {
    pub(crate) fn settle_unknown(&mut self) {
        if let Some(pending) = self.prompt.take() {
            pending.settle(WireOutcome::Unknown)
        }
    }
    pub(crate) fn recover_prompt(&mut self, history: &History) {
        let Some(pending) = &self.prompt else { return };
        if self.native.is_some() {
            return;
        }
        let Some(client_id) = &pending.client_id else {
            self.settle_unknown();
            return;
        };
        let id = history
            .items
            .iter()
            .find(|row| {
                row.pointer("/item/type").unwrap_or(&Value::Null) == "userMessage"
                    && row.pointer("/item/clientId").and_then(Value::as_str)
                        == Some(client_id.as_str())
            })
            .and_then(|row| row["turnId"].as_str());
        if let Some(id) = id {
            self.materialized = true;
            self.native = Some(id.to_owned());
            self.turn.advance(TurnEvent::Ours);
        } else {
            self.settle_unknown()
        }
    }
    pub(crate) fn complete(&mut self, turn: &Value) {
        let Some(mut pending) = self.prompt.take() else {
            return;
        };
        if let Some(text) = turn["items"]
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .rev()
                    .find(|item| item["type"] == "agentMessage")
            })
            .and_then(|item| item["text"].as_str())
        {
            pending.response = text.to_owned();
        }
        let reason = match turn["status"].as_str() {
            Some("completed") => StopReason::EndTurn,
            Some("interrupted") => StopReason::Cancelled,
            _ => {
                pending.settle(WireOutcome::Unknown);
                return;
            }
        };
        let response = std::mem::take(&mut pending.response);
        pending.settle(WireOutcome::Confirmed(PromptCompletion {
            stop_reason: reason,
            local_cause: None,
            response,
        }))
    }
    pub(crate) async fn dispatch(&mut self, work: Work) -> Result<(), Failure> {
        let thread = self.held.session.0.clone();
        let link = &mut self.held.connection;
        match work {
            Work::SetSetting {
                auth,
                kind,
                value,
                reply,
            } => {
                let observation = self.held.settings.apply(kind, value);
                reply.send(WorkReply::Dispatch(DispatchResult::SettingFinished {
                    authorization: auth,
                    observation,
                }));
            }
            Work::Compact { auth, turn, reply } => {
                if self.turn != TurnState::Idle || self.prompt.is_some() {
                    reply.send(WorkReply::Dispatch(DispatchResult::PromptFinished {
                        authorization: auth,
                        outcome: WireOutcome::Refused,
                    }));
                    return Ok(());
                }
                // The RPC only acknowledges the request. The next turn/started supplies its id.
                let pending = PendingPrompt {
                    auth,
                    turn,
                    reply,
                    client_id: None,
                    response: String::new(),
                };
                match link
                    .request::<vendor_protocol::codex::ThreadCompactStartParams>(
                        json!({"threadId":thread}),
                    )
                    .await
                {
                    Ok(_) => self.prompt = Some(pending),
                    Err(Failure::Refused(..)) => pending.settle(WireOutcome::Refused),
                    Err(error) => {
                        pending.settle(WireOutcome::Unknown);
                        return Err(error);
                    }
                }
            }
            Work::Interrupt(turn) => {
                if (self.prompt.as_ref().is_some_and(|p| p.turn == turn)
                    || (self.turn == TurnState::PairedClientTurn
                        && self
                            .observed_lease
                            .matches(switchboard_harness_contracts::ExactTurn {
                                run: self.run,
                                turn,
                            })))
                    && let Some(id) = &self.native
                {
                    match link
                        .request::<TurnInterruptParams>(json!({"threadId":thread,"turnId":id}))
                        .await
                    {
                        Ok(_) | Err(Failure::Refused(..)) => {}
                        Err(e) => return Err(e),
                    }
                }
            }
            Work::Input {
                auth,
                turn,
                kind: InputKind::Prompt,
                input,
                reply,
            } => {
                if self.turn != TurnState::Idle
                    || self.prompt.is_some()
                    || (!self.held.settings.accepts_images()
                        && input.iter().any(|item| item["type"] == "image"))
                {
                    reply.send(WorkReply::Dispatch(DispatchResult::PromptFinished {
                        authorization: auth,
                        outcome: WireOutcome::Refused,
                    }));
                    return Ok(());
                }
                let client_id = (link.inputs.next_id)().to_string();
                self.prompt = Some(PendingPrompt {
                    turn,
                    auth,
                    client_id: Some(client_id.clone()),
                    reply,
                    response: String::new(),
                });
                match link
                    .request::<TurnStartParams>(self.held.settings.turn_parameters(
                        json!({"threadId":thread,"input":input,"clientUserMessageId":client_id}),
                    )?)
                    .await
                {
                    Ok(result) => {
                        let native = result
                            .pointer("/turn/id")
                            .unwrap_or(&Value::Null)
                            .as_str()
                            .filter(|id| !id.is_empty())
                            .ok_or(Failure::Invalid)?;
                        self.materialized = true;
                        self.native = Some(native.into());
                        self.turn.advance(TurnEvent::Ours);
                    }
                    Err(Failure::Refused(..)) => {
                        if let Some(p) = self.prompt.take() {
                            p.settle(WireOutcome::Refused)
                        }
                    }
                    Err(err) => return Err(err),
                }
            }
            Work::Input {
                auth,
                turn,
                kind: InputKind::Steer(idle),
                input,
                reply,
            } => {
                let Some(target) = self.native.as_ref() else {
                    let result = match idle {
                        SteerIdlePolicy::Refuse => DispatchResult::SteerNeedsPrompt(auth),
                        SteerIdlePolicy::AllowOwnerPrompt => DispatchResult::PromptRequired {
                            authorization: auth,
                            replacement_turn: TurnId((link.inputs.next_id)()),
                        },
                    };
                    reply.send(WorkReply::Dispatch(result));
                    return Ok(());
                };
                if self.prompt.as_ref().is_none_or(|p| p.turn != turn) {
                    reply.send(WorkReply::Dispatch(DispatchResult::SteerFinished {
                        authorization: auth,
                        outcome: WireOutcome::Refused,
                    }));
                    return Ok(());
                };
                let client_id = (link.inputs.next_id)().to_string();
                let params = json!({
                    "threadId":thread, "input":input,
                    "expectedTurnId":target, "clientUserMessageId":client_id
                });
                let result = link.request::<TurnSteerParams>(params).await;
                match result {
                    Ok(value)
                        if value.get("turnId").and_then(Value::as_str) == Some(target.as_str()) =>
                    {
                        reply.send(WorkReply::Dispatch(DispatchResult::SteerFinished {
                            authorization: auth,
                            outcome: WireOutcome::Confirmed(()),
                        }))
                    }
                    Err(Failure::Refused(-32600, _)) => {
                        reply.send(WorkReply::Dispatch(DispatchResult::SteerFinished {
                            authorization: auth,
                            outcome: WireOutcome::Refused,
                        }));
                    }
                    other => {
                        reply.send(WorkReply::Dispatch(DispatchResult::SteerFinished {
                            authorization: auth,
                            outcome: WireOutcome::Unknown,
                        }));
                        other?;
                    }
                }
            }
        }
        Ok(())
    }
}
