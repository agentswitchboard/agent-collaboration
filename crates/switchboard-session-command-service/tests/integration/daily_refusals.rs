use crate::support::command_rig::{Rig, driver, person, queue, start, turn, workspace};
use std::sync::Arc;
use switchboard_session_calls::{
    CommandAction as Action, CommandEnding as Ending, RequestStanding, RequestStatusOutcome,
};
use switchboard_session_command_service::{CommandStep, CommandStepProbe, ControlOutcome};
use switchboard_session_log::WaitingState;
use switchboard_session_payloads::CommandRefusalCode as Reason;

#[tokio::test]
async fn close_restores_only_its_own_pause_and_keeps_an_unknown_close_paused() {
    let action = Action::CloseSession;
    for (paused, outcome, expected) in [
        (
            false,
            ControlOutcome::Refused(
                switchboard_session_payloads::CommandRefusalCode::PermissionWithdrawn,
            ),
            WaitingState::Queued,
        ),
        (
            true,
            ControlOutcome::Refused(
                switchboard_session_payloads::CommandRefusalCode::PermissionWithdrawn,
            ),
            WaitingState::Paused,
        ),
        (false, ControlOutcome::Lost, WaitingState::Paused),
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
            ControlOutcome::Refused(
                switchboard_session_payloads::CommandRefusalCode::PermissionWithdrawn,
            ) => assert!(matches!(
                answer,
                Ending::Refused {
                    reason: Reason::PermissionWithdrawn,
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
    *rig.agent.daily.close.lock().expect("close") = Some(ControlOutcome::Refused(
        switchboard_session_payloads::CommandRefusalCode::PermissionWithdrawn,
    ));
    let close = rig.command(&session, &rig.new_request_id(), Action::CloseSession);
    assert!(matches!(
        rig.ending(&who, close).await,
        Ending::Refused {
            reason: Reason::PermissionWithdrawn,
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
        child_session_id: "child".parse().expect("id"),
    });
    let fork = rig.command(
        &session,
        &rig.new_request_id(),
        Action::ForkSession { cut_item_id: None },
    );
    let forked = rig.ending(&sender, fork.clone()).await;
    assert!(matches!(forked, Ending::Forked { .. }));
    let rename = rig.command(
        &session,
        &rig.new_request_id(),
        Action::RenameSession {
            title: "Before archive".into(),
        },
    );
    let renamed = rig.ending(&sender, rename.clone()).await;
    assert!(matches!(&renamed, Ending::Renamed { title, .. } if title == "Before archive"));
    let publishes = rig.central.publish_attempts();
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
    for request in [&fork, &rename, &prompt] {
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
                waiting_reason: None,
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
    assert_eq!(rig.ending(&sender, rename.clone()).await, renamed);
    assert!(matches!(
        rig.ending(&sender, prompt).await,
        Ending::Refused {
            reason: Reason::SessionArchived,
            ..
        }
    ));
    let unknown = rig.new_request_id();
    let retirement = rig.outcome(&sender, &session, &unknown).await;
    assert!(matches!(
        retirement,
        RequestStatusOutcome::NotAdmitted { .. }
    ));
    assert_eq!(rig.outcome(&sender, &session, &unknown).await, retirement);
    assert_eq!(rig.newest(&session).await, head + 1);
    let head = rig.newest(&session).await;
    assert_eq!(rig.newest(&session).await, head);
    assert_eq!(rig.agent.call_count(), calls);
    let rig = rig.restart().await;
    assert_eq!(rig.ending(&sender, rename).await, renamed);
    assert_eq!(rig.newest(&session).await, head);
    assert_eq!(rig.central.publish_attempts(), publishes);
    assert_eq!(rig.agent.call_count(), calls);
}

#[tokio::test]
async fn an_explicit_start_rejects_a_head_advanced_by_a_refusal() {
    let rig = Rig::open().await;
    let who = driver(person(1), &workspace(1));
    let session = rig.add_session("idle", Some(&workspace(1))).await;
    let idle = rig.idle_state(&session).await;
    let rewind = rig.command(&session, &rig.new_request_id(), Action::RewindSession);
    let answer = rig.ending(&who, rewind.clone()).await;
    let Ending::Refused {
        reason: Reason::RewindUnsupported,
        event_number: Some(number),
        ..
    } = answer
    else {
        panic!("{answer:?}")
    };
    assert_eq!(rig.ending(&who, rewind.clone()).await, answer);
    assert_eq!(
        rig.outcome(&who, &session, &rewind.request_id).await,
        RequestStatusOutcome::OnRecord {
            waiting_reason: None,
            event_number: number,
            standing: RequestStanding::Refused,
            refusal: Some(Reason::RewindUnsupported)
        }
    );
    let request = rig.command(&session, &rig.new_request_id(), start("begin", idle));
    assert!(matches!(
        rig.ending(&who, request).await,
        Ending::Refused {
            reason: Reason::SessionStateChanged,
            ..
        }
    ));
    assert_eq!(rig.agent.call_count(), 0);
}
