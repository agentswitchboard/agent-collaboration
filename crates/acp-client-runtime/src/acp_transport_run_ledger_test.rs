use super::*;
use crate::{
    InteractionPort, OwnerApprovalBindings,
    fixture_policy::{FixturePayloads, FixturePolicy},
};
use provider_session_machines::{
    ProviderSettingChoice, ProviderSettingsCatalog, ProviderSettingsCatalogRecord,
};
use std::sync::Arc;
use switchboard_harness_contracts::{ExactTurn, ReservedReply, WorkReply};
use switchboard_harness_shared_mechanics::opening::OpeningOffer;
use switchboard_harness_shared_mechanics::run_ledger::ReadmitOutcome;
use tokio::sync::mpsc::error::TryRecvError;
use tokio_util::sync::CancellationToken;

struct TransportApprovalPort;

impl InteractionPort for TransportApprovalPort {
    type Context = ();
    type OperationId = u64;

    fn operation_id(_: &()) -> u64 {
        1
    }

    fn binding_retirement(_: &()) -> CancellationToken {
        CancellationToken::new()
    }
}

struct UnusedWorkReply;

impl ReservedReply<WorkReply> for UnusedWorkReply {
    fn send(self: Box<Self>, reply: WorkReply) {
        panic!("ledger test runs no provider response task: {reply:?}");
    }
}

fn transport_approval_bindings() -> OwnerApprovalBindings<FixturePayloads<TransportApprovalPort>> {
    OwnerApprovalBindings::new(
        Arc::default(),
        Arc::new(FixturePolicy(Arc::new(TransportApprovalPort))),
        CancellationToken::new(),
    )
}

fn accepted_auto_settings() -> AcceptedRunSettings {
    AcceptedRunSettings {
        router_auto_requested: true,
        catalogue: Arc::new(ProviderSettingsCatalog::from_record(
            ProviderSettingsCatalogRecord {
                current_mode: Some("auto".into()),
                modes: vec![
                    ProviderSettingChoice {
                        value: "auto".into(),
                        label: "Auto".into(),
                    },
                    ProviderSettingChoice {
                        value: "ask".into(),
                        label: "Ask".into(),
                    },
                ],
                ..Default::default()
            },
        )),
    }
}

fn run() -> TransportRun {
    TransportRun {
        incarnation: OwnerIncarnation("019ac19f-aa00-7000-8000-000000000001".parse().unwrap()),
        generation: SessionGeneration::from_number(1),
    }
}

fn close_attempt() -> CloseAttempt {
    CloseAttempt("019ac19f-aa00-7000-8000-000000000002".parse().unwrap())
}

fn authorization(run: TransportRun, input: &str) -> DispatchAuthorization {
    DispatchAuthorization {
        incarnation: run.incarnation,
        run: run.generation,
        input_id: InputId::new(input).unwrap(),
        authorization_seq: 1,
        target: AuthorizationTarget::Session,
    }
}

fn transport() -> (
    AcpTransport<&'static str>,
    mpsc::Receiver<OrderedOutput<&'static str>>,
) {
    AcpTransport::new(NonZeroUsize::MIN)
}

#[test]
fn a_refused_frame_can_read_the_transport_in_its_destructor() {
    use std::sync::{OnceLock, Weak};

    #[derive(Debug, Eq, PartialEq)]
    enum OnDrop {
        ReadSession(Option<String>),
        GuardHeld,
        TransportGone,
    }

    struct Frame {
        transport: Weak<AcpTransport<Frame>>,
        live_run: TransportRun,
        observed: Arc<OnceLock<OnDrop>>,
    }

    impl Drop for Frame {
        fn drop(&mut self) {
            let result = match self.transport.upgrade() {
                None => OnDrop::TransportGone,
                Some(transport) => {
                    // Probe without waiting, so the wrong build records GuardHeld
                    // rather than attempting a same-thread lock and hanging.
                    let unlocked = transport.state.try_lock().is_ok();
                    if unlocked {
                        OnDrop::ReadSession(transport.session_for_route(self.live_run))
                    } else {
                        OnDrop::GuardHeld
                    }
                }
            };
            let _ = self.observed.set(result);
        }
    }

    let live_run = run();
    let missing_run = TransportRun {
        generation: SessionGeneration::from_number(2),
        ..live_run
    };
    let (transport, _output) = AcpTransport::new(NonZeroUsize::MIN);
    let transport = Arc::new(transport);
    transport.open_route(live_run, "still live".into());
    let observed = Arc::new(OnceLock::new());
    let frame = Frame {
        transport: Arc::downgrade(&transport),
        live_run,
        observed: Arc::clone(&observed),
    };

    let refusal = transport.offer_work(authorization(missing_run, "refused"), None, frame);

    assert_eq!(refusal, Err(TransportOfferRefusal::RouteUnavailable));
    assert_eq!(
        observed.get(),
        Some(&OnDrop::ReadSession(Some("still live".into())))
    );
}

