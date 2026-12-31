use super::*;
use central_link_protocol::{
    CentralCall, CentralCallReply, LinkCallRefusal, TypedCallResult,
    keep_warm_rpc::{
        EffectiveKeepWarmView, KeepWarmAnswer, KeepWarmCommandReply, KeepWarmResult,
        KeepWarmSourceWire, KeepWarmSubjectView,
    },
};
use switchboard_central_link::link_driver::simulated_link::SimulatedLink;
use switchboard_message_system::{CentralWorkPort, EnrollmentPair, WorkLinkEnrollment};

#[tokio::test]
async fn managed_policy_recovers_on_pong_after_three_unavailable_answers() {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let enrollment = WorkLinkEnrollment {
        organization_id: "019f0000-0000-7000-8000-000000000006"
            .to_owned()
            .try_into()
            .unwrap(),
        machine_id: "019f0000-0000-7000-8000-000000000007".parse().unwrap(),
        enrollment_id: "019f0000-0000-7000-8000-000000000008"
            .to_owned()
            .try_into()
            .unwrap(),
    };
    let central_session_id: switchboard_coordination_ports::keep_warm_tools::CentralSessionId =
        "019f0000-0000-7000-8000-000000000009".parse().unwrap();
    let mut socket = SimulatedLink::start(clock.clone(), enrollment.clone())
        .await
        .unwrap();
    let port = CentralWorkPort::for_registered_test_lane(
        socket.calls(),
        EnrollmentPair::new(
            enrollment.organization_id.as_str().parse().unwrap(),
            "https://central.example/".parse().unwrap(),
        )
        .unwrap(),
        enrollment.machine_id.clone(),
    );
    let directory = tempfile::tempdir().unwrap();
    let endpoint = claude_endpoint();
    let target = SessionRef {
        endpoint: endpoint.clone(),
        session_id: LOCAL_SESSION.to_owned().try_into().unwrap(),
    };
    let attachment = ProviderRegistrationAttachment {
        machine_id: enrollment.machine_id.clone(),
        enrollment_id: enrollment.enrollment_id.as_str().parse().unwrap(),
        organization_id: enrollment.organization_id.as_str().parse().unwrap(),
        workspace_id: SESSION_WORKSPACE.parse().unwrap(),
    };
    let binding = ProviderSessionBinding::new(central_session_id.clone());

    let db_path = directory.path().join("provider-operations.sqlite");
    let mut store = ProviderOperationStore::open(&db_path).await.unwrap();
    let record = ProviderSessionRecord {
        desired_state: Default::default(),
        antigravity_account_id: None,
        working_directory: directory.path().display().to_string().try_into().unwrap(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: target.clone().into(),
        approver: target.clone().into(),
        target: target.clone(),
        updated_at_ms: clock.utc_now().timestamp_millis(),
        resume: Default::default(),
    };
    let launch = ProviderRegistrationLaunch {
        central_grant_origin: false,
        agent_program: StoredHarness::Claude,
        session_kind: StoredSessionKind::Ordinary {},
        creator: ProviderRegistrationCreator::RouterOperator,
    };
    store
        .record_provider_launch(&record, &attachment, &launch)
        .await
        .unwrap();
    store
        .save_provider_registration(&target, &attachment, &binding, record.updated_at_ms)
        .await
        .unwrap();

    let live = port.clone();
    store.restrict_registered_reads(move |_, attachment| {
        live.registered_link().is_ok_and(|link| {
            attachment.enrollment_id.as_str() == link.enrollment().enrollment_id.as_str()
        })
    });
    assert!(matches!(
        store
            .lookup_provider_registration(&LOCAL_SESSION.parse().unwrap())
            .await
            .unwrap(),
        Some(ProviderRegistrationRead::Readable(_))
    ));
    let store = Arc::new(Mutex::new(store));
    let resolver = CentralKeepWarmPolicyResolver::new(
        KeepWarmRuntimePolicyClient::new(port),
        Arc::downgrade(&store),
    );
    let (sent, _rx) = mpsc::unbounded_channel();
    let warm = ProviderCacheWarm::for_managed_provider(
        ProviderKind::ClaudeCode,
        None,
        endpoint,
        clock.clone(),
        Arc::new(RecordingSubmitter {
            attempts: AtomicUsize::new(0),
            sent,
        }),
        Arc::new(crate::provider_cache_warm::SessionModelLedger::default()),
    )
    .unwrap();
    let (resolved, mut outcomes) = mpsc::unbounded_channel();
    warm.install_policy_resolver(Arc::new(ObservedResolver {
        push: true,
        inner: Arc::new(resolver),
        resolved,
    }));
    warm.observe_live_event(
        LOCAL_SESSION,
        fixture_run(),
        &SessionEvent::TurnStarted {
            turn_id: "turn-1".to_owned(),
            input_id: InputId::new("real-1").unwrap(),
        },
    );
    warm.observe_live_event(
        LOCAL_SESSION,
        fixture_run(),
        &SessionEvent::TurnEnded {
            turn_id: "turn-1".to_owned(),
            outcome: TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                local_cause: None,
            },
        },
    );

    for delay in [5, 30, 60] {
        let (id, request) = tokio::select! {
            call = socket.next_call() => call.unwrap(),
            local = outcomes.recv() => panic!("lookup settled before reaching Central: {local:?}"),
        };
        assert!(matches!(request, CentralCall::KeepWarmCommand(_)));
        socket
            .answer(
                id,
                TypedCallResult::Refused {
                    reason: LinkCallRefusal::CentralFault,
                },
            )
            .await
            .unwrap();
        assert_eq!(socket.calls().in_flight_count_for_test(), 0);
        assert_eq!(outcomes.recv().await, Some(None));
        if delay < 60 {
            let distance = Duration::from_secs(delay);
            let due = clock.monotonic_now().after(distance);
            // A completed frame write also checked a 5s deadline. Only a live wait
            // proves the consumer has processed this refusal and armed its retry.
            while !clock
                .active_waits()
                .iter()
                .any(|wait| wait.deadline == due && wait.first_polled_at.is_some())
            {
                tokio::task::yield_now().await;
            }
            if delay == 30 {
                clock.advance(Duration::from_secs(15)).unwrap();
                socket.heartbeat().await.unwrap();
                clock.advance(Duration::from_secs(15)).unwrap();
            } else {
                clock.advance(distance).unwrap();
            }
        } else {
            assert_eq!(
                socket.calls().owed_health_deadline_for_test(),
                Some(clock.monotonic_now().after(Duration::from_secs(60)))
            );
            for seconds in [5, 20, 20, 20] {
                clock.advance(Duration::from_secs(seconds)).unwrap();
                socket.heartbeat().await.unwrap();
                tokio::task::yield_now().await;
            }
        }
    }
    assert_eq!(socket.calls().owed_health_deadline_for_test(), None);
    let (id, request) = tokio::select! {
        call = socket.next_call() => call.unwrap(),
        local = outcomes.recv() => panic!("retry settled before reaching Central: {local:?}"),
    };
    let CentralCall::KeepWarmCommand(request) = request else {
        panic!("expected policy lookup")
    };
    let effective = EffectiveKeepWarmView {
        subject: KeepWarmSubjectView {
            organization_id: enrollment.organization_id,
            workspace_id: SESSION_WORKSPACE.parse().unwrap(),
            machine_id: enrollment.machine_id,
            session_id: central_session_id,
            harness: HarnessKind::Claude,
            model: None,
        },
        policy: KeepWarmPolicyWire::Enabled {
            every_minutes: 55,
            for_hours: 3,
        },
        source: KeepWarmSourceWire::CompiledDefault {},
        session_toggle_enabled: true,
    };
    let body = KeepWarmCommandReply {
        result: KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Effective { effective },
        },
    };
    socket
        .answer(
            id,
            TypedCallResult::Answered {
                reply: CentralCallReply::KeepWarmCommand(
                    serde_json::from_value(json!({"target":request.target,"body":body})).unwrap(),
                ),
            },
        )
        .await
        .unwrap();
    assert_eq!(socket.calls().in_flight_count_for_test(), 0);
    assert_eq!(outcomes.recv().await, Some(Some(Some(cadence(55, 3)))));
    assert_eq!(socket.calls().owed_slots_for_test(), 0);
    warm.shutdown().await;
}
