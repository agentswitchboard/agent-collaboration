use super::*;

#[test]
fn managed_executable_search_prefers_the_first_executable_then_local_bin() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let first = home.join("first");
    let second = home.join("second");
    let local = home.join(".local/bin");
    let path = std::env::join_paths([&first, &second]).unwrap();
    let lookup = || resolve_account_executable(Path::new("agent"), Some(&path), Some(home));
    for directory in [&first, &second, &local] {
        std::fs::create_dir_all(directory).unwrap();
    }
    std::fs::create_dir(first.join("agent")).unwrap();
    std::fs::write(second.join("agent"), b"fixture").unwrap();
    std::fs::set_permissions(second.join("agent"), std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(lookup(), None);
    let make_executable = |path: &Path| {
        std::fs::write(path, b"fixture").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    };
    make_executable(&local.join("agent"));
    assert_eq!(lookup(), Some(local.join("agent")));
    make_executable(&second.join("agent"));
    assert_eq!(lookup(), Some(second.join("agent")));
    let absolute = home.join("configured-agent");
    assert_eq!(
        resolve_account_executable(&absolute, None, None),
        Some(absolute)
    );
}

#[test]
fn account_harness_endpoints_match_every_acp_provider() {
    use switchboard_account_contracts::AccountHarnessKind;
    for provider in ProviderKind::ALL {
        let harness = match provider {
            ProviderKind::ClaudeCode => AccountHarnessKind::Claude,
            ProviderKind::Antigravity => AccountHarnessKind::Antigravity,
            ProviderKind::Cursor => AccountHarnessKind::Cursor,
        };
        assert_eq!(
            harness.canonical_endpoint_id(),
            provider.canonical_endpoint_id()
        );
    }
}

#[tokio::test]
async fn managed_cursor_keeps_the_resolved_executable_when_the_launch_path_changes() {
    use std::os::unix::fs::PermissionsExt;
    use switchboard_account_contracts::{
        AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
        CredentialClass, PrincipalSlotId, ProfileAdminStatus, ProfileHomeKind,
    };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let executable = root.join("agent");
    let receipt = root.join("launch.json");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/integration/harness_accounts/cursor-agent.ts");
    node_test_fixture::write_node_fixture(
        &executable,
        fixture.to_str().unwrap(),
        &serde_json::json!(receipt),
    )
    .unwrap();
    let mut binding =
        ExternalProviderLaunchBinding::cursor("agent".into(), vec!["acp".into()]).unwrap();
    binding
        .launch
        .environment
        .push(("PATH".into(), root.to_str().unwrap().to_owned()));
    let mut providers = vec![ExternalProviderStartup::Launch(binding)];
    let identity = new_service_uuid().unwrap();
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&root.join("sessions.sqlite"))
            .await
            .unwrap(),
    ));
    let pins = crate::ProviderSessionAccountPinStore::new(
        store.clone(),
        identity.clone(),
        String::from(identity.clone()).parse().unwrap(),
    );
    let accounts = crate::harness_accounts_composition::compose_host_accounts(
        &root,
        &root.join("codex"),
        clock.clone(),
        pins,
        Arc::default(),
        crate::provider_startup_composition::resolve_account_cli_paths(&mut providers).unwrap(),
    )
    .await
    .unwrap();
    let id = AccountProfileId::new_v7(10, [1; 10]);
    let owner: workspace_ids::PersonId = String::from(AccountProfileId::new_v7(10, [2; 10]))
        .parse()
        .unwrap();
    accounts
        .controller()
        .store()
        .save_profile(&AccountProfile {
            profile_id: id,
            label: "managed".to_owned().try_into().unwrap(),
            harness: AccountHarnessKind::Cursor,
            home: ProfileHomeKind::ManagedIsolated,
            credential: CredentialClass::Personal {
                owner_person_id: owner.clone(),
            },
            admin_status: ProfileAdminStatus::Enabled,
            credit_usage_policy: switchboard_account_contracts::CreditUsagePolicy::Disallow,
            weekly_quota_floor_bps: None,
            created_at_ms: 10,
            updated_at_ms: 10,
            principal_slot_id: Some(PrincipalSlotId::new_v7(10, [3; 10])),
        })
        .await
        .unwrap();
    let [ExternalProviderStartup::Launch(prepared)] = providers.as_mut_slice() else {
        panic!("managed Cursor must resolve before account probing")
    };
    assert_eq!(prepared.launch.executable, executable);
    prepared.launch.environment = vec![(
        "PATH".into(),
        root.join("empty").to_str().unwrap().to_owned(),
    )];
    let session_log = switchboard_session_events::SessionLogWriter::open_running_for_test(
        &root.join(switchboard_session_events::SESSION_LOG_FILE_NAME),
        clock.clone(),
    )
    .await
    .unwrap();
    let startup = compose_provider_startup(
        providers,
        Some(accounts),
        Some(owner),
        session_log,
        Some(store),
        &identity,
        &identity,
        &[],
        None,
        Arc::new(collaboration_service::SessionMcpTokenRegistry::new()),
        clock,
    )
    .await
    .unwrap();
    let endpoint = startup.endpoints.first().unwrap();
    assert!(
        matches!(
            endpoint.availability,
            EndpointAvailability::Available { .. }
        ),
        "{:?}",
        endpoint.availability
    );
    let received: serde_json::Value =
        serde_json::from_slice(&std::fs::read(receipt).unwrap()).unwrap();
    assert_eq!(
        received["HOME"],
        serde_json::json!(root.join("harness-profiles/cursor").join(String::from(id)))
    );
    startup.supervisor.unwrap().shutdown().await.unwrap();
}

