//! Retained native prompt connection with explicit terminal and callback handoff.
use crate::final_reply_selection::FinalReplySelection;
use crate::prompt_turn_observer::{CodexPromptTurnObserver, ObservedPromptTurn};
use crate::{
    AcpSchemaCatalog, AcpSessionBinding, NativeInterruptionState, NativePromptTerminal,
    PromptSettlement, PromptTarget, project_assistant_text, translate_prompt_content,
};
use codex_native_integration::{NativeConnectionError, NativeOperation};
use serde_json::{Value, json};
use session_event_model::{StopReason, TurnLostReason, TurnOutcome};
use std::sync::Arc;
pub(crate) enum PromptInput {
    Message(Result<Value, NativeConnectionError>),
    Reply(crate::NativeReply),
}

pub enum PromptEvent {
    Update(Value),
    Terminal(Value),
    /// Other native items remain available to the tool/plan projection owner.
    NativeNotification(Value),
}
#[derive(Debug, thiserror::Error)]
pub enum PromptExecutionError {
    #[error("invalid ACP prompt")]
    InvalidPrompt,
    #[error("native prompt request failed")]
    Native(#[from] NativeConnectionError),
    #[error("native prompt projection failed")]
    Projection,
    #[error("native session has an active turn")]
    Busy,
    #[error("native thread activity status unavailable")]
    NativeThreadStatusUnavailable,
    #[error("native prompt receipt projection failed at {0}")]
    ReceiptProjection(&'static str),
    #[error("requested effort {requested} but native runtime reported {effective}")]
    EffortMismatch {
        requested: String,
        effective: String,
    },
}
/// Seconds since the thread's own recency, taken from the read Router already made.
///
/// The native Thread schema requires `updatedAt` as unix seconds. A response
/// without it is only idle-free when the thread was never updated, so zero is a
/// fact there; anything else must fail rather than invent a recency.
fn thread_idle_seconds(thread: &Value) -> Result<u64, PromptExecutionError> {
    match thread.get("updatedAt").and_then(Value::as_i64) {
        Some(updated_at) => Ok(u64::try_from(
            chrono::Utc::now().timestamp().saturating_sub(updated_at),
        )
        .unwrap_or(0)),
        None if thread.get("createdAt").and_then(Value::as_i64).is_some() => Ok(0),
        None => Err(PromptExecutionError::ReceiptProjection("recency")),
    }
}

pub struct PendingAcpPrompt {
    approval_turn: Option<crate::CodexTurn>,
    callback_written: bool,
    detached: bool,
    session: AcpSessionBinding,
    settlement: PromptSettlement,
    final_reply: FinalReplySelection,
    /// Absent on resume, where the thread's persisted effort governs.
    requested_effort: Option<String>,
    observed_turn: Option<ObservedPromptTurn>,
}
impl PendingAcpPrompt {
    /// Consuming the binding prevents a second concurrent prompt on this mapping.
    pub async fn start(
        session: AcpSessionBinding,
        catalog: &mut AcpSchemaCatalog,
        request_id: Value,
        params: &Value,
    ) -> Result<Self, PromptExecutionError> {
        if !session.schemas.supports_server_messages() {
            return Err(PromptExecutionError::Projection);
        }
        let translated = translate_prompt_content(catalog, params)
            .map_err(|_| PromptExecutionError::InvalidPrompt)?;
        let effort = match params.pointer("/_meta/codexRouter/effort") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_str()
                    .filter(|value| {
                        !value.trim().is_empty() && !value.chars().any(char::is_whitespace)
                    })
                    .ok_or(PromptExecutionError::InvalidPrompt)?
                    .to_owned(),
            ),
        };
        if translated.session_id() != session.session_id {
            return Err(PromptExecutionError::InvalidPrompt);
        }
        let mut pending = Self {
            approval_turn: None,
            callback_written: false,
            detached: false,
            session,
            settlement: PromptSettlement::new(request_id)
                .map_err(|_| PromptExecutionError::InvalidPrompt)?,
            final_reply: FinalReplySelection::new(),
            requested_effort: effort,
            observed_turn: None,
        };
        let thread_state = pending
            .session
            .connection
            .request_validated(
                &pending.session.schemas,
                NativeOperation::ReadThread,
                json!({"threadId":pending.session.session_id,"includeTurns":false}),
            )
            .await?;
        match crate::session_creation::native_thread_activity(&thread_state) {
            crate::session_creation::NativeThreadActivity::Idle => {}
            crate::session_creation::NativeThreadActivity::Active => {
                return Err(PromptExecutionError::Busy);
            }
            crate::session_creation::NativeThreadActivity::Invalid => {
                return Err(PromptExecutionError::NativeThreadStatusUnavailable);
            }
        }
        pending
            .settlement
            .mark_dispatched()
            .map_err(|_| PromptExecutionError::InvalidPrompt)?;
        // Without a requested effort the turn inherits the thread's own.
        let mut turn = json!({"threadId":pending.session.session_id,"input":translated.input()});
        let fields = turn
            .as_object_mut()
            .ok_or(PromptExecutionError::InvalidPrompt)?;
        if pending.session.created_profile.is_some() {
            codex_native_integration::set_router_approvals_reviewer(fields);
        }
        if let Some(effort) = pending.requested_effort.as_ref() {
            fields.insert("effort".into(), json!(effort));
        }
        let result = pending
            .session
            .connection
            .request_validated(&pending.session.schemas, NativeOperation::StartTurn, turn)
            .await?;
        let turn_id = result
            .get("turn")
            .and_then(|turn| turn.get("id"))
            .and_then(Value::as_str)
            .ok_or(PromptExecutionError::Projection)?;
        pending
            .settlement
            .accepted_turn(turn_id.to_owned())
            .map_err(|_| PromptExecutionError::Projection)?;
        pending.session.materialized = true;
        pending.approval_turn = pending
            .session
            .approvals
            .clone()
            .unwrap_or_default()
            .accept_turn(
                pending.session.generation(),
                pending.session.session_id(),
                turn_id,
            );
        Ok(pending)
    }

