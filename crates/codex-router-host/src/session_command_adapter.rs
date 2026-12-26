//! The command owner's agent and Central ports over the Host's session owners
//! (`session-stream/DEL-15`, M19, M21). Wiring only (R004): this maps a session log key to its
//! provider session, a command-owner call to a session-owner call, and the answer back; every
//! command, receipt and queue rule is `SessionCommandService`'s.
//!
//! Lead rulings: the hub gives the user message its place after the agent took the prompt (B1);
//! the agent is told the sender as the local owner only for the local owner, and as
//! `person:<id>` for anyone else (B2); a prompt naming a model or mode is refused before the
//! session owner is touched, since a prompt cannot carry them.

use std::sync::Arc;

use collaboration_protocol::{
    ConversationOperationFailure, EndpointId, EndpointRef, MessageDelivery, OperationId,
    ProviderIdentity, SessionId, SessionRef, UuidIdentity,
};
use provider_session_machines::session_lifecycle_machine::SessionLifecycle;
use provider_session_machines::session_owner::LastLiveTurn;
use provider_session_machines::session_turn_machine::{SessionTurn, TurnId as OwnerTurnId};
use session_event_model::{LocalCause, StopReason, TurnOutcome};
use switchboard_session_command_service::{
    AgentCapabilities, AgentLiveState, AgentPrompt, AgentTurn, CentralRefused,
    CentralSessionCommandPort, CommandAgentPort, CommandSender, ForkOutcome, ForkedChild,
    HubPlacement, PlacementOutcome, PortCall, RestoreOutcome, StopOutcome, TurnEnding,
};
use switchboard_session_log::SessionLogKey;
use switchboard_session_payloads::{CommandRefusalCode, ItemId, TurnId};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use workspace_ids::CentralSessionId;

use crate::external_provider_supervisor::{
    OwnerPromptPlacement, PromptBusyPolicy, ProviderPromptContentsRequest,
};
use crate::session_owner_calls::InputAcceptance;
use crate::{ExternalProviderSupervisor, LiveSessionOwnershipCheck};
use switchboard_session_command_service::TurnEndWatches;

#[cfg(test)]
#[path = "session_command_adapter_test.rs"]
mod tests;

/// The Host's half of the command owner's ports.
pub(crate) struct HostSessionCommandAdapter {
    pub(crate) supervisor: Arc<ExternalProviderSupervisor>,
    pub(crate) hub: Arc<collaboration_service::JoinedSessionEventHub>,
    pub(crate) restore_store: Arc<Mutex<ProviderOperationStore>>,
    pub(crate) store: Arc<dyn switchboard_session_store_contracts::SessionStoreReadPort>,
    pub(crate) ownership: Arc<dyn LiveSessionOwnershipCheck>,
    /// The Mac's local owner, as the agent knows them.
    pub(crate) local_owner: ProviderIdentity,
    pub(crate) turn_ends: TurnEndWatches,
}

/// The provider session a log key names: `service/endpoint/session` (`SessionLogKey::for_hub_session`).
fn provider_session(session: &SessionLogKey) -> Option<SessionRef> {
    let (service_id, endpoint_id, session_id) = session.hub_session()?;
    Some(SessionRef {
        endpoint: EndpointRef {
            service_id: UuidIdentity::try_from(service_id.to_owned()).ok()?,
            endpoint_id: EndpointId::try_from(endpoint_id.to_owned()).ok()?,
        },
        session_id: SessionId::try_from(session_id.to_owned()).ok()?,
    })
}

fn owner_turn(turn: &TurnId) -> Option<OwnerTurnId> {
    uuid::Uuid::parse_str(turn.as_str()).ok().map(OwnerTurnId)
}

fn command_turn(turn: OwnerTurnId) -> Option<TurnId> {
    turn.0.to_string().parse().ok()
}

/// How a prompt's admission ended, before the hub places its message.
#[derive(Debug, PartialEq, Eq)]
enum Taken {
    Into(OwnerTurnId),
    /// The provider started a new turn instead (R65); its id is read from the owner after.
    ProviderStarted,
    NotNow(CommandRefusalCode),
    Refused(CommandRefusalCode),
    Lost,
}

