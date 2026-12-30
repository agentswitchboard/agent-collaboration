//! Private exhaustive frame downgrade rules from `MacVocabulary::CURRENT` to
//! older Mac vocabularies (`v0`, etc.).

#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

#[path = "mac_vocabulary_downgrade_v5.rs"]
mod below_five;
#[path = "mac_vocabulary_downgrade_v7.rs"]
mod below_seven;
#[path = "mac_vocabulary_downgrade_v4.rs"]
mod below_still_waiting;
#[path = "mac_vocabulary_downgrade_v2.rs"]
mod below_two;

use fleet_rpc::Envelope;
use workspace_model::{
    WorkspaceAnswer, WorkspaceReply, WorkspaceResult,
    central_mail::{
        CentralMailRefusal, CentralMailResult, MessageBody, MessageOutcome, MessageRefusal,
        MessageStatus,
    },
    s4a_wake_wire::{
        FirstFireReply, FirstFireResult, WakeAnswer, WakeCommandReply, WakeErrorCode,
        WakeOperationError, WakeOperationStatus, WakeResult,
    },
    s4b_schedule_wire::{
        MissedReason, ScheduleAnswer, ScheduleCommandReply, ScheduleErrorCode,
        ScheduleOperationError, ScheduleResult,
    },
};

use super::MacVocabulary;
use crate::{
    CentralCallReply, DataFrame, DeliveryMessage, LinkFrame, ReplyPayload, RequestRefusal,
    RequestStatusAnswer, TypedCallResult, message_wait_rpc::MessageStatusDetailReply,
};

pub(super) fn adapt_link_frame(frame: &LinkFrame, vocabulary: MacVocabulary) -> Option<LinkFrame> {
    adapt_link_frame_for_number(frame, vocabulary.number())
}

pub(super) fn adapt_link_frame_for_number(frame: &LinkFrame, vocabulary: u16) -> Option<LinkFrame> {
    match frame {
        LinkFrame::Ping | LinkFrame::Pong => None,
        LinkFrame::Data(data) => adapt_data_frame_for_number(data, vocabulary).map(LinkFrame::Data),
    }
}

fn adapt_data_frame_for_number(frame: &DataFrame, vocabulary: u16) -> Option<DataFrame> {
    let mut adapted: Option<DataFrame> = None;
    // Vocabulary steps stand in descending number order, each keyed by a fixed
    // number rather than `MacVocabulary::CURRENT` so a bump never downgrades
    // newer Macs. The step below 3 runs before these, in `adapt_for_reader`,
    // because it can refuse a call; it touches none of the frames changed here.
    if vocabulary < 7 {
        adapted = below_seven::adapt(frame);
    }
    if vocabulary < 6
        && let Some(next) = below_five::adapt(adapted.as_ref().unwrap_or(frame), vocabulary)
    {
        adapted = Some(next);
    }
    if vocabulary < below_still_waiting::STILL_WAITING_VOCABULARY {
        let current = adapted.as_ref().unwrap_or(frame);
        if let Some(next) = below_still_waiting::adapt_data_frame_below_still_waiting(current) {
            adapted = Some(next);
        }
    }
    if vocabulary < 2 {
        let current = adapted.as_ref().unwrap_or(frame);
        if let Some(next) = below_two::adapt_data_frame_below_2(current) {
            adapted = Some(next);
        }
    }
    if vocabulary < 1 {
        let current = adapted.as_ref().unwrap_or(frame);
        if let Some(next) = adapt_data_frame_below_1(current) {
            adapted = Some(next);
        }
    }
    adapted
}

