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
use provider_session_machines::session_turn_machine::{SessionTurn, TurnId as OwnerTurnId};
use switchboard_session_command_service::{
    AgentCapabilities, AgentLiveState, AgentPrompt, CentralRefused, CentralSessionCommandPort,
    CommandAgentPort, CommandSender, ForkOutcome, ForkedChild, HubPlacement, PlacementOutcome,
    PortCall, RestoreOutcome, StopOutcome,
};
use switchboard_session_events::RouterUserMessage;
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

/// The Host's half of the command owner's ports.
pub(crate) struct HostSessionCommandAdapter {
    pub(crate) owner_person: Option<workspace_ids::PersonId>,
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
enum Taken {
    Into(OwnerTurnId),
    /// The provider started a new turn instead (R65); its id is read from the owner after.
    ProviderStarted,
    Refused(CommandRefusalCode),
    Lost,
}

fn taken(
    named: OwnerTurnId,
    placement: Result<OwnerPromptPlacement, ConversationOperationFailure>,
) -> Taken {
    match placement {
        Ok(OwnerPromptPlacement {
            acceptance: Some(InputAcceptance::Started | InputAcceptance::Steered { .. }),
            ..
        }) => Taken::Into(named),
        Ok(OwnerPromptPlacement {
            acceptance: Some(InputAcceptance::ProviderStarted),
            ..
        }) => Taken::ProviderStarted,
        Ok(OwnerPromptPlacement {
            acceptance: Some(InputAcceptance::Unsent { reason }),
            ..
        }) => Taken::Refused(unsent_reason(reason)),
        // Queued by the owner, an answer that cannot be told, or an operation already on
        // record: it may still take effect.
        Ok(_) => Taken::Lost,
        Err(failure) if failure.effect == collaboration_protocol::ProviderOperationEffect::None => {
            Taken::Refused(CommandRefusalCode::TurnRunning)
        }
        Err(_) => Taken::Lost,
    }
}

fn unsent_reason(
    reason: Option<provider_session_machines::session_owner::RevokeReason>,
) -> CommandRefusalCode {
    use provider_session_machines::session_owner::RevokeReason;
    match reason {
        Some(
            RevokeReason::TurnEnded
            | RevokeReason::NamedSteerTurnChanged { .. }
            | RevokeReason::NoActiveTurn,
        ) => CommandRefusalCode::TurnEnded,
        Some(RevokeReason::ProviderSteerRefused) => CommandRefusalCode::SteerUnsupported,
        Some(RevokeReason::NotLoaded) => CommandRefusalCode::HistoryNotRestored,
        _ => CommandRefusalCode::TurnRunning,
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
            Ok(None) => return PlacementOutcome::Refused(CommandRefusalCode::HistoryNotRestored),
            Err(_) => return PlacementOutcome::Lost,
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
        let into = match taken(named, placement) {
            Taken::Into(turn) => turn,
            Taken::ProviderStarted => match self
                .supervisor
                .owner_session_snapshot(&target)
                .map(|snapshot| snapshot.turn)
            {
                Some(SessionTurn::Running { turn } | SessionTurn::Cancelling { turn }) => turn,
                _ => return PlacementOutcome::Lost,
            },
            Taken::Refused(reason) => return PlacementOutcome::Refused(reason),
            Taken::Lost => return PlacementOutcome::Lost,
        };
        let (Some(placed_turn), Ok(board)) = (
            command_turn(into),
            ProviderIdentity::session_to_board(&target),
        ) else {
            return PlacementOutcome::Lost;
        };
        let message = &prompt.user_message;
        // B1: the hub, the one owner of places, gives the user message its place, and the id
        // and first sight it keeps: the prompt's, or those of the agent's echo placed before
        // it (R25).
        let placed = self
            .hub
            .place_router_user_message(
                &board,
                RouterUserMessage {
                    item_id: prompt.item_id.clone(),
                    turn: placed_turn.clone(),
                    text: message.text.clone(),
                    sender: message.sender.clone(),
                    display_alias: message.display_alias.clone(),
                    body_ref: message.body_ref.clone(),
                    first_seen_at_ms: message.first_seen_at_ms,
                    // The whole text the agent was sent, so its echo is recognised even
                    // when the saved message is a cut preview.
                    echo_match_text: prompt.text.clone(),
                },
            )
            .await;
        match placed {
            Ok(placed) => {
                // The session's history is in the hub now; its agent output is watched.
                self.turn_ends.watch(session);
                PlacementOutcome::Placed(HubPlacement {
                    turn_id: placed_turn,
                    place: placed.order,
                    item_id: placed.id,
                    first_seen_at_ms: placed.first_seen_at_ms,
                })
            }
            Err(_) => PlacementOutcome::Lost,
        }
    }
}

use switchboard_harness_controller::external_provider_supervisor::harness_connection::{
    ForkReply, PrivateConversation,
};
struct PrivateHandle(Box<dyn PrivateConversation>);
impl switchboard_session_command_service::SideSession for PrivateHandle {
    fn ask(&mut self, question: String) -> PortCall<'_, Option<String>> {
        self.0.question(question)
    }
}

