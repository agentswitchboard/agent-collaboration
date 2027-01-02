impl LiveKeepWarmFixture {
    async fn start() -> Self { Self::with_push(false).await }

    async fn with_push(push: bool) -> Self {
        let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
        let central = start_session_link_fixture(clock.clone()).await.unwrap();
        let enrolled = EnrolledFixtureMac::enroll(
            central.root_path(),
            LOCAL_SESSION,
            clock.clone(),
            central.organization_id.as_str().parse().unwrap(),
            |machine| {
                let central = &central;
                async move {
                    let (enrollment, token) = central
                        .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000d912")
                        .await
                        .unwrap();
                    central
                        .allow_session_workspace(machine.as_str())
                        .await
                        .unwrap();
                    (
                        enrollment.parse().unwrap(),
                        switchboard_machine_enrollment::SecretValue::new(token).unwrap(),
                    )
                }
            },
        )
        .await;
        let link_url = central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1);
        let mac = enrolled
            .start_with_events(
                DialAddress::test_loopback(&link_url).unwrap(),
                clock.clone(),
                Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
                |events| if push {
                    events.with_session_admission_approved(Arc::new(switchboard_session_registration::SessionAdmissionPushWake::default()))
                } else {events},
            )
            .await;

        let link = mac.system.central_calls().registered_link().unwrap();
        let enrollment = link.enrollment();
        let register_req: RegisterFleetSession = serde_json::from_value(json!({
            "agentSessionId": LOCAL_SESSION,
            "workspaceId": SESSION_WORKSPACE,
            "agentProgram": "claude",
            "sessionKind": {"kind": "ordinary"},
            "creator": {"kind": "routerOperator"},
            "mode": {"kind": "initial"},
        }))
        .unwrap();
        let CentralWorkOutcome::Answered(RegisterFleetSessionReply::Registered {
            central_session_id,
            secret,
            ..
        }) = mac
            .system
            .central_calls()
            .call_on::<RegisterFleetSessionRpc>(
                &link,
                enrollment.organization_id.clone(),
                register_req,
                clock.monotonic_now().after(Duration::from_secs(10)),
            )
            .await
        else {
            panic!("Central must register the session");
        };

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
        let custody =
            MemoryDataKeyCustody::holding(PooledCredentialDataKey::from_bytes([0x42; 32]));
        let sealer = SessionSecretSealer::load(&custody).await.unwrap();
        let context = SessionSecretContext::new(
            attachment.machine_id.as_str(),
            attachment.enrollment_id.as_str(),
            LOCAL_SESSION,
            central_session_id.as_str(),
        )
        .unwrap();
        let _sealed = sealer
            .seal(
                &context,
                &SessionSecret::copy_from(secret.expose_secret()).unwrap(),
            )
            .unwrap();
        let binding = ProviderSessionBinding::new(central_session_id.clone());

        let db_path = enrolled.root().join("provider-operations.sqlite");
        let mut store = ProviderOperationStore::open(&db_path).await.unwrap();
        let record = ProviderSessionRecord {
            desired_state: Default::default(),
            antigravity_account_id: None,
            working_directory: enrolled.root().display().to_string().try_into().unwrap(),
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

        // Also persist a local record in a second store pointing at the SAME Central session +
        // harness but with a DIFFERENT workspace ID to independently prove workspace mismatch
        // rejection (provider_session_records enforces UNIQUE(central_session_id) per store).
        let wrong_ws_db_path = enrolled.root().join("provider-operations-wrong-ws.sqlite");
        let mut wrong_ws_store = ProviderOperationStore::open(&wrong_ws_db_path)
            .await
            .unwrap();
        let wrong_ws_target = SessionRef {
            endpoint: endpoint.clone(),
            session_id: "wrong-workspace-local".to_owned().try_into().unwrap(),
        };
        let wrong_ws_attachment = ProviderRegistrationAttachment {
            workspace_id: "019f0000-0000-7000-8000-00000000d9ff".parse().unwrap(),
            ..attachment.clone()
        };
        let wrong_ws_record = ProviderSessionRecord {
            antigravity_account_id: None,
            target: wrong_ws_target.clone(),
            created_by: wrong_ws_target.clone().into(),
            approver: wrong_ws_target.clone().into(),
            ..record.clone()
        };
        wrong_ws_store
            .record_provider_launch(&wrong_ws_record, &wrong_ws_attachment, &launch)
            .await
            .unwrap();
        wrong_ws_store
            .save_provider_registration(
                &wrong_ws_target,
                &wrong_ws_attachment,
                &binding,
                wrong_ws_record.updated_at_ms,
            )
            .await
            .unwrap();
        let calls_for_wrong_ws = mac.system.central_calls();
        wrong_ws_store.restrict_registered_reads(move |_, row_attachment| {
            calls_for_wrong_ws.registered_link().is_ok_and(|live_link| {
                row_attachment.enrollment_id.as_str()
                    == live_link.enrollment().enrollment_id.as_str()
            })
        });
        let wrong_ws_store = Arc::new(Mutex::new(wrong_ws_store));
        // Mirror the production live-link read gate (`provider_registration_recovery.rs`):
        // sealed bindings become `Withheld` whenever the Central work link is down.
        let calls_for_store = mac.system.central_calls();
        store.restrict_registered_reads(move |_, row_attachment| {
            calls_for_store.registered_link().is_ok_and(|live_link| {
                row_attachment.enrollment_id.as_str()
                    == live_link.enrollment().enrollment_id.as_str()
            })
        });
        let store = Arc::new(Mutex::new(store));

        let (tx, rx) = mpsc::unbounded_channel();
        let submitter = Arc::new(RecordingSubmitter {
            attempts: AtomicUsize::new(0),
            sent: tx,
        });
        let warm = ProviderCacheWarm::for_managed_provider(
            ProviderKind::ClaudeCode,
            None,
            endpoint.clone(),
            clock.clone(),
            submitter.clone(),
            Arc::new(crate::provider_cache_warm::SessionModelLedger::default()),
        )
        .unwrap();
        let warm_weak = Arc::downgrade(&warm);
        let proof_provider: Arc<dyn LocalSessionProofProvider> = Arc::new(FixedProofProvider {
            organization_id: enrollment.organization_id.clone(),
            central_session_id: central_session_id.clone(),
            secret,
        });
        let coordinator = KeepWarmCoordinator::new(
            mac.system.central_calls(),
            Arc::clone(&proof_provider),
            clock.clone(),
        )
        .with_change_hook(Arc::new(move |notice| {
            if !push && let Some(warm) = warm_weak.upgrade() {
                warm.notify_policy_changed(notice);
            }
        }));
        let runtime_client =
            KeepWarmRuntimePolicyClient::new(mac.system.central_calls());
        let real_resolver = Arc::new(CentralKeepWarmPolicyResolver::new(
            runtime_client,
            Arc::downgrade(&store),
        ));
        let wrong_ws_resolver = CentralKeepWarmPolicyResolver::new(
            KeepWarmRuntimePolicyClient::new(mac.system.central_calls()),
            Arc::downgrade(&wrong_ws_store),
        );
        let (resolved_tx, resolved_rx) = mpsc::unbounded_channel();
        warm.install_policy_resolver(Arc::new(ObservedResolver {
            inner: Arc::clone(&real_resolver),
            resolved: resolved_tx,
            push,
        }));
        let caller =
            AdmittedLocalSession::admitted_by_local_session_directory(workspace_ids::SessionRef {
                machine_id: enrollment.machine_id.clone(),
                session_id: LOCAL_SESSION.parse().unwrap(),
            });
        Self {
            clock,
            central,
            mac,
            _enrolled: enrolled,
            central_session_id,
            endpoint,
            target,
            wrong_ws_target,
            store,
            wrong_ws_store,
            submitter,
            rx,
            warm,
            proof_provider,
            coordinator,
            real_resolver,
            wrong_ws_resolver,
            resolved_rx,
            caller,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn central_policy_resolver_drives_provider_cache_warm_over_real_central_link() {
    let LiveKeepWarmFixture {
        clock,
        central,
        mac,
        _enrolled,
        central_session_id,
        endpoint,
        target,
        wrong_ws_target,
        store,
        wrong_ws_store,
        submitter,
        mut rx,
        warm,
        proof_provider: _,
        coordinator,
        real_resolver,
        wrong_ws_resolver,
        mut resolved_rx,
        caller,
    } = LiveKeepWarmFixture::with_push(true).await;

    // 1. Unregistered session resolves Unavailable with no local scope.
    let unregistered = SessionRef {
        endpoint: endpoint.clone(),
        session_id: UNREGISTERED_SESSION.to_owned().try_into().unwrap(),
    };
    assert_eq!(
        real_resolver
            .resolve_policy(unregistered, WarmHarness::Claude, None)
            .await,
        WarmPolicyLookup::Unavailable { scope: None }
    );

    // 2. Registered Claude session resolves compiled 55m/3h default from Central (plus scope),
    //    and independently rejects BOTH mismatched harness AND mismatched workspace!
    assert!(
        matches!(
            real_resolver
                .resolve_policy(target.clone(), WarmHarness::Cursor, None)
                .await,
            WarmPolicyLookup::Unavailable { .. }
        ),
        "resolver must reject a reply whose harness conflicts with the observer's harness"
    );
    assert!(
        matches!(
            wrong_ws_resolver
                .resolve_policy(wrong_ws_target, WarmHarness::Claude, None)
                .await,
            WarmPolicyLookup::Unavailable { .. }
        ),
        "resolver must reject a reply whose workspace conflicts with local registration"
    );
    drop(wrong_ws_resolver);
    drop(wrong_ws_store);
    let WarmPolicyLookup::Resolved(resolved_default) = real_resolver
        .resolve_policy(target.clone(), WarmHarness::Claude, None)
        .await
    else {
        panic!("registered Claude session must resolve compiled default");
    };
    assert_eq!(resolved_default.cadence, Some(cadence(55, 3)));
    assert_eq!(
        resolved_default
            .scope
            .as_ref()
            .map(|s| s.central_session_id.as_str()),
        Some(central_session_id.as_str())
    );

    // The initial policy arms only the local warm deadline.
    let run = fixture_run();
    warm.observe_live_event(
        LOCAL_SESSION,
        run,
        &SessionEvent::TurnStarted {
            turn_id: "turn-1".to_owned(),
            input_id: InputId::new("real-1").unwrap(),
        },
    );
    warm.observe_live_event(
        LOCAL_SESSION,
        run,
        &SessionEvent::TurnEnded {
            turn_id: "turn-1".to_owned(),
            outcome: TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                local_cause: None,
            },
        },
    );
    assert_eq!(
        resolved_rx.recv().await.unwrap(),
        Some(Some(cadence(55, 3)))
    );
    let initial_fire = clock
        .monotonic_now()
        .checked_add(Duration::from_secs(55*60))
        .unwrap();
    clock.not_due_check_now(initial_fire).await;

    // 4. Override cadence on Central to 4m/2h -> the machine notice immediately arms FireWarm at 4m!
    coordinator
        .run(
            &caller,
            KeepWarmRequest::Set {
                scope: KeepWarmScopeInput::Session {
                    id: central_session_id.clone(),
                },
                harness: HarnessKind::Claude,
                model: None,
                policy: KeepWarmPolicyWire::Enabled {
                    every_minutes: 4,
                    max_pings: 2,
                },
            },
        )
        .await
        .unwrap();
    assert_eq!(resolved_rx.recv().await.unwrap(), Some(Some(cadence(4, 2))));
    let override_deadline = clock
        .monotonic_now()
        .checked_add(Duration::from_secs(4 * 60))
        .unwrap();
    clock.not_due_check_now(override_deadline).await;

    clock.advance(Duration::from_secs(4 * 60)).unwrap();
    let (sent_target, warm_input) = rx.recv().await.unwrap();
    assert_eq!(sent_target, target);

    assert!(resolved_rx.try_recv().is_err());
    warm.observe_live_event(
        LOCAL_SESSION,
        run,
        &SessionEvent::TurnStarted {
            turn_id: "warm-1".to_owned(),
            input_id: warm_input,
        },
    );
    warm.observe_live_event(
        LOCAL_SESSION,
        run,
        &SessionEvent::TurnEnded {
            turn_id: "warm-1".to_owned(),
            outcome: TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                local_cause: None,
            },
        },
    );
    assert!(resolved_rx.try_recv().is_err());
    let second_fire = clock
        .monotonic_now()
        .checked_add(Duration::from_secs(4 * 60))
        .unwrap();
    clock.not_due_check_now(second_fire).await;

    coordinator
        .run(
            &caller,
            KeepWarmRequest::Set {
                scope: KeepWarmScopeInput::Session {
                    id: central_session_id.clone(),
                },
                harness: HarnessKind::Claude,
                model: None,
                policy: KeepWarmPolicyWire::Disabled {},
            },
        )
        .await
        .unwrap();
    assert_eq!(resolved_rx.recv().await.unwrap(), Some(None));
    clock.advance(Duration::from_secs(600)).unwrap();
    assert!(resolved_rx.try_recv().is_err());
    assert!(rx.try_recv().is_err());
    assert_eq!(submitter.attempts.load(Ordering::SeqCst), 1);

    // 6. Shutdown and verify ZERO reference-cycle retention on `store`!
    warm.shutdown().await;
    drop(real_resolver);
    drop(warm);
    drop(coordinator);
    assert_eq!(
        Arc::strong_count(&store),
        1,
        "warm observer + resolver + coordinator must not retain ProviderOperationStore after shutdown"
    );
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}

#[tokio::test]
async fn a_session_control_push_permits_a_closed_walk_on_the_same_registration() {
    use central_link_protocol::session_lifecycle_rpc::{CloseSessionRpc,ListClosedMachineSessionsRpc};
    use fleet_identity_protocol::{AttachmentGeneration,CloseFleetSession,CloseFleetSessionReply,CloseSessionTarget,ClosedMachineSessions,SessionCloseCaller};
    let fixture = LiveKeepWarmFixture::with_push(true).await;
    let calls = fixture.mac.system.central_calls();
    let link = calls.registered_link().unwrap();
    let mut changes = calls.session_control_changes();
    let before = fixture.clock.monotonic_now();
    let org = link.enrollment().organization_id.clone();
    let session_id = fixture.central_session_id.clone();
    let result = calls.call_on_with_budget::<CloseSessionRpc>(
        &link,org.clone(),
        CloseFleetSession {
            caller: SessionCloseCaller::RouterOperator {},
            target: CloseSessionTarget::CentralId {
                session_id: session_id.clone(),
                attachment_generation: AttachmentGeneration::INITIAL,
            },
        },
        Duration::from_secs(10),
    ).await;
    assert!(matches!(result,CentralWorkOutcome::Answered(CloseFleetSessionReply::Closed {..})));
    let permit = changes.changed().await.unwrap();
    assert_eq!(permit.link(),&link);
    let page = calls.catch_up::<ListClosedMachineSessionsRpc>(
        &permit,org,ClosedMachineSessions { after_closed_at: None,after_session_id:None,limit:Default::default() },Duration::from_secs(10),
    ).await;
    assert!(matches!(page,CentralWorkOutcome::Answered(page) if page.sessions.iter().any(|row|row.central_session_id==session_id)));
    assert_eq!(fixture.clock.monotonic_now(), before);
    fixture.warm.shutdown().await;
    assert_eq!(fixture.mac.system.close().await, CloseReport::Closed);
    fixture.central.close().await.unwrap();
}
