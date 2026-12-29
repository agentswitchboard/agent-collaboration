#[tokio::test]
async fn shipping_host_wires_cursor_keep_warm_through_production_composition() {
    let clock = Arc::new(ManualClock::new("2030-03-17T18:00:00Z".parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let parent = tempfile::tempdir_in("/tmp").unwrap();
    let enrolled = Arc::new(enroll_mac(&central, parent.path(), clock.clone()).await);
    let root = enrolled.root().to_owned();
    let target = SessionRef {
        endpoint: EndpointRef {
            service_id: collaboration_runtime::load_service_identity(&root).unwrap(),
            endpoint_id: ProviderKind::Cursor
                .canonical_endpoint_id()
                .to_owned()
                .try_into()
                .unwrap(),
        },
        session_id: CURSOR_SESSION.to_owned().try_into().unwrap(),
    };
    let session = ProviderSessionRecord {
        account_profile_id: None,
        desired_state: Default::default(),
        antigravity_account_id: None,
        working_directory: root.display().to_string().try_into().unwrap(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: target.clone().into(),
        approver: target.clone().into(),
        target: target.clone(),
        updated_at_ms: clock.utc_now().timestamp_millis(),
        resume: Default::default(),
    };
    let warm_wire = root.join("cursor-warm-prompt.json");
    let startup_provider = scripted_cursor_provider(&warm_wire);
    let link = DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();
    let custody = test_session_key_custody(root.join("secrets"));
    let (issued, binding) = tokio::sync::oneshot::channel();
    let issued = Arc::new(std::sync::Mutex::new(Some(issued)));
    let fixture_custody = custody.clone();
    let fixture_session = session.clone();
    let link_fixture = HostMessageSystemFixture::new(move |_, clock, recipients, events| {
        let enrolled = enrolled.clone();
        let link = link.clone();
        let custody = fixture_custody.clone();
        let session = fixture_session.clone();
        let issued = issued.clone();
        Box::pin(async move {
            let running = enrolled
                .start_with_events(link, clock.clone(), recipients, |_| events)
                .await;
            let central_id = register_and_persist_cursor(
                enrolled.root(),
                running.system.central_calls(),
                clock.as_ref(),
                &custody,
                &session,
            )
            .await;
            assert!(
                issued
                    .lock()
                    .unwrap()
                    .take()
                    .unwrap()
                    .send(central_id)
                    .is_ok()
            );
            running.system
        })
    });
    let startup = HostMessageStartup::new(root.clone(), root.join("secrets"))
        .with_fixture(Some(link_fixture))
        .with_session_key_custody_fixture(custody);
    let runtime =
        start_host_with_providers(&root, Some(startup), clock.clone(), vec![startup_provider])
            .await;
    let central_id = binding.await.unwrap();
    assert_cursor_binding_started(&runtime, &session, &root, clock.clone()).await;
    load_cursor_provider(&runtime, &session).await;

    let client = CollaborationClient::connect_fixture(&root, CURSOR_SESSION, clock.clone())
        .await
        .unwrap();

    // 1. Impersonating the registered CURSOR_SESSION over the LoopbackTcp / Tailnet listener
    //    is refused before admission or Central dispatch (`ownerSocketRequired`)!
    let tcp_url = format!("http://{}/mcp/coordination", runtime.mcp_listen_address());
    let tcp_body: Value = reqwest::Client::new()
        .post(&tcp_url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(
            reqwest::header::ACCEPT,
            "application/json, text/event-stream",
        )
        .header("mcp-protocol-version", "2025-06-18")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "keep_warm_set",
                "arguments": {
                    "callerSessionId": CURSOR_SESSION,
                    "scope": {"kind": "org"},
                    "harness": "cursor",
                    "policy": {"kind": "enabled", "everyMinutes": 4, "forHours": 2}
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        tcp_body.pointer("/result/structuredContent"),
        Some(&json!({"kind": "refused", "value": {"kind": "ownerSocketRequired"}})),
        "LoopbackTcp listener must refuse keep_warm_set even with a valid registered callerSessionId: {tcp_body}"
    );

    // 1b. Unknown caller on the owner-only Unix socket is also refused before Central.
    let unknown = client
        .keep_warm_set(KeepWarmSetArguments {
            model: None,
            caller_session_id: "unknown-caller".parse().unwrap(),
            scope: KeepWarmScopeInput::Session {
                id: central_id.clone(),
            },
            harness: HarnessKind::Cursor,
            policy: KeepWarmPolicyInput::Enabled {
                every_minutes: 4,
                for_hours: 2,
            },
        })
        .await
        .unwrap();
    assert_eq!(
        unknown,
        KeepWarmToolResult::Refused(KeepWarmToolRefusal::Caller {
            reason: MessageCallerRefusal::UnknownSession,
        })
    );

    // 2. Registered Cursor session starts Disabled by compiled default (TCP call wrote nothing).
    let default_eff = client
        .keep_warm_effective(KeepWarmEffectiveArguments {
            caller_session_id: CURSOR_SESSION.parse().unwrap(),
            session_id: CURSOR_SESSION.parse().unwrap(),
            model: None,
        })
        .await
        .unwrap();
    assert!(matches!(
        default_eff,
        KeepWarmToolResult::Returned(KeepWarmEffectiveOutput {
            effective: EffectiveKeepWarmView {
                ref subject,
                policy: KeepWarmPolicyWire::Disabled {},
                source: KeepWarmSourceWire::CompiledDefault {},
                session_toggle_enabled: true,
            },
        }) if subject.session_id==central_id
    ));

    // 2b. Cancelling the warm submission fence AFTER supervisor task retention and BEFORE
    //     provider-owner admission aborts delivery with zero prompt reaching the Cursor ACP process!
    let supervisor = runtime.external_provider_supervisor.as_ref().unwrap();
    {
        let owner = supervisor
            .session_owner_for(&session.target)
            .expect("loaded cursor owner");
        let snap = owner.snapshots().borrow().clone();
        let provider_session_machines::session_lifecycle_machine::SessionLifecycle::Live {
            generation,
        } = snap.lifecycle
        else {
            panic!("expected live cursor session");
        };
        let fenced_op = OperationId::generate();
        let (entered, release) = supervisor.pause_before_owner_prompt(fenced_op.clone());
        let fence = tokio_util::sync::CancellationToken::new();
        let fence_for_submit = fence.clone();
        let sup_clone = Arc::clone(supervisor);
        let req = ProviderPromptContentsRequest {
            operation_id: fenced_op,
            input_id: InputId::generate(),
            target: session.target.clone(),
            requested_by: session.created_by.clone(),
            approver: session.approver.clone(),
            input: ProviderTurnInput::Prompt(ProviderSubmission::plain(vec![
                PromptContent::text(WARM_PROMPT_TEXT.to_owned()).unwrap(),
            ])),
            busy: PromptBusyPolicy::RefuseBusy,
        };
        let run = crate::provider_cache_warm::WarmRun {
            owner_seq: 1,
            owner: snap.owner,
            generation,
        };
        let task = tokio::spawn(async move {
            sup_clone
                .submit_warm_owner_prompt(req, run, fence_for_submit, WarmModelFence::AnyModel)
                .await
        });
        entered.await.unwrap();
        fence.cancel();
        let _ = release.send(());
        assert!(
            task.await.unwrap().is_err(),
            "post-retention fence cancellation must refuse before owner admission"
        );
        if let Ok(bytes) = tokio::fs::read(&warm_wire).await
            && let Ok(frames) = serde_json::from_slice::<Vec<Value>>(&bytes)
        {
            let leaked = frames.iter().any(|frame| {
                frame
                    .pointer("/params/prompt")
                    .and_then(Value::as_array)
                    .is_some_and(|parts| {
                        parts.iter().any(|part| {
                            part.get("text").and_then(Value::as_str) == Some(WARM_PROMPT_TEXT)
                        })
                    })
            });
            assert!(!leaked, "fenced warm prompt must never reach Cursor ACP");
        }
    }

    // 2c. A warm prompt Central authorized for another model is refused at the owner's own
    //     admission: the owner confirms the fixture's model, read straight from its snapshot,
    //     before any observer or ledger has to have seen it.
    refuses_a_warm_prompt_authorized_for_another_model(supervisor, &session, &warm_wire).await;

    // 3. Enable Cursor keep-warm at 4m/2h through production owner-only control socket -> Central.
    let set = client
        .keep_warm_set(KeepWarmSetArguments {
            model: None,
            caller_session_id: CURSOR_SESSION.parse().unwrap(),
            scope: KeepWarmScopeInput::Session { id: central_id },
            harness: HarnessKind::Cursor,
            policy: KeepWarmPolicyInput::Enabled {
                every_minutes: 4,
                for_hours: 2,
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        set,
        KeepWarmToolResult::Returned(KeepWarmSetOutput { .. })
    ));

    // 4. Complete a real prompt turn on the production Cursor endpoint, wait for the 4m
    //    warm timer to arm on the Host's ManualClock, advance 4m, and prove the real Cursor
    //    ACP process receives `"Cache warm: reply ok"`!
    let real_op = OperationId::generate();
    let content = PromptContent::text("real cursor work".to_owned()).unwrap();
    supervisor
        .prompt_contents(ProviderPromptContentsRequest {
            operation_id: real_op.clone(),
            input_id: InputId::generate(),
            target: session.target.clone(),
            requested_by: session.created_by.clone(),
            approver: session.approver.clone(),
            input: ProviderTurnInput::Prompt(ProviderSubmission::plain(vec![content])),
            busy: PromptBusyPolicy::RefuseBusy,
        })
        .await
        .unwrap();
    let real_settled = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: real_op,
            timeout_seconds: 10.try_into().unwrap(),
        })
        .await
        .unwrap();
    assert!(matches!(
        real_settled.output,
        ConversationOperationWaitOutput::Available { .. }
    ));

    let warm_deadline = clock
        .monotonic_now()
        .checked_add(Duration::from_secs(4 * 60))
        .unwrap();
    clock.not_due_check_now(warm_deadline).await;
    let session_log = runtime
        .provider_test_hub
        .as_ref()
        .and_then(std::sync::Weak::upgrade)
        .and_then(|hub| hub.session_log().cloned())
        .expect("the Host's session log");
    let board_session = collaboration_protocol::ProviderIdentity::session_to_board(&target)
        .expect("Cursor board session");
    let cursor_log_key = switchboard_session_events::session_log_key(&board_session);
    let owner = supervisor
        .session_owner_for(&target)
        .expect("loaded cursor owner");

    // A free store can still have queued saves or a force waiting for the lock. Wait for
    // is_idle() to see no unanswered work and no force in flight so the injected clock
    // cannot age those saves into a recording stall that would refuse the warm prompt.
    let step = Duration::from_millis(200);
    for _ in 0..(4 * 60 * 1000 / 200) {
        while !session_log.is_idle() {
            tokio::task::yield_now().await;
        }
        clock.advance(step).unwrap();
        tokio::task::yield_now().await;
    }
    while !session_log.is_idle() {
        tokio::task::yield_now().await;
    }

    // Check admission before the first frame read and on every poll. A refused prompt
    // never reaches the Cursor ACP fixture.
    loop {
        assert_eq!(
            session_log.admit_new_turn(&cursor_log_key),
            switchboard_session_events::NewTurnAdmission::Admitted,
            "Cursor warm prompt refused while recording is behind, owner: {:?}",
            owner.snapshots().borrow().clone()
        );
        if let Ok(bytes) = tokio::fs::read(&warm_wire).await
            && let Ok(frames) = serde_json::from_slice::<Vec<Value>>(&bytes)
        {
            let warmed = frames.iter().any(|frame| {
                frame.get("method").and_then(Value::as_str) == Some("session/prompt")
                    && frame.pointer("/params/sessionId").and_then(Value::as_str)
                        == Some(CURSOR_SESSION)
                    && frame
                        .pointer("/params/prompt")
                        .and_then(Value::as_array)
                        .is_some_and(|parts| {
                            parts.iter().any(|part| {
                                part.get("text").and_then(Value::as_str) == Some(WARM_PROMPT_TEXT)
                            })
                        })
            });
            if warmed {
                break;
            }
        }
        tokio::task::yield_now().await;
    }

    runtime.shutdown().await.unwrap();
    central.close().await.unwrap();
}