impl CommandAgentPort for HostSessionCommandAdapter {
    fn open_side_session<'a>(
        &'a self,
        session: &'a SessionLogKey,
    ) -> PortCall<'a, Option<Box<dyn switchboard_session_command_service::SideSession>>> {
        Box::pin(async move {
            let target = provider_session(session)?;
            let record = self.store.session_record(&target).await.ok()??;
            if !matches!(
                self.store
                    .provider_registration_state(&target)
                    .await
                    .ok()??,
                switchboard_session_store_contracts::ProviderRegistrationState::Registered { .. }
            ) {
                return None;
            }
            let handle = self.supervisor.private_conversation(&record).await?;
            Some(Box::new(PrivateHandle(handle))
                as Box<dyn switchboard_session_command_service::SideSession>)
        })
    }

    fn compact_session<'a>(
        &'a self,
        session: &'a SessionLogKey,
        turn: &'a TurnId,
        sender: CommandSender,
    ) -> PortCall<'a, switchboard_session_command_service::CompactOutcome> {
        use switchboard_session_command_service::CompactOutcome;
        Box::pin(async move {
            let (Some(target), Some(named), Some(requested_by)) = (
                provider_session(session),
                owner_turn(turn),
                self.requested_by(&sender),
            ) else {
                return CompactOutcome::Unsupported;
            };
            let Ok(Some(record)) = self.store.session_record(&target).await else {
                return CompactOutcome::Lost;
            };
            let request = ProviderPromptContentsRequest {
                operation_id: OperationId::generate(),
                input_id: session_event_model::InputId::generate(),
                target,
                requested_by,
                approver: record.approver,
                input: session_event_model::ProviderTurnInput::Compact,
                busy: PromptBusyPolicy::RefuseBusy,
            };
            match taken(
                named,
                self.supervisor.owner_prompt_on_turn(request, named).await,
            ) {
                Taken::Into(actual) if actual == named => {
                    self.turn_ends.watch(session);
                    CompactOutcome::Started {
                        turn_id: turn.clone(),
                    }
                }
                Taken::Refused(CommandRefusalCode::TurnRunning) => CompactOutcome::Busy,
                Taken::Refused(_) => CompactOutcome::Unsupported,
                _ => CompactOutcome::Lost,
            }
        })
    }

    fn close_session<'a>(
        &'a self,
        session: &'a SessionLogKey,
        sender: CommandSender,
    ) -> PortCall<'a, switchboard_session_command_service::CloseOutcome> {
        use collaboration_protocol::{
            ConversationCloseRequest, ConversationOperationSettlement,
            ConversationOperationWaitOutput, ConversationOperationWaitRequest, PositiveSeconds,
        };
        use switchboard_session_command_service::CloseOutcome;
        Box::pin(async move {
            let (Some(target), Some(requested_by)) =
                (provider_session(session), self.requested_by(&sender))
            else {
                return CloseOutcome::Refused;
            };
            let Ok(Some(record)) = self.store.session_record(&target).await else {
                return CloseOutcome::Refused;
            };
            if !self.supervisor.has_binding(&target.endpoint) {
                return CloseOutcome::Refused;
            }
            if self
                .supervisor
                .owner_session_snapshot(&target)
                .is_none_or(|snapshot| {
                    matches!(snapshot.lifecycle, SessionLifecycle::NotLoaded { .. })
                })
            {
                return CloseOutcome::AlreadyClosed;
            }
            let operation_id = OperationId::generate();
            let request = ConversationCloseRequest {
                operation_id: operation_id.clone(),
                target: target.clone(),
                generation: None,
                requested_by,
                approver: record.approver,
            };
            if let Err(error) = self.supervisor.close(request).await {
                return if error.effect == collaboration_protocol::ProviderOperationEffect::None {
                    CloseOutcome::Refused
                } else {
                    CloseOutcome::Lost
                };
            }
            let Ok(timeout_seconds) = PositiveSeconds::try_from(30_u32) else {
                return CloseOutcome::Lost;
            };
            match self
                .supervisor
                .wait(ConversationOperationWaitRequest {
                    operation_id,
                    timeout_seconds,
                })
                .await
            {
                Ok(reply) if matches!(reply.output,ConversationOperationWaitOutput::Available{settlement:ConversationOperationSettlement::Closed{target:ref closed,..}} if closed==&target) => {
                    CloseOutcome::Closed
                }
                Err(error)
                    if error.effect == collaboration_protocol::ProviderOperationEffect::None =>
                {
                    CloseOutcome::Refused
                }
                _ => CloseOutcome::Lost,
            }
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
            let running_turn = snapshot.as_ref().and_then(|snapshot| match snapshot.turn {
                SessionTurn::Running { turn } | SessionTurn::Cancelling { turn } => {
                    command_turn(turn)
                }
                SessionTurn::Idle => None,
            });
            Some(AgentLiveState {
                loaded: snapshot.as_ref().is_some_and(|snapshot| {
                    matches!(snapshot.lifecycle, SessionLifecycle::Live { .. })
                }),
                running_turn,
                capabilities: AgentCapabilities {
                    steer: capabilities.as_ref().is_some_and(|report| report.steer),
                    fork: capabilities.as_ref().is_some_and(|report| report.fork),
                    compact: self.supervisor.supports_compaction(&target).await,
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
                    StopOutcome::TurnAlreadyEnded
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
        person: &'call workspace_ids::PersonId,
        session: &'call SessionLogKey,
        cut: Option<&'call ItemId>,
    ) -> PortCall<'call, ForkOutcome> {
        Box::pin(async move {
            if cut.is_some() || self.owner_person.as_ref() != Some(person) {
                return ForkOutcome::Unsupported;
            }
            let Some(target) = provider_session(session) else {
                return ForkOutcome::Unsupported;
            };
            let Ok(Some(record)) = self.store.session_record(&target).await else {
                return ForkOutcome::Unsupported;
            };
            let Some(record) = self.supervisor.bounded_fork_record(record) else {
                return ForkOutcome::Unsupported;
            };
            let slot = self.supervisor.registration_slot();
            let Some(registrar) = slot.get() else {
                return ForkOutcome::Lost;
            };
            let abandoned = tokio_util::sync::CancellationToken::new();
            let Ok(registration) = registrar
                .prepare_owner_fork(&record, abandoned.clone())
                .await
            else {
                return ForkOutcome::Lost;
            };
            match self
                .supervisor
                .fork_provider_session(
                    record,
                    Box::new(crate::session_authority_adapters::LaunchRegistration(
                        registration,
                    )),
                    abandoned,
                )
                .await
            {
                ForkReply::Created(child) => match child.0.parse() {
                    Ok(child_session_id) => ForkOutcome::Forked { child_session_id },
                    Err(_) => ForkOutcome::Lost,
                },
                ForkReply::Unsupported => ForkOutcome::Unsupported,
                ForkReply::Lost => ForkOutcome::Lost,
            }
        })
    }
}

impl CentralSessionCommandPort for HostSessionCommandAdapter {
    fn end_session<'a>(
        &'a self,
        session: &'a SessionLogKey,
        generation: workspace_ids::AttachmentGeneration,
    ) -> PortCall<'a, Result<(), CentralRefused>> {
        Box::pin(async move {
            let target = provider_session(session)
                .ok_or_else(|| CentralRefused("invalid session".into()))?;
            let slot = self.supervisor.registration_slot();
            let registration = slot
                .get()
                .ok_or_else(|| CentralRefused("registration unavailable".into()))?;
            registration
                .archive_session(&target, generation)
                .await
                .map_err(|_| CentralRefused("archive not settled".into()))
        })
    }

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
        child: &'call ForkedChild,
    ) -> PortCall<'call, Result<CentralSessionId, CentralRefused>> {
        Box::pin(async move {
            let Some((target, attachment, id)) = self
                .store
                .lookup_registered_scope(&child.child_session_id)
                .await
                .ok()
                .flatten()
            else {
                return Err(CentralRefused("child registration unavailable".into()));
            };
            if Some(target) != provider_session(&child.child)
                || Some(&attachment.workspace_id) != child.workspace_id.as_ref()
            {
                return Err(CentralRefused("child binding changed".into()));
            }
            Ok(id)
        })
    }
}
