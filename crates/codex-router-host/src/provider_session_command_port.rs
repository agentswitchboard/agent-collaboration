//! Host implementation of the provider Session command boundary used by both faces.

use crate::external_provider_supervisor::ExactTurnSteer;
use crate::external_provider_supervisor::operation_store_deadline_failed;
use crate::session_owner_calls::InputAcceptance;
use crate::{
    ExternalProviderSupervisor, ProviderAcpDeliveryRoute, ProviderCancelActiveTurnError,
    ProviderPromptContentsError, ProviderQueueAdmissionError, ProviderQueueCancellationError,
    ProviderSteerContentsError,
};
use collaboration_contracts::{
    CommandFailure, CommandFuture, CreateSessionCommand, PromptSessionCommand,
    ProviderConversationBackend, QueueInputCommand, QueuedSessionInput, SessionCommandPort,
    SessionEventAttachment, SessionEventHub, SessionSteerIntent, SessionSteerOutcome,
    SessionTargetCommand, SessionTurnHandle, SetSessionSettingCommand, SteerSessionCommand,
};
use collaboration_protocol::{
    ConversationCloseRequest, ConversationCreateRequest, ConversationLoadRequest,
    ConversationOperationFailure, ConversationOperationFailureStage,
    ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, ConversationResumeRequest, EndpointId, EndpointRef,
    OperationId, PositiveSeconds, ProviderIdentity, ProviderOperationEffect,
    ProviderRequestedPolicy, ProviderRequestedSettings, ProviderSettingName,
    ProviderSettingsSetRequest, ProviderWorkingDirectory, RouterAccess, SessionId, SessionRef,
    UuidIdentity,
};
use message_board::{Identity, SessionEndpointRef};
use session_event_model::{InputId, SessionEvent};
use std::{sync::Arc, time::Duration};
use switchboard_harness_controller::STORE_WAIT;

use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{ProviderSessionRecord, SavedSessionCommand};
use tokio::sync::Mutex;

const OPERATION_WAIT_SECONDS: u32 = 30;
const SESSION_EVENT_DEADLINE: Duration = Duration::from_secs(30);

#[cfg(all(debug_assertions, feature = "test-support"))]
type FixtureLaunch = Box<
    dyn Fn(
            ConversationCreateRequest,
        )
            -> Result<switchboard_session_registration::AdmittedProviderStart, CommandFailure>
        + Send
        + Sync,
>;

pub struct HostSessionCommandPort {
    #[cfg(all(debug_assertions, feature = "test-support"))]
    fixture_launch: Option<FixtureLaunch>,
    supervisor: Arc<ExternalProviderSupervisor>,
    delivery: Arc<ProviderAcpDeliveryRoute>,
    hub: Arc<dyn SessionEventHub>,
    store: Arc<Mutex<ProviderOperationStore>>,
    /// The Host's one injected clock; the turn-start deadline reads it.
    clock: Arc<dyn router_clock::RuntimeClock>,
}

impl HostSessionCommandPort {
    async fn work_target(
        &self,
        session: &message_board::SessionRef,
        command: SavedSessionCommand,
    ) -> Result<SessionRef, CommandFailure> {
        let target = protocol_session(session)?;
        self.supervisor
            .authorize_provider_work(&target, command)
            .await
            .map_err(map_operation_failure)?;
        Ok(target)
    }

    /// Whether `turn_id` names a turn the agent runs by itself.
    fn is_own_turn(&self, target: &SessionRef, turn_id: &str) -> bool {
        self.supervisor
            .owner_session_snapshot(target)
            .and_then(|snapshot| snapshot.own_turn?.running_turn())
            .is_some_and(|turn| turn.0.to_string() == turn_id)
    }

