use crate::support::{
    command_rig::{Rig, driver, person, queue, start, turn, workspace},
    made_up_agent::CallHold,
};
use std::sync::{Arc, atomic::Ordering::SeqCst};
use switchboard_session_calls::{
    CommandAction as Action, CommandEnding as Ending, RequestStanding, RequestStatusOutcome,
};
use switchboard_session_command_service::{CloseOutcome, CommandStep, CommandStepProbe};
use switchboard_session_log::WaitingState;
use switchboard_session_payloads::CommandRefusalCode as Reason;

#[tokio::test]
async fn close_restores_only_its_own_pause_and_keeps_an_unknown_close_paused() {
    for action in [Action::CloseSession, Action::ArchiveSession] {
        for (paused, outcome, expected) in [
            (false, CloseOutcome::Refused, WaitingState::Queued),
            (true, CloseOutcome::Refused, WaitingState::Paused),
            (false, CloseOutcome::Lost, WaitingState::Paused),
        ] {
            let rig = Rig::open().await;
            let sender = driver(person(1), &workspace(1));
            let session = rig.add_session("close", Some(&workspace(1))).await;
            rig.agent.begin_turn(turn("open"));
            let queued = rig.command(&session, &rig.new_request_id(), queue("wait"));
            assert!(matches!(
                rig.ending(&sender, queued).await,
                Ending::Queued { .. }
            ));
            if paused {
                let close = rig.command(&session, &rig.new_request_id(), Action::CloseSession);
                assert!(matches!(
                    rig.ending(&sender, close).await,
                    Ending::Closed { .. }
                ));
            }
            *rig.agent.daily.close.lock().expect("close") = Some(outcome);
            let request = rig.command(&session, &rig.new_request_id(), action.clone());
            let answer = rig.ending(&sender, request.clone()).await;
            match outcome {
                CloseOutcome::Refused => assert!(matches!(
                    answer,
                    Ending::Refused {
                        reason: Reason::CloseRefused,
                        ..
                    }
                )),
                _ => assert!(matches!(answer, Ending::MayHaveHappened { .. })),
            }
            assert_eq!(rig.ending(&sender, request).await, answer);
            let waiting = rig.waiting(&session).await;
            assert_eq!(waiting.len(), 1);
            assert_eq!(waiting[0].state, expected);
            assert_eq!(rig.rebuilt(&session).await, waiting);
        }
    }
}

#[tokio::test]
async fn refused_close_dispatches_a_waiting_prompt_when_the_turn_has_ended() {
    let rig = Rig::open().await;
    let who = driver(person(1), &workspace(1));
    let session = rig.add_session("idle", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("first"));
    let queued = rig.command(&session, &rig.new_request_id(), queue("next"));
    assert!(matches!(
        rig.ending(&who, queued.clone()).await,
        Ending::Queued { .. }
    ));
    rig.agent.end_turn();
    *rig.agent.daily.close.lock().expect("close") = Some(CloseOutcome::Refused);
    let close = rig.command(&session, &rig.new_request_id(), Action::CloseSession);
    assert!(matches!(
        rig.ending(&who, close).await,
        Ending::Refused {
            reason: Reason::CloseRefused,
            ..
        }
    ));
    assert_eq!(rig.agent.prompt_calls_for(&queued.request_id), 1);
}

#[tokio::test]
async fn permission_withdrawn_after_pause_leaves_the_queue_runnable() {
    struct Withdraw(std::sync::OnceLock<Arc<switchboard_session_read_service::RevocationGate>>);
    impl CommandStepProbe for Withdraw {
        fn reached(&self, step: CommandStep) {
            if step == CommandStep::QueueChangeFlushed
                && let Some(gate) = self.0.get()
            {
                gate.advance_workspace_auth_epoch(&person(1), &workspace(1), 2);
            }
        }
    }
    let steps = Arc::new(Withdraw(std::sync::OnceLock::new()));
    let rig = Rig::open_with_steps(steps.clone()).await;
    let who = driver(person(1), &workspace(1));
    let session = rig.add_session("withdraw", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("first"));
    let queued = rig.command(&session, &rig.new_request_id(), queue("next"));
    assert!(matches!(
        rig.ending(&who, queued).await,
        Ending::Queued { .. }
    ));
    assert!(steps.0.set(rig.gate.clone()).is_ok());
    let close = rig.command(&session, &rig.new_request_id(), Action::ArchiveSession);
    assert!(matches!(
        rig.ending(&who, close).await,
        Ending::Refused {
            reason: Reason::PermissionWithdrawn,
            ..
        }
    ));
    assert_eq!(rig.waiting(&session).await[0].state, WaitingState::Queued);
    assert!(rig.agent.running().is_some());
}

