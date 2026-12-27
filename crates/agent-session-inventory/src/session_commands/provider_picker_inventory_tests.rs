//! Provider partitions and retained Stored metadata through actual read boundaries.
use super::*;

fn native_catalogue_page(sessions: Value, stored: bool) -> Value {
    json!({"endpoint":{"serviceId":SERVICE,"endpointId":"claude-local"},"observedAt":"2026-09-07T00:00:00Z","sessions":sessions,"nextCursor":null,
        "nativeCoverage":{"peer":{"kind":if stored {"notRequested"}else {"complete"}},"background":{"kind":"complete"}}})
}

fn background_observation(target: &Value, peer: Value) -> Value {
    json!({"origin":"claudeCodeBackground","target":target,"workingDirectory":"/historical/job","jobHandle":"separate-job-handle","name":"Historical job","startedAt":1,"state":{"kind":"blocked"},"status":null,"peer":peer})
}

#[tokio::test]
async fn older_peer_without_working_directory_decodes_and_projects_the_job_directory() {
    let target = json!({"endpoint":{"serviceId":SERVICE,"endpointId":"claude-local"},"sessionId":"00000000-0000-4000-8000-000000000042"});
    let live = background_observation(
        &target,
        json!({"name":"Older live peer","status":"idle","startedAt":2,"updatedAt":3,"statusUpdatedAt":3,"kind":"interactive","entrypoint":"cli"}),
    );
    let _decoded =
        serde_json::from_value::<collaboration_client::protocol::ProviderSessionSummary>(
            live.clone(),
        )
        .expect("an older producer's peer must decode without workingDirectory");
    let stored = background_observation(&target, Value::Null);
    let (mut client, serving) = connect_fixture(vec![
        ("endpoints_list", inventory_with_provider()),
        (
            "provider_sessions_list",
            native_catalogue_page(json!([]), true),
        ),
        (
            "provider_sessions_list",
            native_catalogue_page(json!([stored]), true),
        ),
        (
            "provider_sessions_list",
            native_catalogue_page(json!([live]), false),
        ),
        ("endpoints_list", inventory_with_provider()),
    ])
    .await;
    let (_, rows, _) = load_provider_records(&mut client)
        .await
        .expect("the older source must remain readable");
    serving.await.unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.cwd.as_deref(), Some("/historical/job"));
    assert!(
        row.native_peer.is_some(),
        "the peer observation must survive decoding"
    );
    assert_eq!(row.runtime_status, PickerRuntimeStatus::Idle);
    assert!(row.native_restore_eligible());
}

#[tokio::test]
async fn resumed_native_peer_projects_current_directory_and_retains_historical_job_facts() {
    let target = json!({"endpoint":{"serviceId":SERVICE,"endpointId":"claude-local"},"sessionId":"00000000-0000-4000-8000-000000000042"});
    let stored = background_observation(&target, Value::Null);
    let live = background_observation(
        &target,
        json!({"workingDirectory":"/current/peer","name":"Live peer","status":"idle","startedAt":2,"updatedAt":3,"statusUpdatedAt":3,"kind":"interactive","entrypoint":"cli"}),
    );
    let (mut client, serving) = connect_fixture(vec![
        ("endpoints_list", inventory_with_provider()),
        (
            "provider_sessions_list",
            native_catalogue_page(json!([]), true),
        ),
        (
            "provider_sessions_list",
            native_catalogue_page(json!([stored]), true),
        ),
        (
            "provider_sessions_list",
            native_catalogue_page(json!([live]), false),
        ),
        ("endpoints_list", inventory_with_provider()),
    ])
    .await;
    let (_, rows, _) = load_provider_records(&mut client).await.unwrap();
    serving.await.unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.cwd.as_deref(), Some("/current/peer"));
    assert_eq!(
        String::from(
            row.native_background
                .as_ref()
                .unwrap()
                .working_directory
                .clone()
        ),
        "/historical/job"
    );
    assert_eq!(row.runtime_status, PickerRuntimeStatus::Idle);
    assert!(row.native_restore_eligible());
}

