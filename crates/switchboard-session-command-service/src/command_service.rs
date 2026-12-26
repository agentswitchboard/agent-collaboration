//! The Router's command owner (M19, M21), as the servers call it through
//! [`SessionCommandPort`]. Every call is admitted in one order, then decided under its
//! session's one owner, one at a time; a repeat of a request on record gets its saved answer.

use std::sync::Arc;

use switchboard_session_calls::{
    AppendStagePieceRequest, BeginStageRequest, BodyRangeRequest, BodyRangeResponse,
    CancelStageRequest, CommandAction, CommandEnding, CommandRequest, CommandResponse,
    FinalizeStageRequest, INLINE_PROMPT_MAX_BYTES, PromptPart, RequestStatusRequest,
    RequestStatusResponse, StageResponse,
};
use switchboard_session_log::{AdmittedPart, QueueChangeKind, SessionLogKey};
use switchboard_session_payloads::{
    CommandReceiptState, CommandRefusalCode, Item, ItemOrder, Sha256Hex, TurnId,
};
use switchboard_session_ports::{SessionCommandPort, VerifiedReadPrincipal};
use tokio_util::sync::CancellationToken;
use workspace_ids::SessionReadAddress;

use crate::agent_output_correlation::{RecordedPlacement, steered_into};
use crate::command_core::{
    Admitted, CommandCore, CommandServiceParts, DRIVE, NotAdmitted, OwnerState, READ_AND_DRIVE,
};
use crate::command_values::{EntryChange, NewPrompt, PromptAsk, StageRefusal, unrecorded};
use crate::content_digest::{command_digest, manifest_digest};
use crate::saved_answer::{pulled_back_target, queued_parts, saved_answer};

/// The command owner of every session on this Router.
#[derive(Clone)]
pub struct SessionCommandService {
    pub(crate) core: Arc<CommandCore>,
}

/// The checks every new request meets before it is decided (R60, R69, D41).
struct NewRequest<'request> {
    request_id: &'request str,
    digest: &'request Sha256Hex,
    expires_at_ms: u64,
    sender_sequence: Option<u64>,
    /// An interrupt is accepted while recording is behind (D41).
    accepted_while_behind: bool,
}

impl SessionCommandService {
    #[must_use]
    pub fn new(parts: CommandServiceParts) -> Self {
        Self {
            core: Arc::new(CommandCore::new(parts)),
        }
    }

    /// The hub saw `turn_id` end in `session`: a stop it settles parks the queue (D37), an
    /// ordinary end runs the next waiting prompt (R66).
    pub async fn turn_ended(&self, session: &SessionLogKey, turn_id: &TurnId) {
        let owner = self.core.owner(session);
        let mut state = owner.lock().await;
        self.core.turn_ended(&mut state, session, turn_id).await;
    }

    /// Runs the next waiting prompt if it may run now, as after recording caught up (D41).
    pub async fn dispatch_waiting(&self, session: &SessionLogKey) {
        let owner = self.core.owner(session);
        let mut state = owner.lock().await;
        self.dispatch_waiting_locked(&mut state, session).await;
    }

    pub(crate) async fn dispatch_waiting_locked(
        &self,
        state: &mut OwnerState,
        session: &SessionLogKey,
    ) {
        // A lagged watcher may have missed the fenced turn's end. Only a
        // snapshot naming a different turn (or idle) proves it has settled.
        if let Some(turn) = state.stop_fence.clone() {
            if self
                .core
                .agent
                .live_state(session)
                .await
                .is_some_and(|live| live.running_turn() != Some(&turn))
            {
                self.core.turn_ended(state, session, &turn).await;
            }
            return;
        }
        self.core
            .dispatch_queue(state, session, crate::command_values::QueueTrigger::Next)
            .await;
    }

    /// The agent's first output carrying `request_id` arrived (R62).
    pub async fn agent_output_seen(&self, session: &SessionLogKey, request_id: &str) {
        let owner = self.core.owner(session);
        let _state = owner.lock().await;
        self.core.output_seen(session, request_id).await;
    }

    /// The agent's own output was placed at `place` on `turn_id` (R62): every placed prompt
    /// it is the first answering output of is seen at the agent. Placement alone never is.
    pub async fn agent_output_placed(
        &self,
        session: &SessionLogKey,
        turn_id: &TurnId,
        place: ItemOrder,
    ) {
        for request_id in self
            .core
            .outputs
            .agent_output(session, turn_id, place.get())
        {
            self.agent_output_seen(session, &request_id).await;
        }
    }