fn adapt_data_frame_below_1(frame: &DataFrame) -> Option<DataFrame> {
    match frame {
        DataFrame::Reply {
            correlation_id,
            result,
        } => downgrade_reply_payload_v0(result).map(|result| DataFrame::Reply {
            correlation_id: correlation_id.clone(),
            result: Box::new(result),
        }),
        DataFrame::RequestStatusReply {
            correlation_id,
            result,
        } => downgrade_request_status_v0(result).map(|result| DataFrame::RequestStatusReply {
            correlation_id: correlation_id.clone(),
            result: Box::new(result),
        }),
        DataFrame::Deliver {
            message,
            sender,
            time_left,
            target_generation,
        } => downgrade_delivery_message_v0(message).map(|message| DataFrame::Deliver {
            message: Box::new(message),
            sender: sender.clone(),
            time_left: *time_left,
            target_generation: *target_generation,
        }),
        DataFrame::CentralCallReply {
            correlation_id,
            result,
        } => downgrade_central_call_result_v0(result).map(|result| DataFrame::CentralCallReply {
            correlation_id: correlation_id.clone(),
            result: Box::new(result),
        }),
        DataFrame::Welcome { .. }
        | DataFrame::ReceiptResults { .. }
        | DataFrame::CallMac { .. }
        | DataFrame::MachineTokenRenewal { .. }
        | DataFrame::TicketAuthorityRefused(_)
        | DataFrame::RevocationSyncChunk(_)
        | DataFrame::RevocationPush(_)
        | DataFrame::RevocationSyncReady(_)
        | DataFrame::MacCapabilities(_)
        | DataFrame::Request { .. }
        | DataFrame::Batch { .. }
        | DataFrame::RequestStatus { .. }
        | DataFrame::Receipts { .. }
        | DataFrame::CallCentral { .. }
        | DataFrame::MacCallReply { .. }
        | DataFrame::RenewMachineToken { .. }
        | DataFrame::SubscribeChanges { .. }
        | DataFrame::ChangesSubscribed { .. }
        | DataFrame::CentralChanged { .. }
        | DataFrame::SubscribeTicketAuthority(_) => None,
    }
}

fn downgrade_reply_payload_v0(payload: &ReplyPayload) -> Option<ReplyPayload> {
    match payload {
        ReplyPayload::Mail(result) => downgrade_mail_result_v0(result).map(ReplyPayload::Mail),
        ReplyPayload::Workspace(reply) => {
            downgrade_workspace_reply_v0(reply).map(ReplyPayload::Workspace)
        }
    }
}

fn downgrade_mail_result_v0(result: &CentralMailResult) -> Option<CentralMailResult> {
    match result {
        CentralMailResult::Refused(refusal) => {
            downgrade_mail_refusal_v0(refusal).map(CentralMailResult::Refused)
        }
        CentralMailResult::Done(_)
        | CentralMailResult::Conflict
        | CentralMailResult::OutcomeUnknown
        | CentralMailResult::CentralUnavailable => None,
    }
}

fn downgrade_mail_refusal_v0(refusal: &CentralMailRefusal) -> Option<CentralMailRefusal> {
    match refusal {
        CentralMailRefusal::RecipientSessionClosed { target } => {
            Some(CentralMailRefusal::UnknownSession {
                target: target.clone(),
            })
        }
        CentralMailRefusal::NotSession
        | CentralMailRefusal::TimeOutOfRange { .. }
        | CentralMailRefusal::TimingViolation { .. }
        | CentralMailRefusal::Workspace(_)
        | CentralMailRefusal::UnknownSession { .. }
        | CentralMailRefusal::RecipientSessionEnded { .. }
        | CentralMailRefusal::NoOccurrence
        | CentralMailRefusal::InvalidInput { .. }
        | CentralMailRefusal::WakeNotFound { .. }
        | CentralMailRefusal::WakeAlreadyFired { .. }
        | CentralMailRefusal::AutomationNotFound { .. }
        | CentralMailRefusal::AutomationAlreadyDone { .. } => None,
    }
}

fn downgrade_workspace_reply_v0(reply: &WorkspaceReply) -> Option<WorkspaceReply> {
    let WorkspaceResult::Done(WorkspaceAnswer::MessageStatus { status }) = &reply.result else {
        return None;
    };
    let downgraded = downgrade_message_status_v0(*status)?;
    Some(WorkspaceReply {
        result: WorkspaceResult::Done(WorkspaceAnswer::MessageStatus { status: downgraded }),
        actors: reply.actors.clone(),
    })
}

fn downgrade_request_status_v0(answer: &RequestStatusAnswer) -> Option<RequestStatusAnswer> {
    match answer {
        RequestStatusAnswer::Answered(payload) => {
            downgrade_reply_payload_v0(payload).map(RequestStatusAnswer::Answered)
        }
        RequestStatusAnswer::Refused(RequestRefusal::Mail(refusal)) => {
            downgrade_mail_refusal_v0(refusal)
                .map(|refusal| RequestStatusAnswer::Refused(RequestRefusal::Mail(refusal)))
        }
        RequestStatusAnswer::Refused(RequestRefusal::Workspace(_))
        | RequestStatusAnswer::NotFound
        | RequestStatusAnswer::CentralUnavailable {} => None,
    }
}

