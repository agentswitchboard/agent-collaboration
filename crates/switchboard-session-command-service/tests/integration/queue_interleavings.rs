//! Waiting prompts crossing a queue edit, provider response, restart or close.
use super::{FAIL_PAUSE, alter_log, authority::reconnect_id, enqueue, issue, recording::Watches};
use crate::support::{
    authority_feed::{snapshot, sync},
    command_rig::{Rig, driver, driver_in, person, queue, turn, version, workspace},
    made_up_agent::Placement,
};
use central_link_protocol::ticket_authority_feed::AuthorityFloor;
use switchboard_session_calls::{
    CommandAction as Action, CommandEnding as Ending, RequestStanding, RequestStatusOutcome,
};
use switchboard_session_command_service::{CommandAgentPort, ControlOutcome, SessionControl};
use switchboard_session_log::{CommandEvent, SessionLogEventPayload, WaitingState};
use switchboard_session_payloads::{CommandRefusalCode as Code, WaitingReason as Why};
use switchboard_session_ports::test_support::fixture_feed_epoch;

#[tokio::test]
async fn central_returns_after_an_edit() {
    for edit in ["enqueue", "delete", "pull"] {
        let rig = Rig::open().await;
        let session = rig.add_session("edit", Some(&workspace(1))).await;
        rig.agent.begin_turn(turn("busy"));
        let first = enqueue(&rig, &session, "first").await;
        let second = enqueue(&rig, &session, "second").await;
        let mut partial = snapshot(reconnect_id());
        partial.floors.retain(
            |floor| !matches!(floor,AuthorityFloor::Person{person_id,..} if *person_id==person(1)),
        );
        sync(&rig.feed, partial);
        rig.end_turn(&session).await;
        let caller = driver_in(reconnect_id(), person(2), &workspace(1));
        let entry = rig.waiting(&session).await.pop().expect("second");
        let expected_version = version(entry.version);
        let action = match edit {
            "enqueue" => queue("third"),
            "delete" => Action::DeleteQueued {
                target_request_id: second,
                expected_version,
            },
            _ => Action::PullBackQueued {
                target_request_id: second,
                expected_version,
            },
        };
        let answer = rig
            .ending(
                &caller,
                rig.command(&session, &rig.new_request_id(), action),
            )
            .await;
        assert!(
            matches!(answer, Ending::Queued { .. } | Ending::QueueChanged { .. }),
            "{answer:?}"
        );
        let remaining = rig.waiting(&session).await;
        assert_eq!(remaining.len(), if edit == "enqueue" { 3 } else { 1 });
        assert!(
            remaining
                .iter()
                .all(|e| e.state == WaitingState::Queued && e.hold_reason.is_none()),
            "{edit}"
        );
        let watches = Watches::start(&rig);
        sync(&rig.feed, snapshot(fixture_feed_epoch()));
        for _ in 0..100_000 {
            if rig.agent.running().is_some() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(rig.agent.prompt_calls_for(&first), 1, "{edit}");
        for entry in remaining {
            assert_eq!(rig.agent.prompt_calls_for(&entry.request_id), 1);
            rig.end_turn(&session).await;
        }
        assert!(rig.waiting(&session).await.is_empty());
        watches.close().await;
    }
}

#[tokio::test]
async fn central_outage_then_restart_has_restart_reason() {
    let rig = Rig::open().await;
    let session = rig.add_session("restart", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    enqueue(&rig, &session, "first").await;
    rig.gate.authority_lost();
    rig.end_turn(&session).await;
    let rig = rig.restart().await;
    let rows = rig.waiting(&session).await;
    assert_eq!(rows, rig.rebuilt(&session).await);
    assert!(matches!(rows.as_slice(),[e] if e.hold_reason==Some(Why::Restarted)));
}

#[tokio::test]
async fn persistent_agent_backpressure_has_a_bounded_log_with_live_watches() {
    let rig = Rig::open().await;
    let watches = Watches::start(&rig);
    let session = rig.add_session("bounded", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let id = enqueue(&rig, &session, "first").await;
    let head = rig.newest(&session).await;
    rig.agent.answer_next(std::iter::repeat_n(
        Placement::NotNow(Code::RecordingBehind),
        10,
    ));
    rig.end_turn(&session).await;
    // The command owner lock is a barrier for a wake triggered by the hand-back itself.
    for _ in 0..4 {
        let guard = rig.service.hold_command_owner_for_test(&session.key).await;
        assert_eq!(
            rig.newest(&session).await,
            head + 5,
            "two claims, two hand-backs and one pause"
        );
        drop(guard);
        tokio::task::yield_now().await;
    }
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    assert!(
        matches!(rig.waiting(&session).await.as_slice(),[e] if e.hold_reason==Some(Why::AgentGone))
    );
    watches.close().await;
}

#[tokio::test]
async fn taking_away_an_uncertain_entry_preserves_the_original_receipt() {
    for action in ["delete", "pull", "archive", "central"] {
        let rig = Rig::open().await;
        let session = rig.add_session("lost", Some(&workspace(1))).await;
        rig.agent.begin_turn(turn("busy"));
        let id = enqueue(&rig, &session, "first").await;
        rig.agent.answer_next([Placement::Lost]);
        rig.end_turn(&session).await;
        rig.agent.end_turn();
        let original = rig
            .writer
            .receipt(&session.key, id.as_str())
            .await
            .expect("read")
            .expect("receipt");
        let expected_version = version(rig.waiting(&session).await.remove(0).version);
        match action {
            "central" => {
                rig.agent.refuse_new_work(Code::SessionEnded);
                rig.service.dispatch_waiting(&session.key).await;
            }
            "archive" => {
                assert!(matches!(
                    issue(&rig, &session, Action::ArchiveSession).await,
                    Ending::Archived { .. }
                ));
            }
            _ => {
                let change = if action == "delete" {
                    Action::DeleteQueued {
                        target_request_id: id.clone(),
                        expected_version,
                    }
                } else {
                    Action::PullBackQueued {
                        target_request_id: id.clone(),
                        expected_version,
                    }
                };
                assert!(matches!(
                    issue(&rig, &session, change).await,
                    Ending::QueueChanged { .. }
                ));
            }
        }
        assert!(rig.waiting(&session).await.is_empty());
        assert_eq!(
            rig.writer
                .receipt(&session.key, id.as_str())
                .await
                .expect("read")
                .expect("receipt"),
            original,
            "{action}"
        );
        let rig = rig.restart().await;
        assert!(rig.waiting(&session).await.is_empty(), "{action}");
        assert!(rig.rebuilt(&session).await.is_empty());
        let sender = driver(person(1), &workspace(1));
        assert!(matches!(
            rig.outcome(&sender, &session, &id).await,
            RequestStatusOutcome::OnRecord {
                standing: RequestStanding::MayHaveHappened,
                waiting_reason: None,
                ..
            }
        ));
        let answer = rig
            .ending(&sender, rig.command(&session, &id, queue("first")))
            .await;
        assert!(
            matches!(answer, Ending::MayHaveHappened { .. }),
            "{action}: {answer:?}"
        );
        assert_eq!(rig.agent.prompt_calls_for(&id), 1);
    }
}

async fn reason_after_change(change: &str) -> Option<Why> {
    let rig = Rig::open().await;
    let session = rig.add_session("reason", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let id = enqueue(&rig, &session, "first").await;
    match change {
        "stop" => {
            rig.agent.begin_external_stop();
            let answer = issue(
                &rig,
                &session,
                Action::SendQueuedNow {
                    target_request_id: id.clone(),
                    expected_version: version(1),
                },
            )
            .await;
            assert!(matches!(answer, Ending::QueueChanged { .. }));
        }
        "archive" => {
            *rig.central.lost_end.lock().expect("loss") = Some(false);
            assert!(matches!(
                issue(&rig, &session, Action::ArchiveSession).await,
                Ending::MayHaveHappened { .. }
            ));
        }
        _ => {
            for control in [SessionControl::Close, SessionControl::Reopen] {
                assert_eq!(
                    rig.agent.save_control(&session.key, control).await,
                    ControlOutcome::Saved
                );
            }
            alter_log(&rig, FAIL_PAUSE).await;
            assert!(matches!(
                issue(&rig, &session, Action::ResumeQueue).await,
                Ending::Refused {
                    reason: Code::RecordingBehind,
                    ..
                }
            ));
        }
    }
    let RequestStatusOutcome::OnRecord { waiting_reason, .. } = rig
        .outcome(&driver(person(1), &workspace(1)), &session, &id)
        .await
    else {
        panic!("missing status")
    };
    waiting_reason
}
#[tokio::test]
async fn outside_stop_and_send_now() {
    assert_eq!(reason_after_change("stop").await, Some(Why::StopSettling));
}
#[tokio::test]
async fn failed_archive_reason() {
    assert_eq!(reason_after_change("archive").await, Some(Why::Stopped));
}
#[tokio::test]
async fn failed_close_pause_reason() {
    assert_eq!(
        reason_after_change("close").await,
        Some(Why::RecordingBehind)
    );
}

#[tokio::test]
async fn recovered_tie_at_the_cut_keeps_the_earlier_admission() {
    let rig = Rig::open().await;
    let session = rig.add_session("tied", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    for _ in 0..31 {
        enqueue(&rig, &session, "prior").await;
    }
    let first = enqueue(&rig, &session, "earlier").await;
    let event = rig.writer.new_command_event(
        first.as_str(),
        SessionLogEventPayload::Command {
            command: CommandEvent::Claimed {
                turn_id: None,
                admission_id: "cut".into(),
            },
        },
    );
    rig.writer
        .commit_events(session.key.clone(), None, vec![event])
        .await
        .expect("claim");
    let later = enqueue(&rig, &session, "later").await;
    rig.agent.end_turn();
    let rig = rig.restart().await;
    let cut = rig
        .writer
        .capture_position(&session.key)
        .await
        .expect("cut")
        .expect("session");
    assert_eq!(cut.waiting.len(), 32);
    assert_eq!(cut.waiting.last().expect("last visible").request_id, first);
    assert_eq!(cut.unreadable_request_ids, [later.to_string()]);
    assert_eq!(cut.waiting, rig.rebuilt(&session).await[..32]);
}
