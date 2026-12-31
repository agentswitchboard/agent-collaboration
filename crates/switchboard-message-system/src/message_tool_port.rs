//! Projects outbox results and the linked delivery observation for the two message tools.
use central_link_protocol::{ReplyPayload, RequestScope, RequestStatusQuery};
use central_tool_port::{MessageFrontRefusal, MessageWriteRefusal};
use switchboard_coordination_ports::message_tools::{
    AdmittedLocalSession, DirectMessageWrite, MachineId, MessageDeliveryObservation, MessageId,
    MessageInboxPage, MessageInboxRead, MessageOperationFuture, MessageSendOutcome, MessageStatus,
    MessageSubmitRefusal, MessageToolRefusal, MessageUnitPort, MessageWriteStatus, RequestId,
    SessionRef, Timestamp,
};
use switchboard_machine_core_store::{
    LocalOutboxRefusal, OutboxCancellation, OutboxCentralRefusal, OutboxRefusal,
};
use switchboard_message_custody::{
    custody_status::CustodyRequestStatus,
    custody_submission::{Submission, SubmissionPayload, SubmitRefusal},
    custody_task::CustodyTaskHandle,
    inbox_read::{InboxRead, InboxReadError},
};
use workspace_model::{
    Caller,
    central_mail::{CentralMailAnswer, CentralMailResult, MessageDelivery, SendMessageRequest},
};

use crate::{FrontRefusal, MessageFront};

impl MessageUnitPort for MessageFront {
    fn check_available(&self) -> Result<(), MessageToolRefusal> {
        self.outbox_and_inbox().map(drop)
    }

    fn read_inbox<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        read: MessageInboxRead,
    ) -> MessageOperationFuture<'call, MessageInboxPage> {
        Box::pin(async move {
            let selection = match read {
                MessageInboxRead::Recent { limit } => InboxRead::Recent {
                    limit: usize::from(limit),
                },
                MessageInboxRead::Exact {
                    message_id,
                    machine_id,
                } => {
                    if machine_id.is_some_and(|machine| machine != caller.address().machine_id) {
                        return Ok(MessageInboxPage {
                            resolved_senders: Default::default(),
                            messages: Vec::new(),
                        });
                    }
                    InboxRead::Exact { message_id }
                }
            };
            let handle = self.outbox_and_inbox()?;
            let (messages, resolved_senders) = handle
                .read_inbox_selection(caller.clone(), selection)
                .await
                .map_err(|error| self.inbox_error(error))?
                .into_parts();
            Ok(MessageInboxPage {
                messages,
                resolved_senders,
            })
        })
    }

    fn submit<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        write: DirectMessageWrite,
    ) -> MessageOperationFuture<'call, MessageSendOutcome> {
        self.submit_direct_message(caller.address(), write, true)
    }

    fn submit_silent<'call>(
        &'call self,
        sender: &'call SessionRef,
        write: DirectMessageWrite,
    ) -> MessageOperationFuture<'call, MessageSendOutcome> {
        self.submit_direct_message(sender, write, false)
    }

    fn request_status<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        request_id: RequestId,
    ) -> MessageOperationFuture<'call, MessageWriteStatus> {
        Box::pin(async move {
            let handle = self.outbox_and_inbox()?;
            let admission = handle.reserve().await.map_err(|_| self.stopped_tool())?;
            let sender = caller.address();
            let caller = Caller::Session(sender.clone());
            let status = admission
                .request_status(
                    caller.clone(),
                    RequestStatusQuery {
                        request_id,
                        scope: RequestScope::Organization,
                    },
                )
                .resolve()
                .await;
            match status {
                CustodyRequestStatus::InOutbox { flush_at } => Ok(MessageWriteStatus::InOutbox {
                    flush_at: mark_time(flush_at.unix_millis())?,
                }),
                CustodyRequestStatus::Sent => Ok(MessageWriteStatus::InFlight),
                CustodyRequestStatus::Answered(reply) => {
                    let message_id = answered_message(reply)?;
                    let delivery = delivery_observation(
                        handle.status_clock(),
                        |deadline| {
                            handle.message_status_detail(sender, message_id.clone(), deadline)
                        },
                        |deadline| {
                            handle.message_status_before(caller, message_id.clone(), deadline)
                        },
                    )
                    .await;
                    Ok(MessageWriteStatus::Answered {
                        message_id,
                        delivery,
                    })
                }
                CustodyRequestStatus::Refused(reason) => Ok(MessageWriteStatus::Refused {
                    reason: write_refusal(reason),
                }),
                CustodyRequestStatus::Ended {
                    reason: OutboxCancellation::NotSentWithin15Minutes,
                } => Ok(MessageWriteStatus::NotSent),
                CustodyRequestStatus::Ended {
                    reason: OutboxCancellation::NotConfirmedWithin15Minutes,
                } => Ok(MessageWriteStatus::NotConfirmed),
                CustodyRequestStatus::NotFound => Ok(MessageWriteStatus::NotFound),
                CustodyRequestStatus::StatusUnavailable => {
                    self.check_available()?;
                    Ok(MessageWriteStatus::StatusUnavailable)
                }
            }
        })
    }
}

