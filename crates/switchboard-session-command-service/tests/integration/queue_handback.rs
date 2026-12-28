use super::{
    FAIL_PAUSE, REPAIR_PAUSE, alter_log, enqueue, issue, stage, stop, two_kib_body, waiting_body,
};
use crate::support::command_rig::{
    Rig, TestSession, auto, driver, person, queue, steer, turn, version, workspace,
};
use crate::support::made_up_agent::{MadeUpAgent, Placement};
use std::sync::{Arc, Mutex};
use switchboard_session_calls::{
    CommandAction, CommandEnding, QueueChange, RequestStanding, RequestStatusOutcome,
};
use switchboard_session_command_service::{CommandStep, CommandStepProbe};
use switchboard_session_events::{SessionLogCommitFailure, SessionLogEventRefusal};
use switchboard_session_log::{
    BodyBlobRead, CommandEvent, QueuePauseReason, SessionLogEventPayload, WaitingState,
};
use switchboard_session_payloads::{CommandReceiptState, CommandRefusalCode as Code, TurnId};
use workspace_ids::RequestId;

#[derive(Default)]
pub(super) struct TurnAtClaim(Mutex<Option<(Arc<MadeUpAgent>, TurnId)>>);

impl TurnAtClaim {
    /// `competitor` starts in the moment of the next handover. A turn's id is never used twice.
    pub(super) fn arm(&self, rig: &Rig, competitor: TurnId) {
        *self.0.lock().expect("probe") = Some((rig.agent.clone(), competitor));
    }
}

#[tokio::test]
async fn not_now_is_terminal_for_an_immediate_start_and_a_steer() {
    let rig = Rig::open().await;
    let session = rig.add_session("immediate", Some(&workspace(1))).await;
    let running = turn("busy");
    for action in [auto("start"), steer("steer", &running)] {
        rig.agent
            .set_placement(Placement::NotNow(Code::RecordingBehind));
        assert!(matches!(
            issue(&rig, &session, action).await,
            CommandEnding::Refused {
                reason: Code::RecordingBehind,
                event_number: Some(_),
                ..
            }
        ));
        assert!(rig.waiting(&session).await.is_empty());
        rig.agent.begin_turn(running.clone());
    }
    assert_eq!(rig.agent.call_count(), 0);
}

#[tokio::test]
async fn unsent_pastes_survive_an_hour_restart_and_pull_back_and_do_not_block_the_next() {
    use switchboard_session_payloads::WaitingReason as Reason;
    for reason in [Reason::ContentUnsupported, Reason::SenderMayNotDrive] {
        let rig = Rig::open().await;
        let shared = workspace(1);
        let session = rig.add_session("retained", Some(&shared)).await;
        rig.agent.begin_turn(turn("busy"));
        let body = two_kib_body(5);
        let (id, _) = stage(&rig, &driver(person(2), &shared), &session, &body).await;
        let blob = waiting_body(&rig, &session).await;
        let next = enqueue(&rig, &session, "after").await;
        if reason == Reason::SenderMayNotDrive {
            rig.gate.record_person(&person(2), 2, Some(false));
        } else {
            rig.agent
                .answer_next([Placement::Refuse(Code::ContentUnsupported)]);
        }
        rig.end_turn(&session).await;
        assert_eq!(rig.agent.prompt_calls_for(&next), 1);
        let entries = rig.waiting(&session).await;
        assert_eq!(entries, rig.rebuilt(&session).await);
        assert!(matches!(&entries[..], [e] if e.request_id == id && e.hold_reason == Some(reason)));
        assert_eq!(
            rig.writer
                .receipt(&session.key, id.as_str())
                .await
                .unwrap()
                .unwrap()
                .state,
            CommandReceiptState::Paused
        );
        if reason == Reason::ContentUnsupported {
            assert!(matches!(
                events(&rig, &session, &id).await.as_slice(),
                [
                    CommandEvent::Queued { .. },
                    CommandEvent::Claimed { .. },
                    CommandEvent::HandedBack { .. },
                    CommandEvent::EntryChanged {
                        change: switchboard_session_log::WaitingEntryChange::Held {
                            reason: Reason::ContentUnsupported
                        },
                        ..
                    }
                ]
            ));
        }
        rig.clock
            .advance(std::time::Duration::from_secs(3600))
            .unwrap();
        assert!(
            matches!(rig.writer.read_body_blob(&session.key,&blob,0,None).await.unwrap(), BodyBlobRead::Bytes{bytes,..} if bytes == body.as_bytes())
        );
        rig.agent.end_turn();
        let rig = rig.restart().await;
        issue(&rig, &session, CommandAction::ResumeQueue).await;
        assert_eq!(rig.waiting(&session).await, entries);
        assert_eq!(
            rig.agent.prompt_calls_for(&id),
            usize::from(reason == Reason::ContentUnsupported)
        );
        let answer = issue(
            &rig,
            &session,
            CommandAction::PullBackQueued {
                target_request_id: id,
                expected_version: version(entries[0].version),
            },
        )
        .await;
        assert!(
            matches!(answer, CommandEnding::QueueChanged {change:QueueChange::PulledBack {parts},..} if matches!(&parts[..],[switchboard_session_calls::PulledBackPart::ByReference {body_ref,..}] if body_ref.blob_id==blob))
        );
        assert!(
            matches!(rig.writer.read_body_blob(&session.key,&blob,0,None).await.unwrap(), BodyBlobRead::Bytes{bytes,..} if bytes == body.as_bytes())
        );
    }
}

