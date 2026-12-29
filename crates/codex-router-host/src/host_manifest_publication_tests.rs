use crate::{CollaborationRuntime, CollaborationRuntimeInputs, HostCollaborationInputs};
use collaboration_protocol::{RouterExecutableRelation, ServiceManifest};
use std::{net::SocketAddr, os::unix::fs::PermissionsExt as _};

fn runtime_inputs(directory: &std::path::Path) -> CollaborationRuntimeInputs {
    CollaborationRuntimeInputs {
        mcp_stdio_bridge: None,
        directory: directory.to_owned(),
        codex_home: directory.to_owned(),
        backend_socket: directory.join("backend.sock"),
        mcp_bind: SocketAddr::from(([127, 0, 0, 1], 0)),
        native_schema: None,
        peer_registry_directory: Some(directory.join("claude-sessions")),
        remote_control_server_name: None,
        owner_human_id: None,
    }
}

fn service_manifest(directory: &std::path::Path) -> ServiceManifest {
    serde_json::from_slice(
        &std::fs::read(directory.join("service.json")).expect("published service manifest"),
    )
    .expect("typed service manifest")
}

#[tokio::test]
async fn installation_rpc_returns_the_same_persisted_peer_after_a_host_restart() {
    let root = tempfile::tempdir().expect("installation Host fixture");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private installation Host fixture");
    let mut original = None;
    for _ in 0..2 {
        let runtime = CollaborationRuntime::start(runtime_inputs(root.path()))
            .await
            .expect("unenrolled Host starts");
        let peer = runtime.installation_peer();
        let client = collaboration_client::CollaborationClient::connect(
            root.path(),
            "installation-proof",
            "1",
        )
        .await
        .expect("real API client");
        let identity = client
            .installation_show()
            .await
            .expect("installation read RPC");
        assert_eq!(identity.peer_id, peer);
        assert_eq!(&identity.service_id, runtime.service_id());
        assert_eq!(
            collaboration_runtime::load_installation_peer(root.path()).expect("persisted peer"),
            peer
        );
        assert_eq!(service_manifest(root.path()).version, 4);
        if let Some(expected) = &original {
            assert_eq!(&peer, expected);
        } else {
            original = Some(peer);
        }
        drop(client);
        runtime.shutdown().await.expect("owning Host shutdown");
    }
}

#[tokio::test]
async fn host_startup_publishes_the_configured_router_proxy_port() {
    let root = tempfile::tempdir().expect("runtime root");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private runtime root");
    let router_proxy_endpoint: SocketAddr = "127.0.0.1:18787".parse().expect("custom Router port");

    let runtime = CollaborationRuntime::start_for_host_with_router_proxy_endpoint(
        HostCollaborationInputs {
            message_roots: None,
            antigravity_conversations_directory: None,
            remote_access: None,
            collaboration_runtime: runtime_inputs(root.path()),
            harness_accounts_v2: false,
            provider_operation_retention_days: None,
            own_program_policy: switchboard_local_peer_auth::OwnProgramPolicy::for_current_build(),
            router_proxy_endpoint,
        },
        Vec::new(),
        std::sync::Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
            RouterExecutableRelation::Match,
        )),
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
        &tokio_util::sync::CancellationToken::new(),
        None,
    )
    .await
    .expect("Host collaboration runtime");
    let manifest = service_manifest(root.path());
    runtime.shutdown().await.expect("runtime shutdown");

    assert_eq!(manifest.router_proxy_endpoint, Some(router_proxy_endpoint));
}

#[tokio::test]
async fn direct_runtime_publication_omits_the_host_router_proxy_endpoint() {
    let root = tempfile::tempdir().expect("runtime root");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private runtime root");

    let runtime = CollaborationRuntime::start(runtime_inputs(root.path()))
        .await
        .expect("direct collaboration runtime");
    let manifest = service_manifest(root.path());
    runtime.shutdown().await.expect("runtime shutdown");

    assert_eq!(manifest.router_proxy_endpoint, None);
}