    fn sample_steer_target(
        &self,
        command: &SteerSessionCommand,
        target: &SessionRef,
        attachment: &SessionEventAttachment,
    ) -> Result<ExactTurnSteer, CommandFailure> {
        use provider_session_machines::{
            session_lifecycle_machine::SessionLifecycle,
            session_turn_machine::{SessionTurn, TurnId},
        };

        let expected = command.expected_turn_id.as_str();
        if command.intent == SessionSteerIntent::Named {
            let snapshot = self
                .supervisor
                .owner_session_snapshot(target)
                .ok_or(CommandFailure::NoActiveTurn)?;
            let (SessionLifecycle::Live { generation }, SessionTurn::Running { turn }) =
                (snapshot.lifecycle, snapshot.turn)
            else {
                return Err(CommandFailure::NoActiveTurn);
            };
            let actual = turn.0.to_string();
            if expected != actual {
                return Err(steer_target_failure(
                    command.intent,
                    expected,
                    Some(&actual),
                ));
            }
            return Ok(ExactTurnSteer::Named {
                run: acp_client_runtime::acp_transport::TransportRun {
                    incarnation: snapshot.owner.incarnation,
                    generation,
                },
                turn,
            });
        }

        if active_turn_id(attachment) != Some(expected) {
            return Err(CommandFailure::Busy);
        }
        let turn = uuid::Uuid::parse_str(expected)
            .map(TurnId)
            .map_err(|_| CommandFailure::Busy)?;
        Ok(ExactTurnSteer::Auto { turn })
    }