fn taken(
    named: OwnerTurnId,
    placement: Result<Option<InputAcceptance>, ConversationOperationFailure>,
) -> Taken {
    use collaboration_protocol::ProviderOperationEffect;
    match placement {
        Ok(Some(InputAcceptance::Started | InputAcceptance::Steered { .. })) => Taken::Into(named),
        Ok(Some(InputAcceptance::ProviderStarted)) => Taken::ProviderStarted,
        Ok(Some(InputAcceptance::Unsent { reason })) => unsent_reason(reason),
        // The owner may still act, including when the operation was already on record.
        Ok(
            None
            | Some(
                InputAcceptance::QueuePlanChanged
                | InputAcceptance::Queued
                | InputAcceptance::Unknown,
            ),
        ) => Taken::Lost,
        Err(failure) => match failure.effect {
            ProviderOperationEffect::None => unsent_failure(failure.kind),
            ProviderOperationEffect::Applied | ProviderOperationEffect::Unknown => Taken::Lost,
        },
    }
}

fn unsent_reason(reason: Option<provider_session_machines::session_owner::RevokeReason>) -> Taken {
    use CommandRefusalCode as Code;
    use provider_session_machines::session_owner::RevokeReason as Reason;
    match reason {
        None => Taken::NotNow(Code::TurnRunning),
        // Its turn runs on, waiting for the answer to one of its own asks.
        Some(Reason::ProviderWaitsForAnswer) => Taken::NotNow(Code::TurnRunning),
        Some(Reason::RecordingBehind(_)) => Taken::NotNow(Code::RecordingBehind),
        Some(Reason::NotLoaded | Reason::RestoreDidNotActivate) => {
            Taken::NotNow(Code::HistoryNotRestored)
        }
        Some(
            Reason::EarlierOutcomeUnknown { .. }
            | Reason::EarlierSendInFlight { .. }
            | Reason::RunReplaced
            | Reason::NamedSteerRunReplaced
            | Reason::QueueClosed
            | Reason::QueueConnectionLost
            | Reason::ConnectionLost
            | Reason::Closed
            | Reason::EnqueueExpired
            | Reason::DeliveryEvidenceUnavailable
            | Reason::SettingsUnresolved,
        ) => Taken::NotNow(Code::SessionStateChanged),
        Some(Reason::SkillSelectionChanged) => Taken::Refused(Code::ContentUnsupported),
        Some(Reason::Cancelled | Reason::QueueCancelled) => {
            Taken::Refused(Code::SessionStateChanged)
        }
        Some(Reason::TurnEnded | Reason::NamedSteerTurnChanged { .. } | Reason::NoActiveTurn) => {
            Taken::Refused(Code::TurnEnded)
        }
        Some(Reason::ProviderSteerRefused | Reason::ProviderSteerNeedsPrompt) => {
            Taken::Refused(Code::SteerUnsupported)
        }
    }
}

fn unsent_failure(kind: collaboration_protocol::ConversationOperationFailureKind) -> Taken {
    use CommandRefusalCode as Code;
    use collaboration_protocol::ConversationOperationFailureKind as Kind;
    match kind {
        Kind::Busy => Taken::NotNow(Code::TurnRunning),
        Kind::SessionClosed => Taken::NotNow(Code::SessionClosed),
        Kind::SessionArchived => Taken::NotNow(Code::SessionArchived),
        Kind::NotFound | Kind::ProviderSessionNotFound => Taken::NotNow(Code::HistoryNotRestored),
        Kind::Overloaded
        | Kind::SettingsUnresolved
        | Kind::StaleGeneration
        | Kind::Unavailable
        | Kind::ProtocolViolation
        | Kind::OutcomeUnknown => Taken::NotNow(Code::SessionStateChanged),
        Kind::CrossWorkspaceDelegateDenied
        | Kind::MachineOwnerNotMember
        | Kind::CreatorNotAllowed
        | Kind::DefaultNotAllowed
        | Kind::NoAllowedWorkspace
        | Kind::AuthenticationRequired
        | Kind::NotAuthorized
        | Kind::PermissionRejected => Taken::Refused(Code::PermissionWithdrawn),
        Kind::Ambiguous
        | Kind::LegacySettingsSection
        | Kind::InvalidRequest
        | Kind::InvalidSetting
        | Kind::UnsupportedCapability
        | Kind::ProviderRejected => Taken::Refused(Code::ContentUnsupported),
        Kind::CannotSteer => Taken::Refused(Code::SteerUnsupported),
        Kind::NoActiveTurn => Taken::Refused(Code::NoRunningTurn),
    }
}

