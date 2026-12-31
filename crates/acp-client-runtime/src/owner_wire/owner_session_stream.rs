//! Decode SDK session updates into stamped owner facts.

use crate::{
    EventSinkClosed, ExternalProviderRuntimeError, HistoryReplayFuture, OwnTurnSignal,
    ProviderBehavior, ProviderCapabilityReport, SessionEventSink,
};
use crate::{
    acp_transport::TransportRun,
    owner_session_open::{CreatedStream, OpenedSessionRoute, OwnerOpenedSession},
    owner_session_replay::replay_queued_session_updates,
    owner_wire::{OwnerAcpWire, PromptTerminalReceiver},
    provider_item_projection::ProviderItemProjection,
    provider_settings_catalog_codec::decode_settings_update,
    provider_update_kind::{is_known_update_kind, safe_update_kind},
};
use agent_client_protocol::{
    ActiveSession, Agent, Dispatch, SessionMessage,
    schema::v1::{ContentBlock, SessionNotification, SessionUpdate},
};
use futures_util::{FutureExt as _, future::Either};
use provider_session_machines::ProviderSettingsCatalog;
use provider_session_machines::harness_lifecycle::{
    SessionLifecycleFact, SessionLifecyclePort, SessionObservation, StreamTurn,
};
use provider_session_machines::provider_settings_catalog::ProviderSettingsUpdate;
use provider_session_machines::session_turn_machine::TurnId;
use session_event_model::session_profile_codec::{ProfileState, STATE_METHOD, StateNotification};
use session_event_model::{LocalCause, SessionEvent, SessionSettings, SkillView, TypedItemFact};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[cfg(any(test, feature = "test-observation"))]
pub(crate) type TestToolCallRecords =
    Arc<Mutex<Vec<crate::provider_client_contract::ExternalProviderToolCall>>>;

#[path = "stream_facts.rs"]
mod stream_facts;
#[path = "stream_updates.rs"]
mod stream_updates;
pub use stream_facts::ReplayedSessionFacts;
pub(crate) use stream_facts::{ProjectionBuffer, StreamFact, live_facts};
use stream_updates::{own_turn_signal, project_update};
pub struct OwnerStreamTarget {
    pub run: TransportRun,
    pub wire: Arc<OwnerAcpWire>,
    pub retired: CancellationToken,
    events: SessionLifecyclePort,
    terminals: PromptTerminalReceiver,
}

impl Drop for OwnerStreamTarget {
    fn drop(&mut self) {
        self.wire.pickups.end(self.run, None);
    }
}
impl OwnerStreamTarget {
    #[cfg(feature = "test-support")]
    pub fn for_lifecycle(
        run: TransportRun,
        wire: Arc<OwnerAcpWire>,
        retired: CancellationToken,
        events: SessionLifecyclePort,
    ) -> Self {
        let terminals = wire.register_reader(run);
        Self {
            run,
            wire,
            retired,
            events,
            terminals,
        }
    }

    pub(crate) fn for_opening_route(
        route: &switchboard_harness_shared_mechanics::opening::LifecycleRoute,
        wire: Arc<OwnerAcpWire>,
        retired: CancellationToken,
        events: SessionLifecyclePort,
    ) -> Option<Self> {
        let terminals = wire.register_opening_reader(route)?;
        Some(Self {
            run: route.run,
            wire,
            retired,
            events,
            terminals,
        })
    }

    async fn report(&self, fact: SessionLifecycleFact) -> bool {
        tokio::select! {
            biased;
            () = self.retired.cancelled() => false,
            result = self.events.send(fact) => result.is_ok(),
        }
    }

    async fn flush_facts(&self, buffer: &ProjectionBuffer, turn: Option<TurnId>) -> bool {
        for fact in live_facts(buffer.take(), self.run.generation, turn) {
            if !self.report(fact).await {
                return false;
            }
        }
        true
    }
}

#[derive(Default)]
struct TurnResponse {
    text: String,
    overflow: bool,
    #[cfg(any(test, feature = "test-observation"))]
    tool_calls: std::collections::BTreeMap<
        String,
        crate::provider_client_contract::ExternalProviderToolCall,
    >,
}