    /// Installs an observer notified when this prompt's turn starts and once when it ends
    /// (including on drop if the prompt exits by retirement, error, or cancellation).
    #[must_use]
    pub fn with_turn_observer(
        mut self,
        observer: Option<Arc<dyn CodexPromptTurnObserver>>,
    ) -> Self {
        if let (Some(observer), Some(turn_id)) = (observer, self.settlement.turn_id()) {
            self.observed_turn = Some(ObservedPromptTurn::start(
                observer,
                self.session.session_id.clone(),
                turn_id.to_owned(),
            ));
        }
        self
    }

    fn finish_observed_turn(&mut self, outcome: TurnOutcome) {
        if let Some(observed) = self.observed_turn.as_mut() {
            observed.finish(outcome);
        }
    }
    // Only the socket receive and queue receive may be interrupted by a frontend cancel.
    pub(crate) async fn next_input(&mut self) -> PromptInput {
        tokio::select! {
            biased;
            Some(reply)=async {
                match &mut self.approval_turn {
                    Some(reader)=>reader.next_reply().await,
                    None=>std::future::pending().await,
                }
            }=>PromptInput::Reply(reply),
            message=self.session.connection.next_message()=>PromptInput::Message(message),
        }
    }

    pub async fn next_event(
        &mut self,
        catalog: &mut AcpSchemaCatalog,
    ) -> Result<Option<PromptEvent>, PromptExecutionError> {
        let input = self.next_input().await;
        self.process_input(input, catalog).await
    }

