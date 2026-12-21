use super::*;

#[test]
fn writer_full_and_stopped_matrix_for_prompt_steer_setting_and_cancel() {
    use crate::{
        owner_acp_binding::OwnerAcpBinding,
        owner_session_setting::tests::ConnectionCatalogueBehavior, owner_wire::OwnerAcpWire,
    };
    use agent_client_protocol::schema::v1::{ContentBlock, TextContent};
    use provider_session_machines::ProviderSettingKind;
    use switchboard_harness_contracts::{
        CancelDrainWait, HarnessBinding, SettingOffer, SteerIdlePolicy,
    };
    use tokio_util::task::TaskTracker;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum WorkKind {
        Prompt,
        Steer,
        Setting,
        Cancel,
    }

    let run = run();
    let filler_run = TransportRun {
        generation: SessionGeneration::from_number(2),
        ..run
    };
    let turn = TurnId("019ac19f-aa00-7000-8000-000000000003".parse().unwrap());
    for work in [
        WorkKind::Prompt,
        WorkKind::Steer,
        WorkKind::Setting,
        WorkKind::Cancel,
    ] {
        for expected in [HandOverRefusal::WriterFull, HandOverRefusal::WriterStopped] {
            let (wire, writer) =
                OwnerAcpWire::new(NonZeroUsize::MIN, Arc::new(ConnectionCatalogueBehavior));
            let wire = Arc::new(wire);
            let mut binding = OwnerAcpBinding::new(
                Arc::clone(&wire),
                "session".into(),
                transport_approval_bindings(),
                TaskTracker::new(),
            );
            wire.open_route(run, "session".into());
            assert!(wire.activate_route(run));
            wire.publish_run_settings(run, accepted_auto_settings());
            let target = match work {
                WorkKind::Prompt => {
                    wire.apply_membership(
                        run.incarnation,
                        TurnMembership::Provisional {
                            run: run.generation,
                            turn,
                        },
                    );
                    AuthorizationTarget::NewTurn
                }
                WorkKind::Steer | WorkKind::Cancel => {
                    wire.apply_membership(
                        run.incarnation,
                        TurnMembership::ObservedEligible {
                            run: run.generation,
                            turn,
                        },
                    );
                    AuthorizationTarget::ExistingTurn { turn }
                }
                WorkKind::Setting => AuthorizationTarget::Session,
            };
            let mut writer = if expected == HandOverRefusal::WriterStopped {
                drop(writer);
                None
            } else {
                wire.open_route(filler_run, "filler".into());
                assert!(wire.activate_route(filler_run));
                wire.apply_membership(
                    filler_run.incarnation,
                    TurnMembership::ObservedEligible {
                        run: filler_run.generation,
                        turn,
                    },
                );
                let filler = DispatchAuthorization {
                    target: AuthorizationTarget::ExistingTurn { turn },
                    ..authorization(filler_run, "fill ordered writer")
                };
                assert_eq!(wire.offer_cancel(filler.clone(), "filler".into()), Ok(()));
                assert_eq!(wire.take(&filler), Ok(DispatchResult::Taken(filler)));
                Some(writer)
            };
            let key = DispatchAuthorization {
                target,
                ..authorization(run, "offered work")
            };
            let blocks = || vec![ContentBlock::Text(TextContent::new("Continue"))];
            let turn_before = wire.current_turn(run);

            match work {
                WorkKind::Prompt => assert_eq!(
                    wire.offer_work_prompt(
                        key.clone(),
                        turn,
                        "session".into(),
                        blocks(),
                        false,
                        Box::new(UnusedWorkReply),
                    ),
                    Ok(())
                ),
                WorkKind::Steer => assert_eq!(
                    wire.offer_work_steer(
                        key.clone(),
                        "session".into(),
                        blocks(),
                        SteerIdlePolicy::Refuse,
                        Box::new(UnusedWorkReply),
                    ),
                    Ok(())
                ),
                WorkKind::Setting => assert_eq!(
                    wire.offer_work_setting(
                        key.clone(),
                        "session".into(),
                        ProviderSettingKind::Mode,
                        "ask".into(),
                        Box::new(UnusedWorkReply),
                    ),
                    Ok(SettingOffer::Offered)
                ),
                WorkKind::Cancel => {}
            }
            if work == WorkKind::Cancel {
                assert_eq!(
                    binding.send_cancel(key.clone(), CancelDrainWait::Drained),
                    DispatchResult::DefinitelyUnsent(key.clone()),
                    "{work:?} {expected:?}"
                );
            } else {
                assert_eq!(
                    binding.hand_over(&key, &mut || panic!("no writer permit for {work:?}")),
                    Err(expected),
                    "{work:?}"
                );
            }
            assert_eq!(wire.current_turn(run), turn_before, "{work:?}");

            if let Some(writer) = &mut writer {
                drop(writer.hold_next_frame_for_test());
            }
            if work == WorkKind::Cancel {
                assert_eq!(
                    wire.take(&key),
                    Ok(DispatchResult::DefinitelyUnsent(key)),
                    "cancel failure withdraws its offer immediately"
                );
            } else if let Some(mut writer) = writer.take() {
                assert_eq!(
                    wire.take(&key),
                    Ok(DispatchResult::Taken(key.clone())),
                    "{work:?} remains available once the writer has room"
                );
                drop(writer.hold_next_frame_for_test());
                assert_eq!(wire.take(&key), Ok(DispatchResult::AlreadyTaken(key)));
            } else {
                assert_eq!(
                    binding.hand_over(&key, &mut || panic!("the writer is still stopped")),
                    Err(HandOverRefusal::WriterStopped),
                    "{work:?} remains available until taken back"
                );
                assert_eq!(
                    binding.take_back(&key),
                    Ok(DispatchResult::Revoked(key.clone()))
                );
                assert_eq!(wire.take(&key), Ok(DispatchResult::DefinitelyUnsent(key)));
            }
        }
    }
}
#[test]
fn handover_holds_transport_lock_across_pauses_and_orders_following_frames() {
    use crate::handover_test_control::{HandoverPause, HandoverPausePoint};
    use std::{sync::TryLockError, thread};

    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    for (point, expected_capacity) in [
        (HandoverPausePoint::BeforeReserve, 2),
        (HandoverPausePoint::BeforeQuestion, 1),
    ] {
        let run = run();
        let route = LifecycleRoute::new(run);
        let (transport, mut writer) = AcpTransport::new(NonZeroUsize::new(2).unwrap());
        assert_eq!(
            transport.install_lifecycle_route(&route, "session".into()),
            Ok(false)
        );
        assert!(transport.activate_lifecycle_route(&route));
        let key = authorization(run, "setting");
        let attempt = close_attempt();
        assert_eq!(transport.offer_work(key.clone(), None, "setting"), Ok(()));

        let readmit = thread::scope(|scope| {
            let transport = &transport;
            let route = &route;
            let key = &key;
            let HandoverPause { reached, release } =
                transport.handover_test.arm(point, key.input_id.clone());
            let (returned, mut handover) = tokio::sync::oneshot::channel();
            scope.spawn(move || returned.send(transport.take(key)).unwrap());
            runtime.block_on(async {
                tokio::select! {
                    observed = reached => assert_eq!(observed, Ok(key.clone()), "{point:?}"),
                    result = &mut handover => panic!("handover returned before {point:?}: {result:?}"),
                }
            });
            assert_eq!(transport.ordered.capacity(), expected_capacity, "{point:?}");
            assert!(matches!(writer.try_recv(), Err(TryRecvError::Empty)));

            let (started, contenders_started) = std::sync::mpsc::channel();
            let contend = |started: std::sync::mpsc::Sender<bool>| {
                move || {
                    started
                        .send(matches!(
                            transport.state.try_lock(),
                            Err(TryLockError::WouldBlock)
                        ))
                        .unwrap();
                }
            };
            let close_started = contend(started.clone());
            let close = scope.spawn(move || {
                close_started();
                transport.offer_lifecycle_close(route, attempt, &OpeningOffer::default(), "close")
            });
            let readmit_started = contend(started.clone());
            let readmit = scope.spawn(move || {
                readmit_started();
                transport.reopen_lifecycle_route(route, attempt)
            });
            let revoke_started = contend(started);
            let revoke = scope.spawn(move || {
                revoke_started();
                transport.revoke(key)
            });
            for _ in 0..3 {
                assert!(
                    contenders_started.recv().unwrap(),
                    "{point:?} must hold the transport lock"
                );
            }
            release.send(()).unwrap();

            assert_eq!(
                handover.blocking_recv().unwrap(),
                Ok(DispatchResult::Taken(key.clone()))
            );
            assert_eq!(close.join().unwrap(), Ok(()));
            assert_eq!(
                revoke.join().unwrap(),
                Ok(DispatchResult::AlreadyTaken(key.clone()))
            );
            readmit.join().unwrap()
        });
        match readmit {
            ReadmitOutcome::MarkerAbsent => {
                assert_eq!(transport.closing_marker_for_test(run), Some(attempt))
            }
            ReadmitOutcome::Reopened => assert_eq!(transport.closing_marker_for_test(run), None),
            other => panic!("unexpected readmission after handover: {other:?}"),
        }
        let first = writer.try_recv().unwrap();
        let second = writer.try_recv().unwrap();
        assert_eq!(
            [(first.run, first.frame), (second.run, second.frame)],
            [(run, "setting"), (run, "close")]
        );
        assert!(matches!(writer.try_recv(), Err(TryRecvError::Empty)));
    }
}