fn downgrade_delivery_message_v0(message: &DeliveryMessage) -> Option<DeliveryMessage> {
    match message {
        DeliveryMessage::Direct(_) => None,
        DeliveryMessage::System(record) => match &record.body {
            MessageBody::DeliveryOutcome {
                message_id,
                request_id,
                outcome: MessageOutcome::Refused { reason },
            } => {
                let reason = downgrade_message_refusal_v0(*reason)?;
                let mut updated = record.clone();
                updated.body = MessageBody::DeliveryOutcome {
                    message_id: message_id.clone(),
                    request_id: request_id.clone(),
                    outcome: MessageOutcome::Refused { reason },
                };
                Some(DeliveryMessage::System(updated))
            }
            MessageBody::DeliveryOutcome {
                outcome:
                    MessageOutcome::DeliveryNotConfirmed
                    | MessageOutcome::DeliveredSeenNotConfirmed { .. }
                    | MessageOutcome::StillWaiting { .. },
                ..
            }
            | MessageBody::Direct { .. }
            | MessageBody::Notice { .. }
            | MessageBody::Wake { .. }
            | MessageBody::Automation { .. } => None,
        },
    }
}

fn downgrade_message_status_v0(status: MessageStatus) -> Option<MessageStatus> {
    match status {
        MessageStatus::Refused { reason } => {
            downgrade_message_refusal_v0(reason).map(|reason| MessageStatus::Refused { reason })
        }
        MessageStatus::Sent { .. }
        | MessageStatus::Delivered { .. }
        | MessageStatus::Seen { .. }
        | MessageStatus::NotFound {} => None,
    }
}

fn downgrade_message_refusal_v0(reason: MessageRefusal) -> Option<MessageRefusal> {
    match reason {
        MessageRefusal::SessionClosed => Some(MessageRefusal::UnknownSession),
        MessageRefusal::UnknownSession
        | MessageRefusal::AmbiguousSession
        | MessageRefusal::CannotSteer => None,
    }
}