/// Both forms of the sender's status read spend the same command budget.
async fn delivery_observation(
    clock: &dyn router_clock::RuntimeClock,
    detail: impl AsyncFnOnce(
        router_clock::ClockInstant,
    ) -> switchboard_message_custody::message_waits::DetailResult,
    legacy: impl AsyncFnOnce(
        router_clock::ClockInstant,
    ) -> Result<
        Option<MessageStatus>,
        switchboard_message_custody::custody_status::MessageStatusError,
    >,
) -> MessageDeliveryObservation {
    use MessageDeliveryObservation::{Checked, Detailed, Unknown};
    use switchboard_message_custody::message_waits::DetailFailure;

    let deadline = clock
        .monotonic_now()
        .after(switchboard_message_custody::custody_link::IMMEDIATE_COMMAND_WINDOW);
    let read = async {
        match detail(deadline).await {
            Ok(reply) => match reply.detail {
                Some(detail)
                    if detail.wait.is_some()
                        && matches!(detail.status, MessageStatus::Delivered { .. }) =>
                {
                    Detailed(detail)
                }
                Some(detail) => Checked(detail.status),
                None => Checked(MessageStatus::NotFound {}),
            },
            Err(DetailFailure::Unsupported) if clock.monotonic_now() < deadline => {
                match legacy(deadline).await {
                    Ok(status) => Checked(status.unwrap_or(MessageStatus::NotFound {})),
                    Err(_) => Unknown,
                }
            }
            Err(DetailFailure::Unavailable | DetailFailure::Unsupported) => Unknown,
        }
    };
    router_clock::timeout_at(clock, deadline, read)
        .await
        .unwrap_or(Unknown)
}

impl MessageFront {
    fn submit_direct_message<'call>(
        &'call self,
        sender: &'call SessionRef,
        write: DirectMessageWrite,
        notify_sender: bool,
    ) -> MessageOperationFuture<'call, MessageSendOutcome> {
        Box::pin(async move {
            let handle = self.outbox_and_inbox()?;
            let admission = handle.reserve().await.map_err(|_| self.stopped_tool())?;
            let message = SendMessageRequest {
                to: write.to,
                body: write.body,
                delivery: MessageDelivery::Auto,
                reply_to: None,
            };
            let payload = if notify_sender {
                SubmissionPayload::SendMessage {
                    request: write.request_id.clone(),
                    message,
                }
            } else {
                SubmissionPayload::SilentSendMessage {
                    request: write.request_id.clone(),
                    message,
                }
            };
            let result = admission
                .submit(Caller::Session(sender.clone()), payload)
                .resolve()
                .await;
            match result {
                Submission::InOutbox(receipt) => Ok(MessageSendOutcome::InOutbox {
                    request_id: receipt.id,
                    flush_at: mark_time(receipt.flush_at.unix_millis())?,
                }),
                Submission::Answered(reply) => Ok(MessageSendOutcome::Answered {
                    request_id: write.request_id,
                    message_id: answered_message(reply)?,
                }),
                Submission::Uncertain { request, .. } => Ok(MessageSendOutcome::Uncertain {
                    request_id: request,
                }),
                Submission::Refused(reason) => {
                    if matches!(reason, SubmitRefusal::OutboxUnavailable) {
                        self.check_available()?;
                    }
                    Err(MessageToolRefusal::Submission(submit_refusal(reason)))
                }
                Submission::ReadAnswerLost => Err(MessageToolRefusal::ReadAnswerLost),
            }
        })
    }

    fn inbox_error(&self, error: InboxReadError) -> MessageToolRefusal {
        match error {
            InboxReadError::Closed => self.stopped_tool(),
            InboxReadError::Inbox(_) => MessageToolRefusal::InboxUnavailable,
        }
    }

    /// Returns the Fleet identity from the same generation that owns the tool queue.
    pub fn available_machine(&self) -> Result<MachineId, MessageToolRefusal> {
        self.forwarding_machine()
            .map_err(|reason| MessageToolRefusal::Front(front_refusal(reason)))
    }

    fn outbox_and_inbox(&self) -> Result<CustodyTaskHandle, MessageToolRefusal> {
        self.custody()
            .map_err(|reason| MessageToolRefusal::Front(front_refusal(reason)))
    }

    fn stopped_tool(&self) -> MessageToolRefusal {
        self.outbox_and_inbox()
            .err()
            .unwrap_or(MessageToolRefusal::Front(MessageFrontRefusal::ShuttingDown))
    }
}

