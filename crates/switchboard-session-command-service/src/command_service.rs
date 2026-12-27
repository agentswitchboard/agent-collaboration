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
use switchboard_session_log::{AdmittedPart, QueueChangeKind};
use switchboard_session_payloads::{CommandReceiptState, CommandRefusalCode, Sha256Hex};
use switchboard_session_ports::{SessionCommandPort, VerifiedReadPrincipal};
#[path = "command_decision.rs"]
mod command_decision;
use workspace_ids::SessionReadAddress;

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
    pub(crate) searches: Arc<crate::file_searches::FileSearches>,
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
        Self::with_shutdown(parts, tokio_util::sync::CancellationToken::new())
    }

    /// Cancel forks as soon as the Host starts shutting down, before joining callers.
    #[must_use]
    pub fn with_shutdown(
        parts: CommandServiceParts,
        shutdown: tokio_util::sync::CancellationToken,
    ) -> Self {
        Self {
            core: Arc::new(CommandCore::new(parts, shutdown.child_token())),
            searches: Default::default(),
        }
    }

    /// Stop and drain outstanding forks before the Host releases its providers and writer.
    pub async fn stop_forks(&self) {
        self.core.fork_stop.cancel();
        self.core.fork_tasks.close();
        self.core.fork_tasks.wait().await;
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

#[path = "command_reply_boundary.rs"]
mod command_reply_boundary;

impl SessionCommandService {
    async fn submit_command_inner(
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
        let state = owner.lock_owned().await;
        let address = request.address.clone();
        let request_id = request.request_id.clone();
        let ending = self.decide(state, &admitted, request).await;
        answered(&address, request_id, ending)
    }

    async fn begin_stage_inner(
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
        if let Some(reply) = self.core.repeated_upload(&admitted, &request).await {
            return reply.unwrap_or_else(|reason| command(unrecorded(reason)));
        }
        if let Some(answer) = self.repeat(&state, &admitted, &request_text, &digest).await {
            return command(answer);
        }
        if matches!(
            request.verb,
            switchboard_session_calls::StagedVerb::Attachment
        ) && self.core.agent.is_codex_session(&admitted.log_key)
        {
            return command(unrecorded(CommandRefusalCode::ContentUnsupported));
        }
        if let Err(reason) = self
            .core
            .agent
            .check_saved_state(&admitted.log_key, stage_command(&request.verb))
            .await
        {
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
        if matches!(
            request.verb,
            switchboard_session_calls::StagedVerb::Attachment
        ) && let Err(reason) = self.core.prepare_upload(&admitted, &request).await
        {
            return command(unrecorded(reason));
        }
        if !self.core.gate.holds(&admitted.fence) {
            return StageResponse::Command {
                response: CommandResponse::Refused,
            };
        }
        match self
            .core
            .begin_stage(&mut state, &admitted, request, digest)
        {
            Ok(stage) => staging(stage),
            Err(reason) => command(unrecorded(reason)),
        }
    }

    async fn append_stage_piece_inner(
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
        if crate::attachment_upload::old_stage(&state, &request.stage_id, request.read_version) {
            return StageResponse::Command {
                response: CommandResponse::Refused,
            };
        }
        let request_id = state
            .stages
            .get(request.stage_id.as_str())
            .and_then(|stage| stage.request_id().parse::<workspace_ids::RequestId>().ok());
        let expires_at_ms = state
            .stages
            .get(request.stage_id.as_str())
            .map(crate::command_values::Stage::expires_at_ms);
        if let Some(request_id) = request_id.as_ref()
            && let Some(stage) = state.stages.get(request.stage_id.as_str())
            && let Err(reason) = self
                .core
                .agent
                .check_saved_state(&admitted.log_key, stage_command(&stage.manifest.verb))
                .await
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

    async fn finalize_stage_inner(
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
        if crate::attachment_upload::old_stage(&state, &request.stage_id, request.read_version) {
            return CommandResponse::Refused;
        }
        let Some(stage) = state.stages.get(request.stage_id.as_str()) else {
            return CommandResponse::Refused;
        };
        let Ok(request_id) = stage.request_id().parse::<workspace_ids::RequestId>() else {
            return CommandResponse::Refused;
        };
        let request_text = request_id.to_string();
        let digest = stage.digest();
        let command_kind = stage_command(&stage.manifest.verb);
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
        let closed_count = match self
            .core
            .agent
            .check_saved_state(&admitted.log_key, command_kind)
            .await
        {
            Ok((_, count)) => count,
            Err(reason) => return answered(&request.address, request_id, unrecorded(reason)),
        };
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
        if state
            .stages
            .get(request.stage_id.as_str())
            .is_some_and(|s| {
                matches!(
                    s.manifest.verb,
                    switchboard_session_calls::StagedVerb::Attachment
                )
            })
        {
            return match self
                .core
                .finish_attachment(&mut state, &admitted, &request.stage_id)
                .await
            {
                Ok(row) => CommandResponse::AttachmentStored {
                    attachment_id: row.id,
                    bytes: row.bytes,
                    expires_at_ms: row.expires_at_ms,
                },
                Err(reason) => answered(&request.address, request_id, unrecorded(reason)),
            };
        }
        let ending = match self
            .core
            .finalize_stage(&mut state, &admitted, &request.stage_id, closed_count)
            .await
        {
            Ok(ending) => ending,
            Err(reason) => unrecorded(reason),
        };
        answered(&request.address, request_id, ending)
    }

    async fn cancel_stage_inner(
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
        if crate::attachment_upload::old_stage(&state, &request.stage_id, request.read_version) {
            return StageResponse::Command {
                response: CommandResponse::Refused,
            };
        }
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

    async fn query_request_status_inner(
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
}

fn stage_command(verb: &switchboard_session_calls::StagedVerb) -> crate::SavedSessionCommand {
    use switchboard_session_calls::StagedVerb;
    match verb {
        StagedVerb::Attachment | StagedVerb::Auto | StagedVerb::ExplicitStart { .. } => {
            crate::SavedSessionCommand::Prompt
        }
        StagedVerb::ExplicitSteer { .. } => crate::SavedSessionCommand::Steer,
        StagedVerb::Queue => crate::SavedSessionCommand::Queue,
    }
}

impl switchboard_session_read_service::WaitingReasonPort for SessionCommandService {
    fn subscribe(
        &self,
        key: &switchboard_session_log::SessionLogKey,
    ) -> tokio::sync::watch::Receiver<Option<switchboard_session_read_service::PassingWait>> {
        self.core.waiting_updates(key).subscribe()
    }
}
