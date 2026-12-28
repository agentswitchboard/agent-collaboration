//! The writer publishes each taken input once. Recovery consults the persisted client id.
use super::{Failure, HarnessRequestPayloads, History, Value, Work, json};
use crate::{
    live_session::Reader,
    machines::{TurnEvent, TurnState},
    work_frame::InputKind,
};
use switchboard_harness_contracts::{
    DispatchAuthorization, DispatchResult, PromptCompletion, ReservedWorkReply, SteerIdlePolicy,
    StopReason, TurnId, WireOutcome, WorkReply,
};
use vendor_protocol::codex::{TurnInterruptParams, TurnStartParams, TurnSteerParams};

pub(crate) struct PendingPrompt {
    pub turn: TurnId,
    client_id: String,
    auth: DispatchAuthorization,
    reply: ReservedWorkReply,
    steer: Option<(DispatchAuthorization, ReservedWorkReply)>,
    pub response: String,
}

impl PendingPrompt {
    fn settle(self, outcome: WireOutcome<PromptCompletion>) {
        let result = if let Some((auth, _reserved)) = self.steer {
            let credit = if matches!(outcome, WireOutcome::Confirmed(_)) {
                WireOutcome::Confirmed(())
            } else {
                WireOutcome::Unknown
            };
            DispatchResult::InputsFinished {
                primary: self.auth,
                outcome,
                credited: vec![(auth, credit)],
            }
        } else {
            DispatchResult::PromptFinished {
                authorization: self.auth,
                outcome,
            }
        };
        self.reply.send(WorkReply::Dispatch(result))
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
        let id = history
            .items
            .iter()
            .find(|row| {
                row.pointer("/item/type").unwrap_or(&Value::Null) == "userMessage"
                    && row.pointer("/item/clientId").and_then(Value::as_str)
                        == Some(pending.client_id.as_str())
            })
            .and_then(|row| row["turnId"].as_str());
        if let Some(id) = id {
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
            Work::Unsubscribe => self.unsubscribe().await,
            Work::Interrupt(turn) => {
                if self.prompt.as_ref().is_some_and(|p| p.turn == turn)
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
                if self.turn != TurnState::Idle || self.prompt.is_some() {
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
                    client_id: client_id.clone(),
                    reply,
                    steer: None,
                    response: String::new(),
                });
                self.materialized = true;
                match link
                    .request::<TurnStartParams>(
                        json!({"threadId":thread,"input":input,"clientUserMessageId":client_id}),
                    )
                    .await
                {
                    Ok(result) => {
                        let native = result
                            .pointer("/turn/id")
                            .unwrap_or(&Value::Null)
                            .as_str()
                            .filter(|id| !id.is_empty())
                            .ok_or(Failure::Invalid)?;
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
                let Some(primary) = self
                    .prompt
                    .as_mut()
                    .filter(|p| p.turn == turn && p.steer.is_none())
                else {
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
                        primary.steer = Some((auth, reply))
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