fn downgrade_central_call_result_v0(
    result: &TypedCallResult<CentralCallReply>,
) -> Option<TypedCallResult<CentralCallReply>> {
    match result {
        TypedCallResult::Refused { .. } => None,
        TypedCallResult::Answered { reply } => match reply {
            // An answer goes only to the Mac that made the call, so never replace a
            // call reply with a refusal. None of the five v1 closed-session words
            // appear inside CloseSession, ReopenSession, or ListClosedMachineSessions
            // (including AlreadyEnded / SessionEnded settlement and listed rows).
            CentralCallReply::CloseSession(_)
            | CentralCallReply::ReopenSession(_)
            | CentralCallReply::ListClosedMachineSessions(_) => None,
            CentralCallReply::MessageStatusDetail(envelope) => {
                let detail = envelope.body.detail?;
                let status = downgrade_message_status_v0(detail.status)?;
                let mut updated_detail = detail;
                updated_detail.status = status;
                Some(TypedCallResult::Answered {
                    reply: CentralCallReply::MessageStatusDetail(Envelope {
                        target: envelope.target.clone(),
                        body: MessageStatusDetailReply {
                            detail: Some(updated_detail),
                        },
                    }),
                })
            }
            CentralCallReply::WakeCommand(envelope) => {
                downgrade_wake_result_v0(&envelope.body.result).map(|result| {
                    TypedCallResult::Answered {
                        reply: CentralCallReply::WakeCommand(Envelope {
                            target: envelope.target.clone(),
                            body: WakeCommandReply {
                                subject: envelope.body.subject.clone(),
                                result,
                            },
                        }),
                    }
                })
            }
            CentralCallReply::WaitWakeFirstFire(envelope) => {
                downgrade_first_fire_result_v0(&envelope.body.result).map(|result| {
                    TypedCallResult::Answered {
                        reply: CentralCallReply::WaitWakeFirstFire(Envelope {
                            target: envelope.target.clone(),
                            body: FirstFireReply {
                                wait_id: envelope.body.wait_id.clone(),
                                wake_id: envelope.body.wake_id.clone(),
                                after_cursor: envelope.body.after_cursor.clone(),
                                result,
                            },
                        }),
                    }
                })
            }
            CentralCallReply::ScheduleCommand(envelope) => {
                downgrade_schedule_result_v0(&envelope.body.result).map(|result| {
                    TypedCallResult::Answered {
                        reply: CentralCallReply::ScheduleCommand(Envelope {
                            target: envelope.target.clone(),
                            body: ScheduleCommandReply {
                                subject: envelope.body.subject.clone(),
                                result,
                            },
                        }),
                    }
                })
            }
            // Existing v0 Mac replies and person-only replies are unchanged.
            CentralCallReply::RegisterRun(_)
            | CentralCallReply::Raise(_)
            | CentralCallReply::Stop(_)
            | CentralCallReply::ListApprovalsForSession(_)
            | CentralCallReply::ReadApprovalForSession(_)
            | CentralCallReply::DecideApprovalAsSession(_)
            | CentralCallReply::PassOnApproval(_)
            | CentralCallReply::ReadMachineWorkspaces(_)
            | CentralCallReply::CheckSessionStartEligibility(_)
            | CentralCallReply::RegisterFleetSession(_)
            | CentralCallReply::EndFleetSession(_)
            | CentralCallReply::EndedSessionsSince(_)
            | CentralCallReply::UpdateSessionTitle(_)
            | CentralCallReply::ListWorkspaceSessions(_)
            | CentralCallReply::ControlRemoteSession(_)
            | CentralCallReply::ReadMachineSessionControlState(_)
            | CentralCallReply::StageRemotePromptPart(_)
            | CentralCallReply::PromptRemoteSession(_)
            | CentralCallReply::ReadRemotePromptPart(_)
            | CentralCallReply::ReportRemotePromptOutcome(_)
            | CentralCallReply::CreateSession(_)
            | CentralCallReply::ReattachSession(_)
            | CentralCallReply::ReportMessageWaits(_)
            | CentralCallReply::ReportScheduleRunOutcome(_)
            | CentralCallReply::KeepWarmCommand(_)
            | CentralCallReply::SessionActionApproval(_)
            | CentralCallReply::ListOrganizationWorkspaces(_)
            | CentralCallReply::CreateOrganizationWorkspace(_)
            | CentralCallReply::LookupOrganizationWorkspace(_)
            | CentralCallReply::OrganizationTicketSigningKeys(_)
            | CentralCallReply::ReadOrganizationChangeRecords(_)
            | CentralCallReply::RevokeOrganizationMachineEnrollment(_)
            | CentralCallReply::EngineRepair(_)
            | CentralCallReply::ListOrganizationMachines(_)
            | CentralCallReply::SetMachineWorkspaceAllowance(_)
            | CentralCallReply::ListPersonApprovals(_)
            | CentralCallReply::ReadPersonApproval(_)
            | CentralCallReply::DecidePersonApproval(_)
            | CentralCallReply::RecordOwnerDecision(_)
            | CentralCallReply::WorkspaceCollaboration(_)
            | CentralCallReply::WorkspaceBot(_)
            | CentralCallReply::WorkspaceMembership(_)
            | CentralCallReply::WorkspaceJoinRequest(_)
            | CentralCallReply::UpdateOrgWorkspaceSettings(_)
            | CentralCallReply::PersonSessionApproval(_)
            | CentralCallReply::PersonListSchedules(_)
            | CentralCallReply::PersonDisableSchedule(_)
            | CentralCallReply::PersonEnableSchedule(_)
            | CentralCallReply::PersonListRetiredWakes(_)
            | CentralCallReply::PersonRetryWakeDelivery(_)
            | CentralCallReply::PersonDiscardWakeDelivery(_)
            | CentralCallReply::PersonDeleteWorkLogText(_)
            | CentralCallReply::PersonCloseSession(_)
            | CentralCallReply::PersonReopenSession(_)
            | CentralCallReply::ListPersonSessions(_)
            | CentralCallReply::IssueMachineCapabilityTicket(_)
            | CentralCallReply::ListWorkspaceThreads(_)
            | CentralCallReply::ListThreadPosts(_)
            | CentralCallReply::PostToThread(_)
            | CentralCallReply::FetchPersonInbox(_)
            | CentralCallReply::SendPersonDirectNudge(_)
            | CentralCallReply::AuthorizeSessionReattachment(_)
            | CentralCallReply::McpPerson(_) => None,
        },
    }
}