fn mark_time(millis: i64) -> Result<Timestamp, MessageToolRefusal> {
    Timestamp::from_timestamp_millis(millis).ok_or(MessageToolRefusal::UnexpectedReply)
}

fn answered_message(reply: ReplyPayload) -> Result<MessageId, MessageToolRefusal> {
    match reply {
        ReplyPayload::Mail(CentralMailResult::Done(CentralMailAnswer::Queued { message_id })) => {
            Ok(message_id)
        }
        ReplyPayload::Mail(CentralMailResult::Refused(reason)) => Err(
            MessageToolRefusal::Recorded(MessageWriteRefusal::CentralMail(reason)),
        ),
        ReplyPayload::Workspace(_) | ReplyPayload::Mail(_) => {
            Err(MessageToolRefusal::UnexpectedReply)
        }
    }
}

pub(crate) fn front_refusal(reason: FrontRefusal) -> MessageFrontRefusal {
    match reason {
        FrontRefusal::CouldNotStart => MessageFrontRefusal::CouldNotStart,
        FrontRefusal::AwaitingFirstRead => MessageFrontRefusal::AwaitingFirstRead,
        FrontRefusal::NotEnrolled => MessageFrontRefusal::NotEnrolled,
        FrontRefusal::EnrollmentEnded => MessageFrontRefusal::EnrollmentEnded,
        FrontRefusal::MetadataUnreadable => MessageFrontRefusal::MetadataUnreadable,
        FrontRefusal::Starting => MessageFrontRefusal::Starting,
        FrontRefusal::Restarting => MessageFrontRefusal::Restarting,
        FrontRefusal::EnrollmentMismatch => MessageFrontRefusal::EnrollmentMismatch,
        FrontRefusal::ShuttingDown => MessageFrontRefusal::ShuttingDown,
    }
}

fn submit_refusal(reason: SubmitRefusal) -> MessageSubmitRefusal {
    match reason {
        SubmitRefusal::LinkBusy => MessageSubmitRefusal::LinkBusy,
        SubmitRefusal::SendWindowElapsed => MessageSubmitRefusal::SendWindowElapsed,
        SubmitRefusal::RunNotRegistered => MessageSubmitRefusal::RunNotRegistered,
        SubmitRefusal::InvalidFrame => MessageSubmitRefusal::InvalidRequest,
        SubmitRefusal::CentralUnavailable => MessageSubmitRefusal::CentralUnavailable,
        SubmitRefusal::SessionNotAdmitted => MessageSubmitRefusal::SessionNotAdmitted,
        SubmitRefusal::OutboxUnavailable => MessageSubmitRefusal::OutboxUnavailable,
        SubmitRefusal::RequestIdConflict => MessageSubmitRefusal::RequestIdConflict,
        SubmitRefusal::UnstampedMessageRequired => MessageSubmitRefusal::UnstampedMessageRequired,
        SubmitRefusal::TooLargeToSend => MessageSubmitRefusal::TooLargeToSend,
        SubmitRefusal::InvalidSendTime => MessageSubmitRefusal::InvalidSendTime,
        SubmitRefusal::UnmeasurableWrite(_) => MessageSubmitRefusal::UnmeasurableWrite,
        SubmitRefusal::InvalidRequest(_) => MessageSubmitRefusal::InvalidRequest,
    }
}

pub(crate) fn write_refusal(reason: OutboxRefusal) -> MessageWriteRefusal {
    match reason {
        OutboxRefusal::Local(LocalOutboxRefusal::RequestIdConflict) => {
            MessageWriteRefusal::RequestIdConflict
        }
        OutboxRefusal::Central(OutboxCentralRefusal::Workspace(reason)) => {
            MessageWriteRefusal::CentralWorkspace(reason)
        }
        OutboxRefusal::Central(OutboxCentralRefusal::Mail(reason)) => {
            MessageWriteRefusal::CentralMail(reason)
        }
    }
}

#[cfg(test)]
#[path = "message_tool_port_test.rs"]
mod tests;