fn agent_turn(turn: SessionTurn) -> AgentTurn {
    match turn {
        SessionTurn::Idle => AgentTurn::Idle,
        SessionTurn::Running { turn } => {
            command_turn(turn).map_or(AgentTurn::Idle, AgentTurn::Running)
        }
        SessionTurn::Cancelling { turn } => {
            command_turn(turn).map_or(AgentTurn::Idle, AgentTurn::Stopping)
        }
    }
}

/// How the owner's last turn ended, for the queue behind it. The Router's own output limit
/// also cancels a turn, and is nobody's stop. Any other end of a turn that was being
/// cancelled counts as stopped, however the agent answered (D37).
fn ending_of(ended: &LastLiveTurn) -> TurnEnding {
    match &ended.outcome {
        TurnOutcome::Ended {
            local_cause: Some(LocalCause::OutputOverflow),
            ..
        } => TurnEnding::Failed,
        _ if ended.cancel_requested => TurnEnding::Cancelled,
        TurnOutcome::Ended {
            stop_reason: StopReason::Cancelled,
            ..
        } => TurnEnding::Cancelled,
        TurnOutcome::Ended { .. } => TurnEnding::Finished,
        TurnOutcome::Lost { .. } => TurnEnding::Failed,
    }
}

/// What the owner's refusal to cancel `target` means, from the turn it has now.
fn refused_stop(now: Option<SessionTurn>, target: OwnerTurnId) -> StopOutcome {
    if now == Some(SessionTurn::Cancelling { turn: target }) {
        StopOutcome::AlreadyStopping
    } else {
        StopOutcome::TurnAlreadyEnded
    }
}

impl HostSessionCommandAdapter {
    /// B2: who the agent is told sent the prompt; never the owner for a ticket holder.
    fn requested_by(&self, sender: &CommandSender) -> Option<ProviderIdentity> {
        match sender {
            CommandSender::LocalOwner => Some(self.local_owner.clone()),
            CommandSender::Person(person) => {
                ProviderIdentity::try_human(format!("person:{person}")).ok()
            }
        }
    }

