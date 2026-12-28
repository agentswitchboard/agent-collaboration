use crate::support::command_rig::{
    Rig, auto, driver, interrupt, person, queue, steer, turn, workspace,
};
use std::sync::{Arc, atomic::Ordering::SeqCst};
use switchboard_session_calls::{CommandAction as Action, CommandEnding as Ending};
use switchboard_session_payloads::CommandRefusalCode as Reason;

#[tokio::test]
async fn compaction_replays_claim_after_restart_and_never_projects_a_user_item() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("compact", Some(&workspace(1))).await;
    rig.agent.enable_compact();
    let request = rig.command(&session, &rig.new_request_id(), Action::CompactSession);
    let first = rig.ending(&sender, request.clone()).await;
    assert!(
        matches!(&first,Ending::CompactionStarted{turn_id,..} if Some(turn_id)==rig.agent.running().as_ref()),
        "{first:?}"
    );
    assert_eq!(rig.ending(&sender, request.clone()).await, first);
    let busy = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), Action::CompactSession),
        )
        .await;
    assert!(matches!(
        busy,
        Ending::Refused {
            reason: Reason::TurnRunning,
            ..
        }
    ));
    let rig = rig.restart().await;
    assert_eq!(rig.ending(&sender, request).await, first);
    assert_eq!(rig.agent.daily.compact.load(SeqCst), 1);
    assert!(
        rig.writer
            .placed_unseen_prompts(&session.key)
            .await
            .expect("read placements")
            .is_empty()
    );
}

#[tokio::test]
async fn an_unsettled_stop_fences_compaction() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("stop", Some(&workspace(1))).await;
    rig.agent.enable_compact();
    let running = turn("active");
    rig.agent.begin_turn(running.clone());
    let stop = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), interrupt(&running)),
        )
        .await;
    assert!(matches!(stop, Ending::StopRequested { .. }));
    let answer = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), Action::CompactSession),
        )
        .await;
    assert!(
        matches!(
            answer,
            Ending::Refused {
                reason: Reason::StopNotSettled,
                ..
            }
        ),
        "{answer:?}"
    );
    assert_eq!(rig.agent.daily.compact.load(SeqCst), 0);
}

#[tokio::test]
async fn lost_archive_before_effect_allows_a_new_prompt_after_the_stop_settles() {
    stop_after_lost_archive(false).await;
}

#[tokio::test]
async fn lost_archive_after_effect_keeps_the_session_archived_after_the_turn_ends() {
    stop_after_lost_archive(true).await;
}

async fn stop_after_lost_archive(applied: bool) {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("lost-archive", Some(&workspace(1))).await;
    let request = |action| rig.command(&session, &rig.new_request_id(), action);
    let first = rig.ending(&sender, request(auto("first"))).await;
    let Ending::Started { turn_id, .. } = first else {
        panic!("expected a running turn, got {first:?}");
    };
    *rig.central.lost_end.lock().expect("script") = Some(applied);
    let archive = rig.ending(&sender, request(Action::ArchiveSession)).await;
    assert!(
        matches!(archive, Ending::MayHaveHappened { .. }),
        "{archive:?}"
    );
    assert_eq!(rig.central.ends.load(SeqCst), 1);

    let calls = rig.agent.call_count();
    let stop = rig.ending(&sender, request(interrupt(&turn_id))).await;
    if applied {
        assert!(
            matches!(
                stop,
                Ending::Refused {
                    reason: Reason::SessionArchived,
                    ..
                }
            ),
            "{stop:?}"
        );
        // Central's effect already ended the turn. Deliver its notification now.
        assert!(rig.agent.running().is_none());
        rig.service.turn_ended(&session.key, &turn_id).await;
    } else {
        assert!(
            matches!(&stop, Ending::StopRequested { turn_id: stopped, .. } if stopped == &turn_id),
            "{stop:?}"
        );
        assert_eq!(rig.end_turn(&session).await, turn_id);
    }

    let next = request(auto("next"));
    let answer = rig.ending(&sender, next.clone()).await;
    if applied {
        assert!(
            matches!(
                answer,
                Ending::Refused {
                    reason: Reason::SessionArchived,
                    ..
                }
            ),
            "{answer:?}"
        );
        assert_eq!(rig.agent.call_count(), calls);
        assert!(rig.agent.running().is_none());
    } else {
        assert!(
            matches!(&answer, Ending::Started { turn_id: started, .. }
            if *started != turn_id && rig.agent.running().as_ref() == Some(started)),
            "{answer:?}"
        );
        assert_eq!(rig.agent.prompt_calls_for(&next.request_id), 1);
    }
}