    /// The hub's typed view of `session` was attached anew holding `view`, the first time in
    /// this Router run or after a reset (R62). Every prompt the log still reads as placed is
    /// awaited again, so one placed before a restart is seen at its first answering output
    /// after it, and every awaited steer is anchored to the view's new numbering. Call it
    /// before telling the owner any output the view holds. When the log cannot be read, only
    /// the prompts already awaited in this run are anchored again.
    pub async fn agent_output_attached(&self, session: &SessionLogKey, view: &[Item]) {
        let recorded = self
            .core
            .writer
            .placed_unseen_prompts(session)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|prompt| RecordedPlacement {
                steered: steered_into(&prompt.verb, &prompt.turn_id),
                request_id: prompt.request_id,
                turn: prompt.turn_id,
                user_item: prompt.user_item_id,
            })
            .collect();
        let places = view
            .iter()
            .map(|item| (item.id.clone(), item.order.get()))
            .collect::<Vec<_>>();
        self.core.outputs.view_attached(session, recorded, &places);
    }

    /// Publishes every title Central's list does not yet match (R75).
    pub async fn publish_pending_titles(&self) {
        self.core.publish_pending_titles().await;
    }

    /// Retries unmatched titles on the injected clock until shutdown (R75).
    pub async fn run_title_publisher(self, shutdown: CancellationToken) {
        loop {
            self.core.publish_pending_titles().await;
            tokio::select! {
                biased;
                () = shutdown.cancelled() => return,
                () = self.core.clock.sleep_for(self.core.limits.title_retry_interval) => {}
            }
        }
    }

    /// Sweeps expired stages from every session on the injected clock until shutdown, so an
    /// abandoned stage's room and body are given back though nobody calls on it again
    /// (R60, M19).
    pub async fn run_stage_sweeper(self, shutdown: CancellationToken) {
        loop {
            self.core.sweep_expired_stages();
            tokio::select! {
                biased;
                () = shutdown.cancelled() => return,
                () = self.core.clock.sleep_for(self.core.limits.stage_sweep_interval) => {}
            }
        }
    }

    async fn admitted(
        &self,
        principal: &VerifiedReadPrincipal,
        address: &SessionReadAddress,
        version: switchboard_session_calls::ReadContractVersion,
        needed: &[switchboard_session_ports::WorkspaceSessionPermission],
    ) -> Result<Admitted, Box<CommandResponse>> {
        self.core
            .admit(principal, address, version, needed)
            .await
            .map_err(|not| {
                Box::new(match not {
                    NotAdmitted::Refused => CommandResponse::Refused,
                    NotAdmitted::Unavailable(reason) => CommandResponse::Unavailable { reason },
                })
            })
    }

    /// A repeat's saved answer, a refusal of a reused id, or `None` for a new request.
    async fn repeat(
        &self,
        state: &OwnerState,
        admitted: &Admitted,
        request_id: &str,
        digest: &Sha256Hex,
    ) -> Option<CommandEnding> {
        // D46: a stop sent once unrecorded answers its own repeat the same and sends nothing;
        // anything else under its id is a conflict.
        if let Some(stop) = state.unrecorded_stops.get(request_id) {
            return Some(
                if stop.sender == admitted.person && stop.content_sha256 == *digest {
                    CommandEnding::StopRequestedRecordingUnavailable {
                        turn_id: stop.turn_id.clone(),
                    }
                } else {
                    unrecorded(CommandRefusalCode::RequestIdConflict)
                },
            );
        }
        let receipt = match self
            .core
            .writer
            .receipt(&admitted.log_key, request_id)
            .await
        {
            Ok(receipt) => receipt?,
            Err(_) => return Some(unrecorded(CommandRefusalCode::RecordingBehind)),
        };
        if receipt.state == CommandReceiptState::Retired {
            return Some(unrecorded(CommandRefusalCode::RequestRetired));
        }
        if receipt.sender_person_id != admitted.person.as_str()
            || receipt.content_sha256.as_deref() != Some(digest.as_str())
        {
            return Some(unrecorded(CommandRefusalCode::RequestIdConflict));
        }
        let events = self
            .core
            .writer
            .request_events(&admitted.log_key, request_id)
            .await
            .unwrap_or_default();
        let waiting = self
            .core
            .writer
            .waiting_prompts(&admitted.log_key)
            .await
            .unwrap_or_default();
        // A repeated pull-back gets back the parts it first returned, from the entry's own
        // queued receipt, though the entry has left the waiting list (R60, R67).
        let pulled_back_parts = match pulled_back_target(&events) {
            Some(target) => self
                .core
                .writer
                .request_events(&admitted.log_key, &target)
                .await
                .ok()
                .and_then(|target_events| queued_parts(&target_events)),
            None => None,
        };
        Some(
            saved_answer(&events, &waiting.entries, pulled_back_parts).unwrap_or(
                CommandEnding::Received {
                    event_number: receipt.receipt_event_number,
                },
            ),
        )
    }

    /// Expiry, recording behind and the sender's order, for a new request.
    async fn admit_new(&self, admitted: &Admitted, new: &NewRequest<'_>) -> Option<CommandEnding> {
        if new.expires_at_ms <= self.core.now_ms() {
            return Some(
                self.core
                    .refuse(
                        admitted,
                        new.request_id,
                        new.digest,
                        CommandRefusalCode::RequestExpired,
                    )
                    .await,
            );
        }
        if !new.accepted_while_behind
            && self
                .core
                .writer
                .recording_health(&admitted.log_key)
                .is_behind()
        {
            return Some(
                self.core
                    .refuse(
                        admitted,
                        new.request_id,
                        new.digest,
                        CommandRefusalCode::RecordingBehind,
                    )
                    .await,
            );
        }
        if let Some(sequence) = new.sender_sequence {
            // R69 fails closed: a sender order the log cannot read admits nothing.
            let Ok(last) = self
                .core
                .writer
                .sender_last_sequence(&admitted.log_key, admitted.person.as_str())
                .await
            else {
                return Some(unrecorded(CommandRefusalCode::RecordingBehind));
            };
            if sequence != last.saturating_add(1) {
                // R69: named, not held; unrecorded, so the request can come again in order.
                return Some(CommandEnding::Refused {
                    reason: CommandRefusalCode::OutOfOrder,
                    next: crate::command_values::next_move(CommandRefusalCode::OutOfOrder),
                    event_number: None,
                    expected_sequence: Some(last.saturating_add(1)),
                });
            }
        }
        None
    }

    async fn decide(
        &self,
        state: &mut OwnerState,
        admitted: &Admitted,
        request: CommandRequest,
    ) -> CommandEnding {
        let request_id = request.request_id.to_string();
        let digest = command_digest(&request);
        if let Some(answer) = self.repeat(state, admitted, &request_id, &digest).await {
            return answer;
        }
        // The Host command adapter has no native fork. Preserve its capability
        // answer without loading or writing to the saved original (D217).
        if let Err(reason) = self.core.agent.check_saved_state(&admitted.log_key).await {
            return unrecorded(match (reason, &request.action) {
                (
                    CommandRefusalCode::SessionClosed | CommandRefusalCode::SessionArchived,
                    CommandAction::ForkSession { .. },
                ) => CommandRefusalCode::ForkUnsupported,
                _ => reason,
            });
        }
        let is_prompt = matches!(
            request.action,
            CommandAction::AutoPrompt { .. }
                | CommandAction::ExplicitStart { .. }
                | CommandAction::ExplicitSteer { .. }
                | CommandAction::QueuePrompt { .. }
        );
        let new = NewRequest {
            request_id: &request_id,
            digest: &digest,
            expires_at_ms: request.expires_at_ms,
            sender_sequence: request
                .sender_sequence
                .filter(|_| is_prompt)
                .map(std::num::NonZeroU64::get),
            accepted_while_behind: matches!(request.action, CommandAction::InterruptTurn { .. }),
        };
        if let Some(refused) = self.admit_new(admitted, &new).await {
            return refused;
        }
        let core = &self.core;
        let prompt = |parts: Vec<PromptPart>,
                      settings: Option<switchboard_session_calls::PromptSettings>,
                      ask| {
            let encoded_bytes = parts
                .iter()
                .map(|PromptPart::Text { text }| text.len())
                .sum::<usize>();
            let settings =
                settings.unwrap_or_else(switchboard_session_calls::PromptSettings::unchanged);
            NewPrompt {
                request_id: request_id.clone(),
                digest: digest.clone(),
                ask,
                parts: parts
                    .into_iter()
                    .map(|PromptPart::Text { text }| AdmittedPart::Text { text })
                    .collect(),
                model: settings.model,
                mode: settings.mode,
                display_alias: request.display_alias.clone(),
                sender_sequence: new.sender_sequence,
                expires_at_ms: request.expires_at_ms,
                encoded_bytes,
            }
        };
        let new_prompt = match request.action.clone() {
            CommandAction::AutoPrompt { parts, settings } => {
                Some(prompt(parts, Some(settings), PromptAsk::Auto))
            }
            CommandAction::ExplicitStart {
                parts,
                settings,
                expected_idle_state,
            } => Some(prompt(
                parts,
                Some(settings),
                PromptAsk::Start(expected_idle_state),
            )),
            CommandAction::ExplicitSteer {
                parts,
                target_turn_id,
            } => Some(prompt(parts, None, PromptAsk::Steer(target_turn_id))),
            CommandAction::QueuePrompt { parts, settings } => {
                Some(prompt(parts, Some(settings), PromptAsk::Queue))
            }
            _ => None,
        };
        if let Some(new_prompt) = new_prompt {
            if new_prompt.encoded_bytes > INLINE_PROMPT_MAX_BYTES {
                return unrecorded(CommandRefusalCode::PromptTooLarge);
            }
            return core.decide_prompt(state, admitted, new_prompt).await;
        }
        let named =
            |target: workspace_ids::RequestId, version: std::num::NonZeroU32, change| EntryChange {
                target,
                expected_version: version.get(),
                change,
            };
        match request.action {
            CommandAction::SendQueuedNow {
                target_request_id,
                expected_version,
            } => {
                let change = named(
                    target_request_id,
                    expected_version,
                    QueueChangeKind::SendNow,
                );
                core.change_entry(state, admitted, &request_id, &digest, change)
                    .await
            }
            CommandAction::DeleteQueued {
                target_request_id,
                expected_version,
            } => {
                let change = named(target_request_id, expected_version, QueueChangeKind::Delete);
                core.change_entry(state, admitted, &request_id, &digest, change)
                    .await
            }
            CommandAction::PullBackQueued {
                target_request_id,
                expected_version,
            } => {
                let change = named(
                    target_request_id,
                    expected_version,
                    QueueChangeKind::PullBack,
                );
                core.change_entry(state, admitted, &request_id, &digest, change)
                    .await
            }
            CommandAction::ResumeQueue => {
                core.resume_queue(state, admitted, &request_id, &digest)
                    .await
            }
            CommandAction::InterruptTurn { target_turn_id } => {
                core.interrupt(state, admitted, &request_id, &digest, &target_turn_id)
                    .await
            }
            CommandAction::RenameSession { title } => {
                core.rename(admitted, &request_id, &digest, &title).await
            }
            CommandAction::ForkSession { cut_item_id } => {
                core.fork(admitted, &request_id, &digest, cut_item_id.as_ref())
                    .await
            }
            CommandAction::RewindSession => {
                core.refuse(
                    admitted,
                    &request_id,
                    &digest,
                    CommandRefusalCode::RewindUnsupported,
                )
                .await
            }
            CommandAction::AutoPrompt { .. }
            | CommandAction::ExplicitStart { .. }
            | CommandAction::ExplicitSteer { .. }
            | CommandAction::QueuePrompt { .. } => {
                unrecorded(CommandRefusalCode::ContentUnsupported)
            }
        }
    }
}