fn downgrade_wake_result_v0(result: &WakeResult) -> Option<WakeResult> {
    match result {
        WakeResult::Failed(error) => downgrade_wake_error_v0(error).map(WakeResult::Failed),
        WakeResult::Answered(answer) => downgrade_wake_answer_v0(answer).map(WakeResult::Answered),
    }
}

fn downgrade_wake_answer_v0(answer: &WakeAnswer) -> Option<WakeAnswer> {
    match answer {
        WakeAnswer::OperationShown {
            operation_id,
            status,
        } => downgrade_wake_operation_status_v0(status).map(|status| WakeAnswer::OperationShown {
            operation_id: operation_id.clone(),
            status,
        }),
        WakeAnswer::Created { .. }
        | WakeAnswer::Listed { .. }
        | WakeAnswer::Shown { .. }
        | WakeAnswer::Cancelled { .. }
        | WakeAnswer::Paused { .. }
        | WakeAnswer::Resumed { .. }
        | WakeAnswer::Finished { .. }
        | WakeAnswer::DeliveriesListed { .. }
        | WakeAnswer::DeliveryShown { .. }
        | WakeAnswer::DeliveryReconciled(_)
        | WakeAnswer::DeliveryRetryScheduled { .. }
        | WakeAnswer::RetiredDeliveryDiscarded { .. }
        | WakeAnswer::DeliveryDiscarded { .. } => None,
    }
}

fn downgrade_wake_operation_status_v0(status: &WakeOperationStatus) -> Option<WakeOperationStatus> {
    match status {
        WakeOperationStatus::Failed { error } => {
            downgrade_wake_error_v0(error).map(|error| WakeOperationStatus::Failed {
                error: Box::new(error),
            })
        }
        WakeOperationStatus::Applied { answer } => {
            downgrade_wake_answer_v0(answer).map(|answer| WakeOperationStatus::Applied {
                answer: Box::new(answer),
            })
        }
        WakeOperationStatus::InProgress { .. }
        | WakeOperationStatus::Uncertain { .. }
        | WakeOperationStatus::NotFound {} => None,
    }
}

fn downgrade_first_fire_result_v0(result: &FirstFireResult) -> Option<FirstFireResult> {
    match result {
        FirstFireResult::Failed(error) => {
            downgrade_wake_error_v0(error).map(FirstFireResult::Failed)
        }
        FirstFireResult::Answered(_) => None,
    }
}

fn downgrade_wake_error_v0(error: &WakeOperationError) -> Option<WakeOperationError> {
    let code = downgrade_wake_error_code_v0(error.code)?;
    let mut updated = error.clone();
    updated.code = code;
    Some(updated)
}

fn downgrade_wake_error_code_v0(code: WakeErrorCode) -> Option<WakeErrorCode> {
    match code {
        WakeErrorCode::RecipientSessionClosed => Some(WakeErrorCode::RecipientSessionMissing),
        WakeErrorCode::InvalidField
        | WakeErrorCode::TimingOffGrid
        | WakeErrorCode::TimingBeyondSevenDays
        | WakeErrorCode::TimingNotInFuture
        | WakeErrorCode::TimeOutOfRange
        | WakeErrorCode::ExpiryRequired
        | WakeErrorCode::LifetimeTooLong
        | WakeErrorCode::NoOccurrence
        | WakeErrorCode::WakeExists
        | WakeErrorCode::NotAuthorized
        | WakeErrorCode::WakeNotFound
        | WakeErrorCode::RecipientSessionMissing
        | WakeErrorCode::RecipientSessionEnded
        | WakeErrorCode::DeliveryNotFound
        | WakeErrorCode::OperationNotFound
        | WakeErrorCode::InvalidState
        | WakeErrorCode::ChangeMoved
        | WakeErrorCode::OperationIdReused
        | WakeErrorCode::DeliverySuperseded
        | WakeErrorCode::DeliveryAlreadyOpen
        | WakeErrorCode::WakeExpired
        | WakeErrorCode::WaitLimitReached
        | WakeErrorCode::CentralUnavailable
        | WakeErrorCode::PartlyApplied
        | WakeErrorCode::OutcomeUnknown => None,
    }
}

