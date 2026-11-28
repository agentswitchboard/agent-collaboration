//! Projects custody's account of the caller's own writes into the Central port's public types:
//! one write's status, and the thread posts the outbox still holds.
//!
//! The outbox row's lifecycle is `OutboxRowMachine`'s; this module only names each of its
//! states in the port's words and adds no state of its own.
use collaboration_protocol::outgoing_write_tools::{
    PendingPostState, PendingThreadPost, RequestEndReason, RequestStatus, Timestamp,
};
use switchboard_machine_core_store::{
    OutboxAccepted, OutboxCancellation, OutboxWriteTarget, PendingWrite, PendingWriteState,
};
use switchboard_message_custody::custody_status::CustodyRequestStatus;

use crate::message_tool_port::write_refusal;

/// Custody's status in the port's words. A mark that cannot be shown as a time reads as an
/// unreadable status, never as a different state.
pub(crate) fn request_status(status: CustodyRequestStatus) -> RequestStatus {
    match status {
        CustodyRequestStatus::InOutbox { flush_at } => {
            Timestamp::from_timestamp_millis(flush_at.unix_millis())
                .map_or(RequestStatus::StatusUnavailable, |flush_at| {
                    RequestStatus::InOutbox { flush_at }
                })
        }
        CustodyRequestStatus::Sent => RequestStatus::Sent,
        CustodyRequestStatus::Answered(reply) => RequestStatus::Answered { reply },
        CustodyRequestStatus::Refused(reason) => RequestStatus::Refused {
            reason: write_refusal(reason),
        },
        CustodyRequestStatus::Ended { reason } => RequestStatus::Ended {
            reason: end_reason(reason),
        },
        CustodyRequestStatus::NotFound => RequestStatus::NotFound,
        CustodyRequestStatus::StatusUnavailable => RequestStatus::StatusUnavailable,
    }
}

/// A stored pending write the outbox's account of a thread post cannot be shown from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum UnreadablePendingPost {
    /// A thread post whose stored answer is not a post.
    AnswerIsNotAPost,
    /// A mark outside the times the port can show.
    FlushMarkOutOfRange,
}

/// The write as a pending thread post; `None` for a direct message, which no thread read lists.
pub(crate) fn pending_thread_post(
    write: PendingWrite,
) -> Option<Result<PendingThreadPost, UnreadablePendingPost>> {
    let OutboxWriteTarget::Thread {
        workspace_id,
        thread_id,
    } = write.target
    else {
        return None;
    };
    Some(thread_post_state(write.state).and_then(|state| {
        let flush_at = Timestamp::from_timestamp_millis(write.flush_at_ms)
            .ok_or(UnreadablePendingPost::FlushMarkOutOfRange)?;
        Ok(PendingThreadPost {
            request_id: write.request_id,
            workspace_id,
            thread_id,
            flush_at,
            state,
        })
    }))
}

fn thread_post_state(state: PendingWriteState) -> Result<PendingPostState, UnreadablePendingPost> {
    Ok(match state {
        PendingWriteState::Unsent { body } => PendingPostState::InOutbox { body },
        PendingWriteState::SentAnswerLost { body } => {
            PendingPostState::SentAwaitingConfirmation { body }
        }
        PendingWriteState::Answered(OutboxAccepted::ThreadPost {
            post_id, position, ..
        }) => PendingPostState::Confirmed { post_id, position },
        PendingWriteState::Answered(OutboxAccepted::SendMessage { .. }) => {
            return Err(UnreadablePendingPost::AnswerIsNotAPost);
        }
        PendingWriteState::Refused(reason) => PendingPostState::Refused {
            reason: write_refusal(reason),
        },
        PendingWriteState::Cancelled { reason } => PendingPostState::Ended {
            reason: end_reason(reason),
        },
    })
}

const fn end_reason(reason: OutboxCancellation) -> RequestEndReason {
    match reason {
        OutboxCancellation::NotSentWithin15Minutes => RequestEndReason::NotSentWithin15Minutes,
        OutboxCancellation::NotConfirmedWithin15Minutes => {
            RequestEndReason::NotConfirmedWithin15Minutes
        }
    }
}

#[cfg(test)]
#[path = "outgoing_write_projection_test.rs"]
mod tests;