fn answered(
    address: &SessionReadAddress,
    request_id: workspace_ids::RequestId,
    ending: CommandEnding,
) -> CommandResponse {
    CommandResponse::Answered {
        address: address.clone(),
        request_id,
        ending,
    }
}

impl SessionCommandPort for SessionCommandService {
    async fn submit_command(
        &self,
        principal: &VerifiedReadPrincipal,
        request: CommandRequest,
    ) -> CommandResponse {
        // A fork shows the session's history; a pull-back hands its prompt back, whole body
        // included (R67, R79): both need read as well as drive (D43).
        let needed = match request.action {
            CommandAction::ForkSession { .. } | CommandAction::PullBackQueued { .. } => {
                READ_AND_DRIVE
            }
            _ => DRIVE,
        };
        let admitted = match self
            .admitted(principal, &request.address, request.read_version, needed)
            .await
        {
            Ok(admitted) => admitted,
            Err(response) => return *response,
        };
        let owner = self.core.owner(&admitted.log_key);
        let mut state = owner.lock().await;
        let address = request.address.clone();
        let request_id = request.request_id.clone();
        let ending = self.decide(&mut state, &admitted, request).await;
        answered(&address, request_id, ending)
    }

    async fn begin_stage(
        &self,
        principal: &VerifiedReadPrincipal,
        request: BeginStageRequest,
    ) -> StageResponse {
        let admitted = match self
            .admitted(principal, &request.address, request.read_version, DRIVE)
            .await
        {
            Ok(admitted) => admitted,
            Err(response) => {
                return StageResponse::Command {
                    response: *response,
                };
            }
        };
        let owner = self.core.owner(&admitted.log_key);
        let mut state = owner.lock().await;
        let address = request.address.clone();
        let request_id = request.request_id.clone();
        let request_text = request_id.to_string();
        let digest = manifest_digest(&request);
        let command = |ending| StageResponse::Command {
            response: answered(&address, request_id.clone(), ending),
        };
        let staging = |stage: &crate::command_values::Stage| StageResponse::Staging {
            address: address.clone(),
            stage_id: stage.stage_id().clone(),
            expires_at_ms: stage.expires_at_ms(),
            received_bytes: stage.received_bytes(),
        };
        self.core
            .purge_expired_stages(&mut state, &admitted.log_key);
        if let Some(answer) = self.repeat(&state, &admitted, &request_text, &digest).await {
            return command(answer);
        }
        if let Err(reason) = self.core.agent.check_saved_state(&admitted.log_key).await {
            return command(unrecorded(reason));
        }
        // R60: an open stage binds its request id to its sender and manifest. The same begin
        // again recovers it; any other is refused, and nothing is recorded before finalize.
        match self
            .core
            .open_stage_for_request(&state, &admitted, &request_text, &digest)
        {
            Some(Ok(stage)) => return staging(stage),
            Some(Err(reason)) => return command(unrecorded(reason)),
            None => {}
        }
        let new = NewRequest {
            request_id: &request_text,
            digest: &digest,
            expires_at_ms: request.expires_at_ms,
            sender_sequence: None,
            accepted_while_behind: false,
        };
        if let Some(refused) = self.admit_new(&admitted, &new).await {
            return command(refused);
        }
        match self
            .core
            .begin_stage(&mut state, &admitted, request, digest)
        {
            Ok(stage) => staging(stage),
            Err(reason) => command(unrecorded(reason)),
        }
    }