    pub(crate) async fn process_input(
        &mut self,
        input: PromptInput,
        catalog: &mut AcpSchemaCatalog,
    ) -> Result<Option<PromptEvent>, PromptExecutionError> {
        let message = match input {
            PromptInput::Reply(reply) => {
                self.write_reply(reply).await?;
                return Ok(None);
            }
            PromptInput::Message(message) => message,
        };
        let message = match message {
            Ok(message) => message,
            Err(_) => {
                self.detached = true;
                self.reader_lost();
                let terminal = self
                    .settlement
                    .observe_terminal(None, NativePromptTerminal::GenerationLost);
                if terminal.is_some() {
                    self.finish_observed_turn(TurnOutcome::Lost {
                        reason: TurnLostReason::ProviderRetired,
                    });
                }
                return Ok(terminal.map(PromptEvent::Terminal));
            }
        };
        if crate::CodexTurn::observe_guardian_review(
            self.approval_turn
                .as_mut()
                .filter(|_| self.session.created_profile.is_some()),
            &message,
        ) {
            return Ok(Some(PromptEvent::NativeNotification(message)));
        }
        if !self.session.schemas.validates_server_message(&message) {
            self.detached = true;
            return Err(PromptExecutionError::ReceiptProjection(
                "serverMessageSchema",
            ));
        }
        if let Some(reader) = &mut self.approval_turn {
            reader.observe_file_change(&message);
        }
        if !self.settlement.is_settled()
            && let Some(turn_id) = self.settlement.turn_id().map(str::to_owned)
        {
            self.final_reply
                .observe_completed_item(&self.session.session_id, &turn_id, &message);
        }
        if message.get("method").and_then(Value::as_str) == Some("serverRequest/resolved")
            || message.get("id").is_some_and(|id| !id.is_null())
        {
            if let Some(reader) = &mut self.approval_turn
                && let Some(reply) = reader.handle_callback(&message)
            {
                self.write_reply(reply).await?;
            }
            return Ok(None);
        }
        if !self.settlement.is_settled()
            && let Some(turn_id) = self.settlement.turn_id()
            && let Some(update) = project_assistant_text(
                catalog,
                PromptTarget {
                    session_id: &self.session.session_id,
                    turn_id,
                },
                &message,
            )
            .map_err(|_| PromptExecutionError::ReceiptProjection("assistantText"))?
        {
            return Ok(Some(PromptEvent::Update(update)));
        }
        if !self.settlement.is_settled()
            && let Some(turn_id) = self.settlement.turn_id()
            && let Some(update) = crate::project_tool_progress(
                catalog,
                PromptTarget {
                    session_id: &self.session.session_id,
                    turn_id,
                },
                &message,
            )
            .map_err(|_| PromptExecutionError::ReceiptProjection("toolProgress"))?
        {
            return Ok(Some(PromptEvent::Update(update)));
        }
        if message.get("method").and_then(Value::as_str) == Some("turn/completed") {
            let params = message
                .get("params")
                .ok_or(PromptExecutionError::ReceiptProjection("terminalParams"))?;
            if params.get("threadId").and_then(Value::as_str) != Some(&self.session.session_id) {
                return Ok(None);
            }
            let turn = params
                .get("turn")
                .ok_or(PromptExecutionError::ReceiptProjection("terminalTurn"))?;
            let status = match turn.get("status").and_then(Value::as_str) {
                Some("completed") => NativePromptTerminal::Completed,
                Some("interrupted") => NativePromptTerminal::Interrupted,
                Some("failed") => NativePromptTerminal::Failed,
                _ => return Err(PromptExecutionError::ReceiptProjection("terminalStatus")),
            };
            let turn_id = turn.get("id").and_then(Value::as_str).map(str::to_owned);
            let mut terminal = self.settlement.observe_terminal(turn_id.as_deref(), status);
            if terminal.is_some() {
                let outcome = match status {
                    NativePromptTerminal::Completed => TurnOutcome::Ended {
                        stop_reason: StopReason::EndTurn,
                        local_cause: None,
                    },
                    NativePromptTerminal::Interrupted => TurnOutcome::Ended {
                        stop_reason: StopReason::Cancelled,
                        local_cause: None,
                    },
                    NativePromptTerminal::Failed => TurnOutcome::Lost {
                        reason: TurnLostReason::ProviderTurnFailed,
                    },
                    NativePromptTerminal::GenerationLost => TurnOutcome::Lost {
                        reason: TurnLostReason::ProviderRetired,
                    },
                };
                self.finish_observed_turn(outcome);
                if let Some(mut reader) = self.approval_turn.take() {
                    reader.completed();
                    if reader
                        .flush_replies(&mut self.session.connection)
                        .await
                        .is_err()
                    {
                        tracing::warn!("Could not flush Codex replies after turn completion");
                        self.detached = true;
                        if let Some(response) = terminal.as_mut() {
                            attach_final_reply(response, self.final_reply.metadata());
                        }
                        return Ok(terminal.map(PromptEvent::Terminal));
                    }
                }
            }
            if let Some(response) = terminal
                .as_mut()
                .filter(|response| response.get("result").is_some())
            {
                attach_final_reply(response, self.final_reply.metadata());
                let read = self
                    .session
                    .connection
                    .request_validated(
                        &self.session.schemas,
                        NativeOperation::ReadThread,
                        json!({"threadId":self.session.session_id,"includeTurns":false}),
                    )
                    .await?;
                let thread = read
                    .get("thread")
                    .ok_or(PromptExecutionError::ReceiptProjection("thread"))?;
                let model = thread
                    .get("model")
                    .and_then(Value::as_str)
                    .ok_or(PromptExecutionError::ReceiptProjection("model"))?;
                let effective_effort = thread
                    .get("reasoningEffort")
                    .and_then(Value::as_str)
                    .ok_or(PromptExecutionError::ReceiptProjection("effort"))?;
                // A resume without a requested effort reports what the thread kept.
                // A resume that asks for a different one is allowed, and says so:
                // the provider's prompt cache for this session will not be reused.
                let effort_change = match (&self.requested_effort, &self.session.persisted_effort) {
                    (Some(requested), Some(persisted)) if requested != persisted => {
                        Some(json!({"previous":persisted,"requested":requested}))
                    }
                    _ => None,
                };
                if effort_change.is_none()
                    && let Some(requested) = &self.requested_effort
                    && effective_effort != requested
                {
                    return Err(PromptExecutionError::EffortMismatch {
                        requested: requested.clone(),
                        effective: effective_effort.to_owned(),
                    });
                }
                let idle_seconds = thread_idle_seconds(thread)?;
                let result = response
                    .get_mut("result")
                    .and_then(Value::as_object_mut)
                    .ok_or(PromptExecutionError::ReceiptProjection("result"))?;
                if result.get("_meta").is_some_and(Value::is_null) {
                    result.insert("_meta".into(), json!({}));
                }
                let metadata = result
                    .entry("_meta")
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                    .ok_or(PromptExecutionError::ReceiptProjection("metadata"))?;
                let mut router_metadata = json!({
                    "effectiveModel": model,
                    "effectiveEffort": effective_effort,
                    "effectiveAccess": self.session.requested_access,
                    "settingsObservation": &self.session.settings_observation,
                    "idleSeconds": idle_seconds
                });
                let fields = router_metadata
                    .as_object_mut()
                    .ok_or(PromptExecutionError::ReceiptProjection("router metadata"))?;
                if !self.session.permission_differences.is_empty() {
                    fields.insert(
                        "permissionDifferences".into(),
                        json!(self.session.permission_differences),
                    );
                }
                if let Some(effort_change) = effort_change {
                    fields.insert("effortChange".into(), effort_change);
                }
                metadata.insert("codexRouter".into(), router_metadata);
            }
            return Ok(terminal.map(PromptEvent::Terminal));
        }
        Ok(Some(PromptEvent::NativeNotification(message)))
    }
    async fn write_reply(
        &mut self,
        reply: crate::NativeReply,
    ) -> Result<(), NativeConnectionError> {
        let result = reply.write(&mut self.session.connection).await;
        if result.is_ok() {
            self.callback_written = true;
        } else {
            self.detached = true;
            self.reader_lost();
        }
        result
    }