#[test]
fn new_turn_callback_rejected_while_offered_and_accepted_with_approval_after_take() {
    use agent_client_protocol::schema::v1::{
        PermissionOption, PermissionOptionKind, ToolCallLocation, ToolCallUpdate,
        ToolCallUpdateFields, ToolKind,
    };
    let (transport, mut writer) = transport();
    let run = run();
    let turn = TurnId("019ac19f-aa00-7000-8000-000000000003".parse().unwrap());
    transport.open_route(run, "session".into());
    assert!(transport.activate_route(run));
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().canonicalize().unwrap();
    transport.install_folders(run, InFolderGrant::new(&folder, &folder, &[]).unwrap());
    transport.accept_settings(run, accepted_auto_settings());
    let approvals = transport_approval_bindings();
    let _approval_lease = approvals.install("session".into(), run, turn, ()).unwrap();
    let approval_scope = || {
        approvals
            .active
            .lock()
            .unwrap()
            .get("session")
            .and_then(|context| context.exact_turn())
    };
    assert_eq!(approval_scope(), Some(ExactTurn { run, turn }));
    let tool_id = "edit-file";
    let tool = ToolCallUpdate::new(
        tool_id,
        ToolCallUpdateFields::new()
            .kind(ToolKind::Edit)
            .locations(vec![ToolCallLocation::new(folder.join("note.txt"))]),
    );
    let offered = [PermissionOption::new(
        "allow",
        "Allow",
        PermissionOptionKind::AllowOnce,
    )];
    let check_approval = || {
        transport.select_in_folder_permission(
            "session",
            tool_id,
            (run, turn),
            InFolderPermission::from_offer(&tool, &offered, &|_, _| None),
            crate::AutoPermissionMode {
                realized_by: Some("auto"),
                ..crate::AutoPermissionMode::UNREALIZED
            },
        )
    };
    let key = DispatchAuthorization {
        target: AuthorizationTarget::NewTurn,
        ..authorization(run, "prompt")
    };
    transport.apply_membership(
        run.incarnation,
        TurnMembership::Provisional {
            run: run.generation,
            turn,
        },
    );
    assert_eq!(
        transport.offer_work(key.clone(), Some(turn), "prompt"),
        Ok(())
    );

    assert_eq!(
        transport.resolve_callback(tool_id, CallbackKind::Request),
        CallbackResolution::NeverObserved {
            sole_eligible: None
        }
    );
    assert!(!transport.allows_explicit_tool_request("session", tool_id));
    assert_eq!(
        check_approval().unwrap_err().reason(),
        PermissionDenialReason::NoInFolderGrant
    );
    assert!(matches!(writer.try_recv(), Err(TryRecvError::Empty)));

    assert_eq!(transport.take(&key), Ok(DispatchResult::Taken(key)));
    assert_eq!(writer.try_recv().unwrap().frame, "prompt");
    assert!(matches!(
        transport.observe_tool(run, tool_id, ToolObservation::Announcement),
        ToolOwnershipEffect::ForwardFrame { .. }
    ));
    assert_eq!(
        transport.resolve_callback(tool_id, CallbackKind::Request),
        CallbackResolution::Exact { run, turn }
    );
    assert_eq!(approval_scope(), Some(ExactTurn { run, turn }));
    assert!(transport.allows_explicit_tool_request("session", tool_id));
    assert_eq!(check_approval(), Ok(PermissionOptionId::new("allow")));
}

