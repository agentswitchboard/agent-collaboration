//! Only dispatch retries a failed body read. Drive the writer's single listener
//! one wake at a time so every deadline, including the quiet intervals, is observable.
use super::super::entry_change;
use super::{
    alter_log, enqueue, issue,
    recording::{pending_wakes, save_title},
    stage, two_kib_body, waiting_body,
};
use crate::support::command_rig::{Rig, TestSession, auto, driver, person, turn, workspace};
use std::{num::NonZeroU32, time::Duration};
use switchboard_session_calls::{
    AuthorizedSessionEnding, BodyRangeRequest, CommandEnding, ReadContractVersion,
    RequestStatusOutcome, SessionCallResponse, SessionReadEnding,
};
use switchboard_session_events::RecordingHealth;
use switchboard_session_log::WaitingState;
use switchboard_session_payloads::WaitingReason;
use switchboard_session_ports::SessionCommandPort;
use workspace_ids::RequestId;

const HIDE_SIZE: &str = "ALTER TABLE session_body_blobs RENAME COLUMN full_bytes TO hidden_size";
const RESTORE_SIZE: &str = "ALTER TABLE session_body_blobs RENAME COLUMN hidden_size TO full_bytes";

async fn unreadable(rig: &Rig) -> (TestSession, RequestId) {
    let session = rig.add_session("unreadable", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let (id, answer) = stage(
        rig,
        &driver(person(1), &workspace(1)),
        &session,
        &two_kib_body(9),
    )
    .await;
    assert!(matches!(answer, CommandEnding::Queued { .. }));
    alter_log(rig, HIDE_SIZE).await;
    (session, id)
}

#[tokio::test]
async fn a_persons_failed_range_read_registers_no_retry() {
    let rig = Rig::open().await;
    let (session, _) = unreadable(&rig).await;
    let read = rig
        .service
        .read_body_range(
            &driver(person(1), &workspace(1)),
            BodyRangeRequest {
                address: session.address.clone(),
                read_version: ReadContractVersion::SERVED,
                blob_id: waiting_body(&rig, &session).await,
                offset: 0,
                max_bytes: NonZeroU32::new(4096).expect("range"),
            },
        )
        .await;
    assert!(matches!(
        read,
        SessionCallResponse::Ending {
            ending: SessionReadEnding::Authorized {
                ending: AuthorizedSessionEnding::Unavailable { .. }
            }
        }
    ));
    assert_eq!(
        rig.writer.recording_health(&session.key),
        RecordingHealth::Current
    );
    rig.clock.advance(Duration::from_secs(3600)).expect("hour");
    assert!(pending_wakes(&rig).await.is_empty());
}

#[tokio::test]
async fn one_unreadable_prompt_backs_off_while_other_sessions_run() {
    let rig = Rig::open().await;
    let other = rig.add_session("healthy", Some(&workspace(1))).await;
    let (session, id) = unreadable(&rig).await;
    rig.end_turn(&session).await;
    assert_eq!(
        rig.writer.recording_health(&other.key),
        RecordingHealth::Current
    );
    let before = rig.newest(&other).await;
    assert!(matches!(
        issue(&rig, &other, auto("healthy")).await,
        CommandEnding::Started { .. }
    ));
    rig.end_turn(&other).await;
    assert!(rig.newest(&other).await > before);

    let sender = driver(person(1), &workspace(1));
    let mut attempts = 0;
    for millis in [50, 100, 200, 400, 800, 1600, 3200]
        .into_iter()
        .chain(std::iter::repeat_n(5000, 60))
    {
        assert_eq!(
            rig.writer.recording_health(&other.key),
            RecordingHealth::Current
        );
        assert_eq!(
            rig.writer.recording_health(&session.key),
            RecordingHealth::Current
        );
        assert!(matches!(
            rig.outcome(&sender, &session, &id).await,
            RequestStatusOutcome::OnRecord {
                waiting_reason: Some(WaitingReason::TextUnreadable),
                ..
            }
        ));
        assert!(
            matches!(rig.waiting(&session).await.as_slice(),[entry] if entry.request_id==id && entry.state==WaitingState::Queued)
        );
        assert_eq!(rig.agent.prompt_calls_for(&id), 0);
        save_title(&rig, &other).await.expect("other writes");
        save_title(&rig, &session)
            .await
            .expect("same session writes");
        rig.clock
            .advance(Duration::from_millis(millis - 1))
            .expect("not due");
        assert!(pending_wakes(&rig).await.is_empty(), "early at {millis}");
        rig.clock.advance(Duration::from_millis(1)).expect("due");
        assert_eq!(
            pending_wakes(&rig).await,
            std::slice::from_ref(&session.key)
        );
        assert!(rig.writer.take_recording_wake(&session.key));
        assert!(!rig.writer.take_recording_wake(&session.key));
        rig.service.dispatch_waiting(&session.key).await;
        attempts += 1;
    }
    assert_eq!(attempts, 67);
    alter_log(&rig, RESTORE_SIZE).await;
    rig.clock.advance(Duration::from_secs(5)).expect("last");
    assert!(rig.writer.take_recording_wake(&session.key));
    rig.service.dispatch_waiting(&session.key).await;
    assert_eq!(
        rig.agent.prompt_for(&id).expect("delivered").text,
        two_kib_body(9)
    );
    assert_eq!(rig.agent.prompt_calls_for(&id), 1);
    rig.clock.advance(Duration::from_secs(3600)).expect("hour");
    assert!(pending_wakes(&rig).await.is_empty());
}

#[tokio::test]
async fn removing_the_waiting_text_cancels_its_retry_and_runs_the_next_prompt() {
    for delete in [true, false] {
        let rig = Rig::open().await;
        let (session, id) = unreadable(&rig).await;
        let next = enqueue(&rig, &session, "next").await;
        rig.end_turn(&session).await;
        rig.clock.advance(Duration::from_millis(50)).expect("due");
        assert_eq!(
            pending_wakes(&rig).await,
            std::slice::from_ref(&session.key)
        );
        assert!(matches!(
            issue(&rig, &session, entry_change(&id, delete)).await,
            CommandEnding::QueueChanged { .. }
        ));
        assert!(!rig.writer.take_recording_wake(&session.key));
        rig.clock.advance(Duration::from_secs(3600)).expect("hour");
        assert!(pending_wakes(&rig).await.is_empty());
        assert_eq!(rig.agent.prompt_calls_for(&id), 0);
        assert_eq!(rig.agent.prompt_calls_for(&next), 1);
    }
}

#[tokio::test]
async fn shutdown_discards_a_due_text_retry() {
    let mut rig = Rig::open().await;
    let (session, id) = unreadable(&rig).await;
    rig.end_turn(&session).await;
    rig.clock.advance(Duration::from_secs(5)).expect("due");
    assert_eq!(
        pending_wakes(&rig).await,
        std::slice::from_ref(&session.key)
    );
    rig.abort_writer().await;
    assert!(!rig.writer.take_recording_wake(&session.key));
    assert!(pending_wakes(&rig).await.is_empty());
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
}

#[tokio::test]
async fn removing_the_only_prompt_or_pausing_the_queue_retires_a_due_wake() {
    use switchboard_session_calls::CommandAction;
    for action in ["delete", "pull", "close", "archive", "damaged"] {
        let rig = Rig::open().await;
        let (session, id) = unreadable(&rig).await;
        rig.end_turn(&session).await;
        rig.clock.advance(Duration::from_millis(50)).expect("due");
        assert_eq!(
            pending_wakes(&rig).await,
            std::slice::from_ref(&session.key)
        );
        match action {
            "close" => assert!(matches!(
                issue(&rig, &session, CommandAction::CloseSession).await,
                CommandEnding::Closed { .. }
            )),
            "archive" => assert!(matches!(
                issue(&rig, &session, CommandAction::ArchiveSession).await,
                CommandEnding::Archived { .. }
            )),
            "damaged" => {
                alter_log(&rig, RESTORE_SIZE).await;
                alter_log(
                    &rig,
                    "UPDATE session_body_blobs SET body=zeroblob(full_bytes)",
                )
                .await;
                rig.service.dispatch_waiting(&session.key).await;
                assert!(
                    matches!(rig.waiting(&session).await.as_slice(),[row] if row.hold_reason==Some(WaitingReason::TextDamaged))
                );
            }
            _ => assert!(matches!(
                issue(&rig, &session, entry_change(&id, action == "delete")).await,
                CommandEnding::QueueChanged { .. }
            )),
        }
        assert!(!rig.writer.take_recording_wake(&session.key), "{action}");
        rig.clock.advance(Duration::from_secs(3600)).expect("hour");
        assert!(pending_wakes(&rig).await.is_empty(), "{action}");
        assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    }
}

#[tokio::test]
async fn two_sessions_keep_independent_deadlines_and_one_retry_each() {
    let rig = Rig::open().await;
    let (first, _) = unreadable(&rig).await;
    // Admit the second paste before making both bodies unreadable.
    alter_log(&rig, RESTORE_SIZE).await;
    let second = rig.add_session("second", Some(&workspace(1))).await;
    let (_, answer) = stage(
        &rig,
        &driver(person(1), &workspace(1)),
        &second,
        &two_kib_body(4),
    )
    .await;
    assert!(matches!(answer, CommandEnding::Queued { .. }));
    alter_log(&rig, HIDE_SIZE).await;
    rig.end_turn(&first).await;
    rig.clock
        .advance(Duration::from_millis(25))
        .expect("stagger");
    rig.service.dispatch_waiting(&second.key).await;
    rig.service.dispatch_waiting(&first.key).await;
    for session in [&first, &second] {
        rig.clock.advance(Duration::from_millis(25)).expect("due");
        assert_eq!(
            pending_wakes(&rig).await,
            std::slice::from_ref(&session.key)
        );
        assert!(rig.writer.take_recording_wake(&session.key));
        assert!(pending_wakes(&rig).await.is_empty());
        rig.service.dispatch_waiting(&session.key).await;
    }
    rig.clock
        .advance(Duration::from_millis(75))
        .expect("first again");
    assert_eq!(pending_wakes(&rig).await, std::slice::from_ref(&first.key));
}