#[tokio::test]
async fn host_discovers_and_closes_its_stores_without_touching_predecessor_mail() {
    const PREDECESSOR: &[u8] =
        include_bytes!("../tests/fixtures/predecessor-mail/interaction.sqlite");
    const PREDECESSOR_WAL: &[u8] =
        include_bytes!("../tests/fixtures/predecessor-mail/interaction.sqlite-wal");
    const MAIL_FILES: [&str; 4] = [
        "interaction.sqlite",
        "interaction.sqlite-wal",
        "interaction.sqlite-shm",
        "interaction.sqlite-journal",
    ];
    let roots: [(&str, [Option<&[u8]>; 4]); 3] = [
        ("empty", [None, None, None, None]),
        (
            "predecessor",
            [Some(PREDECESSOR), Some(PREDECESSOR_WAL), None, None],
        ),
        (
            "corrupt",
            [
                Some(b"invalid database"),
                Some(b"invalid wal"),
                Some(b"invalid shm"),
                Some(b"invalid rollback journal"),
            ],
        ),
    ];
    for (root_kind, contents) in roots {
        let root = tempfile::tempdir().expect("isolated collaboration directory");
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
            .expect("private collaboration directory");
        for (name, bytes) in MAIL_FILES.into_iter().zip(contents) {
            if let Some(bytes) = bytes {
                std::fs::write(root.path().join(name), bytes).expect("seed inert mail fixture");
            }
        }

        let runtime = CollaborationRuntime::start_for_host_with_router_proxy_endpoint(
            HostCollaborationInputs {
                message_roots: None,
                antigravity_conversations_directory: None,
                remote_access: None,
                collaboration_runtime: runtime_inputs(root.path()),
                harness_accounts_v2: false,
                provider_operation_retention_days: None,
                own_program_policy:
                    switchboard_local_peer_auth::OwnProgramPolicy::for_current_build(),
                router_proxy_endpoint: SocketAddr::from(([127, 0, 0, 1], 18787)),
            },
            Vec::new(),
            std::sync::Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
                RouterExecutableRelation::Match,
            )),
            crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
            &tokio_util::sync::CancellationToken::new(),
            None,
        )
        .await
        .unwrap_or_else(|error| panic!("{root_kind}: Host startup: {error}"));
        let client = collaboration_client::CollaborationClient::connect(
            root.path(),
            "storeless-startup-proof",
            "1",
        )
        .await
        .expect("connect through Host discovery");
        assert_eq!(
            &client
                .installation_show()
                .await
                .expect("retained installation tool")
                .service_id,
            runtime.service_id(),
        );
        drop(client);
        runtime
            .shutdown()
            .await
            .expect("Host releases the provider store");
        assert!(root.path().join("provider-operations.sqlite").is_file());
        assert!(!root.path().join("service.json").exists());
        for (name, expected) in MAIL_FILES.into_iter().zip(contents) {
            let path = root.path().join(name);
            if let Some(bytes) = expected {
                assert_eq!(
                    std::fs::read(&path).expect("seed remains in place"),
                    bytes,
                    "{root_kind}: {name}",
                );
            } else {
                assert!(!path.exists(), "{root_kind}: {name} was created");
            }
        }
    }
}

/// A Codex native schema export from a generator fixture, as the Host receives at startup.
async fn native_schema_export(
    directory: &std::path::Path,
) -> codex_native_integration::NativeSchemaExport {
    let executable = directory.join("schema-generator");
    let mut definitions = serde_json::Map::new();
    for name in ["ThreadRead", "ThreadStart", "TurnStart"] {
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
    std::fs::write(
        &executable,
        format!(
            "#!/bin/sh\ncat > \"$5/codex_app_server_protocol.schemas.json\" <<'SCHEMA'\n{schema}\nSCHEMA\n"
        ),
    )
    .expect("schema generator fixture");
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700))
        .expect("schema generator permissions");
    let identity = codex_native_integration::executable_identity(&executable)
        .await
        .expect("schema generator identity");
    codex_native_integration::NativeSchemaExport::generate(
        &identity,
        &directory.join("schema-export"),
    )
    .await
    .expect("native schema export")
}