#[cfg(any(test, all(debug_assertions, feature = "test-observation")))]
#[test]
fn a_failed_writer_reservation_skips_both_pauses_and_the_question() {
    use crate::handover_test_control::{HandoverPause, HandoverPausePoint};
    use tokio::sync::oneshot::error::TryRecvError as PauseReadError;

    let (transport, mut output) = transport();
    let run = run();
    transport.open_route(run, "session".into());
    let key = authorization(run, "one offer");
    assert_eq!(transport.offer_work(key.clone(), None, "offered"), Ok(()));
    assert_eq!(transport.enqueue_control(run, "occupied"), Ok(()));
    for point in [
        HandoverPausePoint::BeforeQuestion,
        HandoverPausePoint::BeforePublication,
    ] {
        let HandoverPause {
            mut reached,
            release,
        } = transport.handover_test.arm(point, key.input_id.clone());
        drop(release);
        assert_eq!(
            transport.hand_over_work(&key, || panic!("writer full before question")),
            Err(HandOverRefusal::WriterFull)
        );
        assert_eq!(reached.try_recv(), Err(PauseReadError::Empty), "{point:?}");
    }
    assert_eq!(output.try_recv().unwrap().frame, "occupied");
    drop(output);
    for point in [
        HandoverPausePoint::BeforeQuestion,
        HandoverPausePoint::BeforePublication,
    ] {
        let HandoverPause {
            mut reached,
            release,
        } = transport.handover_test.arm(point, key.input_id.clone());
        drop(release);
        assert_eq!(
            transport.hand_over_work(&key, || panic!("writer stopped before question")),
            Err(HandOverRefusal::WriterStopped)
        );
        assert_eq!(reached.try_recv(), Err(PauseReadError::Empty), "{point:?}");
    }
    assert_eq!(transport.revoke(&key), Ok(DispatchResult::Revoked(key)));
}

