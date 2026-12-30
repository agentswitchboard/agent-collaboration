use super::*;
use crate::{ExternalProviderLaunchBinding, ExternalProviderStartup};
use codex_router_core::local_auth::LocalRouterTokenRecord;
use collaboration_protocol::ProviderKind;
use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;

const TEST_ROUTER_SECRET_ROOT_ENV: &str = "CODEX_ROUTER_HOST_TEST_SECRET_ROOT";
const TEST_ROUTER_ENDPOINT_ENV: &str = "CODEX_ROUTER_HOST_TEST_ENDPOINT";
const TEST_ROUTER_TOKEN_OBSERVATION_ENV: &str = "CODEX_ROUTER_HOST_TEST_TOKEN_OBSERVATION";
const TEST_ROUTER_READY_CONTROL_ENV: &str = "CODEX_ROUTER_HOST_TEST_READY_CONTROL";

#[tokio::test]
async fn owned_router_startup_provisions_once_before_router_and_claude_acp_launches() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let fixture_clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let router_root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("isolated Router root");
    let ready_path = router_root.path().join("ready.sock");
    let ready_control = tokio::net::UnixListener::bind(&ready_path).expect("readiness control");
    let secret_root = router_root.path().join("secrets");
    let router_token_observation_path = router_root.path().join("router-token-at-startup");
    let claude_token_observation_path = router_root.path().join("claude-token-at-launch");
    let router_endpoint = unused_loopback_endpoint();
    assert!(
        !secret_root.exists(),
        "test root starts without a token store"
    );

    let config = HostConfig::new(crate::HostConfigInputs {
        coordination_paths: crate::HostCoordinationPaths::new(
            router_root.path().join("operator.sock"),
            router_root.path().join("instance.lock"),
        ),
        router_endpoint,
        mcp_bind: "127.0.0.1:0".parse().expect("MCP endpoint"),
        app_server_socket: router_root.path().join("app-server.sock"),
        managed_executable: PathBuf::from("/unused/codex"),
        deadlines: crate::HostDeadlines::production(),
    });
    let router_command =
        ChildCommandSpec::new(std::env::current_exe().expect("Host test executable"))
            .with_arguments([
                "--ignored",
                "router_child_reads_host_token_and_serves_health",
            ])
            .with_environment(TEST_ROUTER_SECRET_ROOT_ENV, secret_root.as_os_str())
            .with_environment(
                TEST_ROUTER_ENDPOINT_ENV,
                std::ffi::OsString::from(router_endpoint.to_string()),
            )
            .with_environment(
                TEST_ROUTER_TOKEN_OBSERVATION_ENV,
                router_token_observation_path.as_os_str(),
            )
            .with_environment(TEST_ROUTER_READY_CONTROL_ENV, ready_path.as_os_str())
            .with_output(crate::ChildOutput::Null);

    let (retry_observed, retry) = tokio::sync::oneshot::channel();
    let mut startup = Box::pin(start_router(
        &config,
        Some(&router_command),
        fixture_clock.as_ref(),
        Some(retry_observed),
    ));
    tokio::select! {
        observed = retry => observed.expect("unsupported socket must arm a Router retry"),
        result = &mut startup => {
            assert!(result.is_err(), "fixture cannot bind before the retry is observed");
            panic!("Router finished startup before its first readiness retry");
        }
    }
    let retry_at = router_clock::ClockInstant::ZERO.after(ROUTER_READINESS_RETRY);
    let retry_armed = fixture_clock.has_not_due_check_now(retry_at);
    let ready = async {
        let (mut fixture, _) = ready_control
            .accept()
            .await
            .expect("Router fixture control");
        fixture
            .write_all(b"b")
            .await
            .expect("allow fixture to bind health socket");
        assert_eq!(fixture.read_u8().await.expect("health socket ready"), b'r');
    };
    tokio::select! {
        () = ready => {}
        result = &mut startup => {
            assert!(result.is_err(), "Router completed before its ready signal");
            panic!("Router startup failed while waiting for its owned fixture to bind");
        }
    }
    fixture_clock
        .advance(ROUTER_READINESS_RETRY)
        .expect("advance shared readiness clock");
    let (router_condition, mut router_child) = startup
        .await
        .expect("Host startup convergence starts its owned Router");
    let router_shutdown = match router_child.as_mut() {
        Some(router_child) => router_child.shutdown().await,
        None => panic!("tokenless root must start an owned Router child"),
    };
    router_shutdown.expect("stop the isolated Router fixture");
    assert!(
        retry_armed,
        "the owned Router readiness retry must arm the same manual clock as ACP"
    );

    let router_token = load_current_local_router_token(&secret_root);
    assert!(
        secret_root.join(".token.lock").is_file(),
        "Host token provisioning uses the shared creation lock"
    );
    let router_observed_token = std::fs::read_to_string(&router_token_observation_path)
        .expect("Router process reads the provisioned token before serving");
    let configured = crate::claude_provider_launch_environment::configure_claude_provider_launches(
        vec![ExternalProviderStartup::Launch(
            ExternalProviderLaunchBinding::claude("claude-agent-acp".into(), Vec::new())
                .expect("Claude ACP launch binding"),
        )],
        router_endpoint,
        Some(&secret_root),
    )
    .await
    .expect("configured Host provider launches");
    let ExternalProviderStartup::Launch(mut claude_binding) = configured
        .into_iter()
        .next()
        .expect("configured Claude ACP launch")
    else {
        panic!("Claude ACP remains available after Host token provisioning")
    };
    let environment_token = claude_binding
        .launch
        .environment
        .iter()
        .find(|(name, _)| name == "ANTHROPIC_AUTH_TOKEN")
        .map(|(_, value)| value.clone());
    let claude_provider = claude_binding.provider();
    let fake_acp_launch = crate::provider_test_support::AcpFixtureScript::new()
        .expect_request(
            "initialize",
            "initialize",
            serde_json::json!({"protocolVersion": 1}),
        )
        .respond(
            "initialize",
            serde_json::json!({
                "protocolVersion": 1,
                "agentCapabilities": {},
                "agentInfo": {"name": "claude-token-startup-fixture", "version": "1"}
            }),
        )
        .launch();
    let fixture_executable = node_test_fixture::node_executable()
        .expect("absolute Node fixture executable")
        .to_string_lossy()
        .into_owned();
    let fixture_arguments = fake_acp_launch.arguments;
    claude_binding.launch.executable = fake_acp_launch.executable;
    claude_binding.launch.arguments = vec![
        node_test_fixture::fixture_program("token-observed-exec.ts")
            .to_string_lossy()
            .into_owned(),
        claude_token_observation_path.to_string_lossy().into_owned(),
        fixture_executable,
    ];
    claude_binding.launch.arguments.extend(fixture_arguments);

    let runtime = crate::ExternalProviderRuntime::initialize(
        claude_binding.launch,
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        fixture_clock.clone(),
    )
    .await
    .expect("isolated Claude ACP fixture initializes through the Host runtime");
    let claude_observed_token_result = std::fs::read_to_string(&claude_token_observation_path);
    runtime.shutdown().await;

    assert_eq!(router_condition, RouterCondition::OwnedReachable);
    assert_eq!(router_token.generation().as_u64(), 1);
    assert!(
        router_observed_token == router_token.token().expose_secret(),
        "owned Router reads the one token created by startup convergence"
    );
    assert_eq!(claude_provider, ProviderKind::ClaudeCode);
    assert!(
        environment_token
            .as_deref()
            .is_some_and(|token| token == router_token.token().expose_secret()),
        "Claude ACP launch environment uses the Host-provisioned token"
    );
    let claude_observed_token = claude_observed_token_result
        .expect("Claude ACP subprocess receives its configured token environment");
    assert!(
        claude_observed_token == router_token.token().expose_secret(),
        "Claude ACP subprocess receives the same local token observed by Router"
    );
}

