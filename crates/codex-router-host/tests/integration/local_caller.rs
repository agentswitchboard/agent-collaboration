//! A real Host listener and its production Mac process inspector, in one test process.
use codex_router_host::{CollaborationRuntime, CollaborationRuntimeInputs};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

#[tokio::test]
async fn bearerless_call_logs_this_running_program_and_still_answers() {
    switchboard_outbound_tls::install_post_quantum_tls_provider().unwrap();
    let root = tempfile::tempdir().unwrap();
    let directory = root.path();
    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    let log = directory.join("events");
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_writer(Arc::new(std::fs::File::create(&log).unwrap()))
        .finish();
    let _scope = tracing::subscriber::set_default(subscriber);
    let runtime = CollaborationRuntime::start_with_test_clock(
        CollaborationRuntimeInputs {
            directory: directory.to_owned(),
            codex_home: directory.to_owned(),
            backend_socket: directory.join("backend.sock"),
            mcp_stdio_bridge: None,
            mcp_bind: ([127, 0, 0, 1], 0).into(),
            native_schema: None,
            peer_registry_directory: Some(directory.join("sessions")),
            remote_control_server_name: None,
            owner_human_id: None,
        },
        crate::provider_test_clock(),
    )
    .await
    .unwrap();
    let manifest: collaboration_protocol::ServiceManifest =
        serde_json::from_slice(&std::fs::read(directory.join("service.json")).unwrap()).unwrap();
    let call = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "endpoints_list", "arguments": {}}
    });
    let response = reqwest::Client::new()
        .post(manifest.mcp.session.url)
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2025-11-25")
        .json(&call)
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body: Value = response.json().await.unwrap();
    runtime.shutdown().await.unwrap();
    assert_eq!(status, reqwest::StatusCode::OK);
    assert!(
        body.get("result").is_some() && body["result"]["isError"] != true,
        "{body}"
    );
    let events = std::fs::read_to_string(log).unwrap();
    for target in ["local_caller_signature", "local_caller_observation"] {
        assert!(
            events.lines().any(|line| line.contains(target)
                && line.contains(&format!("caller_pid={}", std::process::id()))
                && line.contains("signature_cdhash=")),
            "{events}"
        );
    }
    assert!(
        events.contains("endpoints_list") && events.contains("UnrecognizedProgram"),
        "{events}"
    );
}