    fn reader_lost(&mut self) {
        if let Some(mut turn) = self.approval_turn.take() {
            turn.connection_lost();
        }
    }

    pub async fn cancel(&mut self) -> Option<Value> {
        self.cancel_prompt(None).await
    }
    pub(crate) async fn cancel_for_failure(&mut self) -> Option<Value> {
        self.cancel_prompt(Some(TurnOutcome::Lost {
            reason: TurnLostReason::ProviderTurnFailed,
        }))
        .await
    }

    async fn cancel_prompt(&mut self, confirmed_outcome: Option<TurnOutcome>) -> Option<Value> {
        if self.settlement.is_settled() {
            return None;
        }
        if let Some(reader) = &mut self.approval_turn {
            reader.stop();
            while let Some(reply) = reader.try_reply() {
                if reply.write(&mut self.session.connection).await.is_err() {
                    self.detached = true;
                    break;
                }
                self.callback_written = true;
            }
        }
        self.settlement.request_cancel();
        let mut response =
            match tokio::time::timeout(std::time::Duration::from_secs(30), self.cancel_inner())
                .await
            {
                Ok(response) => response,
                Err(_) => {
                    self.detached = true;
                    self.settlement
                        .settle_cancel(NativeInterruptionState::Unknown)
                }
            };
        if let Some(response) = response.as_mut() {
            attach_final_reply(response, self.final_reply.metadata());
            let state = response
                .pointer("/result/_meta/codex-router~1nativeInterruption/state")
                .and_then(Value::as_str);
            // The socket broke or the time was over, at a refusal or at the interrupt.
            if state == Some("unknown")
                && let Some(reader) = &self.approval_turn
            {
                reader.stop_did_not_arrive();
            }
            let outcome = match state {
                Some("confirmed") => confirmed_outcome.unwrap_or(TurnOutcome::Ended {
                    stop_reason: StopReason::Cancelled,
                    local_cause: None,
                }),
                _ => TurnOutcome::Lost {
                    reason: TurnLostReason::EndNotObservable,
                },
            };
            self.finish_observed_turn(outcome);
        }
        response
    }
    async fn cancel_inner(&mut self) -> Option<Value> {
        let target = self.settlement.request_cancel().map(str::to_owned);
        let outcome = if let Some(turn_id) = target {
            match self
                .session
                .connection
                .request_validated(
                    &self.session.schemas,
                    NativeOperation::InterruptTurn,
                    json!({"threadId":self.session.session_id,"turnId":turn_id}),
                )
                .await
            {
                Ok(_) => NativeInterruptionState::Confirmed,
                Err(NativeConnectionError::Rejected { .. }) if self.callback_written => {
                    self.reconcile_refused_turn().await
                }
                Err(NativeConnectionError::Rejected { .. }) => NativeInterruptionState::Rejected,
                Err(_) => NativeInterruptionState::Unknown,
            }
        } else {
            NativeInterruptionState::Unknown
        };
        self.settlement.settle_cancel(outcome)
    }

