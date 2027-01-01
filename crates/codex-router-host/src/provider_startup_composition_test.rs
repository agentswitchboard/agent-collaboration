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
    use router_clock::ClockNow as _;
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
            serde_json::json!({
                "protocolVersion": 1, "agentCapabilities": {},
                "authMethods": [{"id": "cursor_login", "name": "Cursor Login"}]
            }),
        )
        .expect_request(
            "auth",
            "authenticate",
            serde_json::json!({"methodId": "cursor_login"}),
        )
        .respond("auth", serde_json::json!({}))
        .expect_request(
            "models",
            "cursor/list_available_models",
            serde_json::json!({}),
        )
        .respond("models", serde_json::json!({"models": []}))
        .launch();
    let mut binding =
        ExternalProviderLaunchBinding::cursor(launch.executable.clone(), launch.arguments.clone())
            .expect("Cursor binding");
    binding.launch = launch;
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
        vec![ExternalProviderStartup::Launch(Box::new(binding))],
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
    let retire_signal = retired.clone();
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