#[tokio::test]
async fn a_recorded_side_refusal_does_not_invalidate_an_idle_start() {
    let rig = Rig::open().await;
    let who = driver(person(1), &workspace(1));
    let session = rig.add_session("idle", Some(&workspace(1))).await;
    let idle = rig.idle_state(&session).await;
    let request = rig.command(
        &session,
        &rig.new_request_id(),
        Action::SideChat {
            question: "private question".into(),
            side_chat_id: Some("missing".into()),
        },
    );
    let answer = rig.ending(&who, request.clone()).await;
    let Ending::Refused {
        reason: Reason::SideChatUnsupported,
        event_number: Some(number),
        ..
    } = answer
    else {
        panic!("{answer:?}")
    };
    assert_eq!(rig.ending(&who, request.clone()).await, answer);
    assert_eq!(
        rig.outcome(&who, &session, &request.request_id).await,
        RequestStatusOutcome::OnRecord {
            event_number: number,
            standing: RequestStanding::Refused,
            refusal: Some(Reason::SideChatUnsupported)
        }
    );
    let records = rig
        .writer
        .request_events(&session.key, request.request_id.as_str())
        .await
        .expect("events");
    assert!(!format!("{records:?}").contains("private question"));
    let start = rig.command(&session, &rig.new_request_id(), start("begin", idle));
    assert!(matches!(
        rig.ending(&who, start).await,
        Ending::Started { .. }
    ));
}

#[tokio::test]
async fn archive_drops_all_its_chats_and_an_inflight_answer_is_unknown() {
    let rig = Rig::open().await;
    let parent = rig.add_session("archiving", Some(&workspace(1))).await;
    let other = rig.add_session("untouched", Some(&workspace(1))).await;
    let ask = || Action::SideChat {
        question: "still private".into(),
        side_chat_id: None,
    };
    for (session, sender) in [(&parent, 1), (&parent, 2), (&other, 1)] {
        let request = rig.command(session, &rig.new_request_id(), ask());
        assert!(matches!(
            rig.ending(&driver(person(sender), &workspace(1)), request)
                .await,
            Ending::SideChatAnswered { .. }
        ));
    }
    let hold = Arc::new(CallHold::default());
    *rig.agent.daily.hold.lock().expect("hold") = Some(hold.clone());
    let who = driver(person(3), &workspace(1));
    let request = rig.command(&parent, &rig.new_request_id(), ask());
    let (answer, ()) = tokio::join!(rig.ending(&who, request.clone()), async {
        hold.arrived().await;
        let archive = rig.command(&parent, &rig.new_request_id(), Action::ArchiveSession);
        assert!(matches!(
            rig.ending(&who, archive).await,
            Ending::Archived { .. }
        ));
        hold.release();
    });
    let rows = rig
        .writer
        .request_events(&parent.key, request.request_id.as_str())
        .await
        .expect("events");
    assert_eq!(rows.len(), 2);
    assert_eq!(
        answer,
        Ending::MayHaveHappened {
            event_number: rows[1].event_number
        }
    );
    assert_eq!(rig.agent.daily.dropped.load(SeqCst), 3);
    rig.service.shutdown_side_chats();
    assert_eq!(rig.agent.daily.dropped.load(SeqCst), 4);
}