    async fn reconcile_refused_turn(&mut self) -> NativeInterruptionState {
        let barrier = self.cancellation_barrier();
        match self
            .session
            .connection
            .request_validated(
                &self.session.schemas,
                NativeOperation::ReadThread,
                json!({"threadId":self.session.session_id,"includeTurns":true}),
            )
            .await
        {
            Ok(thread)
                if thread.pointer("/thread/id").and_then(Value::as_str)
                    == Some(self.session.session_id())
                    && barrier.resolved_by_resume(&thread) =>
            {
                NativeInterruptionState::Confirmed
            }
            Ok(_) | Err(NativeConnectionError::Rejected { .. }) => {
                NativeInterruptionState::Rejected
            }
            Err(_) => NativeInterruptionState::Unknown,
        }
    }

    #[must_use]
    pub fn blocks_next_prompt(&self) -> bool {
        self.detached || self.settlement.blocks_next_prompt()
    }
    pub(crate) fn cancellation_barrier(&self) -> crate::CancellationBarrier {
        self.settlement
            .turn_id()
            .map_or(crate::CancellationBarrier::UnknownTurn, |turn| {
                crate::CancellationBarrier::KnownTurn(turn.to_owned())
            })
    }
    pub fn into_session(self) -> Result<AcpSessionBinding, Box<Self>> {
        if self.blocks_next_prompt() {
            Err(Box::new(self))
        } else {
            Ok(self.session)
        }
    }
}

fn attach_final_reply(response: &mut Value, final_reply: Value) {
    let Some(result) = response.get_mut("result").and_then(Value::as_object_mut) else {
        return;
    };
    if result.get("_meta").is_none_or(Value::is_null) {
        result.insert("_meta".to_owned(), json!({}));
    }
    if let Some(metadata) = result.get_mut("_meta").and_then(Value::as_object_mut) {
        metadata.insert("codex-router/finalReply".to_owned(), final_reply);
    }
}

#[cfg(test)]
#[path = "native_prompt_execution_test.rs"]
mod tests;

#[cfg(test)]
#[path = "native_prompt_execution_node_tap_test.rs"]
mod node_tap_tests;