    async fn append_stage_piece(
        &self,
        principal: &VerifiedReadPrincipal,
        request: AppendStagePieceRequest,
    ) -> StageResponse {
        let admitted = match self
            .admitted(principal, &request.address, request.read_version, DRIVE)
            .await
        {
            Ok(admitted) => admitted,
            Err(response) => {
                return StageResponse::Command {
                    response: *response,
                };
            }
        };
        let owner = self.core.owner(&admitted.log_key);
        let mut state = owner.lock().await;
        let request_id = state
            .stages
            .get(request.stage_id.as_str())
            .and_then(|stage| stage.request_id().parse::<workspace_ids::RequestId>().ok());
        let expires_at_ms = state
            .stages
            .get(request.stage_id.as_str())
            .map(crate::command_values::Stage::expires_at_ms);
        if let Some(request_id) = request_id.as_ref()
            && let Err(reason) = self.core.agent.check_saved_state(&admitted.log_key).await
        {
            return StageResponse::Command {
                response: answered(&request.address, request_id.clone(), unrecorded(reason)),
            };
        }
        match (
            self.core.append_piece(
                &mut state,
                &admitted,
                &request.stage_id,
                request.offset,
                &request.piece,
            ),
            request_id,
        ) {
            (Ok(received_bytes), _) => StageResponse::Staging {
                address: request.address,
                stage_id: request.stage_id,
                expires_at_ms: expires_at_ms.unwrap_or_default(),
                received_bytes,
            },
            (Err(refusal), Some(request_id)) => StageResponse::Command {
                response: answered(
                    &request.address,
                    request_id,
                    unrecorded(match refusal {
                        StageRefusal::Retired => CommandRefusalCode::StageRetired,
                        StageRefusal::BadPiece => CommandRefusalCode::StageMismatch,
                    }),
                ),
            },
            (Err(_), None) => StageResponse::Command {
                response: CommandResponse::Refused,
            },
        }
    }