#[tokio::test]
async fn router_health_fixture_consumes_headers_before_closing() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // A legal header spans more than the fixture's old single-read buffer.
    // The real TCP peer must consume it before closing its response socket.
    let router_root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("isolated Router root");
    let secret_root = router_root.path().join("secrets");
    provision_local_router_token(&secret_root).expect("provision fixture token");
    let endpoint = unused_loopback_endpoint();
    let observation_path = router_root.path().join("router-token-at-startup");
    let command = ChildCommandSpec::new(std::env::current_exe().expect("Host test executable"))
        .with_arguments([
            "--ignored",
            "router_child_reads_host_token_and_serves_health",
        ])
        .with_environment(TEST_ROUTER_SECRET_ROOT_ENV, secret_root.as_os_str())
        .with_environment(
            TEST_ROUTER_ENDPOINT_ENV,
            std::ffi::OsString::from(endpoint.to_string()),
        )
        .with_environment(
            TEST_ROUTER_TOKEN_OBSERVATION_ENV,
            observation_path.as_os_str(),
        )
        .with_output(crate::ChildOutput::Null);
    let mut child = RouterChild::spawn(&mut command.command()).expect("start Router fixture");
    let ready = await_router_readiness(
        endpoint,
        Duration::from_secs(10),
        &router_clock::SystemRuntimeClock::new(),
        None,
    )
    .await;
    if !matches!(&ready, Ok(RouterProbeResult::Compatible)) {
        child.shutdown().await.expect("stop unready Router fixture");
    }
    assert_eq!(
        ready.expect("fixture readiness"),
        RouterProbeResult::Compatible
    );

    let response = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            let mut stream = tokio::net::TcpStream::connect(endpoint).await?;
            let request = format!(
                "GET /healthz HTTP/1.1\r\nhost: {endpoint}\r\nx-fixture-padding: {}\r\nconnection: close\r\n\r\n",
                "a".repeat(4096)
            );
            stream.write_all(request.as_bytes()).await?;
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes).await?;
            Ok::<_, std::io::Error>(bytes)
        })
        .await;
    child.shutdown().await.expect("stop Router fixture");
    let bytes = response
        .expect("bounded health response")
        .expect("valid HTTP headers receive the complete response without a reset");
    assert!(bytes.starts_with(b"HTTP/1.1 200 OK\r\n"));
    let body_offset = bytes
        .windows(4)
        .position(|bytes| bytes == b"\r\n\r\n")
        .expect("HTTP response headers")
        + 4;
    let body: serde_json::Value =
        serde_json::from_slice(&bytes[body_offset..]).expect("complete compatibility body");
    assert_eq!(body["product"], "codex-router");
}

