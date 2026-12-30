//! The order of stops, queue releases and unsent attempts decides what runs next (D37, D47):
//! the last word counts, wherever it was said.
use super::{
    Code, CommandAction, CommandEnding, Placement, Rig, StopOutcome, TurnEnding, check_pastes,
    interrupt, issue, send_now, stop, turn, two_kib_body, waiting_pastes,
};
use switchboard_session_payloads::CommandReceiptState;

#[tokio::test]
async fn a_second_agent_recording_delay_needs_a_manual_release() {
    for twice in [false, true] {
        let rig = Rig::open().await;
        let (session, ids) = waiting_pastes(&rig, 2).await;
        let behind = Placement::NotNow(Code::RecordingBehind);
        rig.agent
            .answer_next(std::iter::repeat_n(behind, if twice { 2 } else { 1 }));

        rig.end_turn(&session).await;

        assert!(rig.agent.answered_all());
        if twice {
            let waiting = rig.waiting(&session).await;
            assert_eq!(waiting, rig.rebuilt(&session).await);
            assert!(
                waiting.iter().all(|e| e.hold_reason
                    == Some(switchboard_session_payloads::WaitingReason::AgentGone))
            );
            assert_eq!(waiting.first().expect("first").version, 4);
            rig.service.dispatch_waiting(&session.key).await;
            check_pastes(&rig, &session, &ids, None).await;
            issue(&rig, &session, CommandAction::ResumeQueue).await;
        }
        for (seed, id) in (0..2).zip(&ids) {
            assert_eq!(
                rig.agent.prompt_for(id).expect("started").text,
                two_kib_body(seed)
            );
            rig.end_turn(&session).await;
        }
        assert!(ids.iter().all(|id| rig.agent.prompt_calls_for(id) == 1));
    }
}

#[tokio::test]
async fn refusal_after_busy_leaves_the_next_entry_its_own_retry() {
    let rig = Rig::open().await;
    let (session, ids) = waiting_pastes(&rig, 2).await;
    rig.agent.answer_next([
        Placement::NotNow(Code::TurnRunning),
        Placement::Refuse(Code::ContentUnsupported),
        Placement::NotNow(Code::TurnRunning),
        Placement::Place,
    ]);

    rig.end_turn(&session).await;

    let first = ids.first().expect("first");
    let second = ids.last().expect("second");
    let receipt = rig
        .writer
        .receipt(&session.key, first.as_str())
        .await
        .expect("read")
        .expect("receipt");
    assert_eq!(receipt.state, CommandReceiptState::Paused);
    assert_eq!(receipt.refusal, None);
    assert_eq!(
        rig.agent.prompt_for(second).expect("second started").text,
        two_kib_body(1)
    );
    assert_eq!(rig.agent.prompt_calls_for(second), 1);
    assert!(rig.agent.answered_all());
    assert!(
        matches!(rig.waiting(&session).await.as_slice(), [entry] if entry.request_id==*first && entry.hold_reason == Some(switchboard_session_payloads::WaitingReason::ContentUnsupported))
    );
}

#[tokio::test]
async fn the_last_accepted_stop_supersedes_a_release_but_a_refused_stop_does_not() {
    for named in [true, false] {
        for outcome in [
            StopOutcome::TurnAlreadyEnded,
            StopOutcome::Sent,
            StopOutcome::AlreadyStopping,
            StopOutcome::Lost,
        ] {
            let rig = Rig::open().await;
            let (session, ids) = waiting_pastes(&rig, 2).await;
            stop(&rig, &session).await;
            let release = if named {
                send_now(&ids, 1)
            } else {
                CommandAction::ResumeQueue
            };
            assert!(matches!(
                issue(&rig, &session, release).await,
                CommandEnding::QueueChanged { .. }
            ));
            rig.agent.set_stop(outcome);

            let result = issue(&rig, &session, interrupt(&turn("busy"))).await;
            rig.end_turn(&session).await;

            if outcome == StopOutcome::TurnAlreadyEnded {
                assert!(matches!(
                    result,
                    CommandEnding::Refused {
                        reason: Code::TurnAlreadyEnded,
                        ..
                    }
                ));
                if named {
                    check_pastes(&rig, &session, &ids, ids.last()).await;
                } else {
                    assert_eq!(rig.agent.prompt_calls_for(ids.first().expect("first")), 1);
                }
            } else {
                assert!(matches!(
                    (outcome, result),
                    (StopOutcome::Lost, CommandEnding::MayHaveHappened { .. })
                        | (
                            StopOutcome::Sent | StopOutcome::AlreadyStopping,
                            CommandEnding::StopRequested { .. }
                        )
                ));
                check_pastes(&rig, &session, &ids, None).await;
            }
        }
    }
}