    async fn finalize_stage(
        &self,
        principal: &VerifiedReadPrincipal,
        request: FinalizeStageRequest,
    ) -> CommandResponse {
        let admitted = match self
            .admitted(principal, &request.address, request.read_version, DRIVE)
            .await
        {
            Ok(admitted) => admitted,
            Err(response) => return *response,
        };
        let owner = self.core.owner(&admitted.log_key);
        let mut state = owner.lock().await;
        let Some(stage) = state.stages.get(request.stage_id.as_str()) else {
            return CommandResponse::Refused;
        };
        let Ok(request_id) = stage.request_id().parse::<workspace_ids::RequestId>() else {
            return CommandResponse::Refused;
        };
        let request_text = request_id.to_string();
        let digest = stage.digest();
        // R69: the stage's own sequence and expiry are checked under the owner before the
        // stage is consumed, as an inline prompt's are.
        let sender_sequence = stage
            .manifest
            .sender_sequence
            .map(std::num::NonZeroU64::get);
        let expires_at_ms = stage.manifest.expires_at_ms;
        if !self
            .core
            .holds_live_stage(&mut state, &admitted, &request.stage_id)
        {
            return answered(
                &request.address,
                request_id,
                unrecorded(CommandRefusalCode::StageRetired),
            );
        }
        let new = NewRequest {
            request_id: &request_text,
            digest: &digest,
            expires_at_ms,
            sender_sequence,
            accepted_while_behind: false,
        };
        if let Some(answer) = self.repeat(&state, &admitted, &request_text, &digest).await {
            self.core.take_stage(&mut state, request.stage_id.as_str());
            return answered(&request.address, request_id, answer);
        }
        if let Err(reason) = self.core.agent.check_saved_state(&admitted.log_key).await {
            return answered(&request.address, request_id, unrecorded(reason));
        }
        if let Some(refused) = self.admit_new(&admitted, &new).await {
            // Out of order keeps the stage, so the sender sends the missing prompt first and
            // finalizes again before it expires; a refusal on record spends the request id,
            // and its stage goes with it.
            if matches!(
                refused,
                CommandEnding::Refused {
                    event_number: Some(_),
                    ..
                }
            ) {
                self.core.take_stage(&mut state, request.stage_id.as_str());
            }
            return answered(&request.address, request_id, refused);
        }
        let ending = match self
            .core
            .finalize_stage(&mut state, &admitted, &request.stage_id)
            .await
        {
            Ok(ending) => ending,
            Err(reason) => unrecorded(reason),
        };
        answered(&request.address, request_id, ending)
    }

