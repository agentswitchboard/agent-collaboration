#[cfg(unix)]
#[tokio::test]
async fn configured_router_mcp_is_injected_into_create_and_load_requests() {
    let mcp_servers = [
        ("router-session", "http://127.0.0.1:19090/mcp/session"),
        (
            "router-coordination",
            "http://127.0.0.1:19090/mcp/coordination",
        ),
        ("router-workspace", "http://127.0.0.1:19090/mcp/workspace"),
    ]
    .map(|(name, url)| acp_client_runtime::McpHttpServer::new(name, url))
    .to_vec();
    let create_runtime = ExternalProviderRuntime::initialize_with_mcp_http(
        mcp_session_setup_fixture("session/new"),
        acp_client_runtime::ProviderModelPicker::Standard,
        mcp_servers.clone(),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
    )
    .await
    .expect("create fixture initializes");
    assert!(create_runtime.admission().supports_mcp_http);
    assert_eq!(
        create_runtime
            .create_session(PathBuf::from("/tmp"))
            .await
            .expect("create with MCP binding"),
        "fixture-session"
    );
    create_runtime.shutdown().await;

    let load_runtime = ExternalProviderRuntime::initialize_with_mcp_http(
        mcp_session_setup_fixture("session/load"),
        acp_client_runtime::ProviderModelPicker::Standard,
        mcp_servers,
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
    )
    .await
    .expect("load fixture initializes");
    assert!(load_runtime.admission().supports_mcp_http);
    load_runtime
        .load_session("fixture-session".to_owned(), PathBuf::from("/tmp"))
        .await
        .expect("load with MCP binding");
    load_runtime.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn unsupported_protocol_version_is_rejected() {
    let fixture_root = tempfile::tempdir().expect("fixture root");
    let process_id_path = fixture_root.path().join("provider.pid");
    let error = ExternalProviderRuntime::initialize(
        initialization_fixture(0, Some(&process_id_path)),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
    )
    .await
    .expect_err("v0 must not be admitted");

    assert_eq!(
        error.to_string(),
        "provider selected unsupported ACP protocol version ProtocolVersion(0)"
    );
    assert!(matches!(
        &error,
        ExternalProviderRuntimeError::UnsupportedProtocol {
            actual
        } if *actual == acp_client_runtime::AcpProtocolVersion::new(0)
    ));
    assert_process_reaped(&process_id_path);
}

#[cfg(unix)]
#[tokio::test]
async fn clean_eof_before_initialize_is_a_typed_failure() {
    let error = ExternalProviderRuntime::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            persistence_target: acp_client_runtime::ProviderPersistenceTarget::Unspecified,
            executable: PathBuf::from("/bin/sh"),
            arguments: vec!["-c".to_owned(), "exit 0".to_owned()],
            environment: vec![],
        },
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
    )
    .await
    .expect_err("EOF must fail initialization");

    assert!(matches!(error, ExternalProviderRuntimeError::Initialize(_)));
}