#[tokio::test]
async fn compact_preserves_the_agents_refusal() {
    let rig = Rig::open().await;
    rig.agent.enable_compact();
    let session = rig.add_session("compact", Some(&workspace(1))).await;
    let who = driver(person(1), &workspace(1));
    *rig.agent.daily.compact_refusal.lock().expect("reason") = Some(Reason::HistoryNotRestored);
    let request = rig.command(&session, &rig.new_request_id(), Action::CompactSession);
    let answer = rig.ending(&who, request.clone()).await;
    assert!(matches!(
        answer,
        Ending::Refused {
            reason: Reason::HistoryNotRestored,
            ..
        }
    ));
    assert_eq!(rig.ending(&who, request).await, answer);
}

#[tokio::test]
async fn archived_repeats_and_status_read_the_original_log_without_effects() {
    use switchboard_session_calls::RequestStatusResponse;
    use switchboard_session_command_service::ForkOutcome;
    let rig = Rig::open().await;
    let session = rig.add_session("replay", Some(&workspace(1))).await;
    let sender = driver(person(1), &workspace(1));
    let other = driver(person(2), &workspace(1));
    rig.agent.script_fork(ForkOutcome::Forked {
        accept: tokio::sync::oneshot::channel().0,
        child_session_id: "child".parse().expect("id"),
    });
    let fork = rig.command(
        &session,
        &rig.new_request_id(),
        Action::ForkSession { cut_item_id: None },
    );
    let forked = rig.ending(&sender, fork.clone()).await;
    assert!(matches!(forked, Ending::Forked { .. }));
    let ask = rig.command(
        &session,
        &rig.new_request_id(),
        Action::SideChat {
            question: "remember".into(),
            side_chat_id: None,
        },
    );
    let answered = rig.ending(&sender, ask.clone()).await;
    assert!(matches!(answered, Ending::SideChatAnswered { .. }));
    rig.agent.begin_turn(turn("working"));
    let prompt = rig.command(&session, &rig.new_request_id(), queue("waiting"));
    assert!(matches!(
        rig.ending(&sender, prompt.clone()).await,
        Ending::Queued { .. }
    ));
    let archive = rig.command(&session, &rig.new_request_id(), Action::ArchiveSession);
    assert!(matches!(
        rig.ending(&sender, archive).await,
        Ending::Archived { .. }
    ));
    rig.directory.settle(&session.address.session_id);
    let head = rig.newest(&session).await;
    let calls = rig.agent.call_count();
    for request in [&fork, &ask, &prompt] {
        let receipt = rig
            .writer
            .receipt(&session.key, request.request_id.as_str())
            .await
            .expect("read")
            .expect("receipt");
        let refusal = (request == &prompt).then_some(Reason::SessionArchived);
        let standing = if refusal.is_some() {
            RequestStanding::FailedBeforeEffect
        } else {
            RequestStanding::Ended
        };
        assert_eq!(
            rig.outcome(&sender, &session, &request.request_id).await,
            RequestStatusOutcome::OnRecord {
                event_number: receipt.receipt_event_number,
                standing,
                refusal
            }
        );
        assert_eq!(
            rig.status(&other, &session, &request.request_id).await,
            RequestStatusResponse::Refused
        );
        let changed = rig.command(&session, &request.request_id, Action::CloseSession);
        for answer in [
            rig.ending(&other, request.clone()).await,
            rig.ending(&sender, changed).await,
        ] {
            assert!(matches!(
                answer,
                Ending::Refused {
                    reason: Reason::RequestIdConflict,
                    event_number: None,
                    ..
                }
            ));
        }
    }
    assert_eq!(rig.ending(&sender, fork).await, forked);
    assert_eq!(rig.ending(&sender, ask.clone()).await, answered);
    assert!(matches!(
        rig.ending(&sender, prompt).await,
        Ending::Refused {
            reason: Reason::SessionArchived,
            ..
        }
    ));
    assert_eq!(
        rig.outcome(&sender, &session, &rig.new_request_id()).await,
        RequestStatusOutcome::CannotTellYet
    );
    assert_eq!(rig.newest(&session).await, head);
    assert_eq!(rig.agent.call_count(), calls);
    let rig = rig.restart().await;
    assert_eq!(rig.ending(&sender, ask).await, answered);
    assert_eq!(rig.newest(&session).await, head);
    assert_eq!(rig.agent.daily.side.load(SeqCst), 1);
    assert_eq!(rig.agent.call_count(), calls);
}