#[test]
fn endpoint_startup_reason_preserves_sanitized_failure_metadata() {
    let account_sentinel = "synthetic-account-sentinel@example.invalid";
    let token_sentinel = "synthetic-token-sentinel-7f4e";
    let source_error =
        agent_client_protocol::Error::new(-32001, format!("denied {token_sentinel}"))
            .data(serde_json::json!({"account": account_sentinel, "token": token_sentinel}));
    let runtime_error = crate::ExternalProviderRuntimeError::Initialize(
        acp_client_runtime::sanitized_initialization_error_for_test(&source_error),
    );

    let reason = provider_startup_failure_reason("/fixture/acp-provider", &runtime_error);

    assert!(reason.contains("initialize"));
    assert!(reason.contains("-32001"));
    assert!(reason.contains("error_data_bytes="));
    assert!(!reason.contains(account_sentinel));
    assert!(!reason.contains(token_sentinel));
}

#[tokio::test]
async fn unavailable_provider_start_uses_host_timestamp() {
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let identity = new_service_uuid().expect("service ID");
    let disabled = ExternalProviderStartup::unavailable(
        ProviderKind::Cursor,
        "fixture disabled".into(),
        "enable fixture".into(),
    )
    .expect("unavailable startup");
    let root = tempfile::tempdir().expect("fixture root");
    let session_log = switchboard_session_events::SessionLogWriter::open_running_for_test(
        &root
            .path()
            .join(switchboard_session_events::SESSION_LOG_FILE_NAME),
        clock.clone(),
    )
    .await
    .expect("session log");
    let startup = compose_provider_startup(
        vec![disabled],
        None,
        None,
        session_log,
        None,
        &identity,
        &identity,
        &[],
        None,
        Arc::new(collaboration_service::SessionMcpTokenRegistry::new()),
        clock,
    )
    .await
    .expect("unavailable provider startup");

    let [endpoint] = startup.endpoints.as_slice() else {
        panic!("one unavailable endpoint");
    };
    assert_eq!(
        endpoint.availability,
        EndpointAvailability::Unavailable {
            observed_at: ObservationTimestamp::try_from("2023-11-15T01:39:05.000Z".to_owned())
                .expect("time"),
            reason: NonEmptyText::try_from("fixture disabled".to_owned()).expect("reason"),
            fix: Some(NonEmptyText::try_from("enable fixture".to_owned()).expect("fix")),
        },
        "unavailable inventory uses the Host clock",
    );
}

