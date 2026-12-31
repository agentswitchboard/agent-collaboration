use super::{
    AsyncReadExt, OperationId, Rig, RuntimeClock, SessionRef, UnixListener, fs, new_identity,
    submit_provider_create, submit_provider_prompt,
};
use codex_router_host::{
    CollaborationRuntime, CollaborationRuntimeInputs, ExternalProviderLaunchBinding,
    ExternalProviderStartup,
};
use collaboration_client::{ClientError, CollaborationClient, ConversationClientError};
use collaboration_protocol::{
    ConversationOperationFailureKind, EndpointAvailability, ProviderOperationEffect,
};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{os::unix::fs::PermissionsExt, path::Path};
use switchboard_session_store_contracts::ProviderSessionRecord;

#[tokio::test]
async fn both_acp_children_use_host_home_and_their_own_profile_settings() {
    let rig = Rig::new().await;
    let running = rig.start().await;
    let host_home = std::env::var("HOME").unwrap();
    for index in [0, 1] {
        let profile = rig.profile(index);
        assert_eq!(
            fs::read_to_string(profile.join("acp-home")).unwrap(),
            host_home
        );
        let settings = fs::read(profile.join(".gemini/antigravity-cli/settings.json")).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&settings).unwrap(),
            serde_json::json!({"permissions": {"allow": ["read_url(*)"]}})
        );
    }
    running.host.shutdown().await.unwrap();
}

#[tokio::test]
async fn corrupt_settings_leave_the_healthy_profile_available_for_new_sessions() {
    let rig = Rig::new().await;
    let directory = rig.profile(0).join(".gemini/antigravity-cli");
    fs::create_dir_all(&directory).unwrap();
    let settings = directory.join("settings.json");
    let corrupt = b"{broken";
    fs::write(&settings, corrupt).unwrap();

    let running = rig.start().await;
    let operation = OperationId::generate();
    submit_provider_create(&running.client, running.create(operation.clone()))
        .await
        .unwrap();

    rig.pinned(&operation, 1).await;
    running.host.shutdown().await.unwrap();
    assert!(!rig.profile(0).join("starts").exists());
    assert_eq!(fs::read(settings).unwrap(), corrupt);
}

#[tokio::test]
async fn zero_profiles_publish_guidance_without_launching_the_default_agent() {
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .unwrap();
    let path = root.path();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    let marker = path.join("launch-attempts");
    node_test_fixture::write_node_fixture(
        &path.join("agy"),
        acp_provider_adapters::ANTIGRAVITY_FIXTURE,
        &serde_json::json!({"launchReceipt":marker}),
    )
    .unwrap();
    let (host, client) = start_isolated_host(path).await;
    let endpoints = client.list_endpoints().await.unwrap().endpoints;
    let mut matches = endpoints
        .into_iter()
        .filter(|e| String::from(e.endpoint.endpoint_id.clone()) == "antigravity-local");
    let endpoint = matches.next().unwrap();
    assert!(matches.next().is_none());
    assert!(endpoint.channels.is_empty());
    let EndpointAvailability::Unavailable { fix: Some(fix), .. } = endpoint.availability else {
        panic!("zero profiles must advertise the enrollment step")
    };
    assert!(String::from(fix).contains("codex-router account antigravity add --label"));
    host.shutdown().await.unwrap();
    assert!(!marker.exists(), "unprofiled AGY executable was invoked");
}

async fn start_isolated_host(path: &Path) -> (CollaborationRuntime, CollaborationClient) {
    let mut binding =
        ExternalProviderLaunchBinding::antigravity(path.join("agy"), vec!["acp".into()]).unwrap();
    binding.antigravity_root = Some(path.to_owned());
    let host = CollaborationRuntime::start_isolated_fixture_without_central_auth(
        CollaborationRuntimeInputs {
            mcp_stdio_bridge: None,
            directory: path.into(),
            codex_home: path.into(),
            backend_socket: path.join("unused.sock"),
            mcp_bind: ([127, 0, 0, 1], 0).into(),
            native_schema: None,
            peer_registry_directory: None,
            remote_control_server_name: None,
            owner_human_id: None,
        },
        vec![ExternalProviderStartup::Launch(Box::new(binding))],
    )
    .await
    .unwrap();
    let client = CollaborationClient::connect(path, "profile-startup-test", "1")
        .await
        .unwrap();
    (host, client)
}

async fn insert_unpinned_session(rig: &Rig, pinned: &SessionRef) -> SessionRef {
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(rig.path().join("provider-operations.sqlite")),
    )
    .await
    .unwrap();
    let legacy_id = new_identity(rig.clock.utc_now()).unwrap().to_string();
    sqlx::query(
        "INSERT INTO provider_session_records (
            target_service_id,target_endpoint_id,target_session_id,working_directory,
            requested_policy_json,created_by_json,approver_json,updated_at_ms,antigravity_account_id
         ) SELECT target_service_id,target_endpoint_id,?,working_directory,
            requested_policy_json,created_by_json,approver_json,updated_at_ms,NULL
         FROM provider_session_records WHERE target_session_id=?",
    )
    .bind(&legacy_id)
    .bind(String::from(pinned.session_id.clone()))
    .execute(&mut db)
    .await
    .unwrap();
    let unpinned: bool = sqlx::query_scalar(
        "SELECT antigravity_account_id IS NULL FROM provider_session_records
         WHERE target_session_id=? AND target_endpoint_id='antigravity-local'",
    )
    .bind(&legacy_id)
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert!(unpinned);
    db.close().await.unwrap();
    SessionRef {
        endpoint: pinned.endpoint.clone(),
        session_id: legacy_id.try_into().unwrap(),
    }
}