#[tokio::test]
async fn close_and_failed_archive_keep_the_queue_until_central_confirms() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("archive", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("open"));
    let mut queued = Vec::new();
    for question in ["one", "two", "three"] {
        let id = rig.new_request_id();
        queued.push(id.clone());
        assert!(matches!(
            rig.ending(&sender, rig.command(&session, &id, queue(question)))
                .await,
            Ending::Queued { .. }
        ));
    }
    rig.central.refuse_registrations(true);
    for action in [Action::CloseSession, Action::ArchiveSession] {
        let request = rig.command(&session, &rig.new_request_id(), action.clone());
        let result = rig.ending(&sender, request.clone()).await;
        if action == Action::CloseSession {
            assert!(matches!(result, Ending::Closed { .. }))
        } else {
            assert!(matches!(result, Ending::MayHaveHappened { .. }))
        }
        assert_eq!(result, rig.ending(&sender, request).await);
        rig.service.turn_ended(&session.key, &turn("open")).await;
        let waiting = rig.waiting(&session).await;
        assert_eq!(waiting.len(), 3);
        assert!(
            waiting
                .iter()
                .all(|entry| entry.state == switchboard_session_log::WaitingState::Paused)
        );
    }
    rig.central.refuse_registrations(false);
    let request = rig.command(&session, &rig.new_request_id(), Action::ArchiveSession);
    let archived = rig.ending(&sender, request.clone()).await;
    assert!(matches!(archived, Ending::Archived { .. }), "{archived:?}");
    assert_eq!(archived, rig.ending(&sender, request).await);
    assert!(rig.waiting(&session).await.is_empty());
    for id in queued {
        let row = rig
            .writer
            .receipt(&session.key, id.as_str())
            .await
            .expect("read")
            .expect("receipt");
        assert_eq!(row.refusal, Some(Reason::SessionArchived));
    }
    for action in [
        Action::CompactSession,
        Action::RenameSession {
            title: "new".into(),
        },
        Action::ReopenSession,
    ] {
        assert!(matches!(
            rig.ending(
                &sender,
                rig.command(&session, &rig.new_request_id(), action)
            )
            .await,
            Ending::Refused {
                reason: Reason::SessionArchived,
                ..
            }
        ));
    }
}

#[tokio::test]
async fn steer_then_interrupt_reaches_the_same_running_turn() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let parent = rig.add_session("stream", Some(&workspace(1))).await;
    let running = turn("busy");
    rig.agent.begin_turn(running.clone());
    let steer = rig
        .ending(
            &sender,
            rig.command(&parent, &rig.new_request_id(), steer("continue", &running)),
        )
        .await;
    assert!(matches!(steer, Ending::Steered { .. }), "{steer:?}");
    let stop = rig
        .ending(
            &sender,
            rig.command(&parent, &rig.new_request_id(), interrupt(&running)),
        )
        .await;
    assert!(matches!(stop, Ending::StopRequested { .. }));
}