#[derive(Default)]
struct CapturedTurnResponses {
    projecting: Option<TurnId>,
    /// The turn this reader reported because the agent works by itself.
    own_turn: Option<TurnId>,
    /// Named drafts still open when the agent's own turn gave way to a prompt.
    /// Late chunks extend those drafts without entering the prompted turn's response.
    yielding_own_turn_message_ids: std::collections::BTreeSet<String>,
    turns: std::collections::BTreeMap<TurnId, TurnResponse>,
}

enum SessionUpdates<'borrow, 'runner> {
    Created(&'borrow mut ActiveSession<'runner, Agent>),
    Restored(mpsc::UnboundedReceiver<Dispatch>),
}

impl SessionUpdates<'_, '_> {
    async fn read(&mut self) -> Result<SessionMessage, ExternalProviderRuntimeError> {
        match self {
            Self::Created(sdk) => sdk
                .read_update()
                .await
                .map_err(crate::provider_client_contract::provider_frame_decode_error),
            Self::Restored(updates) => updates
                .recv()
                .await
                .map(SessionMessage::SessionMessage)
                .ok_or(ExternalProviderRuntimeError::TransportFailure),
        }
    }
}

impl TurnResponse {
    fn append(&mut self, text: &str) -> bool {
        if self.overflow {
            return false;
        }
        let remaining = crate::provider_client_contract::MAX_PROMPT_OUTPUT_BYTES
            .saturating_sub(self.text.len());
        let end = text.floor_char_boundary(remaining.min(text.len()));
        self.text.push_str(text.get(..end).unwrap_or_default());
        self.overflow = end != text.len();
        self.overflow
    }

    fn into_response(self) -> (String, Option<LocalCause>) {
        (
            self.text,
            self.overflow.then_some(LocalCause::OutputOverflow),
        )
    }

    #[cfg(any(test, feature = "test-observation"))]
    fn observe_tool(&mut self, update: &SessionUpdate) {
        use crate::provider_client_contract::{
            ExternalProviderToolCall, ExternalProviderToolOutcome, classify_mcp_tool_outcome,
        };
        match update {
            SessionUpdate::ToolCall(tool) => {
                self.tool_calls.insert(
                    tool.tool_call_id.0.to_string(),
                    ExternalProviderToolCall {
                        name: tool.name.clone(),
                        title: tool.title.clone(),
                        kind: tool.kind,
                        status: tool.status,
                        outcome: classify_mcp_tool_outcome(tool.raw_output.as_ref()),
                    },
                );
            }
            SessionUpdate::ToolCallUpdate(update) => {
                if let Some(tool) = self.tool_calls.get_mut(update.tool_call_id.0.as_ref()) {
                    let fields = &update.fields;
                    if let Some(name) = &fields.name {
                        tool.name = Some(name.clone());
                    }
                    if let Some(title) = &fields.title {
                        tool.title.clone_from(title);
                    }
                    tool.kind = fields.kind.unwrap_or(tool.kind);
                    tool.status = fields.status.unwrap_or(tool.status);
                    let outcome = classify_mcp_tool_outcome(fields.raw_output.as_ref());
                    if outcome != ExternalProviderToolOutcome::Unknown {
                        tool.outcome = outcome;
                    }
                }
            }
            _ => {}
        }
    }
}

impl OwnerOpenedSession {
    #[must_use]
    pub fn capabilities(&self) -> &ProviderCapabilityReport {
        &self.capabilities
    }

    #[must_use]
    pub fn catalog(&self) -> &ProviderSettingsCatalog {
        &self.catalog
    }

    #[must_use]
    pub fn settings(&self) -> SessionSettings {
        self.catalog.to_session_settings()
    }

    pub fn prepare_replay(&mut self) -> Result<ReplayedSessionFacts, ExternalProviderRuntimeError> {
        let session_id = self.provider_id();
        let Some(OpenedSessionRoute::Restored { updates, .. }) = self.route.as_mut() else {
            return Err(ExternalProviderRuntimeError::HistoryReplayUnavailable);
        };
        let (projection, completeness) = replay_queued_session_updates(
            session_id,
            updates,
            Arc::clone(&self.buffer) as Arc<dyn SessionEventSink>,
            Arc::clone(&self.behavior),
            &mut self.catalog,
        )?;
        self.projection = Some(projection);
        ReplayedSessionFacts::from_projected(self.buffer.take(), completeness)
    }