#[test]
fn a_removed_but_keyed_route_still_takes_work_and_is_absent_from_name_lookup() {
    let (transport, mut output) = transport();
    let run = run();
    let route = LifecycleRoute::new(run);
    assert_eq!(
        transport.install_lifecycle_route(&route, "session".into()),
        Ok(false)
    );
    assert!(transport.activate_lifecycle_route(&route));
    let turn = TurnId("019ac19f-aa00-7000-8000-000000000003".parse().unwrap());
    transport.apply_membership(
        run.incarnation,
        TurnMembership::ObservedEligible {
            run: run.generation,
            turn,
        },
    );

    route.mark_removed();
    let key = authorization(run, "after removal");
    assert_eq!(
        transport.offer_work(key.clone(), None, "keyed work"),
        Ok(())
    );
    assert_eq!(transport.take(&key), Ok(DispatchResult::Taken(key)));
    let sent = output.try_recv().unwrap();
    assert_eq!((sent.run, sent.frame), (run, "keyed work"));
    assert_eq!(transport.route_for_session("session"), None);
    assert_eq!(transport.current_scope("session"), None);
    assert!(!transport.has_lifecycle_route(&route));
    assert_eq!(
        transport.resolve_callback("unseen", CallbackKind::Request),
        CallbackResolution::NeverObserved {
            sole_eligible: Some((run, turn))
        },
    );
    assert!(transport.retire_lifecycle_route(&route));
    assert_eq!(transport.session_for_route(run), None);
}

#[test]
fn a_replaced_instance_retires_its_claims_and_keeps_all_offer_evidence() {
    let (transport, mut output) = transport();
    let run = run();
    let old = LifecycleRoute::new(run);
    assert_eq!(
        transport.install_lifecycle_route(&old, "session".into()),
        Ok(false)
    );
    assert!(transport.activate_lifecycle_route(&old));
    let turn = TurnId("019ac19f-aa00-7000-8000-000000000003".parse().unwrap());
    transport.apply_membership(
        run.incarnation,
        TurnMembership::ObservedEligible {
            run: run.generation,
            turn,
        },
    );
    assert!(matches!(
        transport.observe_tool(run, "old-claim", ToolObservation::Announcement),
        ToolOwnershipEffect::ForwardFrame { .. }
    ));
    assert_eq!(
        transport.resolve_callback("old-claim", CallbackKind::Request),
        CallbackResolution::Exact { run, turn }
    );

    let taken = authorization(run, "first-taken");
    let offered = authorization(run, "second-offered");
    let revoked = authorization(run, "third-revoked");
    assert_eq!(transport.offer_work(taken.clone(), None, "taken"), Ok(()));
    assert_eq!(
        transport.take(&taken),
        Ok(DispatchResult::Taken(taken.clone()))
    );
    assert_eq!(output.try_recv().unwrap().frame, "taken");
    assert_eq!(
        transport.offer_work(offered.clone(), None, "offered"),
        Ok(())
    );
    assert_eq!(
        transport.offer_work(revoked.clone(), None, "revoked"),
        Ok(())
    );
    assert_eq!(
        transport.revoke(&revoked),
        Ok(DispatchResult::Revoked(revoked.clone()))
    );

    old.mark_removed();
    let next = LifecycleRoute::new(run);
    assert_eq!(
        transport.install_lifecycle_route(&next, "successor".into()),
        Ok(true)
    );

    assert!(!transport.has_lifecycle_route(&old));
    assert!(transport.has_lifecycle_route(&next));
    assert!(!transport.retire_lifecycle_route(&old));
    assert_eq!(transport.route_for_session("session"), None);
    assert_eq!(transport.route_for_session("successor"), Some(run));
    assert!(transport.activate_lifecycle_route(&next));
    // An owned claim for the old turn cannot resolve into an idle continuation.
    // The retired claim can, even though the successor has a different session name.
    assert_eq!(
        transport.resolve_callback("old-claim", CallbackKind::Continuation),
        CallbackResolution::ExactIdle {
            run,
            item_id: "old-claim".into(),
        }
    );
    assert_eq!(transport.current_turn(run), None);

    let successor_turn = TurnId("019ac19f-aa00-7000-8000-000000000004".parse().unwrap());
    transport.apply_membership(
        run.incarnation,
        TurnMembership::ObservedEligible {
            run: run.generation,
            turn: successor_turn,
        },
    );
    assert_eq!(transport.current_turn(run), Some(successor_turn));
    assert_eq!(
        transport.resolve_callback("old-claim", CallbackKind::Request),
        CallbackResolution::Retired
    );
    for key in [&taken, &offered, &revoked] {
        assert_eq!(
            transport.offer_work(key.clone(), None, "duplicate"),
            Err(TransportOfferRefusal::AuthorizationSequenceOnRecord),
        );
    }
    assert_eq!(
        transport.revoke_incarnation(run.incarnation),
        [
            (taken, SlotEvidence::Taken),
            (offered, SlotEvidence::Revoked),
            (revoked, SlotEvidence::Revoked),
        ],
    );

    let attempt = close_attempt();
    let stale = OpeningOffer::default();
    assert_eq!(
        transport.offer_lifecycle_close(&old, attempt, &stale, "stale close"),
        Err(TransportRefusal::RouteUnavailable)
    );
    assert_eq!(
        transport.enqueue_lifecycle_request(&old, &stale, "stale request"),
        Err(TransportRefusal::RouteUnavailable)
    );
    assert!(!stale.was_taken_or_withdraw());
    assert_eq!(transport.closing_marker_for_test(run), None);
    assert_eq!(
        transport.offer_lifecycle_close(
            &next,
            attempt,
            &OpeningOffer::default(),
            "successor close"
        ),
        Ok(())
    );
    assert_eq!(
        transport.reopen_lifecycle_route(&old, attempt),
        ReadmitOutcome::RouteLost
    );
    assert_eq!(transport.closing_marker_for_test(run), Some(attempt));
    assert_eq!(output.try_recv().unwrap().frame, "successor close");
    assert!(matches!(output.try_recv(), Err(TryRecvError::Empty)));
}