#[tokio::test]
async fn available_provider_start_and_retirement_use_distinct_host_timestamps() {
    use router_clock::RuntimeClock as _;
    use std::future::Future as _;
    use std::task::{Context, Poll, Waker};

    let root = tempfile::tempdir().expect("fixture root");
    let launch = crate::provider_test_support::AcpFixtureScript::new()
        .expect_request(
            "initialize",
            "initialize",
            serde_json::json!({"protocolVersion": 1}),
        )
        .respond(
            "initialize",
            serde_json::json!({"protocolVersion": 1, "agentCapabilities": {}}),
        )
        .launch();
    let mut binding =
        ExternalProviderLaunchBinding::claude(launch.executable.clone(), launch.arguments.clone())
            .expect("Claude binding");
    binding.launch = launch;
    codex_router_test_support::global_claude_fixture::declare_global_claude_fixture(
        root.path(),
        &mut binding.launch.environment,
    )
    .expect("test-owned Claude name");
    let store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .expect("store");
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let start_at =
        chrono::DateTime::from_timestamp_millis(1_700_012_345_123).expect("start instant");
    clock.set_utc(start_at);
    let identity = new_service_uuid().expect("service ID");
    let session_log = switchboard_session_events::SessionLogWriter::open_running_for_test(
        &root
            .path()
            .join(switchboard_session_events::SESSION_LOG_FILE_NAME),
        clock.clone(),
    )
    .await
    .expect("session log");
    let startup = compose_provider_startup(
        vec![ExternalProviderStartup::Launch(binding)],
        None,
        None,
        session_log,
        Some(Arc::new(Mutex::new(store))),
        &identity,
        &identity,
        &[],
        None,
        Arc::new(collaboration_service::SessionMcpTokenRegistry::new()),
        clock.clone(),
    )
    .await
    .expect("provider startup");
    let [endpoint] = startup.endpoints.as_slice() else {
        panic!("one admitted endpoint");
    };
    let directory = collaboration_runtime::EndpointDirectory::new(identity);
    directory
        .publish(endpoint.clone())
        .expect("publish initial availability");
    let mut retirements = startup.retirements;
    let (retired, description) = retirements.pop().expect("retirement registration");
    let retire_signal = retired.signal.clone();
    let mut publication = Box::pin(publish_provider_retirement(
        retired,
        description,
        directory.clone(),
        clock.clone(),
    ));
    let first = publication
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()));
    clock
        .advance(std::time::Duration::from_millis(1_234))
        .expect("retirement instant");
    retire_signal.cancel();
    let result = publication
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()));
    drop(publication);
    startup
        .supervisor
        .expect("supervisor")
        .shutdown()
        .await
        .expect("stop provider");

    assert_eq!(
        endpoint.availability,
        EndpointAvailability::Available {
            observed_at: ObservationTimestamp::try_from("2023-11-15T01:39:05.123Z".to_owned())
                .expect("started time")
        },
        "available inventory uses the Host clock",
    );
    assert!(
        first.is_pending(),
        "retirement must await the process retirement signal"
    );
    assert!(
        matches!(result, Poll::Ready(Ok(()))),
        "retirement must publish after the signal"
    );
    let expected_at = ObservationTimestamp::try_from(
        clock
            .utc_now()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    )
    .expect("retired time");
    let actual = directory
        .read_endpoint(&endpoint.endpoint)
        .expect("inventory")
        .expect("retired endpoint");
    assert_eq!(actual.channels, endpoint.channels);
    assert_eq!(
        actual.availability,
        EndpointAvailability::Unavailable {
            observed_at: expected_at,
            reason: NonEmptyText::try_from("provider process retired".to_owned()).expect("reason"),
            fix: Some(
                NonEmptyText::try_from("restart the Host to relaunch the provider".to_owned())
                    .expect("fix")
            ),
        },
        "retirement inventory uses the advanced Host clock",
    );
}