    /// Keep the same item handles across replay, restore notices and live updates.
    pub(crate) fn take_restore_notice_facts(
        &mut self,
        run: provider_session_machines::SessionGeneration,
    ) -> Vec<SessionLifecycleFact> {
        if self.restore_notices.is_empty() {
            return Vec::new();
        }
        let notices = std::mem::take(&mut self.restore_notices);
        let projection = self.projection.get_or_insert_with(|| {
            ProviderItemProjection::new(
                self.provider_id.to_string(),
                Arc::clone(&self.buffer) as Arc<dyn SessionEventSink>,
                Arc::clone(&self.behavior),
            )
        });
        for notice in notices {
            if let Err(error) = projection.emit_notice(notice) {
                tracing::warn!(?error, "could not project ACP restore notice");
            }
        }
        live_facts(self.buffer.take(), run, None)
    }

    /// Consume the SDK route as a stream executor. Scope and presentation
    /// changes are admitted by the owner against the captured run and turn.
    pub async fn read_stream(
        self,
        target: OwnerStreamTarget,
    ) -> Result<(), ExternalProviderRuntimeError> {
        self.start_stream(target)?.await
    }

    /// Take a stream locally, including the actual SDK handoff for creates.
    pub(crate) fn start_stream(
        self,
        target: OwnerStreamTarget,
    ) -> Result<
        impl Future<Output = Result<(), ExternalProviderRuntimeError>> + Send,
        ExternalProviderRuntimeError,
    > {
        let (start, reader) = self.prepare_stream(target)?;
        let _reader_retired = start.send(());
        Ok(reader)
    }

    /// Transfer the reader to its executor, withhold consumption until the
    /// binding authorizes the exact accepted run.
    pub(crate) fn prepare_stream(
        mut self,
        target: OwnerStreamTarget,
    ) -> Result<
        (
            tokio::sync::oneshot::Sender<()>,
            impl Future<Output = Result<(), ExternalProviderRuntimeError>> + Send,
        ),
        ExternalProviderRuntimeError,
    > {
        let (start, wait_for_start) = tokio::sync::oneshot::channel();
        match self.route.take() {
            Some(OpenedSessionRoute::Restored { sdk, updates }) => {
                #[cfg(any(test, feature = "test-observation"))]
                let wait_for_start =
                    (!target.wire.take_restored_start_closure_for_test()).then_some(wait_for_start);
                Ok((
                    start,
                    Either::Left(async move {
                        #[cfg(any(test, feature = "test-observation"))]
                        let wait_for_start =
                            wait_for_start.ok_or(ExternalProviderRuntimeError::SessionReleased)?;
                        wait_for_start
                            .await
                            .map_err(|_| ExternalProviderRuntimeError::SessionReleased)?;
                        let result = self
                            .read_updates(SessionUpdates::Restored(updates), target)
                            .await;
                        drop(sdk);
                        result
                    }),
                ))
            }
            Some(OpenedSessionRoute::Created(activate)) => {
                let (finished, result) = tokio::sync::oneshot::channel();
                activate
                    .send(CreatedStream {
                        opened: self,
                        target,
                        start: wait_for_start,
                        finished,
                    })
                    .map_err(|_| ExternalProviderRuntimeError::TransportFailure)?;
                Ok((
                    start,
                    Either::Right(async move {
                        result
                            .await
                            .map_err(|_| ExternalProviderRuntimeError::TransportFailure)?
                    }),
                ))
            }
            None => Err(ExternalProviderRuntimeError::TransportFailure),
        }
    }

    pub(crate) async fn read_sdk_stream(
        self,
        sdk: &mut ActiveSession<'_, Agent>,
        target: OwnerStreamTarget,
    ) -> Result<(), ExternalProviderRuntimeError> {
        self.read_updates(SessionUpdates::Created(sdk), target)
            .await
    }

