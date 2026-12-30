#[tokio::test]
async fn cursor_auto_queues_a_prepared_push_with_exact_line_and_push_id() {
    let fixture_clock = crate::provider_test_clock();
    let root = tempfile::Builder::new().prefix("sock-").tempdir_in("/tmp").expect("provider root");
    let event_socket = root.path().join("prompt-events.sock");
    let captured_prepared_prompt = root.path().join("prepared-prompt.json");
    let listener = tokio::net::UnixListener::bind(&event_socket).expect("fixture events");
    let target = target();
    let binding = provider_binding(&target);
    let runtime = ExternalProviderRuntime::initialize(
        cursor_prompt_fixture(&event_socket, &captured_prepared_prompt),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        fixture_clock.clone(),
    )
    .await
    .expect("fixture provider");
    let store = Arc::new(tokio::sync::Mutex::new(
        ProviderOperationStore::open(&root.path().join("operations.sqlite"))
            .await
            .expect("store"),
    ));
    store
        .lock()
        .await
        .record_session(&ProviderSessionRecord {
            desired_state: Default::default(),
            antigravity_account_id: None,
            target: target.clone(),
            working_directory: ProviderWorkingDirectory::try_from("/tmp".to_owned()).expect("cwd"),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: (target.clone()).into(),
            approver: (target.clone()).into(),
            updated_at_ms: 1,
            resume: Default::default(),
        })
        .await
        .expect("session record");
    let fixture_retirement = runtime.retirement();
    let supervisor = Arc::new(
        ExternalProviderSupervisor::new(
            vec![runtime.into_binding(binding.clone())],
            Arc::clone(&store),
            fixture_clock.clone(),
        )
        .expect("supervisor"),
    );
    let created = supervisor
        .open_provider_fixture(&target.endpoint, PathBuf::from("/tmp"))
        .await
        .expect("session/new");
    assert_eq!(created, String::from(target.session_id.clone()));
    let directory = available_directory(&target, &binding);
    let route = Arc::new(ProviderAcpDeliveryRoute::new(
        target.endpoint.service_id.clone(),
        std::iter::once(target.endpoint.clone()).collect(),
        directory,
        Arc::clone(&supervisor),
        store,
        Arc::new(NoLivePeer),
        fixture_clock.clone(),
    ));
    let router = SessionDeliveryRouter::new(vec![route.clone()]);
    let first_evidence = RecordedEvidence(tokio::sync::Mutex::new(Vec::new()));
    let second_evidence = RecordedEvidence(tokio::sync::Mutex::new(Vec::new()));
    let stale_evidence = RecordedEvidence(tokio::sync::Mutex::new(Vec::new()));
    let mut stale_request = request(target.clone(), "stale");
    stale_request.precondition = DeliveryPrecondition::EndpointGeneration {
        expected: CodexGeneration {
            service_epoch: binding.generation.service_epoch.clone(),
            generation: GenerationNumber::try_from(2).expect("stale generation"),
        },
    };

    let stale = router
        .deliver(stale_request, &stale_evidence)
        .await
        .expect("stale guard")
        .into_receipt();
    assert!(matches!(stale.outcome, DeliveryOutcome::Rejected(rejection)
        if rejection.reason == DeliveryRejectionReason::StaleGeneration));
    assert!(stale_evidence.0.lock().await.is_empty());

    let first = router
        .deliver(request(target.clone(), "first"), &first_evidence)
        .await
        .expect("first delivery")
        .into_receipt();
    let (mut first_event, _) = crate::provider_socket_event(&listener, &fixture_retirement)
        .await
        .expect("first event");
    let mut first_bytes = [0_u8; 5];
    first_event
        .read_exact(&mut first_bytes)
        .await
        .expect("first bytes");
    let push_id = PushId::try_from("018f47d2-24d5-7a68-b9ec-6f759c394599".to_owned())
        .expect("UUIDv7 push id");
    let line = MessageText::try_from(format!(
        "✉️ Main · \"prepared while busy\" · router://00000000-0000-4000-8000-000000000001/push/{}",
        push_id.as_str()
    ))
    .expect("push line");
    let correlation =
        DeliveryCorrelationId::try_from(push_id.as_str().to_owned()).expect("push correlation");
    assert_eq!(correlation.as_str(), push_id.as_str());
    let attempt = AttemptId::generate();
    let second = router
        .deliver(
            PreparedDeliveryRequest {
                payload: PreparedPush {
                    push_id: push_id.clone(),
                    line: line.clone(),
                    load_policy: LoadPolicy::LoadedOnly,
                },
                target: target.clone(),
                mode: MessageDelivery::Auto,
                precondition: DeliveryPrecondition::Unpinned,
                correlation,
                attempt: attempt.clone(),
            },
            &second_evidence,
        )
        .await
        .expect("second delivery")
        .into_receipt();

    assert!(matches!(first.outcome, DeliveryOutcome::Started));
    assert!(matches!(second.outcome, DeliveryOutcome::Queued));
    assert_eq!(
        second.reachability,
        Some(collaboration_protocol::SessionReachability::ProviderAcp)
    );
    assert!(matches!(
        second.client,
        Some(DeliveryClientReceipt::ProviderAcp { operation_id })
            if operation_id == OperationId::try_from(attempt.as_str().to_owned()).expect("attempt operation id")
    ));
    assert!(
        matches!(second_evidence.0.lock().await.as_slice(), [RouteEffectEvidence::ProviderAcp(effect)]
        if effect.submission == SubmissionEffect::RouterQueued)
    );
    let queued = route.queue_list(&target);
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].input_id.as_str(), push_id.as_str());
    first_event
        .write_all(b"x")
        .await
        .expect("release first prompt");
    let (mut second_event, _) = crate::provider_socket_event(&listener, &fixture_retirement)
        .await
        .expect("second event");
    let mut second_bytes = Vec::new();
    second_event
        .read_to_end(&mut second_bytes)
        .await
        .expect("second bytes");
    assert_eq!(first_bytes, *b"first");
    assert_eq!(second_bytes, b"second");
    let captured_prompt: Value = serde_json::from_slice(
        &std::fs::read(&captured_prepared_prompt).expect("captured prepared prompt"),
    )
    .expect("prepared prompt JSON");
    assert_eq!(
        captured_prompt["params"]["sessionId"].as_str(),
        Some("fixture-session")
    );
    let prompt_blocks = captured_prompt["params"]["prompt"]
        .as_array()
        .expect("ACP prompt content blocks");
    assert_eq!(prompt_blocks.len(), 1);
    assert_eq!(prompt_blocks[0]["text"].as_str(), Some(line.as_str()));
    route.shutdown_queue().await;
    supervisor.shutdown().await.expect("supervisor shutdown");
}