#[tokio::test]
async fn host_publishes_a_version_three_manifest_naming_the_api_socket() {
    let root = tempfile::tempdir().expect("runtime root");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private runtime root");
    let export = native_schema_export(root.path()).await;
    let native_digest = format!(
        "sha256:{}",
        export
            .bundle()
            .digest()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    let mut inputs = runtime_inputs(root.path());
    inputs.native_schema = Some(std::sync::Arc::new(export));

    let runtime = CollaborationRuntime::start(inputs)
        .await
        .expect("collaboration runtime");
    let published: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.path().join("service.json")).expect("published service manifest"),
    )
    .expect("manifest JSON");
    let manifest = service_manifest(root.path());
    let socket_mode = std::fs::metadata(root.path().join("control.sock"))
        .expect("API socket")
        .permissions()
        .mode()
        & 0o777;
    let client =
        collaboration_client::CollaborationClient::connect(root.path(), "manifest-proof", "1")
            .await;
    runtime.shutdown().await.expect("runtime shutdown");

    assert_eq!(published["version"], 4);
    assert_eq!(
        published["api"],
        serde_json::json!({"transport":"streamableHttpUnix","path":"control.sock"})
    );
    assert_eq!(published["serviceVersion"], env!("CARGO_PKG_VERSION"));
    for endpoint in collaboration_protocol::McpEndpoint::WITH_ROUTER_TOOLS {
        let name = serde_json::to_value(endpoint).expect("endpoint name");
        let name = name.as_str().expect("endpoint name string");
        assert!(
            published["mcp"][name]["url"].as_str().is_some_and(|url| {
                url.starts_with("http://127.0.0.1:") && url.ends_with(endpoint.path())
            }),
            "{published}"
        );
    }
    assert_eq!(published["nativeSchemaDigest"], native_digest.as_str());
    assert!(published.get("control").is_none(), "{published}");
    assert!(
        published.get("controlSchemaDigest").is_none(),
        "{published}"
    );
    assert_eq!(socket_mode, 0o600, "the API socket is owner-only");
    let client = client.expect("the CLIs' client reads the version 4 manifest");
    assert_eq!(client.identity().service_id, manifest.service_id);
    assert_eq!(client.identity().service_epoch, manifest.service_epoch);
}

#[tokio::test]
async fn the_cli_client_refuses_a_version_two_manifest_from_the_host_directory() {
    let root = tempfile::tempdir().expect("runtime root");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private runtime root");
    let runtime = CollaborationRuntime::start(runtime_inputs(root.path()))
        .await
        .expect("collaboration runtime");
    let manifest_path = root.path().join("service.json");
    let mut legacy: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest_path).expect("published manifest"))
            .expect("manifest JSON");
    let fields = legacy.as_object_mut().expect("manifest object");
    for field in ["api", "serviceVersion", "nativeSchemaDigest"] {
        fields.remove(field);
    }
    fields.insert("version".to_owned(), serde_json::json!(2));
    fields.insert(
        "control".to_owned(),
        serde_json::json!({"transport":"unixJsonLines","path":"control.sock"}),
    );
    fields.insert(
        "controlSchemaDigest".to_owned(),
        serde_json::json!(format!("sha256:{}", "a".repeat(64))),
    );
    std::fs::write(
        &manifest_path,
        serde_json::to_vec(&legacy).expect("legacy manifest"),
    )
    .expect("rewrite the manifest as version 2");

    let refused =
        collaboration_client::CollaborationClient::connect(root.path(), "legacy-proof", "1").await;
    runtime.shutdown().await.expect("runtime shutdown");

    let error = refused
        .err()
        .expect("a version 2 manifest is refused")
        .to_string();
    assert!(
        error.contains("unsupported service manifest version"),
        "{error}"
    );
}