    async fn read_updates(
        mut self,
        mut updates: SessionUpdates<'_, '_>,
        mut target: OwnerStreamTarget,
    ) -> Result<(), ExternalProviderRuntimeError> {
        let mut projection = self.projection.take().unwrap_or_else(|| {
            ProviderItemProjection::new(
                self.provider_id(),
                Arc::clone(&self.buffer) as Arc<dyn SessionEventSink>,
                Arc::clone(&self.behavior),
            )
        });
        let mut captured = CapturedTurnResponses::default();
        #[cfg(feature = "test-observation")]
        target.wire.before_terminal_receive_for_test().await;
        loop {
            tokio::select! {
                            biased;
                            () = target.retired.cancelled() => return Ok(()),
                            result = updates.read() => {
                                let update = result?;
                                if !self.deliver_update(update, &target, &mut projection, &mut captured).await? {
                                    return Ok(());
                                }
                            }
                            Some(terminal) = target.terminals.recv() => {
                                #[cfg(feature = "test-observation")]
                                target.wire.after_terminal_receive_for_test().await;
                                while let Some(ready) = updates.read().now_or_never() {
                                    let update = ready?;
                                    if !self.deliver_update(update, &target, &mut projection, &mut captured).await? {
                                        return Ok(());
                                    }
                                }
                                let stop_reason = terminal.stop_reason();
                                let mut compact_unconfirmed = false;
                                let was_current = target.wire.current_turn(target.run) == Some(terminal.turn);
                                captured.own_turn = None;
                                captured.yielding_own_turn_message_ids.clear();
                                let turn_response = captured.turns.remove(&terminal.turn).unwrap_or_default();
                                if was_current {
                                    #[cfg(any(test, feature = "test-observation"))]
                                    {
                                        *self.observed_tool_calls.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                                            turn_response.tool_calls.values().cloned().collect();
                                    }
                                    if terminal.compact && let Some(stop) = stop_reason.as_ref()
                                        && *stop != session_event_model::StopReason::Cancelled
                                    {
                                        compact_unconfirmed = *stop != session_event_model::StopReason::EndTurn
                                            || !projection.compact_confirmed();
                                        if !compact_unconfirmed {
                                            projection.promote_compaction()
                                                .map_err(|_| ExternalProviderRuntimeError::PromptOutputLimitExceeded)?;
                                        }
                                    }
                                    if stop_reason.is_some() {
                                        let _output_limited = projection.finish();
                                    }
                                    if !target.flush_facts(&self.buffer, Some(terminal.turn)).await {
                                        return Ok(());
                                    }
                                }
                                let (text, cause) = turn_response.into_response();
                                let cause = cause.or_else(|| {
                                    compact_unconfirmed.then(|| LocalCause::Other("compactionUnconfirmed".to_owned()))
                                });
                                if was_current && stop_reason.is_none() {
                                    projection.discard_turn_local_cursors();
                                }
            target.wire.pickups.end(target.run,Some(terminal.turn));
                                terminal.finish(text, cause);
                            }
                        }
        }
    }

