use codex_router_host::{CollaborationRuntime, CollaborationRuntimeInputs};
use collaboration_client::CollaborationClient;
use collaboration_protocol::{EndpointAvailability, ObservationTimestamp};
use std::os::unix::fs::PermissionsExt;

/// Returns the UUID version of an id the Host minted.
#[expect(clippy::panic, reason = "An id that is not a UUID fails the test.")]
fn minted_version(id: &collaboration_protocol::UuidIdentity) -> usize {
    uuid::Uuid::parse_str(&String::from(id.clone()))
        .unwrap_or_else(|error| panic!("minted id {id:?}: {error}"))
        .get_version_num()
}

#[tokio::test]
async fn host_without_provider_faces_does_not_require_owner_lookup()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in("/tmp")?;
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
    let runtime = CollaborationRuntime::start(CollaborationRuntimeInputs {
        mcp_stdio_bridge: None,
        directory: root.path().to_owned(),
        codex_home: root.path().to_owned(),
        backend_socket: root.path().join("backend.sock"),
        mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
        native_schema: None,
        peer_registry_directory: None,
        remote_control_server_name: None,
        owner_human_id: None,
    })
    .await?;
    if runtime.owner_human_id().is_some() {
        return Err("Host resolved a provider face owner without provider faces".into());
    }
    runtime.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn host_serves_the_stateless_collaboration_api_at_the_manifest_url() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    // Arrange
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in("/tmp")
        .expect("temporary runtime root");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private runtime root");
    let inputs = CollaborationRuntimeInputs {
        mcp_stdio_bridge: None,
        directory: root.path().to_owned(),
        codex_home: root.path().to_owned(),
        backend_socket: root.path().join("backend.sock"),
        mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
        native_schema: None,
        peer_registry_directory: None,
        remote_control_server_name: None,
        owner_human_id: None,
    };
    let runtime = CollaborationRuntime::start_with_test_clock(inputs, crate::provider_test_clock())
        .await
        .expect("runtime starts");
    let manifest: collaboration_protocol::ServiceManifest =
        serde_json::from_slice(&std::fs::read(root.path().join("service.json")).expect("manifest"))
            .expect("manifest decode");
    assert_eq!(
        manifest.native_schema_digest, None,
        "startup without a native schema must publish no native schema digest"
    );
    let authority = manifest
        .mcp
        .session
        .url
        .strip_prefix("http://")
        .and_then(|rest| rest.strip_suffix(collaboration_protocol::SESSION_MCP_PATH))
        .expect("loopback MCP URL")
        .to_owned();
    let body = serde_json::to_vec(&serde_json::json!({
        "jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":"endpoints_list","arguments":{}}
    }))
    .expect("tool call JSON");

    // Act: one stateless call, with no initialize and no session.
    let mut stream = tokio::net::TcpStream::connect(&authority)
        .await
        .expect("connect to the collaboration API");
    stream
        .write_all(
            format!(
                "POST {} HTTP/1.1\r\nHost: {authority}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2025-11-25\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                collaboration_protocol::SESSION_MCP_PATH,
                body.len()
            )
            .as_bytes(),
        )
        .await
        .expect("request head");
    stream.write_all(&body).await.expect("request body");
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .await
        .expect("API response");

    // Assert
    let (head, payload) = response.split_once("\r\n\r\n").expect("HTTP response");
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    let answer: serde_json::Value = serde_json::from_str(payload).expect("JSON-RPC response");
    assert_eq!(answer["result"]["isError"], false, "{answer}");
    assert_eq!(
        answer["result"]["structuredContent"]["serviceEpoch"],
        serde_json::json!(runtime.service_epoch())
    );
    runtime.shutdown().await.expect("runtime shutdown");
}

#[tokio::test]
async fn post_bind_manifest_failure_releases_mcp_port() {
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in("/tmp")
        .expect("temporary runtime root");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private runtime root");
    std::fs::create_dir(root.path().join("service.json")).expect("blocking manifest destination");
    let reservation = std::net::TcpListener::bind("127.0.0.1:0").expect("port reservation");
    let mcp_bind = reservation.local_addr().expect("reserved address");
    drop(reservation);

    let result = CollaborationRuntime::start(CollaborationRuntimeInputs {
        mcp_stdio_bridge: None,
        directory: root.path().to_owned(),
        codex_home: root.path().to_owned(),
        backend_socket: root.path().join("backend.sock"),
        mcp_bind,
        native_schema: None,
        peer_registry_directory: None,
        remote_control_server_name: None,
        owner_human_id: None,
    })
    .await;
    assert!(result.is_err());
    tokio::task::yield_now().await;
    let rebound = tokio::net::TcpListener::bind(mcp_bind)
        .await
        .expect("MCP port released after later startup failure");
    drop(rebound);
}

