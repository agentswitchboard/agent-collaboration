//! Saved records reach both inventory readers after the store and hub are reconstructed.
use super::*;
use collaboration_protocol::{
    NativeSessionScope, NativeSessionSource, NativeSessionView, ProviderSessionListParams,
    ProviderSessionState, ProviderSessionSummary,
};
use switchboard_session_store::{ProviderOperationStore, SharedSessionStore};
use switchboard_session_store_contracts::{
    ProviderRegistrationCreator, ProviderRegistrationLaunch, ProviderSessionBinding,
    ProviderSessionEnding, StoredEndCause, StoredHarness, StoredSessionKind,
    StoredSessionSettlement,
};

#[tokio::test]
async fn saved_state_survives_an_empty_hub_and_overrides_stale_live_events() {
    for (endpoint, harness) in [
        ("claude-local", StoredHarness::Claude),
        ("cursor-local", StoredHarness::Cursor),
        ("antigravity-local", StoredHarness::Antigravity),
        ("codex-local", StoredHarness::Codex),
    ] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("operations.sqlite");
        let mut row = record(7, endpoint, 123);
        if harness == StoredHarness::Antigravity {
            row.antigravity_account_id =
                Some("019abcde-f001-7a23-8b45-6789abcdef28".parse().unwrap());
        }
        let attachment = ProviderRegistrationAttachment {
            machine_id: SERVICE.parse().unwrap(),
            organization_id: EPOCH.parse().unwrap(),
            enrollment_id: CENTRAL.parse().unwrap(),
            workspace_id: WORKSPACE.parse().unwrap(),
        };
        let launch = ProviderRegistrationLaunch {
            central_grant_origin: false,
            agent_program: harness,
            session_kind: StoredSessionKind::Ordinary {},
            creator: ProviderRegistrationCreator::RouterOperator,
        };
        let binding = ProviderSessionBinding::new(CENTRAL.parse().unwrap());
        let mut store = ProviderOperationStore::open(&path).await.unwrap();
        store
            .record_provider_launch(&row, &attachment, &launch)
            .await
            .unwrap();
        store
            .save_provider_registration(&row.target, &attachment, &binding, 124)
            .await
            .unwrap();
        assert!(
            store
                .set_session_desired_state(
                    &row.target,
                    SessionDesiredState::Closed { closed_at_ms: 125 },
                    125,
                )
                .await
                .unwrap()
        );
        drop(store);
        assert_restored_projection(
            &path,
            &row.target,
            harness,
            SessionState::Closed,
            ProviderSessionState::Closed,
        )
        .await;

        let mut store = ProviderOperationStore::open(&path).await.unwrap();
        assert!(
            store
                .set_session_desired_state(&row.target, SessionDesiredState::Open, 126)
                .await
                .unwrap()
        );
        drop(store);
        assert_restored_projection(
            &path,
            &row.target,
            harness,
            SessionState::Unloaded,
            ProviderSessionState::Unloaded,
        )
        .await;

        let mut store = ProviderOperationStore::open(&path).await.unwrap();
        let ending = ProviderSessionEnding::Settled {
            central_session_id: binding.central_session_id,
            settlement: StoredSessionSettlement::Ended {
                cause: StoredEndCause::EndedForGood {},
                time: "1970-01-01T00:00:00.127Z".to_owned().try_into().unwrap(),
            },
        };
        assert!(
            store
                .settle_provider_registration(&row.target, &attachment, &ending, 127)
                .await
                .unwrap()
        );
        drop(store);
        assert_restored_projection(
            &path,
            &row.target,
            harness,
            SessionState::Archived,
            ProviderSessionState::Archived,
        )
        .await;
    }
}

async fn assert_restored_projection(
    path: &std::path::Path,
    target: &Target,
    harness: StoredHarness,
    expected: SessionState,
    listed: ProviderSessionState,
) {
    let shared = Arc::new(SharedSessionStore::new(Arc::new(tokio::sync::Mutex::new(
        ProviderOperationStore::open(path).await.unwrap(),
    ))));
    let endpoint = target.endpoint.clone();
    let external = |provider: &str| {
        json!({
            "kind":"externalProvider", "transport":"stdioAcp", "bindingId":"fixture-binding",
            "bindingGeneration":7, "runtime":{"provider":provider,"runtimeName":"fixture"},
            "capabilities":[{"name":"create","status":"supported","evidence":"advertised"}]
        })
    };
    let channel = match harness {
        StoredHarness::Codex => {
            json!({"kind":"nativeCodex", "transport":"unixWebSocket","path":"native.sock","schemaDigest":null,"generation":null})
        }
        StoredHarness::Claude => external("claudeCode"),
        StoredHarness::Cursor => external("cursor"),
        StoredHarness::Antigravity => external("antigravity"),
    };
    let description = serde_json::from_value(json!({
        "endpoint": endpoint, "label": "Test agent",
        "availability": {"state":"unprobed"}, "channels":[channel]
    }))
    .unwrap();
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let fixture = crate::ApplicationFixture::new(SERVICE, EPOCH)
        .unwrap()
        .with_clock(clock.clone())
        .with_endpoints(vec![description])
        .unwrap();
    let hub = Arc::new(ProviderSessionEventHub::new(
        clock,
        Arc::new(StoreRegistrationScopeLookup::new(shared.clone())),
    ));
    let joined = JoinedSessionEventHub::new(hub.clone(), shared.clone());
    let inventory = crate::ProviderSessionInventory::new(
        fixture.router_identity(),
        fixture.endpoint_directory(),
        Some(shared),
        Some(hub.clone()),
        None,
        None,
    );
    let session = board(target);
    assert!(hub.live_state(&session).await.is_none());
    for stale_live in [false, true] {
        if stale_live {
            let stale = if expected == SessionState::Unloaded {
                SessionState::Closed
            } else {
                SessionState::Running
            };
            hub.publish(session.clone(), SessionEvent::StateChanged { state: stale })
                .await
                .unwrap();
        }
        assert_eq!(joined.state(session.clone()).await.unwrap(), expected);
        let rows = joined.sessions(session.endpoint.clone()).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].state, expected);
        for view in [
            NativeSessionView::Stored,
            NativeSessionView::Loaded,
            NativeSessionView::Active,
        ] {
            let request = ProviderSessionListParams {
                endpoint: endpoint.clone(),
                view,
                scope: NativeSessionScope::Any,
                source: NativeSessionSource::All,
                query: None,
                page_size: 100,
                cursor: None,
            };
            let result = inventory
                .list(request, crate::ResultByteBudget::new(1_000_000, 0))
                .await
                .unwrap();
            if matches!(view, NativeSessionView::Stored) {
                assert!(
                    matches!(result.sessions.as_slice(), [ProviderSessionSummary::HostedProvider {state, target: observed, ..}] if *state == listed && observed == target)
                );
            } else {
                assert!(result.sessions.is_empty());
            }
        }
    }
}
