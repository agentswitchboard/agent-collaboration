use crate::{
    conversation_operation_recorder::AcceptingConversationRecorder,
    native_permission_echo::applied_router_sandbox,
    recording_scratch_scopes::{RecordingScratchScopes, ScratchScopeEvent},
};
use codex_acp_adapter::{
    AcpSchemaCatalog, AcpSessionBinding, CreateActorPolicy, RouterThreadGrant, RouterThreadServers,
    SessionSetupInputs, test_support::load_managed_session,
};
use codex_native_integration::{
    NativePayloadSchemas, NativeProtocolConnection, NativeSchemaBundle,
};
use collaboration_protocol::RouterAccess;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, protocol::Role},
};

fn schemas() -> Result<Arc<NativePayloadSchemas>, Box<dyn std::error::Error>> {
    let mut definitions = serde_json::Map::new();
    for op in [
        "ThreadRead",
        "ThreadFork",
        "ThreadResume",
        "ThreadStart",
        "ThreadLoadedList",
        "TurnStart",
        "TurnSteer",
        "TurnInterrupt",
    ] {
        definitions.insert(format!("{op}Params"), json!({"type":"object"}));
        definitions.insert(format!("{op}Response"), json!({"type":"object"}));
    }
    let doc = json!({"definitions":{"v2":definitions}});
    let bundle = NativeSchemaBundle::from_documents(BTreeMap::from([(
        "codex_app_server_protocol.schemas.json".to_owned(),
        serde_json::to_vec(&doc)?,
    )]))?;
    Ok(Arc::new(NativePayloadSchemas::from_bundle(&bundle)?))
}

#[tokio::test]
async fn another_connection_restores_the_created_profile_and_owns_its_lease() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let scope = "session-019f0000-0000-7000-8000-00000000aa01";
    let scratch = root
        .path()
        .canonicalize()
        .unwrap()
        .join("scratch")
        .join(scope);
    std::fs::create_dir_all(&scratch).unwrap();
    std::fs::set_permissions(&scratch, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cwd = "/work/project";
    let actor = json!({"endpoint":{"serviceId":"019f0000-0000-7000-8000-00000000aa02","endpointId":"codex-local"},"sessionId":"creator"});
    for (access, name) in [
        (RouterAccess::WorkspaceWrite, "workspace-write"),
        (RouterAccess::WriteRestricted, "write-restricted"),
    ] {
        let servers = RouterThreadServers {
            grant: Some(RouterThreadGrant {
                access,
                working_directory: cwd.into(),
                scratch_folder: scratch.clone(),
            }),
            servers: vec![],
            settings: Default::default(),
        };
        let mut original = Value::Null;
        for creating in [true, false] {
            let mut catalog = AcpSchemaCatalog::load().unwrap();
            let (client, server) = tokio::net::UnixStream::pair().unwrap();
            let scopes = Arc::new(RecordingScratchScopes::default());
            let inputs = SessionSetupInputs {
                actor_policy: CreateActorPolicy::LocalSessions,
                scratch_scopes: scopes.clone(),
                operation_id: None,
                recorder: Arc::new(AcceptingConversationRecorder),
                connection: NativeProtocolConnection::from_websocket(
                    WebSocketStream::from_raw_socket(client, Role::Client, None).await,
                ),
                schemas: schemas().unwrap(),
                generation: serde_json::from_value(
                    json!({"serviceEpoch":"019f0000-0000-7000-8000-00000000aa03","generation":1}),
                )
                .unwrap(),
                params: if creating {
                    json!({"cwd":cwd,"mcpServers":[],"_meta":{"codexRouter":{"model":"gpt-5.6-sol","effort":"medium","access":name,"scratchScope":scope,"scratchPath":scratch,"createdBy":actor,"approver":actor}}})
                } else {
                    json!({"sessionId":"new-thread","cwd":cwd,"mcpServers":[]})
                },
            };
            let peer = async {
                let mut wire = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
                let frame = wire.next().await.unwrap().unwrap();
                let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                assert_eq!(
                    request["method"],
                    if creating {
                        "thread/start"
                    } else {
                        "thread/resume"
                    }
                );
                let params = &request["params"];
                let profile = format!("router-{name}");
                assert_eq!(params["permissions"], profile);
                let config = &params["config"];
                let roots = &config[format!("permissions.{profile}.filesystem")];
                assert_eq!(roots[scratch.to_str().unwrap()], "write");
                let temp = config.get("shell_environment_policy.set.TMPDIR");
                if creating {
                    original = config.clone();
                } else {
                    assert_eq!(
                        roots,
                        &original[format!("permissions.{profile}.filesystem")]
                    );
                    assert_eq!(temp, original.get("shell_environment_policy.set.TMPDIR"));
                }
                if access == RouterAccess::WorkspaceWrite {
                    assert_eq!(temp, Some(&json!(scratch)));
                } else {
                    assert!(temp.is_none());
                }
                let sandbox = applied_router_sandbox(&request);
                wire.send(Message::Text(json!({"id":request["id"],"result":{"cwd":cwd,"model":"gpt-5.6-sol","approvalPolicy":"on-request","approvalsReviewer":"user","activePermissionProfile":{"id":profile,"extends":config[format!("permissions.{profile}.extends")]},"sandbox":sandbox,"thread":{"id":"new-thread","cwd":cwd,"status":{"type":"idle"},"turns":[]}}}).to_string().into())).await.unwrap();
            };
            let setup = async {
                if creating {
                    AcpSessionBinding::create(&mut catalog, inputs).await
                } else {
                    load_managed_session(&mut catalog, inputs, &servers).await
                }
            };
            let (binding, ()) = tokio::join!(setup, peer);
            let binding = binding.unwrap();
            assert!(binding.permission_differences().is_empty());
            assert_eq!(
                binding
                    .new_session_result()
                    .pointer("/_meta/codexRouter/permissionMode/access"),
                Some(&json!(access))
            );
            assert_eq!(
                scopes.events(),
                vec![ScratchScopeEvent::Opened(scratch.clone())]
            );
            drop(binding);
            assert_eq!(
                scopes.events(),
                vec![
                    ScratchScopeEvent::Opened(scratch.clone()),
                    ScratchScopeEvent::Closed(scratch.clone())
                ]
            );
        }
    }
}