async fn reject_hand_back(rig: &Rig, session: &TestSession, id: &RequestId, order: u32) {
    let event = rig.writer.new_command_event(
        id.as_str(),
        SessionLogEventPayload::Command {
            command: CommandEvent::HandedBack {
                queue_order: order,
                entry_version: 2,
                reason: Code::TurnRunning,
            },
        },
    );
    let head = rig.newest(session).await;
    assert_eq!(
        rig.writer
            .commit_events(session.key.clone(), None, vec![event])
            .await,
        Err(SessionLogCommitFailure::Refused(
            SessionLogEventRefusal::NotClaimable
        ))
    );
    assert_eq!(rig.newest(session).await, head);
}

#[tokio::test]
async fn the_log_requires_a_claim_and_the_original_queued_receipt_and_place() {
    let rig = Rig::open().await;
    let session = rig.add_session("guard", Some(&workspace(1))).await;
    rig.agent.set_placement(Placement::Lost);
    let immediate = rig.new_request_id();
    let answer = rig
        .ending(
            &driver(person(1), &workspace(1)),
            rig.command(&session, &immediate, auto("first")),
        )
        .await;
    assert!(matches!(answer, CommandEnding::MayHaveHappened { .. }));
    reject_hand_back(&rig, &session, &immediate, 1).await;
    let queued = enqueue(&rig, &session, "wait").await;
    reject_hand_back(&rig, &session, &queued, 1).await;
    rig.end_turn(&session).await;
    reject_hand_back(&rig, &session, &queued, 2).await;
    reject_hand_back(&rig, &session, &queued, 1).await;
    let waiting = rig.waiting(&session).await;
    assert_eq!(rig.rebuilt(&session).await, waiting);
    assert!(
        matches!(&waiting[..], [entry] if entry.request_id==queued && entry.hold_reason==Some(switchboard_session_payloads::WaitingReason::MayHaveBeenSent))
    );
}