/// D46: a stop is sent once although the log cannot be written. It is a last word too.
#[tokio::test]
async fn a_stop_that_could_not_be_recorded_supersedes_a_release_unless_it_was_refused() {
    for refused in [false, true] {
        let rig = Rig::open().await;
        let (session, ids) = waiting_pastes(&rig, 2).await;
        stop(&rig, &session).await;
        issue(&rig, &session, CommandAction::ResumeQueue).await;
        super::super::recording::fall_behind(&rig, &session).await;
        if refused {
            rig.agent.set_stop(StopOutcome::TurnAlreadyEnded);
        }

        let result = issue(&rig, &session, interrupt(&turn("busy"))).await;
        super::super::recording::save_title(&rig, &session)
            .await
            .expect("the log can save again");
        rig.end_turn(&session).await;

        if refused {
            assert!(matches!(
                result,
                CommandEnding::Refused {
                    reason: Code::TurnAlreadyEnded,
                    event_number: None,
                    ..
                }
            ));
            assert_eq!(rig.agent.prompt_calls_for(ids.first().expect("first")), 1);
        } else {
            assert!(matches!(
                result,
                CommandEnding::StopRequestedRecordingUnavailable { .. }
            ));
            check_pastes(&rig, &session, &ids, None).await;
        }
    }
}

#[tokio::test]
async fn a_release_after_an_outside_stop_survives_its_end() {
    for named in [true, false] {
        for ending in [TurnEnding::Cancelled, TurnEnding::Finished] {
            let rig = Rig::open().await;
            let (session, ids) = waiting_pastes(&rig, 2).await;
            rig.agent.begin_external_stop();
            let action = if named {
                send_now(&ids, 1)
            } else {
                CommandAction::ResumeQueue
            };
            assert!(matches!(
                issue(&rig, &session, action).await,
                CommandEnding::QueueChanged { .. }
            ));

            rig.agent.remember_end(turn("busy"), ending);
            rig.end_turn(&session).await;

            if named {
                check_pastes(&rig, &session, &ids, ids.last()).await;
            } else {
                for id in ids {
                    assert_eq!(rig.agent.prompt_calls_for(&id), 1);
                    rig.end_turn(&session).await;
                }
            }
        }
    }
}

#[tokio::test]
async fn a_late_end_after_reconciliation_does_not_park_a_resumed_queue_again() {
    let rig = Rig::open().await;
    let (session, ids) = waiting_pastes(&rig, 2).await;
    stop(&rig, &session).await;
    let stopped = rig.agent.end_turn().expect("stopped");
    rig.service.dispatch_waiting(&session.key).await;
    check_pastes(&rig, &session, &ids, None).await;
    issue(&rig, &session, CommandAction::ResumeQueue).await;
    let before = rig.waiting(&session).await;
    assert_eq!(before.len(), 1);

    rig.service.turn_ended(&session.key, &stopped).await;

    assert_eq!(rig.waiting(&session).await, before);
    rig.end_turn(&session).await;
    assert!(ids.iter().all(|id| rig.agent.prompt_calls_for(id) == 1));
}

#[tokio::test]
async fn lagged_dispatch_observes_an_outside_stop_before_starting_anything() {
    let rig = Rig::open().await;
    let (session, ids) = waiting_pastes(&rig, 2).await;
    rig.agent.begin_external_stop();
    let ended = rig.agent.end_turn().expect("stopped outside");
    rig.service.dispatch_waiting(&session.key).await;
    check_pastes(&rig, &session, &ids, None).await;
    let paused = rig.waiting(&session).await;
    rig.service.turn_ended(&session.key, &ended).await;
    assert_eq!(rig.waiting(&session).await, paused);
}

#[tokio::test]
async fn resume_before_late_outside_end_keeps_the_queue_running() {
    let rig = Rig::open().await;
    let (session, ids) = waiting_pastes(&rig, 2).await;
    rig.agent.begin_external_stop();
    let ended = rig.agent.end_turn().expect("outside stop");
    assert!(matches!(
        issue(&rig, &session, CommandAction::ResumeQueue).await,
        CommandEnding::QueueChanged { .. }
    ));
    assert_eq!(rig.agent.prompt_calls_for(ids.first().expect("first")), 1);
    let before = rig.waiting(&session).await;
    assert_eq!(before.len(), 1);
    rig.service.turn_ended(&session.key, &ended).await;
    assert_eq!(rig.waiting(&session).await, before);
    rig.end_turn(&session).await;
    assert!(ids.iter().all(|id| rig.agent.prompt_calls_for(id) == 1));
}

async fn send_now_before_end_notification(outside: bool) {
    let rig = Rig::open().await;
    let (session, ids) = waiting_pastes(&rig, 2).await;
    if outside {
        rig.agent.begin_external_stop();
    } else {
        stop(&rig, &session).await;
    }
    let ended = rig.agent.end_turn().expect("stopped before notification");

    assert!(matches!(
        issue(&rig, &session, send_now(&ids, 1)).await,
        CommandEnding::QueueChanged { .. }
    ));
    let second = ids.last().expect("second");
    assert_eq!(rig.agent.prompt_calls_for(second), 1);
    let before = rig.waiting(&session).await;
    rig.service.turn_ended(&session.key, &ended).await;
    assert_eq!(rig.waiting(&session).await, before);
    rig.end_turn(&session).await;
    check_pastes(&rig, &session, &ids, Some(second)).await;
    assert_eq!(rig.waiting(&session).await, before);

    assert!(matches!(
        issue(&rig, &session, CommandAction::ResumeQueue).await,
        CommandEnding::QueueChanged { .. }
    ));
    let first = ids.first().expect("first");
    assert_eq!(
        rig.agent.prompt_for(first).expect("resumed").text,
        two_kib_body(0)
    );
    assert!(ids.iter().all(|id| rig.agent.prompt_calls_for(id) == 1));
    assert!(rig.waiting(&session).await.is_empty());
}