    async fn place(
        &self,
        session: &SessionLogKey,
        turn_id: &TurnId,
        prompt: &AgentPrompt,
        steer: bool,
    ) -> PlacementOutcome {
        if prompt.model.is_some() || prompt.mode.is_some() {
            return PlacementOutcome::Refused(CommandRefusalCode::ContentUnsupported);
        }
        let (Some(target), Some(named)) = (provider_session(session), owner_turn(turn_id)) else {
            return PlacementOutcome::Refused(CommandRefusalCode::ContentUnsupported);
        };
        let Some(requested_by) = self.requested_by(&prompt.sender) else {
            return PlacementOutcome::Refused(CommandRefusalCode::ContentUnsupported);
        };
        let record = match self.store.session_record(&target).await {
            Ok(Some(record)) => record,
            // Nothing has gone to the agent yet, so a waiting prompt keeps its place.
            Ok(None) => return PlacementOutcome::NotNow(CommandRefusalCode::HistoryNotRestored),
            Err(_) => return PlacementOutcome::NotNow(CommandRefusalCode::SessionStateChanged),
        };
        let Ok(content) = session_event_model::PromptContent::text(prompt.text.clone()) else {
            return PlacementOutcome::Refused(CommandRefusalCode::ContentUnsupported);
        };
        let request = ProviderPromptContentsRequest {
            operation_id: OperationId::generate(),
            input_id: session_event_model::InputId::generate(),
            target: target.clone(),
            requested_by,
            approver: record.approver,
            input: session_event_model::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![content]),
            ),
            busy: if steer {
                PromptBusyPolicy::Send(MessageDelivery::Steer)
            } else {
                PromptBusyPolicy::RefuseBusy
            },
        };
        let placement = self.supervisor.owner_prompt_on_turn(request, named).await;
        let into = match taken(
            named,
            placement.map(|OwnerPromptPlacement { acceptance, .. }| acceptance),
        ) {
            Taken::Into(turn) => turn,
            Taken::ProviderStarted => match self
                .supervisor
                .owner_session_snapshot(&target)
                .map(|snapshot| snapshot.turn)
            {
                Some(SessionTurn::Running { turn } | SessionTurn::Cancelling { turn }) => turn,
                _ => return PlacementOutcome::Lost,
            },
            Taken::NotNow(reason) => return PlacementOutcome::NotNow(reason),
            Taken::Refused(reason) => return PlacementOutcome::Refused(reason),
            Taken::Lost => return PlacementOutcome::Lost,
        };
        let (Some(placed_turn), Ok(board)) = (
            command_turn(into),
            ProviderIdentity::session_to_board(&target),
        ) else {
            return PlacementOutcome::Lost;
        };
        let placed = self
            .hub
            .place_router_user_message(&board, prompt.router_message(placed_turn.clone()))
            .await;
        match placed {
            Ok(placed) => {
                // The session's history is in the hub now; its agent output is watched.
                self.turn_ends.watch(session);
                PlacementOutcome::Placed(HubPlacement::from_hub(placed_turn, placed))
            }
            Err(_) => PlacementOutcome::Lost,
        }
    }
}