#[tokio::test]
async fn native_conflict_marks_only_its_session_and_unexplained_skips_still_reject() {
    let target = json!({"endpoint":{"serviceId":SERVICE,"endpointId":"claude-local"},"sessionId":"00000000-0000-4000-8000-000000000042"});
    let other =
        json!({"endpoint":target["endpoint"],"sessionId":"00000000-0000-4000-8000-000000000043"});
    for skipped in [0, 1] {
        let jobs = json!([
            background_observation(&target, Value::Null),
            background_observation(&other, Value::Null)
        ]);
        let mut loaded = native_catalogue_page(jobs.clone(), false);
        loaded["nativeCoverage"]["conflicts"] =
            json!([{"target":target,"reason":{"kind":"duplicateLiveClaims","claims":2}}]);
        loaded["skippedRecords"] = json!(skipped);
        let mut replies = vec![
            ("endpoints_list", inventory_with_provider()),
            (
                "provider_sessions_list",
                native_catalogue_page(json!([]), true),
            ),
            ("provider_sessions_list", native_catalogue_page(jobs, true)),
            ("provider_sessions_list", loaded),
        ];
        if skipped == 0 {
            replies.push(("endpoints_list", inventory_with_provider()));
        }
        let (mut client, serving) = connect_fixture(replies).await;
        let result = load_provider_records(&mut client).await;
        serving.await.unwrap();
        if skipped > 0 {
            assert!(result.is_err());
            continue;
        }
        let (_, rows, coverage) = result.unwrap();
        assert_eq!(rows.len(), 2);
        let conflicted = rows
            .iter()
            .find(|row| row.session_id.ends_with("42"))
            .unwrap();
        assert_eq!(conflicted.runtime_status, PickerRuntimeStatus::Conflict);
        assert!(!conflicted.native_restore_eligible());
        assert!(conflicted.native_peer.is_none());
        let other = rows
            .iter()
            .find(|row| row.session_id.ends_with("43"))
            .unwrap();
        assert_eq!(other.runtime_status, PickerRuntimeStatus::Blocked);
        assert!(other.native_restore_eligible());
        assert_eq!(coverage[1].state.conflicts().len(), 1);
    }
}

#[tokio::test]
async fn provider_inventory_reaches_picker_as_a_qualified_read_only_row() {
    let provider_page = json!({
        "endpoint":{"serviceId":SERVICE,"endpointId":"claude-local"},
        "observedAt":"2026-09-07T00:00:00Z",
        "sessions":[{
            "origin":"hostedProvider",
            "target":{"endpoint":{"serviceId":SERVICE,"endpointId":"claude-local"},"sessionId":"first"},
            "workingDirectory":"/repo","updatedAt":3,"state":"requiresAction","requestedPolicy":{"access":"write-restricted"},
            "approver":{"kind":"human","humanId":"owner"},
            "createdBy":{"endpoint":endpoint(),"sessionId":"creator"}
        }],"nextCursor":null
    });
    let (mut client, peer) = connect_fixture(vec![
        ("endpoints_list", inventory_with_provider()),
        ("provider_sessions_list", provider_page),
        (
            "provider_sessions_list",
            native_catalogue_page(json!([]), true),
        ),
        (
            "provider_sessions_list",
            native_catalogue_page(json!([]), false),
        ),
        ("endpoints_list", inventory_with_provider()),
    ])
    .await;
    let (native_endpoint, rows, _) = load_provider_records(&mut client)
        .await
        .expect("provider rows");
    let requests = peer.await.expect("peer");
    assert_eq!(
        native_endpoint.expect("native endpoint"),
        serde_json::from_value(endpoint()).unwrap()
    );
    assert_eq!(rows.len(), 1);
    assert!(matches!(
        rows[0].identity,
        SessionPickerIdentity::HostedProvider(_)
    ));
    assert!(rows[0].title.contains("Claude fixture"));
    assert_eq!(rows[0].runtime_status, PickerRuntimeStatus::Blocked);
    assert_eq!(requests[1]["arguments"]["source"], "all");
}

