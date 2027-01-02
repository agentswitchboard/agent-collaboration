//! All command replies cross this boundary, including early exits and saved answers.
use super::{
    AppendStagePieceRequest, BeginStageRequest, BodyRangeRequest, BodyRangeResponse,
    CancelStageRequest, CommandAction, CommandEnding, CommandRequest, CommandResponse,
    FinalizeStageRequest, RequestStatusRequest, RequestStatusResponse, SessionCommandPort,
    SessionCommandService, StageResponse, VerifiedReadPrincipal,
};
use switchboard_session_calls::session_account as account;
use switchboard_session_calls::{
    PulledBackPart, QueueChange, ReadContractVersion as Version, RequestStatusOutcome,
};

fn command_reply(version: Version, mut reply: CommandResponse) -> CommandResponse {
    use CommandEnding as End;
    if version == Version::V1
        && let CommandResponse::Answered { ending, .. } = &mut reply
    {
        match ending {
            End::CompactionStarted { .. }
            | End::Closed { .. }
            | End::Reopened { .. }
            | End::Archived { .. } => return CommandResponse::Refused,
            End::Refused { reason, .. } => {
                let Some(known) = reason.for_v1_command() else {
                    return CommandResponse::Refused;
                };
                *reason = known;
            }
            End::QueueChanged {
                change: QueueChange::PulledBack { parts },
                ..
            } => {
                parts.retain(|part| !matches!(part, PulledBackPart::Attachment { .. }));
            }
            End::Received { .. }
            | End::Queued { .. }
            | End::Started { .. }
            | End::Steered { .. }
            | End::MayHaveHappened { .. }
            | End::StopRequested { .. }
            | End::StopRequestedRecordingUnavailable { .. }
            | End::QueueChanged { .. }
            | End::BeingDelivered { .. }
            | End::AlreadyPlaced { .. }
            | End::Renamed { .. }
            | End::Forked { .. } => {}
        }
    }
    reply
}

fn stage_reply(version: Version, reply: StageResponse) -> StageResponse {
    match reply {
        StageResponse::Command { response } => StageResponse::Command {
            response: command_reply(version, response),
        },
        other => other,
    }
}

fn status_reply(version: Version, mut reply: RequestStatusResponse) -> RequestStatusResponse {
    use switchboard_session_payloads::WaitingReason;
    if version == Version::V2
        && let RequestStatusResponse::Answered {
            outcome:
                RequestStatusOutcome::OnRecord {
                    waiting_reason: Some(reason),
                    ..
                },
            ..
        } = &mut reply
        && *reason == WaitingReason::AccountSwitching
    {
        *reason = WaitingReason::StopSettling;
    }
    if version == Version::V1
        && let RequestStatusResponse::Answered {
            outcome:
                RequestStatusOutcome::OnRecord {
                    refusal,
                    waiting_reason,
                    ..
                },
            ..
        } = &mut reply
    {
        *waiting_reason = None;
        if refusal.is_some_and(|reason| !reason.known_to_v1()) {
            *refusal = None;
        }
    }
    reply
}

impl SessionCommandPort for SessionCommandService {
    async fn account_options(
        &self,
        principal: &VerifiedReadPrincipal,
        request: account::SessionAccountOptionsRequest,
    ) -> switchboard_session_ports::GuardedReply<account::SessionAccountOptionsResponse> {
        self.admit_account_options(principal, request).await
    }

    async fn switch_account(
        &self,
        principal: &VerifiedReadPrincipal,
        request: account::SessionAccountSwitchRequest,
    ) -> switchboard_session_ports::GuardedReply<account::SessionAccountSwitchResponse> {
        self.admit_switch_account(principal, request).await
    }

    async fn submit_command(
        &self,
        principal: &VerifiedReadPrincipal,
        request: CommandRequest,
    ) -> CommandResponse {
        if request.read_version == Version::V1
            && let CommandAction::AutoPrompt { parts, .. }
            | CommandAction::ExplicitStart { parts, .. }
            | CommandAction::ExplicitSteer { parts, .. }
            | CommandAction::QueuePrompt { parts, .. } = &request.action
            && parts
                .iter()
                .any(|p| matches!(p, switchboard_session_calls::PromptPart::Attachment { .. }))
        {
            return CommandResponse::Refused;
        }
        if request.read_version == Version::V1
            && matches!(
                request.action,
                CommandAction::CompactSession
                    | CommandAction::CloseSession
                    | CommandAction::ReopenSession
                    | CommandAction::ArchiveSession
            )
        {
            return CommandResponse::Refused;
        }
        command_reply(
            request.read_version,
            self.submit_command_inner(principal, request).await,
        )
    }
    async fn begin_stage(
        &self,
        principal: &VerifiedReadPrincipal,
        request: BeginStageRequest,
    ) -> StageResponse {
        stage_reply(
            request.read_version,
            self.begin_stage_inner(principal, request).await,
        )
    }
    async fn append_stage_piece(
        &self,
        principal: &VerifiedReadPrincipal,
        request: AppendStagePieceRequest,
    ) -> StageResponse {
        stage_reply(
            request.read_version,
            self.append_stage_piece_inner(principal, request).await,
        )
    }
    async fn finalize_stage(
        &self,
        principal: &VerifiedReadPrincipal,
        request: FinalizeStageRequest,
    ) -> CommandResponse {
        command_reply(
            request.read_version,
            self.finalize_stage_inner(principal, request).await,
        )
    }
    async fn cancel_stage(
        &self,
        principal: &VerifiedReadPrincipal,
        request: CancelStageRequest,
    ) -> StageResponse {
        stage_reply(
            request.read_version,
            self.cancel_stage_inner(principal, request).await,
        )
    }
    async fn query_request_status(
        &self,
        principal: &VerifiedReadPrincipal,
        request: RequestStatusRequest,
    ) -> RequestStatusResponse {
        status_reply(
            request.read_version,
            self.query_request_status_inner(principal, request).await,
        )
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

#[cfg(test)]
#[path = "command_reply_boundary_test.rs"]
mod tests;