    async fn cancel_stage(
        &self,
        principal: &VerifiedReadPrincipal,
        request: CancelStageRequest,
    ) -> StageResponse {
        let admitted = match self
            .admitted(principal, &request.address, request.read_version, DRIVE)
            .await
        {
            Ok(admitted) => admitted,
            Err(response) => {
                return StageResponse::Command {
                    response: *response,
                };
            }
        };
        let owner = self.core.owner(&admitted.log_key);
        let mut state = owner.lock().await;
        if self
            .core
            .cancel_stage(&mut state, &admitted, &request.stage_id)
        {
            StageResponse::Cancelled {
                address: request.address,
                stage_id: request.stage_id,
            }
        } else {
            StageResponse::Command {
                response: CommandResponse::Refused,
            }
        }
    }

    async fn query_request_status(
        &self,
        principal: &VerifiedReadPrincipal,
        request: RequestStatusRequest,
    ) -> RequestStatusResponse {
        let admitted = match self
            .admitted(principal, &request.address, request.read_version, DRIVE)
            .await
        {
            Ok(admitted) => admitted,
            Err(response) => {
                return match *response {
                    CommandResponse::Unavailable { reason } => {
                        RequestStatusResponse::Unavailable { reason }
                    }
                    _ => RequestStatusResponse::Refused,
                };
            }
        };
        let owner = self.core.owner(&admitted.log_key);
        let mut state = owner.lock().await;
        match self
            .core
            .request_status(&mut state, &admitted, request.request_id.as_str())
            .await
        {
            Some(outcome) => RequestStatusResponse::Answered {
                address: request.address,
                outcome,
            },
            None => RequestStatusResponse::Refused,
        }
    }

    /// The reply as prepared: a server that sends it over a network hands it over through
    /// [`SessionCommandService::read_body_range_guarded`]'s barrier instead.
    async fn read_body_range(
        &self,
        principal: &VerifiedReadPrincipal,
        request: BodyRangeRequest,
    ) -> BodyRangeResponse {
        self.read_body_range_guarded(principal, request)
            .await
            .into_parts()
            .0
    }
}