    async fn deliver_update(
        &mut self,
        update: SessionMessage,
        target: &OwnerStreamTarget,
        projection: &mut ProviderItemProjection,
        captured: &mut CapturedTurnResponses,
    ) -> Result<bool, ExternalProviderRuntimeError> {
        if let SessionMessage::SessionMessage(Dispatch::Notification(notification)) = &update
            && notification.method() == STATE_METHOD
        {
            if let Some(turn) = target.wire.provider_started_turn(target.run)
                && let Ok(state) =
                    serde_json::from_value::<StateNotification>(notification.params().clone())
                && state.session_id == self.provider_id()
                && state.state == ProfileState::Idle
            {
                let _flushed = projection.finish();
                captured.yielding_own_turn_message_ids.clear();
                captured.turns.remove(&turn);
                if !target.flush_facts(&self.buffer, Some(turn)).await {
                    return Ok(false);
                }
                let end_seen = SessionLifecycleFact::ObservedTurnEnded {
                    run: target.run.generation,
                    turn,
                    outcome: session_event_model::TurnOutcome::Ended {
                        stop_reason: session_event_model::StopReason::Unknown(
                            session_event_model::StopReason::PROVIDER_IDLE.to_owned(),
                        ),
                        local_cause: None,
                    },
                };
                return Ok(target.report(end_seen).await);
            }
            return Ok(true);
        }
        let turn = target.wire.current_turn(target.run);
        if let Some(turn) = turn
            && captured.projecting != Some(turn)
        {
            captured.projecting = Some(turn);
            if captured.own_turn.is_some() {
                captured.yielding_own_turn_message_ids = projection.yield_own_turn_cursors();
            } else {
                captured.yielding_own_turn_message_ids.clear();
                projection.discard_turn_local_cursors();
            }
        }
        let signal = if turn.is_some() {
            // The owner ended the agent's own turn when it started this one.
            captured.own_turn = None;
            None
        } else {
            own_turn_signal(&update, self.behavior.as_ref(), projection)
        };
        if signal == Some(OwnTurnSignal::Works) && captured.own_turn.is_none() {
            let own_turn = TurnId(uuid::Uuid::now_v7());
            captured.own_turn = Some(own_turn);
            let observed = SessionLifecycleFact::OwnTurnObserved {
                run: target.run.generation,
                turn: own_turn,
            };
            if !target.report(observed).await {
                return Ok(false);
            }
        }
        let ended = captured
            .own_turn
            .take_if(|_| signal == Some(OwnTurnSignal::Ended));
        let mut current = turn.map(|turn| captured.turns.entry(turn).or_default());
        let declined = target
            .wire
            .declined_tools
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&target.run);
        for tool in declined.into_iter().flatten() {
            projection.record_tool_call_declined(&tool, None);
        }
        let echo = if let SessionMessage::SessionMessage(Dispatch::Notification(note)) = &update
            && note.method() == "session/update"
            && let Some(raw) = note.params().get("update")
            && raw.get("sessionUpdate").and_then(serde_json::Value::as_str)
                == Some("user_message_chunk")
        {
            serde_json::from_value::<SessionNotification>(note.params().clone())
                .ok()
                .and_then(|notification| match notification.update {
                    SessionUpdate::UserMessageChunk(chunk) => match chunk.content {
                        ContentBlock::Text(text) => Some(text.text),
                        _ => None,
                    },
                    _ => None,
                })
        } else {
            None
        };
        let projected = project_update(
            update,
            projection,
            self.behavior.as_ref(),
            &self.buffer,
            |tool| target.wire.transport.tool_in_current_turn(target.run, tool),
            #[cfg(any(test, feature = "test-observation"))]
            |update| {
                if let Some(response) = current.as_deref_mut() {
                    response.observe_tool(update);
                }
            },
        )?;
        if let (Some(turn), Some(echo)) = (turn, echo) {
            target.wire.pickups.echo(target.run, turn, &echo);
        }
        if let (Some(turn), Some(projected), Some(response)) = (turn, projected, current.take()) {
            let from_yielding_own_turn = projected
                .message_id
                .as_deref()
                .is_some_and(|id| captured.yielding_own_turn_message_ids.contains(id));
            if !from_yielding_own_turn
                && response.append(&projected.text)
                && !target
                    .report(SessionLifecycleFact::OutputLimit {
                        run: target.run.generation,
                        turn,
                    })
                    .await
            {
                return Ok(false);
            }
        }
        if let Some(own_turn) = ended {
            captured.yielding_own_turn_message_ids.clear();
            let _output_limited = projection.finish();
            if !target.flush_facts(&self.buffer, turn).await {
                return Ok(false);
            }
            let end_seen = SessionLifecycleFact::ObservedTurnEnded {
                run: target.run.generation,
                turn: own_turn,
                outcome: session_event_model::TurnOutcome::Ended {
                    stop_reason: session_event_model::StopReason::EndTurn,
                    local_cause: None,
                },
            };
            return Ok(target.report(end_seen).await);
        }
        Ok(target.flush_facts(&self.buffer, turn).await)
    }
}

#[cfg(test)]
#[path = "owner_session_stream_test.rs"]
mod tests;
