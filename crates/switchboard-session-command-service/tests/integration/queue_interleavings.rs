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

use crate::support::command_rig::TestSession;
use switchboard_session_read_service::WaitingReasonPort;
use workspace_ids::RequestId;

const FAIL_RETURN: &str = "CREATE TRIGGER refuse_return BEFORE INSERT ON session_waiting_prompts
    WHEN NEW.entry_version > 1 BEGIN SELECT RAISE(ABORT, 'hand-back refused'); END;";
const REPAIR_RETURN: &str = "DROP TRIGGER refuse_return";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum QueueFault {
    CloseWhileOwed {
        beside: bool,
        again: bool,
    },
    StopWhileOwed {
        beside: bool,
        again: bool,
    },
    StopWhileBehind {
        hand_back_owed: bool,
        next_ended: bool,
    },
    PartialFeed {
        pull: bool,
        known: bool,
    },
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum FaultKind {
    CloseWhileOwed,
    StopWhileOwed,
    StopWhileBehind,
    KnownNeighbour,
    UnknownNeighbour,
}

impl FaultKind {
    pub(crate) const ALL: [Self; 5] = [
        Self::CloseWhileOwed,
        Self::StopWhileOwed,
        Self::StopWhileBehind,
        Self::KnownNeighbour,
        Self::UnknownNeighbour,
    ];

    pub(crate) fn draw(self, case: &hegel::TestCase) -> QueueFault {
        let flag = || case.draw(hegel::generators::booleans());
        match self {
            Self::CloseWhileOwed => QueueFault::CloseWhileOwed {
                beside: flag(),
                again: flag(),
            },
            Self::StopWhileOwed => QueueFault::StopWhileOwed {
                beside: flag(),
                again: flag(),
            },
            Self::StopWhileBehind => QueueFault::StopWhileBehind {
                hand_back_owed: flag(),
                next_ended: flag(),
            },
            Self::KnownNeighbour | Self::UnknownNeighbour => QueueFault::PartialFeed {
                pull: flag(),
                known: matches!(self, Self::KnownNeighbour),
            },
        }
    }
}

impl QueueFault {
    pub(crate) fn draw(case: &hegel::TestCase) -> Self {
        case.draw(hegel::generators::sampled_from(FaultKind::ALL.to_vec()))
            .draw(case)
    }

    // Use the history's current session. The returned prompts stay in its model.
    pub(crate) async fn exercise(self, rig: &Rig, session: &TestSession) -> Vec<RequestId> {
        // Reopening the record does not load the agent. This transition
        // specifically starts from a live agent with a busy turn.
        rig.agent.set_loaded(true);
        if rig.agent.running().is_none() {
            rig.agent
                .begin_turn(turn(&format!("busy-{}", rig.new_request_id())));
        }
        let first = enqueue(rig, session, "waits").await;
        match self {
            Self::StopWhileBehind {
                hand_back_owed,
                next_ended,
            } => {
                outside_stop_during_recording_delay(
                    rig,
                    session,
                    &first,
                    hand_back_owed,
                    next_ended,
                )
                .await;
                vec![first]
            }
            Self::CloseWhileOwed { beside, again } | Self::StopWhileOwed { beside, again } => {
                let mut ids = vec![first.clone()];
                if beside {
                    ids.push(enqueue(rig, session, "waits").await);
                }
                rig.agent
                    .answer_next([Placement::NotNow(Code::TurnRunning)]);
                alter_log(rig, FAIL_RETURN).await;
                rig.end_turn(session).await;
                assert!(rig.agent.answered_all());
                assert!(
                    rig.waiting(session)
                        .await
                        .iter()
                        .all(|entry| entry.request_id != first)
                );
                let reason = if matches!(self, Self::CloseWhileOwed { .. }) {
                    for control in [SessionControl::Close, SessionControl::Reopen] {
                        assert_eq!(
                            rig.agent.save_control(&session.key, control).await,
                            ControlOutcome::Saved
                        );
                    }
                    rig.agent.set_loaded(true);
                    Why::SessionClosed
                } else {
                    rig.agent
                        .begin_turn(turn(&format!("outside-{}", rig.new_request_id())));
                    rig.agent.begin_external_stop();
                    rig.agent.end_turn().expect("outside stop");
                    Why::Stopped
                };
                if again {
                    rig.service.dispatch_waiting(&session.key).await;
                    assert!(ids.iter().all(|id| rig.agent.prompt_calls_for(id) == 0));
                    assert!(
                        rig.waiting(session)
                            .await
                            .iter()
                            .all(|entry| entry.state == WaitingState::Queued),
                        "a pause overtook its hand-back"
                    );
                }
                alter_log(rig, REPAIR_RETURN).await;
                if again {
                    alter_log(rig, FAIL_PAUSE).await;
                    rig.service.dispatch_waiting(&session.key).await;
                    let restored = rig.waiting(session).await;
                    assert_eq!(restored.len(), ids.len());
                    assert!(
                        restored
                            .iter()
                            .all(|entry| entry.state == WaitingState::Queued)
                    );
                    assert!(ids.iter().all(|id| rig.agent.prompt_calls_for(id) == 0));
                    alter_log(rig, super::REPAIR_PAUSE).await;
                }
                rig.service.dispatch_waiting(&session.key).await;
                assert!(
                    ids.iter().all(|id| rig.agent.prompt_calls_for(id) == 0),
                    "started without release after {self:?}"
                );
                let rows = rig.waiting(session).await;
                assert_eq!(rows, rig.rebuilt(session).await);
                assert_eq!(rows.len(), ids.len());
                for (row, id) in rows.iter().zip(&ids) {
                    assert_eq!(&row.request_id, id);
                    assert_eq!(row.state, WaitingState::Paused);
                    assert_eq!(row.hold_reason, Some(reason));
                }
                ids
            }
            Self::PartialFeed { pull, known } => {
                let next = rig.new_request_id();
                let sender = driver(person(if known { 2 } else { 1 }), &workspace(1));
                assert!(matches!(
                    rig.ending(&sender, rig.command(session, &next, queue("waits")))
                        .await,
                    Ending::Queued { .. }
                ));
                let mut partial = snapshot(reconnect_id());
                partial.floors.retain(|floor|!matches!(floor,AuthorityFloor::Person{person_id,..} if *person_id==person(1)));
                sync(&rig.feed, partial);
                rig.end_turn(session).await;
                let view = rig.service.subscribe(&session.key);
                assert_eq!(
                    view.borrow().as_ref().map(|wait| wait.reason),
                    Some(Why::CentralUnavailable)
                );
                let caller = driver_in(reconnect_id(), person(2), &workspace(1));
                let edit = super::super::entry_change(&first, !pull);
                assert!(matches!(
                    rig.ending(&caller, rig.command(session, &rig.new_request_id(), edit))
                        .await,
                    Ending::QueueChanged { .. }
                ));
                assert_eq!(rig.agent.prompt_calls_for(&first), 0);
                assert_eq!(
                    rig.agent.prompt_calls_for(&next),
                    usize::from(known),
                    "{self:?}"
                );
                assert_eq!(
                    view.borrow().as_ref().map(|wait| wait.reason),
                    (!known).then_some(Why::CentralUnavailable)
                );
                assert_eq!(rig.waiting(session).await, rig.rebuilt(session).await);
                sync(&rig.feed, snapshot(fixture_feed_epoch()));
                if !known {
                    rig.service.dispatch_waiting(&session.key).await;
                }
                assert_eq!(rig.agent.prompt_calls_for(&next), 1);
                assert!(rig.waiting(session).await.is_empty());
                vec![next]
            }
        }
    }
}

#[tokio::test]
async fn a_close_covers_the_owed_hand_back_before_any_new_claim() {
    for beside in [false, true] {
        for again in [false, true] {
            let rig = Rig::open().await;
            let session = rig.add_session("close", Some(&workspace(1))).await;
            QueueFault::CloseWhileOwed { beside, again }
                .exercise(&rig, &session)
                .await;
        }
    }
}
#[tokio::test]
async fn an_outside_stop_covers_the_owed_hand_back_before_any_new_claim() {
    for beside in [false, true] {
        for again in [false, true] {
            let rig = Rig::open().await;
            let session = rig.add_session("stop", Some(&workspace(1))).await;
            QueueFault::StopWhileOwed { beside, again }
                .exercise(&rig, &session)
                .await;
        }
    }
}
#[tokio::test]
async fn removing_the_head_rechecks_the_next_sender_on_the_same_partial_feed() {
    for pull in [false, true] {
        for known in [true, false] {
            let rig = Rig::open().await;
            let session = rig.add_session("partial", Some(&workspace(1))).await;
            QueueFault::PartialFeed { pull, known }
                .exercise(&rig, &session)
                .await;
        }
    }
}

#[tokio::test]
async fn a_paused_neighbour_does_not_need_a_running_turn_hint() {
    let rig = Rig::open().await;
    let session = rig.add_session("hint", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    enqueue(&rig, &session, "held").await;
    let second = enqueue(&rig, &session, "run").await;
    super::stop(&rig, &session).await;
    rig.end_turn(&session).await;
    let view = rig.service.subscribe(&session.key);
    assert_eq!(*view.borrow(), None);
    assert!(matches!(
        issue(
            &rig,
            &session,
            Action::SendQueuedNow {
                target_request_id: second.clone(),
                expected_version: version(2),
            }
        )
        .await,
        Ending::QueueChanged { .. }
    ));
    assert_eq!(rig.agent.prompt_calls_for(&second), 1);
    assert!(!view.has_changed().expect("watch"));
    rig.end_turn(&session).await;
    assert!(!view.has_changed().expect("watch"));
}

#[tokio::test]
async fn a_reopened_session_can_reach_a_new_hand_back_failure() {
    let rig = Rig::open().await;
    let session = rig.add_session("reopened", Some(&workspace(1))).await;
    assert!(matches!(
        issue(&rig, &session, Action::CloseSession).await,
        Ending::Closed { .. }
    ));
    assert!(matches!(
        issue(&rig, &session, Action::ReopenSession).await,
        Ending::Reopened { .. }
    ));
    QueueFault::CloseWhileOwed {
        beside: true,
        again: true,
    }
    .exercise(&rig, &session)
    .await;
}

async fn outside_stop_during_recording_delay(
    rig: &Rig,
    session: &TestSession,
    first: &RequestId,
    hand_back_owed: bool,
    next_ended: bool,
) {
    use super::recording::{fall_behind, save_title};
    if hand_back_owed {
        rig.agent
            .answer_next([Placement::NotNow(Code::TurnRunning)]);
        alter_log(rig, FAIL_RETURN).await;
        rig.end_turn(session).await;
        assert!(rig.agent.answered_all());
        assert!(rig.waiting(session).await.is_empty());
        alter_log(rig, REPAIR_RETURN).await;
        rig.agent
            .begin_turn(turn(&format!("stopped-{}", rig.new_request_id())));
    }
    fall_behind(rig, session).await;
    rig.agent.begin_external_stop();
    rig.end_turn(session).await;
    assert!(rig.writer.recording_health(&session.key).is_behind());
    assert_eq!(rig.agent.prompt_calls_for(first), 0);

    rig.agent
        .begin_turn(turn(&format!("next-{}", rig.new_request_id())));
    if next_ended {
        rig.end_turn(session).await;
    }
    save_title(rig, session).await.expect("recording recovered");
    assert!(rig.writer.take_recording_wake(&session.key));
    rig.service.dispatch_waiting(&session.key).await;
    if !next_ended {
        rig.end_turn(session).await;
    }
    assert_eq!(
        rig.agent.prompt_calls_for(first),
        0,
        "outside stop lost across the next turn"
    );
    let waiting = rig.waiting(session).await;
    assert_eq!(waiting, rig.rebuilt(session).await);
    let [entry] = waiting.as_slice() else {
        panic!("the waiting prompt must be retained")
    };
    assert_eq!(&entry.request_id, first);
    assert_eq!(entry.state, WaitingState::Paused);
    assert_eq!(entry.hold_reason, Some(Why::Stopped));
}

async fn check_stop_during_recording_delay(hand_back_owed: bool, next_ended: bool) {
    let rig = Rig::open().await;
    let session = rig.add_session("recording-stop", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    QueueFault::StopWhileBehind {
        hand_back_owed,
        next_ended,
    }
    .exercise(&rig, &session)
    .await;
}

#[tokio::test]
async fn outside_stop_while_behind_survives_the_next_running_turn() {
    check_stop_during_recording_delay(false, false).await;
}

#[tokio::test]
async fn outside_stop_while_behind_survives_the_next_finished_turn() {
    check_stop_during_recording_delay(false, true).await;
}

#[tokio::test]
async fn outside_stop_while_behind_covers_a_return_during_the_next_turn() {
    check_stop_during_recording_delay(true, false).await;
}

#[tokio::test]
async fn outside_stop_while_behind_covers_a_return_after_the_next_turn() {
    check_stop_during_recording_delay(true, true).await;
}
