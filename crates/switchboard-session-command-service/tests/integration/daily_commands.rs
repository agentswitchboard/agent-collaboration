use crate::support::{
    command_rig::{Rig, driver, interrupt, person, queue, start, steer, turn, workspace},
    made_up_agent::CallHold,
};
use std::sync::{Arc, atomic::Ordering::SeqCst};
use switchboard_session_calls::{
    CommandAction as Action, CommandEnding as Ending, CommandResponse,
};
use switchboard_session_payloads::CommandRefusalCode as Reason;

fn ask(question: &str, side: Option<&str>) -> Action {
    Action::SideChat {
        question: question.to_owned(),
        side_chat_id: side.map(str::to_owned),
    }
}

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
        ask("ask", None),
        Action::RenameSession {
            title: "new".into(),
        },
        Action::ForkSession { cut_item_id: None },
    ] {
        assert!(matches!(
            rig.ending(
                &sender,
                rig.command(&session, &rig.new_request_id(), action)
            )
            .await,
            Ending::Refused {
                reason: Reason::SessionEnded,
                ..
            }
        ));
    }
}

#[tokio::test]
async fn private_answers_join_replay_and_leave_explicit_start_valid() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let parent = rig.add_session("parent", Some(&workspace(1))).await;
    let other = rig.add_session("other", Some(&workspace(1))).await;
    let idle = rig.idle_state(&parent).await;
    let request = rig.command(
        &parent,
        &rig.new_request_id(),
        ask("private question", None),
    );
    let hold = Arc::new(CallHold::default());
    *rig.agent.daily.hold.lock().expect("hold") = Some(hold.clone());
    let (answer, repeat) = tokio::join!(rig.ending(&sender, request.clone()), async {
        hold.arrived().await;
        let repeat = rig.ending(&sender, request.clone());
        tokio::pin!(repeat);
        tokio::select! {
            biased;
            result = &mut repeat => panic!("repeat did not join: {result:?}"),
            () = tokio::task::yield_now() => {}
        }
        hold.release();
        repeat.await
    });
    assert_eq!(answer, repeat);
    let Ending::SideChatAnswered {
        ref side_chat_id,
        ref answer_markdown,
        ..
    } = answer
    else {
        panic!("{answer:?}")
    };
    assert!(answer_markdown.contains("private answer 1"));
    assert_eq!(rig.agent.daily.side.load(SeqCst), 1);
    let rows = rig
        .writer
        .request_events(&parent.key, request.request_id.as_str())
        .await
        .expect("events");
    let receipt = format!("{rows:?}");
    assert!(!receipt.contains("private question") && !receipt.contains("private answer"));
    let follow = ask("next", Some(side_chat_id));
    for (target, who) in [(&other, 1), (&parent, 2)] {
        let caller = driver(person(who), &workspace(1));
        for id in [side_chat_id.as_str(), "never-existed"] {
            for action in [
                ask("next", Some(id)),
                Action::CloseSideChat {
                    side_chat_id: id.into(),
                },
            ] {
                let reply = rig
                    .ending(&caller, rig.command(target, &rig.new_request_id(), action))
                    .await;
                assert!(
                    matches!(
                        reply,
                        Ending::Refused {
                            reason: Reason::SideChatUnsupported,
                            event_number: Some(_),
                            expected_sequence: None,
                            ..
                        }
                    ),
                    "{reply:?}"
                );
            }
        }
    }
    let next = rig
        .ending(
            &sender,
            rig.command(&parent, &rig.new_request_id(), follow.clone()),
        )
        .await;
    assert!(
        matches!(next,Ending::SideChatAnswered{answer_markdown,..} if answer_markdown=="private answer 2: next")
    );
    let close = Action::CloseSideChat {
        side_chat_id: side_chat_id.clone(),
    };
    assert!(matches!(
        rig.ending(&sender, rig.command(&parent, &rig.new_request_id(), close))
            .await,
        Ending::SideChatClosed { .. }
    ));
    assert_eq!(rig.agent.daily.dropped.load(SeqCst), 1);
    let start = rig
        .ending(
            &sender,
            rig.command(&parent, &rig.new_request_id(), start("main", idle)),
        )
        .await;
    assert!(matches!(start, Ending::Started { .. }), "{start:?}");
    let rig = rig.restart().await;
    assert_eq!(answer, rig.ending(&sender, request.clone()).await);
    assert_eq!(rig.agent.daily.side.load(SeqCst), 2);
    assert!(matches!(
        rig.ending(&driver(person(2), &workspace(1)), request).await,
        Ending::Refused {
            reason: Reason::RequestIdConflict,
            ..
        }
    ));
}

