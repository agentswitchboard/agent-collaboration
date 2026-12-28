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
    EndpointId, EndpointRef, MessageDelivery, OperationId, ProviderIdentity, SessionId, SessionRef,
    UuidIdentity,
};
use provider_session_machines::session_lifecycle_machine::SessionLifecycle;
use provider_session_machines::session_turn_machine::{SessionTurn, TurnId as OwnerTurnId};
use switchboard_session_command_service::{
    AgentCapabilities, AgentLiveState, AgentPrompt, AgentTurn, CommandAgentPort, CommandSender,
    ForkOutcome, HubPlacement, PlacementOutcome, PortCall, RestoreOutcome, SessionFolder,
    StopOutcome, TurnEnding,
};
use switchboard_session_log::SessionLogKey;
use switchboard_session_payloads::{
    CommandRefusalCode, ItemId, TurnId, session_client::AttachmentMediaType,
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;

use crate::external_provider_supervisor::{
    OwnerPromptPlacement, PromptBusyPolicy, ProviderPromptContentsRequest,
};

use crate::{ExternalProviderSupervisor, LiveSessionOwnershipCheck};
use switchboard_session_command_service::TurnEndWatches;

#[path = "session_command_acceptance.rs"]
mod acceptance;
use acceptance::{Taken, agent_turn, ending_of, refused_stop, taken};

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
        let mut contents = Vec::new();
        if !prompt.text.is_empty() || prompt.attachments.is_empty() {
            let Ok(content) = session_event_model::PromptContent::text(prompt.text.clone()) else {
                return PlacementOutcome::Refused(CommandRefusalCode::ContentUnsupported);
            };
            contents.push(content);
        }
        for file in &prompt.attachments {
            let block = if file.media_type == AttachmentMediaType::Pdf.as_str() {
                session_event_model::PromptContent::embedded_blob(
                    format!("attachment:{}", file.id),
                    Some(file.media_type.clone()),
                    file.encoded.clone(),
                )
            } else {
                session_event_model::PromptContent::image(
                    file.media_type.clone(),
                    file.encoded.clone(),
                    None,
                )
            };
            let Ok(content) = block else {
                return PlacementOutcome::Refused(CommandRefusalCode::ContentUnsupported);
            };
            contents.push(content);
        }
        let request = ProviderPromptContentsRequest {
            operation_id: OperationId::generate(),
            input_id: session_event_model::InputId::generate(),
            target: target.clone(),
            requested_by,
            approver: record.approver,
            input: session_event_model::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(contents),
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
            Taken::AgentSignInRequired => return PlacementOutcome::AgentSignInRequired,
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

use switchboard_harness_controller::external_provider_supervisor::harness_connection::ForkReply;
use switchboard_harness_controller::session_authority::RegistrationDisposition;

fn mode_needs_approval(session: &SessionLogKey, mode: &str) -> bool {
    session
        .hub_session()
        .and_then(|(_, endpoint, _)| {
            collaboration_protocol::ProviderKind::from_canonical_endpoint_id(endpoint)
        })
        .is_none_or(|kind| collaboration_contracts::is_full_access_mode(kind, mode))
}

impl CommandAgentPort for HostSessionCommandAdapter {
    fn is_codex_session(&self, session: &SessionLogKey) -> bool {
        session
            .hub_session()
            .is_some_and(|(_, endpoint, _)| endpoint == "codex-local")
    }
    fn needs_approval(&self, session: &SessionLogKey, mode: &str) -> bool {
        mode_needs_approval(session, mode)
    }

    fn change_setting<'a>(
        &'a self,
        session: &'a SessionLogKey,
        person: &'a workspace_ids::PersonId,
        setting: switchboard_session_payloads::session_client::ClientSetting,
        value: String,
        expected_model: Option<String>,
    ) -> PortCall<
        'a,
        Result<
            switchboard_session_payloads::session_client::SessionChoices,
            switchboard_session_payloads::session_client::SettingRefusal,
        >,
    > {
        Box::pin(async move {
            use switchboard_session_payloads::session_client::{SettingReason, SettingRefusal};
            let target = provider_session(session)
                .filter(|_| self.owns_machine(person))
                .ok_or_else(|| SettingRefusal {
                    setting,
                    reason: SettingReason::NotKnown,
                    detail: "No owner session".into(),
                })?;
            self.supervisor
                .change_client_setting(
                    target,
                    self.local_owner.clone(),
                    setting,
                    value,
                    expected_model,
                )
                .await
        })
    }

    fn file_search(&self) -> Option<&dyn switchboard_session_command_service::SessionFileSearch> {
        Some(self)
    }
    fn start_agents(
        &self,
    ) -> PortCall<'_, Vec<switchboard_session_payloads::session_client::StartAgent>> {
        Box::pin(std::future::ready(self.supervisor.client_start_agents()))
    }

    fn working_directory<'a>(&'a self, session: &'a SessionLogKey) -> PortCall<'a, SessionFolder> {
        Box::pin(async move {
            let Some(target) = provider_session(session) else {
                return SessionFolder::Missing;
            };
            match self.store.session_record(&target).await {
                Ok(Some(row)) => SessionFolder::Available(String::from(row.working_directory)),
                Ok(None) => SessionFolder::Missing,
                Err(_) => {
                    tracing::warn!("session folder could not be read");
                    SessionFolder::StoreUnavailable
                }
            }
        })
    }

    fn owns_machine(&self, person: &workspace_ids::PersonId) -> bool {
        self.owner_person.as_ref() == Some(person)
    }

    fn attachment_limits<'a>(
        &'a self,
        key: &'a SessionLogKey,
    ) -> PortCall<'a, Option<switchboard_session_payloads::session_client::AttachmentLimits>> {
        let limits = provider_session(key)
            .and_then(|target| self.supervisor.live_attachment_limits(&target));
        Box::pin(std::future::ready(limits))
    }

    fn capabilities_for_client<'a>(
        &'a self,
        session: &'a SessionLogKey,
        driver: bool,
        owner: bool,
        open: bool,
    ) -> PortCall<'a, Option<switchboard_session_payloads::session_client::SessionCapabilities>>
    {
        Box::pin(async move {
            let target = provider_session(session)?;
            let Some(record) = self.store.session_record(&target).await.ok()? else {
                use switchboard_harness_controller::external_provider_supervisor::ExternalProviderSupervisor as Controller;
                return self
                    .is_codex_session(session)
                    .then(|| Controller::native_codex_capabilities(driver, owner, open));
            };
            self.supervisor
                .client_capabilities(record, driver, owner, open)
                .await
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
                return CompactOutcome::Refused(CommandRefusalCode::ContentUnsupported);
            };
            let record = match self.store.session_record(&target).await {
                Ok(Some(record)) => record,
                Ok(None) => return CompactOutcome::Refused(CommandRefusalCode::HistoryNotRestored),
                Err(_) => return CompactOutcome::Refused(CommandRefusalCode::SessionStateChanged),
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
                self.supervisor
                    .owner_prompt_on_turn(request, named)
                    .await
                    .map(|placement| placement.acceptance),
            ) {
                Taken::Into(actual) if actual == named => {
                    self.turn_ends.watch(session);
                    CompactOutcome::Started {
                        turn_id: turn.clone(),
                    }
                }
                Taken::AgentSignInRequired => {
                    CompactOutcome::Refused(CommandRefusalCode::PermissionWithdrawn)
                }
                Taken::Refused(reason) | Taken::NotNow(reason) => CompactOutcome::Refused(reason),
                Taken::Into(_) | Taken::ProviderStarted | Taken::Lost => CompactOutcome::Lost,
            }
        })
    }

    fn save_control<'a>(
        &'a self,
        session: &'a SessionLogKey,
        change: switchboard_session_command_service::SessionControl,
    ) -> PortCall<'a, switchboard_session_command_service::ControlOutcome> {
        Box::pin(self.apply_saved_control(session, change))
    }

    fn check_saved_state<'call>(
        &'call self,
        session: &'call SessionLogKey,
        command: switchboard_session_command_service::SavedSessionCommand,
    ) -> PortCall<
        'call,
        Result<(switchboard_session_command_service::SavedAdmission, u64), CommandRefusalCode>,
    > {
        use switchboard_session_command_service::{SavedAdmission, SavedSessionCommand as Action};
        use switchboard_session_registration::SessionCloseReopenError as Failure;
        use switchboard_session_store_contracts::{
            SavedSessionCommand as Store, SessionCommandRefusal, SessionDesiredState,
        };
        let command = match command {
            Action::Prompt => Store::Prompt,
            Action::Steer => Store::Steer,
            Action::Queue => Store::Queue,
            Action::Resume => Store::Resume,
            Action::Rename => Store::Rename,
            Action::Interrupt => Store::Interrupt,
            Action::Compact => Store::Compact,
            Action::Fork => Store::Fork,
            Action::Close => Store::Close,
            Action::Reopen => Store::Reopen,
            Action::Archive => Store::Archive,
        };
        Box::pin(async move {
            let target = provider_session(session).ok_or(CommandRefusalCode::HistoryNotRestored)?;
            let slot = self.supervisor.registration_slot();
            let state = if let Some(registrar) = slot.get() {
                registrar
                    .session_state_with_closures(&target)
                    .await
                    .map_err(|error| match error {
                        Failure::SessionEnded => CommandRefusalCode::SessionEnded,
                        Failure::NoSuchSession => CommandRefusalCode::HistoryNotRestored,
                        _ => CommandRefusalCode::RecordingBehind,
                    })?
            } else {
                self.restore_store
                    .lock()
                    .await
                    .session_state_for_target(&target)
                    .await
                    .map_err(|_| CommandRefusalCode::RecordingBehind)?
            };
            let (state, closed_count) = state.ok_or(CommandRefusalCode::HistoryNotRestored)?;
            state
                .authorize(command)
                .map(|()| match (command, state) {
                    (Store::Reopen, SessionDesiredState::Closed { .. }) => {
                        SavedAdmission::ReopeningClosed
                    }
                    (Store::Archive, SessionDesiredState::Archived) => {
                        SavedAdmission::CompletingArchive
                    }
                    _ => SavedAdmission::Allowed,
                })
                .map(|admission| (admission, closed_count))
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
            if !self.supervisor.has_binding(&target.endpoint) {
                return None;
            }
            let capabilities = match self.supervisor.session_capabilities(&target).await {
                Some(report) => Some(AgentCapabilities {
                    steer: report.steer,
                    fork: report.fork,
                    compact: self.supervisor.supports_compaction(&target).await,
                }),
                None => None,
            };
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
                capabilities,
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
            let unavailable = |cause: &'static str| {
                tracing::warn!(cause, "fork unavailable before agent dispatch");
                ForkOutcome::Refused(CommandRefusalCode::ForkUnavailable)
            };
            let record = match self.store.session_record(&target).await {
                Ok(Some(record)) => record,
                Ok(None) => return ForkOutcome::Refused(CommandRefusalCode::ForkRefused),
                Err(_) => return unavailable("parent record unreadable"),
            };
            let Some(record) = self.supervisor.bounded_fork_record(record) else {
                return unavailable("parent has no bounded fork setup");
            };
            let slot = self.supervisor.registration_slot();
            let Some(registrar) = slot.get() else {
                return unavailable("session registrar unavailable");
            };
            let registration = match registrar.prepare_owner_fork(&record).await {
                Ok(opening) => opening,
                Err(failure) => {
                    let failure =
                        crate::session_authority_adapters::project_failure(failure, false);
                    if failure.disposition == RegistrationDisposition::CentralRefused {
                        tracing::warn!(cause = failure.message, "Central refused fork eligibility");
                        return ForkOutcome::Refused(CommandRefusalCode::ForkRefused);
                    }
                    return unavailable(failure.message);
                }
            };
            match self
                .supervisor
                .fork_provider_session(
                    record,
                    Box::new(crate::session_authority_adapters::LaunchRegistration(
                        registration,
                    )),
                )
                .await
            {
                ForkReply::Created(child) => match child.0.parse() {
                    Ok(child_session_id) => ForkOutcome::Forked { child_session_id },
                    Err(_) => {
                        // The supervisor already validated this id and registered the copy.
                        tracing::error!("registered fork id failed workspace validation");
                        ForkOutcome::Lost
                    }
                },
                ForkReply::Unsupported => ForkOutcome::Unsupported,
                ForkReply::NotAsked | ForkReply::NotKept => {
                    ForkOutcome::Refused(CommandRefusalCode::ForkUnavailable)
                }
                ForkReply::Refused => ForkOutcome::Refused(CommandRefusalCode::ForkRefused),
                ForkReply::Lost => ForkOutcome::Lost,
            }
        })
    }
}

#[path = "central_session_command_adapter.rs"]
mod central;
#[path = "saved_session_control.rs"]
mod saved_session_control;

#[cfg(test)]
#[path = "mode_preflight_test.rs"]
mod tests;
