#[tokio::test]
async fn failed_queued_prompt_advances_to_the_next_accepted_item() {
    let fixture_clock = crate::provider_test_clock();
    let root = tempfile::Builder::new().prefix("sock-").tempdir_in("/tmp").expect("provider root");
    let event_socket = root.path().join("prompt-events.sock");
    let listener = tokio::net::UnixListener::bind(&event_socket).expect("fixture events");
    let target = target();
    let binding = provider_binding(&target);
    let runtime = ExternalProviderRuntime::initialize(
        first_prompt_refusal_fixture(&event_socket),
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
    let active_prompt = collaboration_contracts::ProviderConversationBackend::prompt(
        supervisor.as_ref(),
        collaboration_protocol::ConversationPromptRequest {
            delivery: collaboration_protocol::MessageDelivery::Auto,
            input_id: None,
            operation_id: collaboration_protocol::OperationId::generate(),
            target: target.clone(),
            generation: Some(binding.generation.clone()),
            requested_by: (target.clone()).into(),
            approver: (target.clone()).into(),
            prompt: MessageContent::Router {
                text: MessageText::try_from("active prompt".to_owned()).expect("prompt"),
            },
        },
    )
    .await
    .expect("active prompt admission");
    let (mut active_event, _) = crate::provider_socket_event(&listener, &fixture_retirement)
        .await
        .expect("active prompt event");
    let mut active_bytes = [0_u8; 6];
    active_event
        .read_exact(&mut active_bytes)
        .await
        .expect("active event bytes");
    assert_eq!(&active_bytes, b"active");
    let route = ProviderAcpDeliveryRoute::new(
        target.endpoint.service_id.clone(),
        std::iter::once(target.endpoint.clone()).collect(),
        available_directory(&target, &binding),
        Arc::clone(&supervisor),
        Arc::clone(&store),
        Arc::new(NoLivePeer),
        fixture_clock.clone(),
    );
    let evidence = RecordedEvidence(tokio::sync::Mutex::new(Vec::new()));
    let mut first_request = request(target.clone(), "first queued prompt");
    first_request.mode = MessageDelivery::Queue;
    let first_id =
        collaboration_protocol::OperationId::try_from(first_request.attempt.as_str().to_owned())
            .expect("first queue operation ID");
    let mut second_request = request(target.clone(), "second queued prompt");
    second_request.mode = MessageDelivery::Queue;
    let second_id =
        collaboration_protocol::OperationId::try_from(second_request.attempt.as_str().to_owned())
            .expect("second queue operation ID");
    let mut second_dispatch = supervisor.observe_queued_dispatch_offer_fixture(&target, &second_id);
    for queued_request in [first_request, second_request] {
        assert!(matches!(
            route
                .deliver(queued_request, &evidence)
                .await
                .expect("queued delivery")
                .receipt()
                .outcome
                .clone(),
            DeliveryOutcome::Queued
        ));
    }
    active_event
        .write_all(b"x")
        .await
        .expect("release active prompt");
    let _first_settled = collaboration_contracts::ProviderConversationBackend::wait(
        supervisor.as_ref(),
        collaboration_protocol::ConversationOperationWaitRequest {
            operation_id: first_id.clone(),
            timeout_seconds: collaboration_protocol::PositiveSeconds::try_from(2)
                .expect("wait seconds"),
        },
    )
    .await;
    let first = collaboration_contracts::ProviderConversationBackend::show(
        supervisor.as_ref(),
        collaboration_protocol::ConversationOperationShowRequest {
            operation_id: first_id.clone(),
        },
    )
    .await
    .expect("first operation remains inspectable");
    assert_eq!(
        first.stage,
        collaboration_protocol::ProviderOperationStage::Terminal
    );
    assert_eq!(
        first.effect,
        collaboration_protocol::ProviderOperationEffect::None
    );
    if let Err(error) = second_dispatch.try_recv() {
        drop(second_dispatch);
        drop(active_event);
        route.shutdown_queue().await;
        supervisor.shutdown().await.expect("stop live FIFO fixture");
        panic!(
            "the owner must offer the second queue head after settling the first refusal: {error}"
        );
    }
    let (mut event, _) = crate::provider_socket_event(&listener, &fixture_retirement)
        .await
        .expect("second queued prompt event");
    let mut received = [0_u8; 6];
    event.read_exact(&mut received).await.expect("event bytes");
    assert_eq!(&received, b"second");
    let second_settlement = collaboration_contracts::ProviderConversationBackend::wait(
        supervisor.as_ref(),
        collaboration_protocol::ConversationOperationWaitRequest {
            operation_id: second_id.clone(),
            timeout_seconds: collaboration_protocol::PositiveSeconds::try_from(2)
                .expect("wait seconds"),
        },
    )
    .await
    .expect("second prompt settlement");
    assert!(matches!(
        second_settlement.output,
        collaboration_protocol::ConversationOperationWaitOutput::Available { .. }
    ));
    let second = collaboration_contracts::ProviderConversationBackend::show(
        supervisor.as_ref(),
        collaboration_protocol::ConversationOperationShowRequest {
            operation_id: second_id,
        },
    )
    .await
    .expect("second operation remains inspectable");
    assert_eq!(
        second.stage,
        collaboration_protocol::ProviderOperationStage::Terminal
    );
    assert_eq!(
        second.effect,
        collaboration_protocol::ProviderOperationEffect::Applied
    );
    let active_settlement = collaboration_contracts::ProviderConversationBackend::wait(
        supervisor.as_ref(),
        collaboration_protocol::ConversationOperationWaitRequest {
            operation_id: active_prompt.operation.operation_id,
            timeout_seconds: collaboration_protocol::PositiveSeconds::try_from(2)
                .expect("wait seconds"),
        },
    )
    .await
    .expect("active prompt settlement");
    assert!(matches!(
        active_settlement.output,
        collaboration_protocol::ConversationOperationWaitOutput::Available { .. }
    ));

    route.shutdown_queue().await;
    supervisor.shutdown().await.expect("supervisor shutdown");
}

#[tokio::test]
async fn provider_retirement_marks_queued_items_not_submitted() {
    let fixture_clock = crate::provider_test_clock();
    let root = tempfile::Builder::new().prefix("sock-").tempdir_in("/tmp").expect("provider root");
    let event_socket = root.path().join("prompt-events.sock");
    let listener = tokio::net::UnixListener::bind(&event_socket).expect("fixture events");
    let target = target();
    let binding = provider_binding(&target);
    let runtime = ExternalProviderRuntime::initialize(
        cursor_prompt_fixture(&event_socket),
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
    let route = ProviderAcpDeliveryRoute::new(
        target.endpoint.service_id.clone(),
        std::iter::once(target.endpoint.clone()).collect(),
        available_directory(&target, &binding),
        Arc::clone(&supervisor),
        store,
        Arc::new(NoLivePeer),
        fixture_clock.clone(),
    );
    let first = collaboration_contracts::ProviderConversationBackend::prompt(
        supervisor.as_ref(),
        collaboration_protocol::ConversationPromptRequest {
            delivery: collaboration_protocol::MessageDelivery::Auto,
            input_id: None,
            operation_id: collaboration_protocol::OperationId::generate(),
            target: target.clone(),
            generation: Some(binding.generation.clone()),
            requested_by: (target.clone()).into(),
            approver: (target.clone()).into(),
            prompt: MessageContent::Router {
                text: MessageText::try_from("active".to_owned()).expect("prompt"),
            },
        },
    )
    .await
    .expect("Control conversation/prompt admission");
    let (_first_event, _) = crate::provider_socket_event(&listener, &fixture_retirement)
        .await
        .expect("first event");
    let evidence = RecordedEvidence(tokio::sync::Mutex::new(Vec::new()));
    let queued_request = request(target.clone(), "drop on retirement");
    let queued_id =
        collaboration_protocol::OperationId::try_from(queued_request.attempt.as_str().to_owned())
            .expect("queued operation ID");
    assert!(matches!(
        route
            .deliver(queued_request, &evidence)
            .await
            .expect("queued delivery")
            .receipt()
            .outcome
            .clone(),
        DeliveryOutcome::Queued
    ));
    let second_queued_request = request(target, "also drop on retirement");
    let second_queued_id = collaboration_protocol::OperationId::try_from(
        second_queued_request.attempt.as_str().to_owned(),
    )
    .expect("second queued operation ID");
    assert!(matches!(
        route
            .deliver(second_queued_request, &evidence)
            .await
            .expect("second queued delivery")
            .receipt()
            .outcome
            .clone(),
        DeliveryOutcome::Queued
    ));

    supervisor.shutdown().await.expect("provider retires");
    for operation_id in [queued_id, second_queued_id] {
        let snapshot = collaboration_contracts::ProviderConversationBackend::show(
            supervisor.as_ref(),
            collaboration_protocol::ConversationOperationShowRequest { operation_id },
        )
        .await
        .expect("retired queue item remains inspectable");
        assert!(
            matches!(
                &snapshot.queue_state,
                Some(collaboration_protocol::ConversationOperationQueueState::NotSubmitted { reason })
                    if reason == "provider connection closed"
            ),
            "{:?}",
            snapshot.queue_state
        );
    }
    let _ = first;
    route.shutdown_queue().await;
}
