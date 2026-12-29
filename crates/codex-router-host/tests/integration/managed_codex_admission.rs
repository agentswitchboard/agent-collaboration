//! Auth-enforcing Hosts must never let an unavailable registration store enable raw creation.
use codex_acp_adapter::{read_acp_frame, write_acp_frame};
use codex_router_host::{CollaborationRuntime, CollaborationRuntimeInputs};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
};

#[tokio::test]
async fn unavailable_provider_store_refuses_codex_creates_on_control_and_raw_acp() {
    let root = collaboration_central_tokio::test_support::socket_root().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let store = root.path().join("provider-operations.sqlite");
    std::fs::create_dir(&store).unwrap();
    let runtime = CollaborationRuntime::start_with_external_providers_and_policy(
        CollaborationRuntimeInputs {
            directory: root.path().to_owned(),
            codex_home: root.path().to_owned(),
            backend_socket: root.path().join("backend.sock"),
            mcp_bind: ([127, 0, 0, 1], 0).into(),
            mcp_stdio_bridge: None,
            native_schema: None,
            peer_registry_directory: None,
            remote_control_server_name: None,
            owner_human_id: None,
        },
        Vec::new(),
        crate::operator_client::test_own_program_policy(),
    )
    .await
    .unwrap();
    assert!(store.is_dir());
    let operation = "019c0000-0000-7000-8000-00000000d101";
    let endpoint = json!({"serviceId":runtime.service_id(), "endpointId":"codex-local"});
    let actor = json!({"endpoint":endpoint, "sessionId":"claimed-parent"});
    let create = json!({"operationId":operation, "endpoint":endpoint, "workingDirectory":root.path(),
        "access":"workspace-write", "createdBy":actor, "model":"fixture-model", "effort":"high"});
    for (tool, args) in [
        ("conversation_create", create.clone()),
        (
            "conversation_create_and_prompt",
            json!({"create":create, "message":{"kind":"humanUser","text":"hello"}}),
        ),
    ] {
        let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}}).to_string();
        let mut api = UnixStream::connect(root.path().join("control.sock"))
            .await
            .unwrap();
        let request = format!(
            "POST /mcp/session HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        api.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        api.read_to_string(&mut response).await.unwrap();
        let (head, payload) = response.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let reply: Value = serde_json::from_str(payload).unwrap();
        let detail = &reply["result"]["structuredContent"];
        assert_eq!(detail["kind"], "authenticationRequired", "{reply}");
        assert_eq!(detail["effect"], "none");
        assert_eq!(detail["operationId"], operation);
    }

    let stream = UnixStream::connect(root.path().join("codex-acp.sock"))
        .await
        .unwrap();
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader);
    write_acp_frame(
        &mut writer,
        &json!({"jsonrpc":"2.0","id":1,"method":"initialize",
        "params":{"protocolVersion":1,"clientCapabilities":{}}}),
    )
    .await
    .unwrap();
    let hello = read_acp_frame(&mut reader).await.unwrap().unwrap();
    assert_eq!(hello["result"]["protocolVersion"], 1, "{hello}");
    for (id, fork) in [(2, None), (3, Some("existing-thread"))] {
        let mut metadata = json!({"operationId":operation,"createdBy":actor,"approver":actor});
        if let Some(source) = fork {
            metadata["forkThreadId"] = json!(source);
        }
        write_acp_frame(
            &mut writer,
            &json!({"jsonrpc":"2.0","id":id,"method":"session/new",
            "params":{"cwd":root.path(),"mcpServers":[],"_meta":{"codexRouter":metadata}}}),
        )
        .await
        .unwrap();
        let reply = read_acp_frame(&mut reader).await.unwrap().unwrap();
        assert_eq!(
            reply["error"]["data"]["kind"], "authenticationRequired",
            "{reply}"
        );
        assert_eq!(reply["error"]["data"]["effect"], "none");
    }
    drop(writer);
    drop(reader);
    runtime.shutdown().await.unwrap();
}