#[tokio::test]
async fn send_now_before_late_outside_end_parks_the_first_until_resume() {
    send_now_before_end_notification(true).await;
}

#[tokio::test]
async fn send_now_before_late_service_end_parks_the_first_until_resume() {
    send_now_before_end_notification(false).await;
}

#[tokio::test]
async fn send_now_before_late_end_cannot_start_if_the_pause_save_fails() {
    use super::super::{FAIL_PAUSE, REPAIR_PAUSE, alter_log};
    let rig = Rig::open().await;
    let (session, ids) = waiting_pastes(&rig, 2).await;
    rig.agent.begin_external_stop();
    rig.agent.end_turn().expect("outside stop");
    let before = rig.waiting(&session).await;
    alter_log(&rig, FAIL_PAUSE).await;
    let answer = issue(&rig, &session, send_now(&ids, 1)).await;
    assert!(ids.iter().all(|id| rig.agent.prompt_calls_for(id) == 0));
    assert!(
        matches!(
            answer,
            CommandEnding::Refused {
                reason: Code::RecordingBehind,
                event_number: None,
                ..
            }
        ),
        "{answer:?}"
    );
    assert_eq!(rig.waiting(&session).await, before);
    alter_log(&rig, REPAIR_PAUSE).await;
    rig.service.dispatch_waiting(&session.key).await;
    check_pastes(&rig, &session, &ids, None).await;
}

#[tokio::test]
async fn immediate_queue_before_late_outside_end_keeps_the_queue_running() {
    let rig = Rig::open().await;
    let session = rig.add_session("late", Some(&super::workspace(1))).await;
    rig.agent.begin_turn(turn("stopped"));
    rig.agent.begin_external_stop();
    let ended = rig.agent.end_turn().expect("outside stop");
    assert!(matches!(
        issue(&rig, &session, super::queue("new")).await,
        CommandEnding::Started { .. }
    ));
    let next = super::super::enqueue(&rig, &session, "next").await;
    rig.service.turn_ended(&session.key, &ended).await;
    rig.end_turn(&session).await;
    assert_eq!(rig.agent.prompt_calls_for(&next), 1);
}

async fn start_before_outside_end(explicit: bool, fail_pause: bool) {
    use super::super::{FAIL_PAUSE, REPAIR_PAUSE, alter_log, enqueue};
    use crate::support::command_rig::{auto, start};
    use switchboard_session_log::WaitingState;

    let rig = Rig::open().await;
    let (session, old) = waiting_pastes(&rig, 1).await;
    rig.agent.begin_external_stop();
    let ended = rig.agent.end_turn().expect("outside stop");
    if fail_pause {
        alter_log(&rig, FAIL_PAUSE).await;
    }
    let action = if explicit {
        start("new", rig.idle_state(&session).await)
    } else {
        auto("new")
    };
    let answer = issue(&rig, &session, action).await;
    assert!(
        matches!(answer, CommandEnding::Started { .. }),
        "{answer:?}"
    );
    if fail_pause {
        assert_eq!(
            rig.waiting(&session).await.first().expect("old").state,
            WaitingState::Queued
        );
        use switchboard_session_read_service::WaitingReasonPort;
        assert_eq!(
            rig.service
                .subscribe(&session.key)
                .borrow()
                .as_ref()
                .map(|wait| wait.reason),
            Some(switchboard_session_payloads::WaitingReason::RecordingBehind)
        );
        alter_log(&rig, REPAIR_PAUSE).await;
    } else {
        check_pastes(&rig, &session, &old, None).await;
    }
    let next = enqueue(&rig, &session, "behind new").await;
    rig.service.turn_ended(&session.key, &ended).await;
    let waiting = rig.waiting(&session).await;
    assert!(
        matches!(waiting.as_slice(), [before, after] if before.state == WaitingState::Paused
        && after.state == WaitingState::Queued && after.request_id == next)
    );
    rig.end_turn(&session).await;
    assert_eq!(rig.agent.prompt_calls_for(&next), 1);
    assert_eq!(
        rig.agent.prompt_for(&next).expect("new follower").text,
        "behind new"
    );
    check_pastes(&rig, &session, &old, None).await;
}

#[tokio::test]
async fn auto_before_outside_end_parks_only_the_older_queue() {
    start_before_outside_end(false, false).await;
}

#[tokio::test]
async fn explicit_start_before_outside_end_parks_only_the_older_queue() {
    start_before_outside_end(true, false).await;
}

#[tokio::test]
async fn a_failed_pause_before_outside_end_does_not_block_either_new_start() {
    for explicit in [false, true] {
        start_before_outside_end(explicit, true).await;
    }
}