#[test]
fn an_unsent_close_leaves_the_route_open_and_does_not_take_the_lifecycle_claim() {
    let (transport, mut output) = transport();
    let run = run();
    let route = LifecycleRoute::new(run);
    assert_eq!(
        transport.install_lifecycle_route(&route, "session".into()),
        Ok(false)
    );
    let attempt = close_attempt();
    let claim = OpeningOffer::default();
    assert_eq!(transport.enqueue_control(run, "occupied"), Ok(()));

    assert_eq!(
        transport.enqueue_close(run, attempt, "keyed close"),
        Err(TransportRefusal::WriterFull)
    );
    assert_eq!(
        transport.offer_lifecycle_close(&route, attempt, &claim, "exact close"),
        Err(TransportRefusal::WriterFull)
    );
    assert_eq!(transport.closing_marker_for_test(run), None);
    assert_eq!(output.try_recv().unwrap().frame, "occupied");
    assert_eq!(
        transport.offer_lifecycle_close(&route, attempt, &claim, "exact close"),
        Ok(())
    );
    assert!(claim.was_taken_or_withdraw());
    assert_eq!(transport.closing_marker_for_test(run), Some(attempt));
    assert_eq!(output.try_recv().unwrap().frame, "exact close");

    assert_eq!(
        transport.reopen_lifecycle_route(&route, attempt),
        ReadmitOutcome::Reopened
    );
    drop(output);
    let stopped_claim = OpeningOffer::default();
    assert_eq!(
        transport.enqueue_close(run, attempt, "keyed close"),
        Err(TransportRefusal::WriterStopped)
    );
    assert_eq!(
        transport.offer_lifecycle_close(&route, attempt, &stopped_claim, "exact close"),
        Err(TransportRefusal::WriterStopped)
    );
    assert!(!stopped_claim.was_taken_or_withdraw());
    assert_eq!(transport.closing_marker_for_test(run), None);
}

#[test]
fn a_withdrawn_lifecycle_claim_leaves_no_close_mark_and_releases_its_permit() {
    let (transport, mut output) = transport();
    let run = run();
    let route = LifecycleRoute::new(run);
    let attempt = close_attempt();
    assert_eq!(
        transport.install_lifecycle_route(&route, "session".into()),
        Ok(false)
    );
    let withdrawn = OpeningOffer::default();
    assert!(!withdrawn.was_taken_or_withdraw());

    assert_eq!(
        transport.offer_lifecycle_close(&route, attempt, &withdrawn, "withdrawn close"),
        Err(TransportRefusal::AuthorizationMismatch)
    );
    assert_eq!(transport.closing_marker_for_test(run), None);
    assert!(matches!(output.try_recv(), Err(TryRecvError::Empty)));
    assert_eq!(transport.enqueue_request(run, "next request"), Ok(()));
    assert_eq!(output.try_recv().unwrap().frame, "next request");
}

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
fn competing_close_admit_again_and_take_back_wait_for_handover_before_and_after_reserve() {
    use crate::handover_test_control::{HandoverPause, HandoverPausePoint};
    use std::{sync::TryLockError, thread};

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
            let handover = scope.spawn(move || transport.take(key));
            assert_eq!(reached.blocking_recv(), Ok(key.clone()), "{point:?}");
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
                handover.join().unwrap(),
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

#[cfg(all(debug_assertions, feature = "test-observation"))]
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

#[cfg(all(debug_assertions, feature = "test-observation"))]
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