fn downgrade_schedule_result_v0(result: &ScheduleResult) -> Option<ScheduleResult> {
    match result {
        ScheduleResult::Failed(error) => {
            downgrade_schedule_error_v0(error).map(ScheduleResult::Failed)
        }
        ScheduleResult::Answered(answer) => {
            downgrade_schedule_answer_v0(answer).map(ScheduleResult::Answered)
        }
    }
}

fn downgrade_schedule_error_v0(error: &ScheduleOperationError) -> Option<ScheduleOperationError> {
    let code = downgrade_schedule_error_code_v0(error.code)?;
    let mut updated = error.clone();
    updated.code = code;
    Some(updated)
}

fn downgrade_schedule_error_code_v0(code: ScheduleErrorCode) -> Option<ScheduleErrorCode> {
    match code {
        ScheduleErrorCode::RecipientSessionClosed => Some(ScheduleErrorCode::InvalidField),
        ScheduleErrorCode::InvalidField
        | ScheduleErrorCode::InvalidTiming
        | ScheduleErrorCode::TimeOutOfRange
        | ScheduleErrorCode::NoOccurrence
        | ScheduleErrorCode::ThreadOwnedByAnotherSchedule
        | ScheduleErrorCode::ThreadAlreadyScheduled
        | ScheduleErrorCode::UnauthorizedActor
        | ScheduleErrorCode::ScheduleNotFound
        | ScheduleErrorCode::RunNotFound
        | ScheduleErrorCode::ScheduleFinished
        | ScheduleErrorCode::OperationIdReused
        | ScheduleErrorCode::CentralUnavailable
        | ScheduleErrorCode::PartlyApplied
        | ScheduleErrorCode::OutcomeUnknown => None,
    }
}

fn downgrade_schedule_answer_v0(answer: &ScheduleAnswer) -> Option<ScheduleAnswer> {
    match answer {
        ScheduleAnswer::RunsListed {
            limit,
            after_run_id,
            runs,
            next_after_run_id,
        } => {
            let needs_downgrade = runs.iter().any(|run| {
                run.missed_reason()
                    .and_then(downgrade_missed_reason_v0)
                    .is_some()
            });
            if !needs_downgrade {
                return None;
            }
            let runs = runs
                .iter()
                .cloned()
                .map(|run| {
                    run.map_missed_reason(|reason| {
                        downgrade_missed_reason_v0(reason).unwrap_or(reason)
                    })
                })
                .collect();
            Some(ScheduleAnswer::RunsListed {
                limit: *limit,
                after_run_id: after_run_id.clone(),
                runs,
                next_after_run_id: next_after_run_id.clone(),
            })
        }
        ScheduleAnswer::RunShown {
            run,
            frozen_instruction,
        } => {
            let downgraded = downgrade_missed_reason_v0(run.missed_reason()?)?;
            Some(ScheduleAnswer::RunShown {
                run: Box::new(run.as_ref().clone().map_missed_reason(|_| downgraded)),
                frozen_instruction: frozen_instruction.clone(),
            })
        }
        ScheduleAnswer::Created { .. }
        | ScheduleAnswer::Listed { .. }
        | ScheduleAnswer::Shown { .. }
        | ScheduleAnswer::InstructionUpdated { .. }
        | ScheduleAnswer::TimeoutUpdated { .. }
        | ScheduleAnswer::Disabled { .. }
        | ScheduleAnswer::Enabled { .. } => None,
    }
}

fn downgrade_missed_reason_v0(reason: MissedReason) -> Option<MissedReason> {
    match reason {
        MissedReason::SessionClosed => Some(MissedReason::SessionGone),
        MissedReason::CentralBusy
        | MissedReason::MacOffline
        | MissedReason::InternalFault
        | MissedReason::SessionBusy
        | MissedReason::SessionBlocked
        | MissedReason::SessionGone
        | MissedReason::PreviousRunStillRunning
        | MissedReason::RetryWindowExpired => None,
    }
}