#[tokio::test]
async fn a_held_question_never_blocks_steer_or_stop_and_revocation_withholds_the_answer() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let parent = rig.add_session("stream", Some(&workspace(1))).await;
    let running = turn("busy");
    rig.agent.begin_turn(running.clone());
    let hold = Arc::new(CallHold::default());
    *rig.agent.daily.hold.lock().expect("hold") = Some(hold.clone());
    let question = rig.command(&parent, &rig.new_request_id(), ask("question", None));
    let (answer, ()) = tokio::join!(rig.ending(&sender, question), async {
        hold.arrived().await;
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
        rig.gate
            .advance_workspace_auth_epoch(&person(1), &workspace(1), 2);
        hold.release();
    });
    assert!(
        matches!(
            answer,
            Ending::Refused {
                reason: Reason::PermissionWithdrawn,
                ..
            }
        ),
        "{answer:?}"
    );
}

#[tokio::test]
async fn timeout_releases_the_slot_and_invalid_questions_never_reach_the_agent() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let parent = rig.add_session("timeout", Some(&workspace(1))).await;
    for text in ["é".repeat(16385), "\0".to_owned(), String::new()] {
        let result = rig
            .ending(
                &sender,
                rig.command(&parent, &rig.new_request_id(), ask(&text, None)),
            )
            .await;
        assert!(matches!(
            result,
            Ending::Refused {
                reason: Reason::ContentUnsupported,
                ..
            }
        ));
    }
    assert_eq!(rig.agent.daily.side.load(SeqCst), 0);
    let hold = Arc::new(CallHold::default());
    *rig.agent.daily.hold.lock().expect("hold") = Some(hold.clone());
    let request = rig.command(
        &parent,
        &rig.new_request_id(),
        ask(&"é".repeat(16384), None),
    );
    let (answer, ()) = tokio::join!(rig.ending(&sender, request), async {
        hold.arrived().await;
        rig.clock
            .advance(std::time::Duration::from_secs(60))
            .expect("advance");
    });
    assert!(matches!(answer, Ending::MayHaveHappened { .. }));
    assert_eq!(rig.agent.daily.dropped.load(SeqCst), 1);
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
async fn running_chats_are_not_evicted_and_shutdown_closes_every_idle_handle() {
    let rig = Rig::open().await;
    let session = rig.add_session("bound", Some(&workspace(1))).await;
    let mut holds = Vec::new();
    let mut tasks = Vec::new();
    for number in 1..=8 {
        let hold = Arc::new(CallHold::default());
        *rig.agent.daily.hold.lock().expect("hold") = Some(hold.clone());
        let service = rig.service.clone();
        let request = rig.command(&session, &rig.new_request_id(), ask("hello", None));
        tasks.push(tokio::spawn(async move {
            use switchboard_session_ports::SessionCommandPort;
            service
                .submit_command(&driver(person(number), &workspace(1)), request)
                .await
        }));
        hold.arrived().await;
        holds.push(hold);
    }
    let outsider = driver(person(9), &workspace(1));
    let answer = rig
        .ending(
            &outsider,
            rig.command(&session, &rig.new_request_id(), ask("ninth", None)),
        )
        .await;
    assert!(matches!(
        answer,
        Ending::Refused {
            reason: Reason::SideChatBusy,
            ..
        }
    ));
    assert_eq!(rig.agent.daily.dropped.load(SeqCst), 0);
    for (hold, task) in holds.into_iter().zip(tasks) {
        hold.release();
        assert!(matches!(
            task.await.expect("joined"),
            CommandResponse::Answered {
                ending: Ending::SideChatAnswered { .. },
                ..
            }
        ));
    }
    let ninth = rig
        .ending(
            &outsider,
            rig.command(&session, &rig.new_request_id(), ask("again", None)),
        )
        .await;
    assert!(matches!(ninth, Ending::SideChatAnswered { .. }));
    assert_eq!(rig.agent.daily.dropped.load(SeqCst), 1);
    rig.service.shutdown_side_chats();
    assert_eq!(rig.agent.daily.dropped.load(SeqCst), 9);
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