#[tokio::test]
#[ignore = "spawned by the Host startup-convergence acceptance test"]
async fn router_child_reads_host_token_and_serves_health() {
    let secret_root = std::env::var_os(TEST_ROUTER_SECRET_ROOT_ENV)
        .map(PathBuf::from)
        .expect("isolated Router secret root");
    let endpoint = std::env::var(TEST_ROUTER_ENDPOINT_ENV)
        .expect("isolated Router endpoint")
        .parse::<SocketAddr>()
        .expect("valid isolated Router endpoint");
    let observation_path = std::env::var_os(TEST_ROUTER_TOKEN_OBSERVATION_ENV)
        .map(PathBuf::from)
        .expect("Router token observation path");

    let store = FileSecretStore::open_read_only(&secret_root).expect("Host token store");
    let token = LocalRouterTokenService::new(store)
        .load_current()
        .expect("Host provisions the token before spawning Router");
    std::fs::write(&observation_path, token.token().expose_secret())
        .expect("record token observed at Router process start");

    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut ready_control = if let Some(path) = std::env::var_os(TEST_ROUTER_READY_CONTROL_ENV) {
        let mut control = tokio::net::UnixStream::connect(PathBuf::from(path))
            .await
            .expect("connect readiness control");
        assert_eq!(control.read_u8().await.expect("bind command"), b'b');
        Some(control)
    } else {
        None
    };
    let listener = tokio::net::TcpListener::bind(endpoint)
        .await
        .expect("bind isolated Router endpoint");
    if let Some(control) = &mut ready_control {
        control
            .write_all(b"r")
            .await
            .expect("report bound health listener");
    }
    let health = axum::Router::new().route(
        "/healthz",
        axum::routing::get(|| async {
            axum::Json(codex_router_core::router_compatibility::RouterCompatibility::current(false))
        }),
    );
    axum::serve(listener, health)
        .await
        .expect("serve Router health fixture");
}

fn load_current_local_router_token(secret_root: &Path) -> LocalRouterTokenRecord {
    let store =
        FileSecretStore::open_read_only(secret_root).expect("Host secret store remains available");
    let service = LocalRouterTokenService::new(store);
    service.load_current().expect("Host local Router token")
}

fn unused_loopback_endpoint() -> SocketAddr {
    TcpListener::bind(("127.0.0.1", 0))
        .expect("reserve an available loopback port")
        .local_addr()
        .expect("read the available loopback port")
}

#[test]
fn local_router_token_host_error_names_provisioning_and_preserves_the_cause() {
    let source = LocalRouterTokenError::Random(std::io::Error::other("fixture failure"));
    let error = HostError::from(source);

    assert!(
        error
            .to_string()
            .contains("local Router token could not be ensured")
    );
    assert!(
        error
            .to_string()
            .contains("failed to generate local router token")
    );
    assert!(error.to_string().contains("fixture failure"));
}