#[tokio::test]
async fn router_queued_reconciliation_uses_only_the_operation_store() {
    let fixture_clock = crate::provider_test_clock();
    let root = tempfile::Builder::new().prefix("sock-").tempdir_in("/tmp").expect("provider root");
    let target = target();
    let binding = provider_binding(&target);
    let store = Arc::new(tokio::sync::Mutex::new(
        ProviderOperationStore::open(&root.path().join("operations.sqlite"))
            .await
            .expect("store"),
    ));
    let supervisor = Arc::new(
        ExternalProviderSupervisor::new(Vec::new(), Arc::clone(&store), fixture_clock.clone())
            .expect("supervisor"),
    );
    let route = ProviderAcpDeliveryRoute::new(
        target.endpoint.service_id.clone(),
        std::iter::once(target.endpoint.clone()).collect(),
        EndpointDirectory::new(target.endpoint.service_id.clone()),
        supervisor,
        Arc::clone(&store),
        Arc::new(NoLivePeer),
        fixture_clock.clone(),
    );
    let attempt = AttemptId::generate();
    let operation_id =
        agent_automation::OperationId::try_from(attempt.as_str().to_owned()).expect("operation ID");
    let evidence = RouteEffectEvidence::ProviderAcp(ProviderAcpEffectEvidence {
        target: target.clone(),
        generation: binding.generation.clone(),
        binding: ProviderBindingReference::try_from(String::from(binding.binding_id.clone()))
            .expect("binding reference"),
        attempt_id: attempt,
        submission: SubmissionEffect::RouterQueued,
        settlement: ProviderSettlementEffect::NotObserved,
    });
    let context = || AttemptReconciliationContext {
        target: target.clone(),
        prepared_push_id: PushId::try_from("018f47d2-24d5-7a68-b9ec-6f759c394599".to_owned())
            .expect("UUIDv7 push id"),
        mode: MessageDelivery::Queue,
        recorded: evidence.clone(),
    };

    let absent = route
        .reconcile_attempt(context())
        .await
        .expect("absent reconciliation");
    assert!(matches!(absent, AttemptReconciliation::KnownNotSubmitted));
    store
        .lock()
        .await
        .admit(ProviderOperationAdmission {
            operation_id: operation_id.clone(),
            operation_kind: ProviderOperationKind::ConversationPrompt,
            binding: collaboration_protocol::ConversationBindingIdentity::ExternalProvider {
                binding,
            },
            admitted_at_ms: 1,
        })
        .await
        .expect("operation admission");
    store
        .lock()
        .await
        .record_target(&operation_id, &target, 2)
        .await
        .expect("target");
    store
        .lock()
        .await
        .mark_may_have_dispatched(&operation_id, 3)
        .await
        .expect("dispatch marker");
    store
        .lock()
        .await
        .record_terminal(
            &operation_id,
            ProviderOperationEffect::Applied,
            ProviderReconciliationState::Confirmed,
            None,
            4,
        )
        .await
        .expect("operation settlement");

    let present = route
        .reconcile_attempt(context())
        .await
        .expect("settled reconciliation");
    assert!(matches!(present, AttemptReconciliation::Accepted(receipt)
        if matches!(receipt.outcome, DeliveryOutcome::Queued)));
}