#[tokio::test]
async fn after_catch_up_settles_a_lost_end_retry_completes_only_local_work() {
    for fresh in [false, true] {
        let rig = Rig::open().await;
        let other = driver(person(2), &workspace(1));
        let driver = driver(person(1), &workspace(1));
        let session = rig.add_session("catch-up", Some(&workspace(1))).await;
        rig.agent.begin_turn(turn("working"));
        let waiting = rig.new_request_id();
        assert!(matches!(
            rig.ending(&driver, rig.command(&session, &waiting, queue("wait")))
                .await,
            Ending::Queued { .. }
        ));
        rig.central.refuse_registrations(true);
        let archive = rig.command(&session, &rig.new_request_id(), Action::ArchiveSession);
        assert!(matches!(
            rig.ending(&driver, archive.clone()).await,
            Ending::MayHaveHappened { .. }
        ));
        rig.directory.settle(&session.address.session_id);
        rig.agent.refuse_new_work(Reason::SessionArchived);
        let request = if fresh {
            rig.command(&session, &rig.new_request_id(), Action::ArchiveSession)
        } else {
            archive
        };
        let reply = rig.ending(&driver, request.clone()).await;
        assert!(matches!(reply, Ending::Archived { .. }), "{reply:?}");
        assert!(rig.waiting(&session).await.is_empty());
        let row = rig
            .writer
            .receipt(&session.key, waiting.as_str())
            .await
            .expect("read")
            .expect("receipt");
        assert_eq!(row.refusal, Some(Reason::SessionArchived));
        let rig = rig.restart().await;
        assert_eq!(rig.ending(&driver, request.clone()).await, reply);
        assert!(matches!(
            rig.outcome(&driver, &session, &request.request_id).await,
            switchboard_session_calls::RequestStatusOutcome::OnRecord {
                standing: switchboard_session_calls::RequestStanding::Ended,
                refusal: None,
                ..
            }
        ));
        let before = rig.event_rows().await;
        let fresh = rig.command(&session, &rig.new_request_id(), Action::ArchiveSession);
        assert!(matches!(
            rig.ending(&driver, fresh).await,
            Ending::Refused {
                reason: Reason::SessionEnded,
                ..
            }
        ));
        let changed = rig.command(&session, &request.request_id, Action::CompactSession);
        for answer in [
            rig.ending(&other, request.clone()).await,
            rig.ending(&driver, changed).await,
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
        assert_eq!(rig.event_rows().await, before);
        assert_eq!(rig.central.ends.load(SeqCst), 1);
    }
}

#[tokio::test]
async fn compact_recovery_still_tracks_a_placed_prompt_on_another_turn() {
    use switchboard_session_payloads::{CommandReceiptState, ItemOrder};
    let rig = Rig::open().await;
    let who = driver(person(1), &workspace(1));
    let session = rig.add_session("track", Some(&workspace(1))).await;
    let id = rig.new_request_id();
    let first = rig
        .ending(
            &who,
            rig.command(&session, &id, crate::support::command_rig::auto("main")),
        )
        .await;
    let Ending::Started { turn_id, .. } = first else {
        panic!("expected placement")
    };
    rig.agent.end_turn();
    rig.agent.enable_compact();
    let compact = rig
        .ending(
            &who,
            rig.command(&session, &rig.new_request_id(), Action::CompactSession),
        )
        .await;
    assert!(matches!(compact, Ending::CompactionStarted { .. }));
    let rig = rig.restart().await;
    assert_eq!(
        rig.writer
            .placed_unseen_prompts(&session.key)
            .await
            .expect("placed")
            .len(),
        1
    );
    rig.service.agent_output_attached(&session.key, &[]).await;
    rig.service
        .agent_output_placed(&session.key, &turn_id, ItemOrder::from(1))
        .await;
    let row = rig
        .writer
        .receipt(&session.key, id.as_str())
        .await
        .expect("read")
        .expect("row");
    assert_eq!(row.state, CommandReceiptState::SeenAtAgent);
}

#[tokio::test]
async fn compact_permission_withdrawn_at_claim_never_dispatches() {
    use switchboard_session_command_service::{CommandStep, CommandStepProbe};
    use switchboard_session_read_service::RevocationGate;
    struct Withdraw(std::sync::OnceLock<Arc<RevocationGate>>);
    impl CommandStepProbe for Withdraw {
        fn reached(&self, step: CommandStep) {
            if step == CommandStep::ClaimFlushed {
                self.0.get().expect("armed").advance_workspace_auth_epoch(
                    &person(1),
                    &workspace(1),
                    2,
                );
            }
        }
    }
    let steps = Arc::new(Withdraw(std::sync::OnceLock::new()));
    let rig = Rig::open_with_steps(steps.clone()).await;
    let who = driver(person(1), &workspace(1));
    let session = rig.add_session("withdraw", Some(&workspace(1))).await;
    rig.agent.enable_compact();
    assert!(steps.0.set(rig.gate.clone()).is_ok());
    let result = rig
        .ending(
            &who,
            rig.command(&session, &rig.new_request_id(), Action::CompactSession),
        )
        .await;
    assert!(matches!(
        result,
        Ending::Refused {
            reason: Reason::PermissionWithdrawn,
            ..
        }
    ));
    assert_eq!(rig.agent.daily.compact.load(SeqCst), 0);
}
