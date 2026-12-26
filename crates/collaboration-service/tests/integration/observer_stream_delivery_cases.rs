async fn provider_fixture() -> Result<ProviderFixture, Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let service_id = "00000000-0000-4000-8000-000000000001";
    let epoch = "00000000-0000-4000-8000-000000000002";
    let target: SessionRef = serde_json::from_value(json!({
        "endpoint":{"serviceId":service_id,"endpointId":"claude-local"},
        "sessionId":"provider-session"
    }))?;
    let owner: SessionRef = serde_json::from_value(json!({
        "endpoint":{"serviceId":service_id,"endpointId":"codex-local"},
        "sessionId":"owner"
    }))?;
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&root.path().join("operations.sqlite")).await?,
    ));
    store
        .lock()
        .await
        .record_session(&ProviderSessionRecord {
            account_profile_id: None,
            desired_state: Default::default(),
            antigravity_account_id: None,
            target: target.clone(),
            working_directory: ProviderWorkingDirectory::try_from(
                root.path().display().to_string(),
            )?,
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: owner.clone().into(),
            approver: owner.into(),
            updated_at_ms: 1,
            resume: Default::default(),
        })
        .await?;
    let clock = Arc::new(router_clock::SystemRuntimeClock::new());
    let (hub, joined) = collaboration_service::provider_hub_fixture(store, clock.clone(), 2);
    let board_target: message_board::SessionRef =
        serde_json::from_value(serde_json::to_value(&target)?)?;
    hub.publish(board_target.clone(), item("item-1", "first"))
        .await?;
    let description: EndpointDescription = serde_json::from_value(json!({
        "endpoint":target.endpoint,"label":"Claude fixture",
        "availability":{"state":"available","observedAt":"2026-09-26T00:00:00Z"},
        "channels":[{"kind":"externalProvider","transport":"stdioAcp",
            "bindingId":"fixture-binding","bindingGeneration":7,
            "runtime":{"provider":"claudeCode","runtimeName":"fixture"},
            "capabilities":[{"name":"create","status":"supported","evidence":"advertised"}]}]
    }))?;
    let identity = ApplicationFixture::new(service_id, epoch)?
        .with_live_provider_hub(hub.clone(), joined)
        .with_clock(clock);
    identity.endpoint_directory().publish(description)?;
    Ok(ProviderFixture {
        _root: root,
        target,
        board_target,
        hub,
        identity,
    })
}

#[tokio::test]
async fn the_client_hands_on_each_streamed_event_before_the_call_returns() {
    // Arrange: one retained event; the call is bounded at two events and thirty seconds.
    let fixture = provider_fixture().await.expect("provider fixture");
    let served = served_api::ServedApi::start(fixture.identity).expect("serve the API");
    let client = served
        .client("streaming-observer")
        .await
        .expect("observing client");
    let (observed, mut streamed) = tokio::sync::mpsc::unbounded_channel();
    let request = BoundedObservationRequest {
        target: fixture.target.clone(),
        timeout_seconds: 30,
        max_events: 2,
        max_bytes: 262_144,
        after_sequence: None,
        epoch: None,
        service_epoch: None,
    };

    // Act
    let call = tokio::spawn(async move {
        client
            .observe_provider_session_streaming(request, Some(observed))
            .await
    });
    let retained = streamed.recv().await.expect("streamed event");
    let snapshot_end = streamed.recv().await.expect("snapshot end streamed");
    let still_open = !call.is_finished();
    fixture
        .hub
        .publish(fixture.board_target.clone(), item("item-2", "second"))
        .await
        .expect("live item");
    let result = call
        .await
        .expect("call joins")
        .expect("bounded observation");
    let live = streamed.recv().await.expect("live event streamed");

    // Assert
    assert!(
        still_open,
        "the call ended before its first event was handed on"
    );
    assert_eq!(retained.event["sequence"], 1);
    let epoch = result.epoch.expect("provider epoch");
    assert_eq!(
        retained.cursor,
        Some(collaboration_protocol::ObservationCursor {
            epoch,
            after_sequence: 1
        })
    );
    assert_eq!(live.event["sequence"], 2);
    assert_eq!(snapshot_end.event, snapshot_marker(epoch, 1));
    assert_eq!(snapshot_end.cursor, retained.cursor);
    assert_eq!(
        result.events,
        vec![retained.event, snapshot_end.event, live.event]
    );
    assert_eq!(result.end_reason, ObservationEndReason::ResultLimitReached);
    served.stop().await.expect("API stops");
}

#[tokio::test]
async fn a_stale_epoch_streams_its_resync_marker_without_a_cursor() {
    // Arrange: the hub's current epoch, then a call that names an older one.
    let fixture = provider_fixture().await.expect("provider fixture");
    let served = served_api::ServedApi::start(fixture.identity).expect("serve the API");
    let client = served
        .client("stale-observer")
        .await
        .expect("observing client");
    let (_, epoch) = single_event(&client, &fixture.target, None, None)
        .await
        .expect("current epoch");
    let (observed, mut streamed) = tokio::sync::mpsc::unbounded_channel();

    // Act
    let result = client
        .observe_provider_session_streaming(
            BoundedObservationRequest {
                target: fixture.target.clone(),
                timeout_seconds: 1,
                max_events: 1,
                max_bytes: 262_144,
                after_sequence: Some(1),
                epoch: Some(epoch.expect("provider epoch") + 1),
                service_epoch: None,
            },
            Some(observed),
        )
        .await
        .expect("stale epoch response");

    // Assert: the marker was streamed like every other event, with no cursor to continue
    // from; the result is unchanged.
    let marker = streamed.try_recv().expect("the resync marker was streamed");
    assert_eq!(
        marker,
        collaboration_protocol::ObservationEventNotification {
            event: json!({"kind":"resyncRequired"}),
            cursor: None,
        }
    );
    assert_eq!(result.events, vec![json!({"kind":"resyncRequired"})]);
    assert_eq!(result.end_reason, ObservationEndReason::ResyncRequired);
    served.stop().await.expect("API stops");
}