fn prompt_counts(rig: &Rig) -> [usize; 2] {
    [0, 1].map(|index| {
        fs::read_to_string(rig.profile(index).join("calls"))
            .unwrap()
            .lines()
            .filter(|line| *line == "session/prompt")
            .count()
    })
}

#[tokio::test]
async fn legacy_null_pin_session_does_not_block_profile_startup_and_refuses_prompt_fail_closed() {
    let rig = Rig::new().await;
    let running = rig.start().await;
    let initial = OperationId::generate();
    submit_provider_create(&running.client, running.create(initial.clone()))
        .await
        .unwrap();
    let pinned = rig.pinned(&initial, 0).await;
    running.host.shutdown().await.unwrap();
    let legacy = insert_unpinned_session(&rig, &pinned).await;

    let restored = rig.start().await;
    let endpoints = restored.client.list_endpoints().await.unwrap().endpoints;
    assert!(endpoints.iter().any(|e| e.endpoint == pinned.endpoint
        && matches!(e.availability, EndpointAvailability::Available { .. })));
    restored.load(&pinned).await;
    submit_provider_prompt(&restored.client, restored.prompt(&pinned))
        .await
        .unwrap();
    assert_eq!(prompt_counts(&rig), [1, 0]);

    let fresh = OperationId::generate();
    submit_provider_create(&restored.client, restored.create(fresh.clone()))
        .await
        .unwrap();
    let mut store = rig.store().await;
    let created = store.inspect(&fresh).await.unwrap().unwrap();
    let target = created.target.unwrap();
    assert_ne!(target, pinned);
    let saved = store.session_record(&target).await.unwrap().unwrap();
    assert!(
        rig.accounts
            .contains(&saved.antigravity_account_id.unwrap())
    );
    assert_eq!(saved.antigravity_account_id, created.antigravity_account_id);
    store.close().await.unwrap();

    let rejection = submit_provider_prompt(&restored.client, restored.prompt(&legacy))
        .await
        .unwrap_err();
    let ConversationClientError::Client(ClientError::Rejected {
        data: Some(data), ..
    }) = rejection
    else {
        panic!("expected typed refusal: {rejection:?}")
    };
    assert_eq!(
        data["kind"],
        serde_json::json!(ConversationOperationFailureKind::Unavailable)
    );
    assert_eq!(
        data["effect"],
        serde_json::json!(ProviderOperationEffect::None)
    );
    restored.host.shutdown().await.unwrap();
    assert_eq!(prompt_counts(&rig), [1, 0]);
}

#[tokio::test]
async fn unknown_non_null_pin_still_fails_profile_startup_closed() {
    let rig = Rig::new().await;
    let running = rig.start().await;
    let request = running.create(OperationId::generate());
    running.host.shutdown().await.unwrap();
    let starts = || [0, 1].map(|index| fs::read(rig.profile(index).join("starts")).unwrap());
    let before = starts();
    assert!(before.iter().all(|marker| !marker.is_empty()));
    let unknown = new_identity(rig.clock.utc_now()).unwrap();
    assert!(!rig.accounts.contains(&unknown));
    let mut store = rig.store().await;
    store
        .record_session(&ProviderSessionRecord {
            desired_state: Default::default(),
            target: SessionRef {
                endpoint: running.endpoint.clone(),
                session_id: new_identity(rig.clock.utc_now())
                    .unwrap()
                    .to_string()
                    .try_into()
                    .unwrap(),
            },
            antigravity_account_id: Some(unknown),
            working_directory: request.working_directory,
            requested_policy: request.requested_policy,
            created_by: request.created_by,
            approver: request.approver,
            updated_at_ms: rig.clock.utc_now().timestamp_millis(),
            resume: Default::default(),
        })
        .await
        .unwrap();
    store.close().await.unwrap();

    let (host, client) = start_isolated_host(rig.path()).await;
    let endpoint = client
        .list_endpoints()
        .await
        .unwrap()
        .endpoints
        .into_iter()
        .find(|e| e.endpoint == running.endpoint)
        .unwrap();
    assert!(matches!(
        endpoint.availability,
        EndpointAvailability::Unavailable { .. }
    ));
    assert!(endpoint.channels.is_empty());
    host.shutdown().await.unwrap();
    assert_eq!(starts(), before);
}

#[tokio::test]
async fn shutdown_reaps_the_profile_process_group_including_its_descendant() {
    let rig = Rig::new().await;
    let listener = UnixListener::bind(rig.profile(0).join("descendant.sock")).unwrap();
    let runtime = rig.start().await;
    let (mut witness, _) = listener.accept().await.unwrap();
    let child = witness.read_u32().await.unwrap();
    let parent = fs::read_to_string(rig.profile(0).join("starts"))
        .unwrap()
        .trim()
        .parse::<i32>()
        .unwrap();
    assert_ne!(child.cast_signed(), parent);
    let pid = rustix::process::Pid::from_raw(child.cast_signed()).unwrap();
    assert_eq!(
        rustix::process::getpgid(Some(pid))
            .unwrap()
            .as_raw_nonzero()
            .get(),
        parent
    );
    let mut byte = [0u8; 1];
    assert_eq!(
        witness.try_read(&mut byte).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    runtime.host.shutdown().await.unwrap();
    assert_eq!(
        witness.read(&mut byte).await.unwrap(),
        0,
        "the descendant socket must close on group teardown"
    );
}
