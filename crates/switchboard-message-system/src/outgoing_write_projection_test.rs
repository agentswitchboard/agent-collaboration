use central_link_protocol::ReplyPayload;
use collaboration_protocol::outgoing_write_tools::{
    MessageWriteRefusal, PendingPostState, PendingThreadPost, RequestEndReason, RequestStatus,
    Timestamp,
};
use runtime_primitives::SyncTime;
use switchboard_machine_core_store::{
    LocalOutboxRefusal, OutboxAccepted, OutboxCancellation, OutboxCentralRefusal, OutboxRefusal,
    OutboxWriteTarget, PendingWrite, PendingWriteState,
};
use switchboard_message_custody::custody_status::CustodyRequestStatus;
use workspace_model::{ChangePosition, PostText, RefusalReason, WorkspaceReply, WorkspaceResult};

use super::{UnreadablePendingPost, pending_thread_post, request_status};

const REQUEST: &str = "019a0000-0000-7000-8000-000000000071";
const WORKSPACE: &str = "019a0000-0000-7000-8000-000000000072";
const THREAD: &str = "019a0000-0000-7000-8000-000000000073";
const POST: &str = "019a0000-0000-7000-8000-000000000074";
const SESSION: &str = "019a0000-0000-7000-8000-000000000075";
const MACHINE: &str = "019a0000-0000-7000-8000-000000000076";
/// 2030-03-17T17:47:00Z, a minute mark.
const MARK_MS: i64 = 1_900_000_020_000;

fn body() -> PostText {
    PostText::try_from("Draft ready for review".to_owned()).unwrap()
}

fn thread_write(state: PendingWriteState) -> PendingWrite {
    PendingWrite {
        request_id: REQUEST.parse().unwrap(),
        target: OutboxWriteTarget::Thread {
            workspace_id: Some(WORKSPACE.parse().unwrap()),
            thread_id: THREAD.parse().unwrap(),
        },
        flush_at_ms: MARK_MS,
        state,
    }
}

fn mark() -> Timestamp {
    "2030-03-17T17:47:00Z".parse().unwrap()
}

#[test]
fn each_stored_post_state_reads_as_its_own_pending_state_with_its_target_and_mark() {
    // Arrange
    let position = ChangePosition::try_from(41).unwrap();
    let cases = [
        (
            PendingWriteState::Unsent { body: body() },
            PendingPostState::InOutbox { body: body() },
        ),
        (
            PendingWriteState::SentAnswerLost { body: body() },
            PendingPostState::SentAwaitingConfirmation { body: body() },
        ),
        (
            PendingWriteState::Answered(OutboxAccepted::ThreadPost {
                post_id: POST.parse().unwrap(),
                position,
                actors: vec![],
            }),
            PendingPostState::Confirmed {
                post_id: POST.parse().unwrap(),
                position,
            },
        ),
        (
            PendingWriteState::Refused(OutboxRefusal::Central(OutboxCentralRefusal::Workspace(
                RefusalReason::ThreadResolved {
                    thread_id: THREAD.parse().unwrap(),
                },
            ))),
            PendingPostState::Refused {
                reason: MessageWriteRefusal::CentralWorkspace(RefusalReason::ThreadResolved {
                    thread_id: THREAD.parse().unwrap(),
                }),
            },
        ),
        (
            PendingWriteState::Cancelled {
                reason: OutboxCancellation::NotConfirmedWithin15Minutes,
            },
            PendingPostState::Ended {
                reason: RequestEndReason::NotConfirmedWithin15Minutes,
            },
        ),
    ];

    for (stored, expected) in cases {
        // Act
        let projected = pending_thread_post(thread_write(stored));

        // Assert
        assert_eq!(
            projected,
            Some(Ok(PendingThreadPost {
                request_id: REQUEST.parse().unwrap(),
                workspace_id: Some(WORKSPACE.parse().unwrap()),
                thread_id: THREAD.parse().unwrap(),
                flush_at: mark(),
                state: expected,
            }))
        );
    }
}

#[test]
fn a_direct_message_is_no_thread_post_and_an_unshowable_account_is_refused() {
    // Arrange
    let direct = PendingWrite {
        target: OutboxWriteTarget::Session {
            to: collaboration_protocol::message_tools::SessionRef {
                machine_id: MACHINE.parse().unwrap(),
                session_id: SESSION.parse().unwrap(),
            },
        },
        ..thread_write(PendingWriteState::Unsent { body: body() })
    };
    let message_answer = thread_write(PendingWriteState::Answered(OutboxAccepted::SendMessage {
        message_id: POST.parse().unwrap(),
    }));
    let beyond_any_time = PendingWrite {
        flush_at_ms: i64::MAX,
        ..thread_write(PendingWriteState::Unsent { body: body() })
    };

    // Act / Assert
    assert_eq!(pending_thread_post(direct), None);
    assert_eq!(
        pending_thread_post(message_answer),
        Some(Err(UnreadablePendingPost::AnswerIsNotAPost))
    );
    assert_eq!(
        pending_thread_post(beyond_any_time),
        Some(Err(UnreadablePendingPost::FlushMarkOutOfRange))
    );
}

#[test]
fn each_custody_status_reads_as_its_own_request_status() {
    // Arrange
    let reply = ReplyPayload::Workspace(WorkspaceReply {
        result: WorkspaceResult::OutcomeUnknown,
        actors: vec![],
    });
    let cases = [
        (
            CustodyRequestStatus::InOutbox {
                flush_at: SyncTime::from_unix_millis(MARK_MS),
            },
            RequestStatus::InOutbox { flush_at: mark() },
        ),
        (
            // A mark no time can show is an unreadable status, not another state.
            CustodyRequestStatus::InOutbox {
                flush_at: SyncTime::from_unix_millis(i64::MAX),
            },
            RequestStatus::StatusUnavailable,
        ),
        (CustodyRequestStatus::Sent, RequestStatus::Sent),
        (
            CustodyRequestStatus::Answered(reply.clone()),
            RequestStatus::Answered { reply },
        ),
        (
            CustodyRequestStatus::Refused(OutboxRefusal::Local(
                LocalOutboxRefusal::RequestIdConflict,
            )),
            RequestStatus::Refused {
                reason: MessageWriteRefusal::RequestIdConflict,
            },
        ),
        (
            CustodyRequestStatus::Ended {
                reason: OutboxCancellation::NotSentWithin15Minutes,
            },
            RequestStatus::Ended {
                reason: RequestEndReason::NotSentWithin15Minutes,
            },
        ),
        (CustodyRequestStatus::NotFound, RequestStatus::NotFound),
        (
            CustodyRequestStatus::StatusUnavailable,
            RequestStatus::StatusUnavailable,
        ),
    ];

    for (custody, expected) in cases {
        // Act
        let status = request_status(custody);

        // Assert
        assert_eq!(status, expected);
    }
}