#[tokio::test]
async fn a_hand_back_rechecks_the_sender_across_a_new_feed() {
    let probe = Arc::new(TurnAtClaim::default());
    let rig = Rig::open_with_steps(probe.clone()).await;
    let session = rig.add_session("fence", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let id = enqueue(&rig, &session, "original").await;
    probe.arm(&rig, turn("interloper"));
    rig.end_turn(&session).await;
    assert_eq!(rig.waiting(&session).await.len(), 1);
    rig.agent.end_turn();
    rig.gate.authority_ready(
        "019abcde-f001-7a23-8b45-6789abcdef45"
            .parse()
            .expect("new epoch"),
    );
    rig.service.dispatch_waiting(&session.key).await;
    assert_eq!(
        rig.agent.prompt_for(&id).expect("placed once").text,
        "original"
    );
    assert_eq!(rig.agent.prompt_calls_for(&id), 1);
    assert_eq!(
        rig.writer
            .receipt(&session.key, id.as_str())
            .await
            .expect("read")
            .expect("receipt")
            .refusal,
        None
    );
}

impl CommandStepProbe for TurnAtClaim {
    fn reached(&self, step: CommandStep) {
        if matches!(step, CommandStep::ClaimFlushed)
            && let Some((agent, competitor)) = self.0.lock().expect("probe").take()
        {
            agent.begin_turn(competitor);
            agent.set_placement(Placement::NotNow(Code::TurnRunning));
        }
    }
}

#[tokio::test]
async fn another_turn_at_claim_returns_the_whole_paste_to_its_place_twice() {
    let probe = Arc::new(TurnAtClaim::default());
    let rig = Rig::open_with_steps(probe.clone()).await;
    let shared = workspace(1);
    let session = rig.add_session("race", Some(&shared)).await;
    rig.agent.begin_turn(turn("busy"));
    let body = two_kib_body(1);
    let (id, _) = stage(&rig, &driver(person(1), &shared), &session, &body).await;
    let blob = waiting_body(&rig, &session).await;
    let next = enqueue(&rig, &session, "next").await;
    let mut expected = rig.waiting(&session).await;
    assert_eq!(expected.len(), 2);
    for competitor in ["first", "second"].map(turn) {
        probe.arm(&rig, competitor.clone());
        rig.end_turn(&session).await;
        assert_eq!(rig.agent.running(), Some(competitor));
        expected.first_mut().expect("first").version += 1;
        let waiting = rig.waiting(&session).await;
        assert_eq!(
            waiting.len(),
            2,
            "a turn won the race but neither prompt was sent"
        );
        assert_eq!(waiting, expected);
        assert_eq!(waiting, rig.rebuilt(&session).await);
        assert_eq!(rig.agent.prompt_calls_for(&id), 0);
        assert_eq!(rig.agent.prompt_calls_for(&next), 0);
        assert!(
            matches!(rig.writer.read_body_blob(&session.key, &blob, 0, None).await.expect("paste"),
            BodyBlobRead::Bytes {bytes, ..} if bytes == body.as_bytes())
        );
    }
    rig.end_turn(&session).await;
    assert_eq!(rig.agent.prompt_for(&id).expect("delivered").text, body);
    assert_eq!(rig.agent.prompt_calls_for(&next), 0);
    rig.end_turn(&session).await;
    assert_eq!(rig.agent.prompt_calls_for(&id), 1);
    assert_eq!(rig.agent.prompt_calls_for(&next), 1);
}

async fn events(rig: &Rig, session: &TestSession, id: &RequestId) -> Vec<CommandEvent> {
    rig.writer
        .request_events(&session.key, id.as_str())
        .await
        .expect("events")
        .into_iter()
        .filter_map(|event| match event.record.payload {
            SessionLogEventPayload::Command { command } => Some(command),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn repeat_uses_the_new_version_and_only_an_unavailable_agent_parks_the_queue() {
    for reason in [Code::TurnRunning, Code::HistoryNotRestored] {
        let probe = Arc::new(TurnAtClaim::default());
        let rig = Rig::open_with_steps(probe.clone()).await;
        let shared = workspace(1);
        let sender = driver(person(1), &shared);
        let session = rig.add_session("handover", Some(&shared)).await;
        rig.agent.begin_turn(turn("busy"));
        let id = enqueue(&rig, &session, "first").await;
        let next = enqueue(&rig, &session, "second").await;
        let mut expected = rig.waiting(&session).await;
        let head = rig.newest(&session).await;
        let paused = reason == Code::HistoryNotRestored;
        if reason != Code::TurnRunning {
            rig.agent.set_placement(Placement::NotNow(reason));
        } else {
            probe.arm(&rig, turn("interloper"));
        }
        rig.end_turn(&session).await;

        let saved = events(&rig, &session, &id).await;
        let [
            CommandEvent::Queued { .. },
            CommandEvent::Claimed { .. },
            CommandEvent::HandedBack {
                queue_order: 1,
                entry_version: 2,
                reason: actual,
            },
            rest @ ..,
        ] = saved.as_slice()
        else {
            panic!("unexpected handover {saved:?}")
        };
        assert_eq!(*actual, reason);
        if paused {
            assert_eq!(
                rest,
                [CommandEvent::QueuePaused {
                    waiting_reason: Some(switchboard_session_payloads::WaitingReason::AgentGone),
                    reason: QueuePauseReason::AgentUnavailable
                }]
            );
            for entry in &mut expected {
                entry.state = WaitingState::Paused;
                entry.hold_reason = Some(switchboard_session_payloads::WaitingReason::AgentGone);
                entry.version += 1;
            }
        } else {
            assert!(rest.is_empty());
        }
        expected.first_mut().expect("first").version += 1;
        assert_eq!(rig.waiting(&session).await, expected);
        assert_eq!(rig.rebuilt(&session).await, expected);
        let receipt = rig
            .writer
            .receipt(&session.key, id.as_str())
            .await
            .expect("read")
            .expect("receipt");
        assert_eq!((receipt.turn_id, receipt.refusal), (None, None));
        let standing = if paused {
            RequestStanding::Paused
        } else {
            RequestStanding::Queued
        };
        assert_eq!(
            rig.outcome(&sender, &session, &id).await,
            RequestStatusOutcome::OnRecord {
                waiting_reason: Some(match reason {
                    Code::HistoryNotRestored =>
                        switchboard_session_payloads::WaitingReason::AgentGone,
                    Code::TurnRunning => switchboard_session_payloads::WaitingReason::TurnRunning,
                    other => panic!("unexpected reason {other:?}"),
                }),
                event_number: receipt.receipt_event_number,
                standing,
                refusal: None,
            }
        );
        assert_eq!(
            rig.ending(&sender, rig.command(&session, &id, queue("first")))
                .await,
            CommandEnding::Queued {
                event_number: head + 2,
                order: version(1),
                version: version(if paused { 3 } else { 2 })
            }
        );
        assert_eq!(rig.agent.call_count(), 0);
        rig.agent.end_turn();
        rig.service.dispatch_waiting(&session.key).await;
        if paused {
            assert_eq!(rig.agent.call_count(), 0);
            issue(&rig, &session, CommandAction::ResumeQueue).await;
        }
        assert_eq!(rig.agent.prompt_for(&id).expect("first").text, "first");
        assert_eq!(rig.agent.prompt_calls_for(&next), 0);
        rig.end_turn(&session).await;
        assert_eq!(rig.agent.prompt_calls_for(&id), 1);
        assert_eq!(rig.agent.prompt_calls_for(&next), 1);
    }
}

#[tokio::test]
async fn a_failed_pause_rolls_back_the_hand_back_and_keeps_the_claim_and_bytes() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("fault", Some(&shared)).await;
    rig.agent.begin_turn(turn("busy"));
    let body = two_kib_body(2);
    let (id, _) = stage(&rig, &driver(person(1), &shared), &session, &body).await;
    let blob = waiting_body(&rig, &session).await;
    let next = enqueue(&rig, &session, "next").await;
    alter_log(&rig, FAIL_PAUSE).await;
    rig.agent
        .set_placement(Placement::NotNow(Code::HistoryNotRestored));
    rig.end_turn(&session).await;
    assert_eq!(rig.agent.call_count(), 0);
    assert!(matches!(
        events(&rig, &session, &id).await.as_slice(),
        [CommandEvent::Queued { .. }, CommandEvent::Claimed { .. }]
    ));
    assert!(
        matches!(rig.waiting(&session).await.as_slice(), [entry] if entry.request_id == next && entry.state == WaitingState::Queued)
    );
    alter_log(&rig, REPAIR_PAUSE).await;
    rig.service.dispatch_waiting(&session.key).await;
    assert_eq!(rig.agent.prompt_calls_for(&next), 0);
    let waiting = rig.waiting(&session).await;
    assert_eq!(waiting, rig.rebuilt(&session).await);
    assert!(
        matches!(waiting.as_slice(),[a,b] if a.request_id==id && b.request_id==next && [a,b].iter().all(|e| e.hold_reason==Some(switchboard_session_payloads::WaitingReason::AgentGone)))
    );
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    assert!(
        matches!(rig.writer.read_body_blob(&session.key, &blob, 0, None).await.expect("body"),
        BodyBlobRead::Bytes { bytes, .. } if bytes == body.as_bytes())
    );
}

#[tokio::test]
async fn a_stop_or_restart_parks_the_returned_paste_until_resume() {
    for restart in [true, false] {
        let probe = Arc::new(TurnAtClaim::default());
        let mut rig = Rig::open_with_steps(probe.clone()).await;
        let shared = workspace(1);
        let session = rig.add_session("pause", Some(&shared)).await;
        rig.agent.begin_turn(turn("busy"));
        let body = two_kib_body(3);
        let (id, _) = stage(&rig, &driver(person(1), &shared), &session, &body).await;
        let blob = waiting_body(&rig, &session).await;
        probe.arm(&rig, turn("interloper"));
        rig.end_turn(&session).await;
        if restart {
            rig.agent.end_turn();
            rig = Box::pin(rig.restart()).await;
        } else {
            stop(&rig, &session).await;
            rig.end_turn(&session).await;
        }
        rig.service.dispatch_waiting(&session.key).await;
        let waiting = rig.waiting(&session).await;
        assert_eq!(waiting, rig.rebuilt(&session).await);
        assert!(
            matches!(waiting.as_slice(), [entry] if entry.version == 3 && entry.state == WaitingState::Paused)
        );
        assert_eq!(rig.agent.prompt_calls_for(&id), 0);
        assert!(
            matches!(rig.writer.read_body_blob(&session.key, &blob, 0, None).await.expect("body"),
            BodyBlobRead::Bytes { bytes, .. } if bytes == body.as_bytes())
        );
        issue(&rig, &session, CommandAction::ResumeQueue).await;
        assert_eq!(rig.agent.prompt_calls_for(&id), 1);
        assert_eq!(rig.agent.prompt_for(&id).expect("sent").text, body);
    }
}

#[tokio::test]
async fn returned_entries_only_accept_changes_at_the_current_version() {
    use switchboard_session_log::QueueChangeKind;
    for change in [
        QueueChangeKind::Delete,
        QueueChangeKind::PullBack,
        QueueChangeKind::SendNow,
    ] {
        let rig = Rig::open().await;
        let shared = workspace(1);
        let session = rig.add_session("change", Some(&shared)).await;
        rig.agent.begin_turn(turn("busy"));
        let body = two_kib_body(4);
        let (id, _) = stage(&rig, &driver(person(1), &shared), &session, &body).await;
        let blob = waiting_body(&rig, &session).await;
        let next = enqueue(&rig, &session, "next").await;
        rig.agent
            .set_placement(Placement::NotNow(Code::HistoryNotRestored));
        rig.end_turn(&session).await;
        let action = |expected_version| {
            let target_request_id = id.clone();
            match change {
                QueueChangeKind::Delete => CommandAction::DeleteQueued {
                    target_request_id,
                    expected_version,
                },
                QueueChangeKind::PullBack => CommandAction::PullBackQueued {
                    target_request_id,
                    expected_version,
                },
                QueueChangeKind::SendNow => CommandAction::SendQueuedNow {
                    target_request_id,
                    expected_version,
                },
            }
        };
        for stale in [1, 2] {
            assert!(matches!(
                issue(&rig, &session, action(version(stale))).await,
                CommandEnding::Refused {
                    reason: Code::VersionMismatch,
                    ..
                }
            ));
        }
        let result = issue(&rig, &session, action(version(3))).await;
        let read = rig
            .writer
            .read_body_blob(&session.key, &blob, 0, None)
            .await
            .expect("body");
        match change {
            QueueChangeKind::Delete => {
                assert!(matches!(
                    result,
                    CommandEnding::QueueChanged {
                        change: QueueChange::Deleted,
                        ..
                    }
                ));
                assert_eq!(read, BodyBlobRead::Released);
            }
            QueueChangeKind::PullBack => {
                assert!(
                    matches!(result, CommandEnding::QueueChanged {change: QueueChange::PulledBack {parts}, ..}
                    if matches!(parts.as_slice(), [switchboard_session_calls::PulledBackPart::ByReference { body_ref, .. }] if body_ref.blob_id == blob))
                );
                assert!(
                    matches!(read, BodyBlobRead::Bytes {bytes, ..} if bytes == body.as_bytes())
                );
            }
            QueueChangeKind::SendNow => {
                assert!(matches!(
                    result,
                    CommandEnding::QueueChanged {
                        change: QueueChange::Released,
                        ..
                    }
                ));
                assert_eq!(rig.agent.prompt_for(&id).expect("sent").text, body);
                rig.end_turn(&session).await;
            }
        }
        assert_eq!(
            rig.agent.prompt_calls_for(&id),
            usize::from(change == QueueChangeKind::SendNow)
        );
        assert_eq!(rig.agent.prompt_calls_for(&next), 0);
        assert_eq!(rig.waiting(&session).await, rig.rebuilt(&session).await);
    }
}

#[tokio::test]
async fn a_lost_handover_can_only_be_taken_back_or_deleted() {
    for delete in [false, true] {
        let rig = Rig::open().await;
        let shared = workspace(1);
        let session = rig.add_session("uncertain", Some(&shared)).await;
        rig.agent.begin_turn(turn("busy"));
        let body = two_kib_body(5);
        let sender = driver(person(1), &shared);
        let (id, _) = stage(&rig, &sender, &session, &body).await;
        let blob = waiting_body(&rig, &session).await;
        let next = enqueue(&rig, &session, "later").await;
        rig.agent.answer_next([Placement::Lost]);
        rig.end_turn(&session).await;
        let held = rig.waiting(&session).await;
        assert_eq!(held, rig.rebuilt(&session).await);
        assert_eq!(held[0].request_id, id);
        assert_eq!(
            held[0].hold_reason,
            Some(switchboard_session_payloads::WaitingReason::MayHaveBeenSent)
        );
        assert!(matches!(
            rig.outcome(&sender, &session, &id).await,
            RequestStatusOutcome::OnRecord {
                standing: RequestStanding::MayHaveHappened,
                waiting_reason: Some(switchboard_session_payloads::WaitingReason::MayHaveBeenSent),
                ..
            }
        ));
        let expected_version = version(held[0].version);
        let send = CommandAction::SendQueuedNow {
            target_request_id: id.clone(),
            expected_version,
        };
        assert!(matches!(
            issue(&rig, &session, send).await,
            CommandEnding::Refused { .. }
        ));
        rig.end_turn(&session).await;
        assert_eq!(rig.agent.prompt_calls_for(&next), 1);
        rig.end_turn(&session).await;
        issue(&rig, &session, CommandAction::ResumeQueue).await;
        let rig = rig.restart().await;
        assert_eq!(rig.waiting(&session).await, [held[0].clone()]);
        let action = if delete {
            CommandAction::DeleteQueued {
                target_request_id: id.clone(),
                expected_version,
            }
        } else {
            CommandAction::PullBackQueued {
                target_request_id: id.clone(),
                expected_version,
            }
        };
        let reply = issue(&rig, &session, action).await;
        let saved = rig
            .writer
            .read_body_blob(&session.key, &blob, 0, None)
            .await
            .unwrap();
        if delete {
            assert!(matches!(
                reply,
                CommandEnding::QueueChanged {
                    change: QueueChange::Deleted,
                    ..
                }
            ));
            assert_eq!(saved, BodyBlobRead::Released);
        } else {
            assert!(
                matches!(reply, CommandEnding::QueueChanged {change:QueueChange::PulledBack {parts},..} if matches!(&parts[..],[switchboard_session_calls::PulledBackPart::ByReference {body_ref,..}] if body_ref.blob_id==blob))
            );
            assert!(matches!(saved,BodyBlobRead::Bytes{bytes,..} if bytes==body.as_bytes()));
        }
        assert_eq!(rig.agent.prompt_calls_for(&id), 1);
        assert!(rig.waiting(&session).await.is_empty());
        assert!(rig.rebuilt(&session).await.is_empty());
    }
}

#[tokio::test]
async fn a_lost_answer_with_a_failed_hold_recovers_exactly_once() {
    for restart in [false, true] {
        let mut rig = Rig::open().await;
        let session = rig.add_session("owed", Some(&workspace(1))).await;
        rig.agent.begin_turn(turn("busy"));
        let id = enqueue(&rig, &session, "keep this").await;
        rig.agent.answer_next([Placement::Lost]);
        alter_log(&rig, FAIL_PAUSE).await;
        rig.end_turn(&session).await;
        let receipt = rig
            .writer
            .receipt(&session.key, id.as_str())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(receipt.state, CommandReceiptState::Claimed);
        assert!(rig.waiting(&session).await.is_empty());
        alter_log(&rig, REPAIR_PAUSE).await;
        if restart {
            rig = Box::pin(rig.restart()).await;
        }
        rig.service.dispatch_waiting(&session.key).await;
        rig.service.dispatch_waiting(&session.key).await;
        assert_eq!(rig.agent.prompt_calls_for(&id), 1);
        let held = rig.waiting(&session).await;
        assert_eq!(held, rig.rebuilt(&session).await);
        assert!(
            matches!(&held[..],[entry] if entry.request_id==id && entry.hold_reason==Some(switchboard_session_payloads::WaitingReason::MayHaveBeenSent))
        );
        assert_eq!(events(&rig, &session, &id).await.len(), 3);
        assert_eq!(
            rig.writer
                .receipt(&session.key, id.as_str())
                .await
                .unwrap()
                .unwrap(),
            receipt
        );
    }
}

#[tokio::test]
async fn changed_connection_rechecks_once_then_requires_a_person() {
    for twice in [false, true] {
        let rig = Rig::open().await;
        let session = rig.add_session("changed", Some(&workspace(1))).await;
        rig.agent.begin_turn(turn("busy"));
        let id = enqueue(&rig, &session, "keep").await;
        let next = enqueue(&rig, &session, "later").await;
        rig.agent.answer_next(std::iter::repeat_n(
            Placement::NotNow(Code::SessionStateChanged),
            if twice { 2 } else { 1 },
        ));
        rig.end_turn(&session).await;
        assert!(rig.agent.answered_all());
        let history = events(&rig, &session, &id).await;
        assert_eq!(
            history
                .iter()
                .filter(|e| matches!(
                    e,
                    CommandEvent::HandedBack {
                        reason: Code::SessionStateChanged,
                        ..
                    }
                ))
                .count(),
            if twice { 2 } else { 1 }
        );
        let waiting = rig.waiting(&session).await;
        assert_eq!(waiting, rig.rebuilt(&session).await);
        if twice {
            assert_eq!(waiting.len(), 2);
            assert!(
                waiting.iter().all(|e| e.hold_reason
                    == Some(switchboard_session_payloads::WaitingReason::AgentGone))
            );
            rig.service.dispatch_waiting(&session.key).await;
            assert_eq!(rig.agent.prompt_calls_for(&id), 0);
            issue(&rig, &session, CommandAction::ResumeQueue).await;
        }
        assert_eq!(rig.agent.prompt_calls_for(&id), 1);
        assert_eq!(rig.agent.prompt_calls_for(&next), 0);
        rig.end_turn(&session).await;
        assert_eq!(rig.agent.prompt_calls_for(&next), 1);
    }
}

#[tokio::test]
async fn placement_close_and_archive_have_distinct_endings() {
    for code in [Code::SessionClosed, Code::SessionArchived] {
        let rig = Rig::open().await;
        let session = rig.add_session("closing", Some(&workspace(1))).await;
        rig.agent.begin_turn(turn("busy"));
        let first = enqueue(&rig, &session, "first").await;
        let second = enqueue(&rig, &session, "second").await;
        rig.agent.answer_next([Placement::NotNow(code)]);
        rig.end_turn(&session).await;
        let waiting = rig.waiting(&session).await;
        assert_eq!(waiting, rig.rebuilt(&session).await);
        if code == Code::SessionClosed {
            assert_eq!(waiting.len(), 2);
            assert!(waiting.iter().all(|entry| entry.hold_reason
                == Some(switchboard_session_payloads::WaitingReason::SessionClosed)));
        } else {
            assert!(waiting.is_empty());
            for target in [&first, &second] {
                let receipt = rig
                    .writer
                    .receipt(&session.key, target.as_str())
                    .await
                    .expect("read")
                    .expect("receipt");
                assert_eq!(receipt.refusal, Some(Code::SessionArchived));
            }
        }
        assert_eq!(rig.agent.call_count(), 0);
    }
}

#[tokio::test]
async fn signing_in_is_an_agent_hold_but_an_immediate_request_keeps_its_refusal() {
    let rig = Rig::open().await;
    let session = rig.add_session("login", Some(&workspace(1))).await;
    rig.agent
        .answer_next([Placement::SignInRequired, Placement::SignInRequired]);
    assert!(matches!(
        issue(&rig, &session, auto("now")).await,
        CommandEnding::Refused {
            reason: Code::PermissionWithdrawn,
            ..
        }
    ));
    rig.agent.begin_turn(turn("busy"));
    let id = enqueue(&rig, &session, "queued").await;
    rig.end_turn(&session).await;
    assert!(
        matches!(rig.waiting(&session).await.as_slice(),[entry] if entry.hold_reason==Some(switchboard_session_payloads::WaitingReason::AgentGone))
    );
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    issue(&rig, &session, CommandAction::ResumeQueue).await;
    assert_eq!(rig.agent.prompt_calls_for(&id), 1);
}

#[derive(Default)]
struct ChangeAtHandBack(Mutex<Option<(Arc<MadeUpAgent>, Code)>>);

impl CommandStepProbe for ChangeAtHandBack {
    fn reached(&self, step: CommandStep) {
        if step == CommandStep::QueueChangeFlushed
            && let Some((agent, code)) = self.0.lock().expect("probe").take()
        {
            agent.refuse_new_work(code);
        }
    }
}

#[tokio::test]
async fn a_changed_connection_rechecks_persistent_state_before_retrying_the_agent() {
    use switchboard_session_payloads::WaitingReason;
    for code in [
        Code::RecordingBehind,
        Code::SessionClosed,
        Code::SessionArchived,
    ] {
        let probe = Arc::new(ChangeAtHandBack::default());
        let rig = Rig::open_with_steps(probe.clone()).await;
        let session = rig.add_session("recheck", Some(&workspace(1))).await;
        rig.agent.begin_turn(turn("busy"));
        let id = enqueue(&rig, &session, "first").await;
        *probe.0.lock().expect("probe") = Some((rig.agent.clone(), code));
        rig.agent
            .answer_next([Placement::NotNow(Code::SessionStateChanged)]);
        rig.end_turn(&session).await;
        assert_eq!(rig.agent.prompt_calls_for(&id), 0);
        let waiting = rig.waiting(&session).await;
        assert_eq!(waiting, rig.rebuilt(&session).await);
        match code {
            Code::SessionArchived => {
                assert!(waiting.is_empty());
                assert_eq!(
                    rig.writer
                        .receipt(&session.key, id.as_str())
                        .await
                        .expect("read")
                        .expect("stored")
                        .refusal,
                    Some(code)
                );
            }
            Code::SessionClosed => assert!(
                matches!(waiting.as_slice(),[entry] if entry.hold_reason==Some(WaitingReason::SessionClosed))
            ),
            Code::RecordingBehind => {
                assert!(
                    matches!(waiting.as_slice(),[entry] if entry.state==WaitingState::Queued && entry.version==2)
                );
                assert!(matches!(
                    rig.outcome(&driver(person(1), &workspace(1)), &session, &id)
                        .await,
                    RequestStatusOutcome::OnRecord {
                        waiting_reason: Some(WaitingReason::RecordingBehind),
                        ..
                    }
                ));
            }
            unexpected => panic!("unexpected test condition {unexpected:?}"),
        }
    }
}