#[tokio::test]
async fn provider_inventory_adds_loaded_native_claude_without_collapsing_managed_equal_ids() {
    let target = json!({"endpoint":{"serviceId":SERVICE,"endpointId":"claude-local"},"sessionId":"00000000-0000-4000-8000-000000000042"});
    let managed = json!({"origin":"hostedProvider","target":target,
        "workingDirectory":"/managed","updatedAt":3,"state":"idle",
        "requestedPolicy":{"access":"write-restricted"},
        "approver":{"humanId":"saved-approver"},"createdBy":{"humanId":"creator"}});
    let native = json!({"origin":"claudeCodeInteractive","target":target,
        "workingDirectory":"/native","name":"Live native Claude","status":"idle",
        "startedAt":1,"updatedAt":3,"statusUpdatedAt":3,"kind":"interactive","entrypoint":"cli"});
    let provider_page = |sessions: Value| {
        json!({"endpoint":target["endpoint"],
        "observedAt":"2026-09-07T00:00:00Z","sessions":sessions,"nextCursor":null})
    };
    let (mut client, peer) = connect_fixture(vec![
        ("endpoints_list", inventory_with_provider()),
        (
            "provider_sessions_list",
            provider_page(json!([managed.clone()])),
        ),
        (
            "provider_sessions_list",
            native_catalogue_page(json!([]), true),
        ),
        (
            "provider_sessions_list",
            native_catalogue_page(json!([native]), false),
        ),
        ("endpoints_list", inventory_with_provider()),
    ])
    .await;
    let (_, rows, coverage) = load_provider_records(&mut client)
        .await
        .expect("qualified provider rows");
    assert_eq!(
        rows.len(),
        2,
        "Stored managed and Loaded native origins both remain visible: {rows:?}"
    );
    assert!(rows.iter().any(|row| matches!(
        row.identity,
        SessionPickerIdentity::HostedProvider(_)
    ) && row.cwd.as_deref() == Some("/managed")));
    assert!(rows.iter().any(
        |row| matches!(row.identity, SessionPickerIdentity::NativeClaude(_))
            && row.cwd.as_deref() == Some("/native")
    ));
    let requests = peer.await.unwrap();
    assert_eq!(requests[1]["arguments"]["view"], "stored");
    assert_eq!(requests[2]["arguments"]["view"], "stored");
    assert_eq!(requests[3]["arguments"]["view"], "loaded");
    assert_eq!(requests[2]["arguments"]["source"], "interactive");
    assert_eq!(coverage.len(), 2);
    assert_eq!(
        coverage[0].state,
        crate::picker_runtime_status::NativeLiveReadState::Complete
    );
    assert_eq!(
        requests.len(),
        5,
        "only read-only inventory requests and binding revalidation"
    );
}

#[tokio::test]
async fn hosted_refresh_keeps_equal_provider_and_codex_ids_as_two_rows() {
    use collaboration_client::protocol::{
        EndpointDescription, ProviderRequestedPolicy, ProviderWorkingDirectory, RouterAccess,
        SessionRef,
    };
    use collaboration_service::ApplicationFixture;
    use std::sync::Arc;
    use switchboard_session_store::ProviderOperationStore;
    use switchboard_session_store_contracts::ProviderSessionRecord;
    use tokio::sync::Mutex;

    let root = tempfile::Builder::new()
        .prefix("provider-picker-")
        .tempdir_in("/tmp")
        .expect("service root");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private root");
    let target: SessionRef = serde_json::from_value(json!({
        "endpoint":{"serviceId":SERVICE,"endpointId":"claude-local"},"sessionId":"shared-id"
    }))
    .expect("provider target");
    let creator: SessionRef = serde_json::from_value(json!({
        "endpoint":endpoint(),"sessionId":"creator"
    }))
    .expect("creator");
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&root.path().join("operations.sqlite"))
            .await
            .expect("store"),
    ));
    store
        .lock()
        .await
        .record_session(&ProviderSessionRecord {
            account_profile_id: None,
            desired_state: Default::default(),
            antigravity_account_id: None,
            target: target.clone(),
            working_directory: ProviderWorkingDirectory::try_from("/repo/project-a".to_owned())
                .expect("cwd"),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: creator.clone().into(),
            approver: creator.into(),
            updated_at_ms: 3_000,
            resume: Default::default(),
        })
        .await
        .expect("provider record");
    // This service deliberately has no native backend. Keep Stored attribution
    // qualified without advertising a runtime connection the fixture cannot serve.
    let mut descriptions_json = inventory_with_provider();
    descriptions_json["endpoints"][0]["availability"] = json!({
        "state":"unavailable","observedAt":"2026-09-07T00:00:00Z",
        "reason":"Fixture has no native backend"
    });
    let descriptions: Vec<EndpointDescription> = descriptions_json["endpoints"]
        .as_array()
        .expect("descriptions")
        .iter()
        .cloned()
        .map(|entry| serde_json::from_value(entry).expect("description"))
        .collect();
    let identity = ApplicationFixture::new(SERVICE, EPOCH)
        .expect("identity")
        .with_endpoints(descriptions)
        .expect("endpoints")
        .with_provider_operation_store(store);
    let served = collaboration_mcp::test_support::ServedCollaborationApi::start(
        root.path(),
        (identity).build(),
    )
    .expect("serve collaboration API");
    let codex = runtime_record(
        "shared-id",
        "Codex row",
        "/repo/project-a",
        &json!({"source":"cli"}),
    );
    let rows = PickerRuntimeInventory::default()
        .refresh(Some(root.path()), vec![codex], false, &Default::default())
        .await
        .unwrap()
        .records;
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .any(|row| matches!(row.identity, SessionPickerIdentity::HostedCodex(_)))
    );
    assert!(
        rows.iter()
            .any(|row| matches!(row.identity, SessionPickerIdentity::HostedProvider(_)))
    );
    served.stop().await.expect("collaboration API stops");
}