impl CommandAgentPort for HostSessionCommandAdapter {
    fn check_saved_state<'call>(
        &'call self,
        session: &'call SessionLogKey,
    ) -> PortCall<'call, Result<(), CommandRefusalCode>> {
        use switchboard_session_store_contracts::{SavedSessionCommand, SessionCommandRefusal};
        Box::pin(async move {
            let target = provider_session(session).ok_or(CommandRefusalCode::HistoryNotRestored)?;
            let slot = self.supervisor.registration_slot();
            let state = if let Some(registrar) = slot.get() {
                registrar
                    .session_desired_state(&target)
                    .await
                    .map_err(|_| CommandRefusalCode::RecordingBehind)?
            } else {
                self.store
                    .session_record(&target)
                    .await
                    .map_err(|_| CommandRefusalCode::RecordingBehind)?
                    .map(|record| record.desired_state)
            };
            let state = state.ok_or(CommandRefusalCode::HistoryNotRestored)?;
            state
                .authorize(SavedSessionCommand::Prompt)
                .map_err(|reason| match reason {
                    SessionCommandRefusal::Closed => CommandRefusalCode::SessionClosed,
                    SessionCommandRefusal::Archived => CommandRefusalCode::SessionArchived,
                })
        })
    }

    fn live_state<'call>(
        &'call self,
        session: &'call SessionLogKey,
    ) -> PortCall<'call, Option<AgentLiveState>> {
        Box::pin(async move {
            let target = provider_session(session)?;
            self.turn_ends.watch(session);
            let snapshot = self.supervisor.owner_session_snapshot(&target);
            let capabilities = match &snapshot {
                Some(snapshot) => snapshot.projection.capabilities.clone(),
                None => self.supervisor.session_capabilities(&target).await,
            };
            if snapshot.is_none() && !self.supervisor.has_binding(&target.endpoint) {
                return None;
            }
            Some(AgentLiveState {
                last_ended: snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.last_live_turn.as_ref())
                    .and_then(|ended| Some((command_turn(ended.turn)?, ending_of(ended)))),
                loaded: snapshot.as_ref().is_some_and(|snapshot| {
                    matches!(snapshot.lifecycle, SessionLifecycle::Live { .. })
                }),
                turn: snapshot
                    .as_ref()
                    .map_or(AgentTurn::Idle, |snapshot| agent_turn(snapshot.turn)),
                capabilities: AgentCapabilities {
                    steer: capabilities.is_some_and(|report| report.steer),
                    // No agent this Router drives forks natively (R76).
                    fork: false,
                },
            })
        })
    }

    fn start_turn<'call>(
        &'call self,
        session: &'call SessionLogKey,
        turn_id: &'call TurnId,
        prompt: &'call AgentPrompt,
    ) -> PortCall<'call, PlacementOutcome> {
        Box::pin(self.place(session, turn_id, prompt, false))
    }

    fn steer_turn<'call>(
        &'call self,
        session: &'call SessionLogKey,
        turn_id: &'call TurnId,
        prompt: &'call AgentPrompt,
    ) -> PortCall<'call, PlacementOutcome> {
        Box::pin(self.place(session, turn_id, prompt, true))
    }

    fn interrupt_turn<'call>(
        &'call self,
        session: &'call SessionLogKey,
        turn_id: &'call TurnId,
    ) -> PortCall<'call, StopOutcome> {
        Box::pin(async move {
            let (Some(target), Some(turn)) = (provider_session(session), owner_turn(turn_id))
            else {
                return StopOutcome::TurnAlreadyEnded;
            };
            let Some(SessionLifecycle::Live { generation }) = self
                .supervisor
                .owner_session_snapshot(&target)
                .map(|snapshot| snapshot.lifecycle)
            else {
                return StopOutcome::TurnAlreadyEnded;
            };
            let Ok(owner) = self.supervisor.session_owner_for(&target) else {
                return StopOutcome::Lost;
            };
            // R68: the owner stops exactly this turn, and refuses a turn that is not running.
            match owner.cancel_turn(generation, turn).await {
                Ok(Ok(_drained)) => StopOutcome::Sent,
                Ok(Err(_)) | Err(crate::session_owner_door::OwnerDoorError::Refused { .. }) => {
                    let now = self.supervisor.owner_session_snapshot(&target);
                    refused_stop(now.map(|snapshot| snapshot.turn), turn)
                }
                Err(_) => StopOutcome::Lost,
            }
        })
    }

    fn restore_session<'call>(
        &'call self,
        session: &'call SessionLogKey,
    ) -> PortCall<'call, RestoreOutcome> {
        Box::pin(async move {
            let Some(target) = provider_session(session) else {
                return RestoreOutcome::NotExact;
            };
            use crate::provider_acp_session_loading::ProviderSessionLoadOutcome;
            match crate::provider_acp_session_loading::ensure_provider_session_loaded(
                &self.supervisor,
                &self.restore_store,
                self.ownership.as_ref(),
                &target,
                collaboration_contracts::LoadPolicy::MayLoad,
            )
            .await
            {
                ProviderSessionLoadOutcome::Ready | ProviderSessionLoadOutcome::AlreadyLoaded => {
                    RestoreOutcome::Restored
                }
                ProviderSessionLoadOutcome::Unavailable { .. }
                | ProviderSessionLoadOutcome::ClosedWhileLoading { .. } => RestoreOutcome::Lost,
                _ => RestoreOutcome::NotExact,
            }
        })
    }

    fn fork_session<'call>(
        &'call self,
        _session: &'call SessionLogKey,
        _cut: Option<&'call ItemId>,
    ) -> PortCall<'call, ForkOutcome> {
        Box::pin(std::future::ready(ForkOutcome::Unsupported))
    }
}

impl CentralSessionCommandPort for HostSessionCommandAdapter {
    fn publish_title<'call>(
        &'call self,
        session: &'call SessionLogKey,
        title: &'call str,
    ) -> PortCall<'call, Result<(), CentralRefused>> {
        Box::pin(async move {
            let target = provider_session(session)
                .ok_or_else(|| CentralRefused("not a provider session".to_owned()))?;
            self.supervisor
                .publish_router_title(&target, title)
                .await
                .map_err(CentralRefused)
        })
    }

    fn register_forked_session<'call>(
        &'call self,
        _child: &'call ForkedChild,
    ) -> PortCall<'call, Result<CentralSessionId, CentralRefused>> {
        Box::pin(std::future::ready(Err(CentralRefused(
            "no agent this Router drives forks natively".to_owned(),
        ))))
    }
}
