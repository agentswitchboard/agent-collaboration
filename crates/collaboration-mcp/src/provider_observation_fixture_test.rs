/// A Router with one provider endpoint whose Session hub records `sessions`.
async fn provider_router(
    directory: &Path,
    sessions: &[&SessionRef],
    clock: Arc<dyn RuntimeClock>,
) -> (ApplicationFixture, Arc<ProviderSessionEventHub>) {
    let owner: SessionRef = serde_json::from_value(json!({
        "endpoint": {"serviceId": TEST_SERVICE_ID, "endpointId": "codex-local"},
        "sessionId": "owner"
    }))
    .expect("owner");
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&directory.join("operations.sqlite"))
            .await
            .expect("provider operation store"),
    ));
    for &session in sessions {
        store
            .lock()
            .await
            .record_session(&ProviderSessionRecord {
                account_profile_id: None,
                desired_state: Default::default(),
                antigravity_account_id: None,
                target: session.clone(),
                working_directory: ProviderWorkingDirectory::try_from(
                    directory.display().to_string(),
                )
                .expect("working directory"),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
                created_by: owner.clone().into(),
                approver: owner.clone().into(),
                updated_at_ms: 1,
                resume: Default::default(),
            })
            .await
            .expect("session record");
    }
    let (hub, joined) = collaboration_service::provider_hub_fixture(store, clock.clone(), 16);
    let identity = test_identity()
        .with_live_provider_hub(hub.clone(), joined)
        .with_clock(clock);
    let description: EndpointDescription = serde_json::from_value(json!({
        "endpoint": {"serviceId": TEST_SERVICE_ID, "endpointId": "claude-local"},
        "label": "Claude fixture",
        "availability": {"state": "available", "observedAt": "2026-09-26T00:00:00Z"},
        "channels": [{"kind": "externalProvider", "transport": "stdioAcp",
            "bindingId": "fixture-binding", "bindingGeneration": 7,
            "runtime": {"provider": "claudeCode", "runtimeName": "fixture"},
            "capabilities": [{"name": "create", "status": "supported", "evidence": "advertised"}]}]
    }))
    .expect("provider endpoint");
    identity
        .endpoint_directory()
        .publish(description)
        .expect("endpoint publication");
    (identity, hub)
}