#[test]
fn equal_provider_session_ids_keep_managed_and_native_claude_origins_distinct() {
    let target = json!({"endpoint":{"serviceId":SERVICE,"endpointId":"claude-local"},"sessionId":"same-visible-id"});
    let managed: collaboration_client::protocol::ProviderSessionSummary =
        serde_json::from_value(json!({
            "origin":"hostedProvider","target":target,"workingDirectory":"/managed/project",
            "updatedAt":3,"state":"idle","requestedPolicy":{"access":"write-restricted"},
            "approver":{"humanId":"saved-approver"},"createdBy":{"humanId":"creator"}
        }))
        .expect("managed summary");
    let native: collaboration_client::protocol::ProviderSessionSummary =
        serde_json::from_value(json!({
            "origin":"claudeCodeInteractive","target":target,"workingDirectory":"/native/project",
            "name":"Native fixture","status":"idle","startedAt":1,"updatedAt":3,
            "statusUpdatedAt":3,"kind":"interactive","entrypoint":"cli"
        }))
        .expect("native summary");
    let managed_row = SessionPickerRecord::from_provider_summary(&managed, "Claude");
    let native_row = SessionPickerRecord::from_provider_summary(&native, "Claude");
    assert_eq!(managed_row.session_id, native_row.session_id);
    assert_ne!(
        managed_row.identity, native_row.identity,
        "native and managed actions must not share a picker identity even with equal endpoint and visible ID"
    );
    let identities = std::collections::BTreeSet::from([managed_row.identity, native_row.identity]);
    assert_eq!(
        identities.len(),
        2,
        "origin-qualified refresh deduplication must retain both records"
    );
}

#[tokio::test]
async fn local_native_availability_keeps_stored_when_final_probe_is_unavailable_but_not_invalid() {
    use crate::picker_runtime_status::{NativeLiveReadState, NativeLiveUnavailableReason};
    let target = json!({"endpoint":{"serviceId":SERVICE,"endpointId":"claude-local"},"sessionId":"retained-managed"});
    let stored = json!({"endpoint":target["endpoint"],"observedAt":"2026-10-18T00:00:00Z","nextCursor":null,"sessions":[{
        "origin":"hostedProvider","target":target,"workingDirectory":"/retained","updatedAt":2,"state":"idle","requestedPolicy":{"access":"write-restricted"},"approver":{"humanId":"owner"},"createdBy":{"humanId":"creator"}}]});
    let unavailable = json!({"code":-32050,"message":"PRIVATE_LOCAL_SENTINEL","data":{"kind":"unavailable","stage":"discovery","message":"PRIVATE_LOCAL_SENTINEL"}});
    for valid_availability in [true, false] {
        let mut api = FakeCollaborationApi::new(SERVICE, EPOCH).unwrap();
        let final_reply = if valid_availability {
            unavailable.clone()
        } else {
            json!({"code":-32602,"message":"PRIVATE_LOCAL_SENTINEL","data":{"private":"PRIVATE_LOCAL_SENTINEL"}})
        };
        let peer = api.serve_then_watch(
            vec![
                FakeReply::Result(inventory_with_provider()),
                FakeReply::Result(stored.clone()),
                FakeReply::Error(unavailable.clone()),
                FakeReply::Error(unavailable.clone()),
                FakeReply::Error(final_reply),
            ],
            std::time::Duration::from_millis(25),
        );
        let mut client = CollaborationClient::connect(api.directory(), "local-partial-proof", "1")
            .await
            .unwrap();
        let result = load_provider_records(&mut client).await;
        let transcript = tokio::time::timeout(std::time::Duration::from_secs(5), peer)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(transcript.calls.len(), 5);
        assert!(transcript.further_call.is_none());
        if valid_availability {
            let (_, records, coverage) = result
                .expect("unavailable extra native revalidation must retain qualified Stored rows");
            assert_eq!(records.len(), 1);
            assert_eq!(records.first().unwrap().session_id, "retained-managed");
            assert_eq!(
                coverage.first().unwrap().state,
                NativeLiveReadState::Unavailable(NativeLiveUnavailableReason::ProviderUnavailable)
            );
            assert!(!format!("{coverage:?}").contains("PRIVATE_LOCAL_SENTINEL"));
        } else {
            let rejection = result.unwrap_err();
            assert!(!format!("{rejection:?}").contains("PRIVATE_LOCAL_SENTINEL"));
        }
    }
}