#[cfg(any(test, all(debug_assertions, feature = "test-observation")))]
#[test]
fn the_question_follows_its_pause_and_only_yes_reaches_publication() {
    use crate::handover_test_control::{HandoverPause, HandoverPausePoint};
    use tokio::sync::oneshot::error::TryRecvError as PauseReadError;

    let (transport, mut output) = transport();
    let run = run();
    transport.open_route(run, "session".into());
    let before_question = authorization(run, "before question");
    assert_eq!(
        transport.offer_work(before_question.clone(), None, "denied"),
        Ok(())
    );
    let HandoverPause {
        mut reached,
        release,
    } = transport.handover_test.arm(
        HandoverPausePoint::BeforeQuestion,
        before_question.input_id.clone(),
    );
    drop(release);
    assert_eq!(
        transport.hand_over_work(&before_question, || {
            assert_eq!(reached.try_recv(), Ok(before_question.clone()));
            false
        }),
        Ok(DispatchResult::DefinitelyUnsent(before_question)),
    );

    let denied = authorization(run, "no publication");
    assert_eq!(transport.offer_work(denied.clone(), None, "denied"), Ok(()));
    let HandoverPause {
        mut reached,
        release,
    } = transport.handover_test.arm(
        HandoverPausePoint::BeforePublication,
        denied.input_id.clone(),
    );
    drop(release);
    assert_eq!(
        transport.hand_over_work(&denied, || false),
        Ok(DispatchResult::DefinitelyUnsent(denied))
    );
    assert_eq!(reached.try_recv(), Err(PauseReadError::Empty));
    assert!(matches!(output.try_recv(), Err(TryRecvError::Empty)));

    let approved = authorization(run, "publication");
    assert_eq!(
        transport.offer_work(approved.clone(), None, "approved"),
        Ok(())
    );
    let HandoverPause {
        mut reached,
        release,
    } = transport.handover_test.arm(
        HandoverPausePoint::BeforePublication,
        approved.input_id.clone(),
    );
    drop(release);
    assert_eq!(
        transport.hand_over_work(&approved, || {
            assert_eq!(reached.try_recv(), Err(PauseReadError::Empty));
            assert!(matches!(output.try_recv(), Err(TryRecvError::Empty)));
            true
        }),
        Ok(DispatchResult::Taken(approved.clone())),
    );
    assert_eq!(reached.try_recv(), Ok(approved));
    assert_eq!(output.try_recv().unwrap().frame, "approved");
}