#[tokio::test]
async fn invalid_agent_display_text_does_not_prevent_the_next_agent_starting() {
    let root = tempfile::tempdir().unwrap();
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let identity = new_service_uuid().unwrap();
    let log = switchboard_session_events::SessionLogWriter::open_running_for_test(
        &root
            .path()
            .join(switchboard_session_events::SESSION_LOG_FILE_NAME),
        clock.clone(),
    )
    .await
    .unwrap();
    let store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .unwrap();
    let custom = |id: &str, name: &str, version: &str| {
        let launch=crate::provider_test_support::AcpFixtureScript::new()
            .expect_request("init","initialize",serde_json::json!({"protocolVersion":1}))
            .respond("init",serde_json::json!({"protocolVersion":1,"agentCapabilities":{},"agentInfo":{"name":name,"version":version}})).launch();
        ExternalProviderStartup::Launch(ExternalProviderLaunchBinding {
            fixture_principal: None,
            antigravity_root: None,
            endpoint_id: format!("acp-{id}-local").try_into().unwrap(),
            label: text(id).unwrap(),
            provider: crate::LaunchProvider::Custom {
                id: id.parse().unwrap(),
                name: id.parse().unwrap(),
                safe_modes: Default::default(),
                extras: Default::default(),
            },
            launch,
            cache_warm: None,
            work_roots: Vec::new(),
            mcp_stdio_bridge: None,
        })
    };
    let startup = compose_provider_startup(
        vec![
            custom("atlas", "", "bad\0version"),
            custom("next", "Valid", "1"),
        ],
        None,
        None,
        log,
        Some(Arc::new(Mutex::new(store))),
        &identity,
        &identity,
        &[],
        None,
        Arc::new(collaboration_service::SessionMcpTokenRegistry::new()),
        clock,
    )
    .await
    .unwrap();
    assert_eq!(startup.endpoints.len(), 2);
    for (description, (name, version)) in startup
        .endpoints
        .iter()
        .zip([("atlas", None), ("Valid", Some("1"))])
    {
        let [ChannelDescription::ExternalProvider { runtime, .. }] =
            description.channels.as_slice()
        else {
            panic!("agent did not start")
        };
        assert_eq!(String::from(runtime.runtime_name.clone()), name);
        assert_eq!(
            runtime.runtime_version.clone().map(String::from).as_deref(),
            version
        );
    }
    startup.supervisor.unwrap().shutdown().await.unwrap();
}

#[tokio::test]
async fn malformed_custom_configuration_keeps_both_built_in_workers_available() {
    use serde_json::json;
    let root = tempfile::tempdir().unwrap();
    let mut providers =
        serde_json::to_value(crate::ProviderConfigurationEntries::default()).unwrap();
    providers["custom"] = json!(false);
    let claude = crate::provider_test_support::AcpFixtureScript::new()
        .expect_request("initialize", "initialize", json!({"protocolVersion":1}))
        .respond(
            "initialize",
            json!({"protocolVersion":1,"agentCapabilities":{}}),
        )
        .launch();
    providers["providers"]["claude"]["executable"] = json!(claude.executable);
    providers["providers"]["claude"]["arguments"] = json!(claude.arguments);
    providers["providers"]["cursor"]["executable"] = json!("node");
    providers["providers"]["cursor"]["arguments"] = json!([
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../acp-client-runtime/tests/support/behavior-agent.ts"
        ),
        root.path().join("models.jsonl"),
        "settings",
        "cursor_login"
    ]);
    std::fs::write(
        crate::router_settings_path(root.path()),
        json!({"providers":providers}).to_string(),
    )
    .unwrap();
    let entries = crate::load_or_create_provider_settings(root.path()).unwrap();
    assert_eq!(entries.custom_error(), Some("custom must be an object"));
    assert!(entries.custom_startups(root.path()).is_empty());
    let mut starts = Vec::new();
    for (kind, entry) in [
        (ProviderKind::ClaudeCode, entries.claude()),
        (ProviderKind::Cursor, entries.cursor()),
    ] {
        assert!(entry.enabled);
        let mut binding = ExternalProviderLaunchBinding::built_in(
            kind,
            entry.executable.clone().unwrap(),
            entry.arguments.clone(),
        )
        .unwrap();
        if kind == ProviderKind::ClaudeCode {
            binding.launch = claude.clone();
            codex_router_test_support::global_claude_fixture::declare_global_claude_fixture(
                root.path(),
                &mut binding.launch.environment,
            )
            .unwrap();
        }
        starts.push(ExternalProviderStartup::Launch(binding));
    }
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let identity = new_service_uuid().unwrap();
    let log = switchboard_session_events::SessionLogWriter::open_running_for_test(
        &root
            .path()
            .join(switchboard_session_events::SESSION_LOG_FILE_NAME),
        clock.clone(),
    )
    .await
    .unwrap();
    let store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .unwrap();
    let startup = compose_provider_startup(
        starts,
        None,
        None,
        log,
        Some(Arc::new(Mutex::new(store))),
        &identity,
        &identity,
        &[],
        None,
        Arc::new(collaboration_service::SessionMcpTokenRegistry::new()),
        clock,
    )
    .await
    .unwrap();
    assert_eq!(startup.endpoints.len(), 2);
    assert!(startup.endpoints.iter().all(|description| matches!(
        description.availability,
        EndpointAvailability::Available { .. }
    )));
    startup.supervisor.unwrap().shutdown().await.unwrap();
}