#[tokio::test]
async fn host_composes_discovery_and_retires_only_owned_communication_sockets() {
    let private_root = tempfile::Builder::new()
        .prefix("sock-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap_or_else(|error| panic!("private root: {error}"));
    let root = private_root.path().to_owned();
    let executable = root.join("schema-generator");
    let mut definitions = serde_json::Map::new();
    for name in [
        "ThreadRead",
        "ThreadResume",
        "ThreadStart",
        "ThreadLoadedList",
        "TurnStart",
        "TurnSteer",
        "TurnInterrupt",
    ] {
        definitions.insert(
            format!("{name}Params"),
            serde_json::json!({"type":"object"}),
        );
        definitions.insert(
            format!("{name}Response"),
            serde_json::json!({"type":"object"}),
        );
    }
    let schema = serde_json::json!({"definitions":{"v2":definitions}});
    std::fs::write(&executable, format!("#!/bin/sh\ncat > \"$5/codex_app_server_protocol.schemas.json\" <<'SCHEMA'\n{schema}\nSCHEMA\n"))
        .unwrap_or_else(|error| panic!("generator: {error}"));
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700))
        .unwrap_or_else(|error| panic!("permissions: {error}"));
    let executable_identity = codex_native_integration::executable_identity(&executable)
        .await
        .unwrap_or_else(|error| panic!("identity: {error}"));
    let export_directory = root.join("schema-export");
    let export = std::sync::Arc::new(
        codex_native_integration::NativeSchemaExport::generate(
            &executable_identity,
            &export_directory,
        )
        .await
        .unwrap_or_else(|error| panic!("export: {error}")),
    );
    let inputs = || CollaborationRuntimeInputs {
        mcp_stdio_bridge: None,
        directory: root.clone(),
        codex_home: root.clone(),
        backend_socket: root.join("backend.sock"),
        mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
        native_schema: Some(export.clone()),
        peer_registry_directory: None,
        remote_control_server_name: Some(
            "remote-control-fixture"
                .to_owned()
                .try_into()
                .expect("valid fixture Remote Control name"),
        ),
        owner_human_id: Some(
            "test-owner"
                .to_owned()
                .try_into()
                .expect("test owner identity"),
        ),
    };
    let clock = crate::provider_test_clock();
    let mut runtime = CollaborationRuntime::start_with_test_clock(inputs(), clock.clone())
        .await
        .unwrap_or_else(|e| panic!("start: {e}"));
    assert_eq!(
        runtime.owner_human_id().map(message_board::HumanId::as_str),
        Some("test-owner")
    );
    assert!(root.join("provider-operations.sqlite").is_file());
    let manifest: collaboration_protocol::ServiceManifest = serde_json::from_slice(
        &std::fs::read(root.join("service.json")).unwrap_or_else(|e| panic!("manifest read: {e}")),
    )
    .unwrap_or_else(|e| panic!("manifest decode: {e}"));
    assert_eq!(&manifest.service_id, runtime.service_id());
    assert_eq!(manifest.machine_label.as_str(), "remote-control-fixture");
    assert_eq!(manifest.version, 4);
    assert_eq!(
        manifest.api.path,
        collaboration_protocol::ApiSocketPath::ServiceSocket
    );
    assert!(manifest.native_schema_digest.is_some());
    for endpoint in collaboration_protocol::McpEndpoint::ALL {
        let selector = manifest.mcp.selector(endpoint);
        assert_eq!(
            selector.transport,
            collaboration_protocol::McpTransport::StreamableHttp
        );
        assert!(selector.url.starts_with("http://127.0.0.1:"));
        assert!(selector.url.ends_with(endpoint.path()), "{endpoint:?}");
    }
    assert_eq!(
        minted_version(&manifest.service_id),
        7,
        "fresh-root service id"
    );
    assert_eq!(minted_version(&manifest.service_epoch), 7, "service epoch");
    let control_schema_files = std::fs::read_dir(&root)
        .unwrap_or_else(|error| panic!("service directory: {error}"))
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("control-schema-")
        })
        .count();
    assert_eq!(control_schema_files, 0, "no Control schema is published");
    let original_id = runtime.service_id().clone();
    let original_epoch = runtime.service_epoch().clone();
    let client = CollaborationClient::connect(&root, "host-proof", "1")
        .await
        .unwrap_or_else(|e| panic!("discovery: {e}"));
    // A bundle no start has used for 31 days; backend publication retires it.
    let unused_bundle = codex_native_integration::NativeSchemaBundle::from_documents(
        std::collections::BTreeMap::from([(
            "codex_app_server_protocol.schemas.json".to_owned(),
            br#"{"definitions":{"v2":{"unused":{}}}}"#.to_vec(),
        )]),
    )
    .unwrap_or_else(|error| panic!("unused bundle: {error}"));
    let unused_bundle_path = unused_bundle
        .publish(
            &root,
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1),
        )
        .unwrap_or_else(|error| panic!("unused bundle publish: {error}"));
    let backend = tokio::net::UnixListener::bind(root.join("backend.sock"))
        .unwrap_or_else(|error| panic!("backend fixture: {error}"));
    let backend_stop = tokio_util::sync::CancellationToken::new();
    let backend_task = tokio::spawn({
        let stop = backend_stop.clone();
        async move {
            let mut connections = 0;
            let mut handlers = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = backend.accept() => {
                        let (stream, _) = accepted.expect("accept native fixture connection");
                        connections += 1;
                        handlers.spawn(serve_empty_loaded_list(stream));
                    }
                    () = stop.cancelled() => break,
                }
            }
            while let Some(handler) = handlers.join_next().await {
                handler.expect("native fixture handler");
            }
            connections
        }
    });
    runtime
        .backend_ready(
            ObservationTimestamp::try_from("2026-09-05T12:00:00Z".to_owned())
                .unwrap_or_else(|e| panic!("time: {e}")),
            Some(codex_router_host::BackendSchemaEvidence {
                running_executable: &executable_identity,
                export: &export,
            }),
        )
        .await
        .unwrap_or_else(|e| panic!("ready: {e}"));
    let endpoints = client
        .list_endpoints()
        .await
        .unwrap_or_else(|e| panic!("list: {e}"));
    assert!(matches!(
        endpoints.endpoints.first().map(|entry| &entry.availability),
        Some(EndpointAvailability::Available { .. })
    ));
    let schema_digest = endpoints
        .endpoints
        .first()
        .and_then(|endpoint| endpoint.channels.first())
        .and_then(|channel| match channel {
            collaboration_protocol::ChannelDescription::NativeCodex { schema_digest, .. } => {
                schema_digest.clone()
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("schema digest missing"));
    let encoded: String = schema_digest.into();
    let schema_path = root.join(format!(
        "{}.json",
        encoded
            .strip_prefix("sha256:")
            .unwrap_or_else(|| panic!("digest prefix"))
    ));
    assert_eq!(
        std::fs::read(&schema_path).unwrap_or_else(|error| panic!("published schema: {error}")),
        export.bundle().canonical_bytes()
    );
    assert!(
        !unused_bundle_path.exists(),
        "backend publication retires a bundle unused for 31 days"
    );
    let _ = clock.advance(std::time::Duration::from_secs(31));
    let target = endpoints
        .endpoints
        .first()
        .expect("native endpoint")
        .endpoint
        .clone();
    let loaded = client
        .list_sessions(collaboration_protocol::NativeSessionListParams {
            endpoint: target,
            view: collaboration_protocol::NativeSessionView::Loaded,
            scope: collaboration_protocol::NativeSessionScope::Any,
            source: collaboration_protocol::NativeSessionSource::All,
            include_empty_sessions: false,
            query: None,
            page_size: 100,
            cursor: None,
        })
        .await
        .expect("the published native generation serves loaded inventory");
    assert!(loaded.sessions.is_empty());
    runtime
        .backend_unavailable(
            "2026-09-05T12:01:00Z"
                .to_owned()
                .try_into()
                .unwrap_or_else(|error| panic!("time: {error}")),
            "Fixture retired"
                .to_owned()
                .try_into()
                .unwrap_or_else(|error| panic!("reason: {error}")),
        )
        .unwrap_or_else(|error| panic!("retire: {error}"));
    let retired = client
        .list_endpoints()
        .await
        .expect("retired endpoint publication");
    assert!(matches!(
        retired
            .endpoints
            .first()
            .map(|endpoint| &endpoint.availability),
        Some(collaboration_protocol::EndpointAvailability::Unavailable { .. })
    ));
    drop(client);
    backend_stop.cancel();
    assert_eq!(
        backend_task.await.expect("backend fixture"),
        1,
        "the only native connection is the explicitly requested loaded-list"
    );
    runtime
        .shutdown()
        .await
        .unwrap_or_else(|e| panic!("shutdown: {e}"));
    assert!(!root.join("service.json").exists());
    assert!(!root.join("control.sock").exists());
    assert!(!root.join("codex-native.sock").exists());
    let second = CollaborationRuntime::start(inputs())
        .await
        .unwrap_or_else(|e| panic!("restart: {e}"));
    assert_eq!(second.service_id(), &original_id);
    assert_ne!(second.service_epoch(), &original_epoch);
    second
        .shutdown()
        .await
        .unwrap_or_else(|e| panic!("shutdown: {e}"));
    std::fs::remove_file(root.join("service-identity.json"))
        .unwrap_or_else(|e| panic!("identity cleanup: {e}"));
    std::fs::remove_file(root.join("installation-peer.json"))
        .unwrap_or_else(|e| panic!("installation peer cleanup: {e}"));
    std::fs::remove_file(schema_path).unwrap_or_else(|error| panic!("schema cleanup: {error}"));
    std::fs::remove_file(root.join("backend.sock"))
        .unwrap_or_else(|error| panic!("backend cleanup: {error}"));
    std::fs::remove_file(executable).unwrap_or_else(|error| panic!("generator cleanup: {error}"));
    std::fs::remove_file(export_directory.join("codex_app_server_protocol.schemas.json"))
        .unwrap_or_else(|error| panic!("export cleanup: {error}"));
    std::fs::remove_dir(export_directory)
        .unwrap_or_else(|error| panic!("export directory cleanup: {error}"));
    assert!(!root.join("fleet.sqlite").exists());
    assert!(!root.join("interaction.sqlite").exists());
    std::fs::remove_file(root.join("provider-operations.sqlite"))
        .unwrap_or_else(|error| panic!("provider operation database cleanup: {error}"));
    // The Router's one session log, opened and repaired at every start; a clean stop leaves no
    // write-ahead file beside it.
    assert!(!root.join("session-log.sqlite-wal").exists());
    std::fs::remove_file(root.join(switchboard_session_events::SESSION_LOG_FILE_NAME))
        .unwrap_or_else(|error| panic!("session log cleanup: {error}"));
}

#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "An unexpected fixture request or transport error fails the Host proof."
)]
async fn serve_empty_loaded_list(stream: tokio::net::UnixStream) {
    use futures_util::{SinkExt, StreamExt};
    let mut socket = tokio_tungstenite::accept_async(stream)
        .await
        .expect("native fixture upgrade");
    for method in ["initialize", "initialized", "thread/loaded/list"] {
        let frame = match socket.next().await {
            Some(Ok(frame)) => frame,
            None
            | Some(Err(tokio_tungstenite::tungstenite::Error::Protocol(
                tokio_tungstenite::tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
            ))) => return,
            Some(Err(error)) => panic!("receive native request: {error}"),
        };
        let request: serde_json::Value =
            serde_json::from_str(frame.to_text().expect("text frame")).expect("request JSON");
        assert_eq!(
            request.get("method").and_then(serde_json::Value::as_str),
            Some(method)
        );
        if method != "initialized" {
            let result = if method == "initialize" {
                serde_json::json!({})
            } else {
                serde_json::json!({"data":[],"nextCursor":null})
            };
            socket
                .send(tokio_tungstenite::tungstenite::Message::Text(
                    serde_json::json!({"id":request.get("id"),"result":result})
                        .to_string()
                        .into(),
                ))
                .await
                .expect("send fixture response");
        }
    }
}

#[tokio::test]
async fn occupied_mcp_port_is_a_visible_startup_failure_without_fallback() {
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in("/tmp")
        .expect("temporary runtime root");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private runtime root");
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").expect("occupied listener");
    let mcp_bind = occupied.local_addr().expect("occupied address");
    let result = CollaborationRuntime::start(CollaborationRuntimeInputs {
        mcp_stdio_bridge: None,
        directory: root.path().to_owned(),
        codex_home: root.path().to_owned(),
        backend_socket: root.path().join("backend.sock"),
        mcp_bind,
        native_schema: None,
        peer_registry_directory: None,
        remote_control_server_name: None,
        owner_human_id: None,
    })
    .await;
    let error = match result {
        Ok(_) => panic!("occupied MCP port must fail startup"),
        Err(error) => error,
    };
    assert_eq!(error.kind(), std::io::ErrorKind::AddrInUse);
    drop(occupied);
}