    #[must_use]
    pub fn new(
        supervisor: Arc<ExternalProviderSupervisor>,
        delivery: Arc<ProviderAcpDeliveryRoute>,
        hub: Arc<dyn SessionEventHub>,
        store: Arc<Mutex<ProviderOperationStore>>,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> Self {
        Self {
            #[cfg(all(debug_assertions, feature = "test-support"))]
            fixture_launch: None,
            supervisor,
            delivery,
            hub,
            store,
            clock,
        }
    }

    #[cfg(all(debug_assertions, feature = "test-support"))]
    #[must_use]
    pub fn with_fixture_launch(mut self, launch: FixtureLaunch) -> Self {
        self.fixture_launch = Some(launch);
        self
    }

    async fn stored_session(
        &self,
        target: &SessionRef,
    ) -> Result<ProviderSessionRecord, CommandFailure> {
        self.store
            .lock()
            .await
            .session_record(target)
            .await
            .map_err(|_| CommandFailure::ProviderFailure)?
            .ok_or(CommandFailure::SessionNotFound)
    }

    async fn wait_for_activation(
        &self,
        session: message_board::SessionRef,
        previous_epoch: Option<u64>,
    ) -> Result<(), CommandFailure> {
        wait_for_session_event(
            self.clock.as_ref(),
            self.hub.as_ref(),
            session,
            None,
            |epoch, event| {
                (Some(epoch) != previous_epoch
                    && matches!(event, SessionEvent::CapabilitiesChanged { .. }))
                .then_some(())
            },
        )
        .await
    }

    async fn read_restore_baseline(
        &self,
        operation_id: &OperationId,
        target: &SessionRef,
        hub_session: &message_board::SessionRef,
    ) -> Result<(ProviderSessionRecord, u64), CommandFailure> {
        router_clock::timeout(self.clock.as_ref(), STORE_WAIT, async {
            let saved = self.stored_session(target).await?;
            let attachment = self
                .hub
                .attach(hub_session.clone())
                .await
                .map_err(|_| CommandFailure::ProviderFailure)?;
            Ok((saved, attachment.epoch))
        })
        .await
        .unwrap_or_else(|_| Err(pre_admission_store_elapsed(operation_id, target)))
    }

    async fn wait_for_restore_settlement(
        &self,
        operation_id: OperationId,
    ) -> Result<ConversationOperationSettlement, CommandFailure> {
        if let Some(result) = self
            .supervisor
            .retained_restore_settlement(&operation_id)
            .await
        {
            return result.map_err(map_operation_failure);
        }
        // After loss of the retained completion, use the existing wait
        // projection under one local store deadline, even across a restart.
        let timeout_seconds = PositiveSeconds::try_from(OPERATION_WAIT_SECONDS)
            .map_err(|_| CommandFailure::ProviderFailure)?;
        let read = self.supervisor.wait(ConversationOperationWaitRequest {
            operation_id: operation_id.clone(),
            timeout_seconds,
        });
        let Ok(result) = router_clock::timeout(self.clock.as_ref(), STORE_WAIT, read).await else {
            return Err(map_operation_failure(operation_store_deadline_failed(
                operation_id,
                None,
                ConversationOperationFailureStage::Settlement,
                ProviderOperationEffect::Unknown,
            )));
        };
        match result.map_err(map_operation_failure)?.output {
            ConversationOperationWaitOutput::Available { settlement } => Ok(settlement),
            ConversationOperationWaitOutput::Pending
            | ConversationOperationWaitOutput::OutputUnavailable { .. } => {
                Err(CommandFailure::ProviderFailure)
            }
        }
    }
}

#[path = "provider_session_commands.rs"]
mod provider_session_commands;

fn default_policy() -> ProviderRequestedPolicy {
    ProviderRequestedPolicy {
        access: RouterAccess::WriteRestricted,
    }
}

fn working_directory(path: &std::path::Path) -> Result<ProviderWorkingDirectory, CommandFailure> {
    let path = path.to_str().ok_or(CommandFailure::ProviderFailure)?;
    ProviderWorkingDirectory::try_from(path.to_owned()).map_err(|_| CommandFailure::ProviderFailure)
}

fn protocol_endpoint(endpoint: &SessionEndpointRef) -> Result<EndpointRef, CommandFailure> {
    Ok(EndpointRef {
        service_id: UuidIdentity::try_from(endpoint.service_id.as_str().to_owned())
            .map_err(|_| CommandFailure::ProviderFailure)?,
        endpoint_id: EndpointId::try_from(endpoint.endpoint_id.as_str().to_owned())
            .map_err(|_| CommandFailure::ProviderFailure)?,
    })
}

pub(crate) fn protocol_session(
    session: &message_board::SessionRef,
) -> Result<SessionRef, CommandFailure> {
    Ok(SessionRef {
        endpoint: protocol_endpoint(&session.endpoint)?,
        session_id: SessionId::try_from(session.session_id.as_str().to_owned())
            .map_err(|_| CommandFailure::ProviderFailure)?,
    })
}

fn board_session(session: SessionRef) -> Result<message_board::SessionRef, CommandFailure> {
    let identity = ProviderIdentity::Session(session)
        .to_board_identity()
        .map_err(|_| CommandFailure::ProviderFailure)?;
    match identity {
        Identity::Session { session } => Ok(session),
        Identity::Human { .. } => Err(CommandFailure::ProviderFailure),
    }
}

fn provider_actor(actor: &Identity) -> Result<ProviderIdentity, CommandFailure> {
    ProviderIdentity::from_board_identity(actor).map_err(|_| CommandFailure::UnauthorizedActor)
}

fn queued_input(queued: crate::ProviderQueuedInput) -> QueuedSessionInput {
    QueuedSessionInput {
        input_id: queued.input_id.as_str().to_owned(),
        position: queued.position,
        preview: queued.preview,
    }
}

fn map_admission_failure(error: ProviderQueueAdmissionError) -> CommandFailure {
    match error {
        ProviderQueueAdmissionError::SessionNotFound => CommandFailure::SessionNotFound,
        ProviderQueueAdmissionError::SettingsUnresolved => CommandFailure::SettingsUnresolved,
        ProviderQueueAdmissionError::UnsupportedContent { content_type } => {
            CommandFailure::UnsupportedContent(content_type)
        }
        ProviderQueueAdmissionError::Busy => CommandFailure::Busy,
        _ => CommandFailure::ProviderFailure,
    }
}

fn map_prompt_failure(error: ProviderPromptContentsError) -> CommandFailure {
    match error {
        ProviderPromptContentsError::Admission(error) => map_admission_failure(error),
        ProviderPromptContentsError::RestoreFailed { reason } => {
            CommandFailure::RestoreFailed { reason }
        }
        ProviderPromptContentsError::Operation(error) => map_operation_failure(*error),
    }
}

fn steer_target_failure(
    intent: SessionSteerIntent,
    expected: &str,
    active: Option<&str>,
) -> CommandFailure {
    match (intent, active) {
        (SessionSteerIntent::Named, None) => CommandFailure::NoActiveTurn,
        (SessionSteerIntent::Named, Some(actual)) if actual != expected => {
            CommandFailure::TurnMismatch {
                expected: expected.into(),
                actual: actual.into(),
            }
        }
        _ => CommandFailure::Busy,
    }
}

fn map_steer_failure(error: ProviderSteerContentsError) -> CommandFailure {
    match error {
        ProviderSteerContentsError::Admission(error) => map_admission_failure(error),
        #[cfg(any(test, feature = "test-support"))]
        ProviderSteerContentsError::Runtime(error) => {
            crate::provider_test_support::acp_failures::map_runtime_failure(error)
        }
        ProviderSteerContentsError::Operation(error) => {
            CommandFailure::ProviderSteerOperation(error)
        }
    }
}

fn map_operation_failure(error: ConversationOperationFailure) -> CommandFailure {
    CommandFailure::ProviderOperation(Box::new(error))
}

fn pre_admission_store_elapsed(operation_id: &OperationId, target: &SessionRef) -> CommandFailure {
    map_operation_failure(operation_store_deadline_failed(
        operation_id.clone(),
        Some(target.clone()),
        ConversationOperationFailureStage::Admission,
        ProviderOperationEffect::None,
    ))
}

async fn wait_for_settlement(
    supervisor: &ExternalProviderSupervisor,
    operation_id: OperationId,
) -> Result<ConversationOperationSettlement, CommandFailure> {
    let timeout_seconds = PositiveSeconds::try_from(OPERATION_WAIT_SECONDS)
        .map_err(|_| CommandFailure::ProviderFailure)?;
    loop {
        let result = supervisor
            .wait(ConversationOperationWaitRequest {
                operation_id: operation_id.clone(),
                timeout_seconds,
            })
            .await
            .map_err(map_operation_failure)?;
        match result.output {
            ConversationOperationWaitOutput::Available { settlement } => return Ok(settlement),
            ConversationOperationWaitOutput::Pending => {}
            ConversationOperationWaitOutput::OutputUnavailable { .. } => {
                return Err(CommandFailure::ProviderFailure);
            }
        }
    }
}

/// A queued input's outcome, however long it waits in the line (D1 R12,
/// R14): Started when the turn carrying its input ID starts, or NotSent with
/// the reason the line records, which outranks "no turn started". No deadline
/// applies: waiting in the line is not a dispatch that failed to start.
async fn queued_input_outcome(
    hub: &dyn SessionEventHub,
    registry: &crate::provider_queue_operation_registry::ProviderQueueOperationRegistry,
    session: message_board::SessionRef,
    protocol_target: &SessionRef,
    attachment: SessionEventAttachment,
    input_id: InputId,
) -> Result<collaboration_contracts::QueuedInputOutcome, CommandFailure> {
    tokio::select! {
        biased;
        reason = registry.wait_not_sent(protocol_target, &input_id) => {
            Ok(collaboration_contracts::QueuedInputOutcome::NotSent { reason })
        }
        started = wait_for_queued_turn_start(hub, session, attachment, input_id.clone()) => {
            Ok(collaboration_contracts::QueuedInputOutcome::Started { turn_id: started? })
        }
    }
}

/// The turn a queued input starts, with no deadline. A lagged receiver
/// re-reads the session's history; a closed one waits for the line's
/// not-sent reason instead of failing.
async fn wait_for_queued_turn_start(
    hub: &dyn SessionEventHub,
    session: message_board::SessionRef,
    mut attachment: SessionEventAttachment,
    input_id: InputId,
) -> Result<String, CommandFailure> {
    loop {
        if let Some(turn_id) = attachment
            .snapshot
            .iter()
            .find_map(|event| match &event.event {
                SessionEvent::TurnStarted {
                    turn_id,
                    input_id: observed,
                } if observed == &input_id => Some(turn_id.clone()),
                _ => None,
            })
        {
            return Ok(turn_id);
        }
        loop {
            match attachment.receiver.recv().await {
                Ok(event) => {
                    if let SessionEvent::TurnStarted {
                        turn_id,
                        input_id: observed,
                    } = &event.event
                        && observed == &input_id
                    {
                        return Ok(turn_id.clone());
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    attachment = hub
                        .attach(session.clone())
                        .await
                        .map_err(|_| CommandFailure::ProviderFailure)?;
                    break;
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    std::future::pending::<()>().await;
                }
            }
        }
    }
}

/// The turn a dispatched input starts, within the start deadline on the
/// injected clock.
async fn wait_for_turn_start(
    clock: &dyn router_clock::RuntimeClock,
    hub: &dyn SessionEventHub,
    session: message_board::SessionRef,
    attachment: SessionEventAttachment,
    input_id: InputId,
) -> Result<String, CommandFailure> {
    wait_for_session_event(
        clock,
        hub,
        session,
        Some(attachment),
        |_, event| match event {
            SessionEvent::TurnStarted {
                turn_id,
                input_id: observed,
            } if observed == &input_id => Some(turn_id.clone()),
            _ => None,
        },
    )
    .await
}

async fn wait_for_session_event<T>(
    clock: &dyn router_clock::RuntimeClock,
    hub: &dyn SessionEventHub,
    session: message_board::SessionRef,
    attachment: Option<SessionEventAttachment>,
    observe: impl Fn(u64, &SessionEvent) -> Option<T>,
) -> Result<T, CommandFailure> {
    let received = router_clock::timeout(clock, SESSION_EVENT_DEADLINE, async {
        let mut attachment = match attachment {
            Some(attachment) => attachment,
            None => hub
                .attach(session.clone())
                .await
                .map_err(|_| CommandFailure::ProviderFailure)?,
        };
        loop {
            if let Some(observed) = attachment
                .snapshot
                .iter()
                .find_map(|event| observe(attachment.epoch, &event.event))
            {
                return Ok(observed);
            }
            while let Ok(event) = attachment.receiver.recv().await {
                if let Some(observed) = observe(attachment.epoch, &event.event) {
                    return Ok(observed);
                }
                if matches!(event.event, SessionEvent::ResyncRequired { .. }) {
                    break;
                }
            }
            attachment = hub
                .attach(session.clone())
                .await
                .map_err(|_| CommandFailure::ProviderFailure)?;
        }
    })
    .await;
    received.unwrap_or(Err(CommandFailure::ProviderFailure))
}

fn active_turn_id(attachment: &SessionEventAttachment) -> Option<&str> {
    attachment
        .snapshot
        .iter()
        .fold(None, |current, event| match &event.event {
            SessionEvent::TurnStarted { turn_id, .. } => Some(turn_id.as_str()),
            SessionEvent::TurnEnded { turn_id, .. } if current == Some(turn_id.as_str()) => None,
            _ => current,
        })
}

#[cfg(test)]
#[path = "provider_session_command_port_test.rs"]
mod tests;

#[cfg(test)]
#[path = "provider_session_command_port_node_tap_test.rs"]
mod node_tap_tests;
