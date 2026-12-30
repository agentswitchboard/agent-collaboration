use super::*;
use codex_acp_adapter::{CodexSessionAccess, RouterThreadServers};
use collaboration_protocol::{
    ConversationOperationFailure, ConversationOperationFailureKind, OperationId,
};
use futures_util::{SinkExt, StreamExt, future::BoxFuture};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, protocol::Role},
};

struct ManagedThread;
impl CodexSessionAccess for ManagedThread {
    fn refuse_unproven(&self, _: OperationId) -> ConversationOperationFailure {
        panic!("unexpected create")
    }
    fn require_open<'a>(
        &'a self,
        _: &'a str,
    ) -> BoxFuture<'a, Result<(), ConversationOperationFailureKind>> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn restore<'a>(&'a self, thread: &'a str) -> BoxFuture<'a, std::io::Result<()>> {
        assert_eq!(thread, "managed");
        Box::pin(std::future::ready(Ok(())))
    }
    fn thread_servers<'a>(
        &'a self,
        thread: &'a str,
    ) -> BoxFuture<'a, std::io::Result<Option<RouterThreadServers>>> {
        assert_eq!(thread, "managed");
        Box::pin(std::future::ready(Ok(Some(RouterThreadServers {
            grant: Some(codex_acp_adapter::RouterThreadGrant {
                access: collaboration_protocol::RouterAccess::WriteRestricted,
                working_directory: "/work".into(),
                scratch_folder: "/scratch/thread".into(),
            }),
            servers: vec![],
            settings: Default::default(),
        }))))
    }
}

fn test_schemas() -> NativePayloadSchemas {
    let mut definitions = serde_json::Map::new();
    for name in [
        "ThreadStart",
        "ThreadRead",
        "ThreadResume",
        "ThreadLoadedList",
        "TurnStart",
        "TurnSteer",
        "TurnInterrupt",
        "ThreadTurnsList",
        "ThreadApproveGuardianDeniedAction",
    ] {
        for suffix in ["Params", "Response"] {
            definitions.insert(format!("{name}{suffix}"), json!({"type":"object"}));
        }
    }
    let doc = json!({"definitions":{"v2":definitions}});
    let bundle = codex_native_integration::NativeSchemaBundle::from_documents(
        std::collections::BTreeMap::from([(
            "codex_app_server_protocol.schemas.json".to_owned(),
            serde_json::to_vec(&doc).unwrap(),
        )]),
    )
    .unwrap();
    NativePayloadSchemas::from_bundle(&bundle).unwrap()
}

#[tokio::test]
async fn approval_precedes_one_nudge_and_only_a_confirmed_end_allows_start_after_steer() {
    for (initial, reject, after, expected) in [
        ("idle", false, "idle", Some("new")),
        ("notLoaded", false, "idle", Some("new")),
        ("active", false, "active", None),
        ("active", true, "idle", Some("new")),
        ("active", true, "active", None),
    ] {
        let holder = UnmaterializedThreadHolder::with_managed_access(Arc::new(ManagedThread));
        let clock = router_clock::ManualClock::new("2030-01-01T10:00:00Z".parse().unwrap());
        let schemas = test_schemas();
        let command = GuardianApprovalCommand {
            generation: serde_json::from_value(
                json!({"serviceEpoch":"01960000-0000-7000-8000-000000000003","generation":1}),
            )
            .unwrap(),
            thread_id: "managed".into(),
            turn_id: "old".into(),
            review_id: "review".into(),
            action_summary: "file edit".into(),
            event: json!({"id":"review","status":"denied"}),
        };
        let (client, server) = tokio::net::UnixStream::pair().unwrap();
        let mut connection = Connection::from_websocket(
            WebSocketStream::from_raw_socket(client, Role::Client, None).await,
        );
        let mut delivery = GuardianDelivery {
            holder: &holder,
            clock: &clock,
            command: &command,
            schemas: &schemas,
            connection: &mut connection,
        };
        let peer = async {
            let mut wire = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
            let mut methods = vec!["thread/read"];
            if initial != "active" {
                methods.push("thread/resume");
            }
            methods.extend(["thread/approveGuardianDeniedAction", "thread/read"]);
            if initial == "active" {
                methods.extend(["thread/turns/list", "turn/steer"]);
                if reject {
                    methods.push("thread/read");
                }
                if expected.is_some() {
                    methods.push("thread/resume");
                }
            }
            if expected.is_some() {
                methods.push("turn/start");
            }
            let mut state = initial;
            for method in methods {
                let frame = wire.next().await.unwrap().unwrap();
                let req: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                assert_eq!(req["method"], method);
                let params = &req["params"];
                assert_eq!(params["threadId"], "managed");
                let mut reply = json!({"id":req["id"]});
                let result = match method {
                    "thread/read" => json!({"thread":{"id":"managed","status":{"type":state}}}),
                    "thread/resume" => {
                        assert_eq!(params["permissions"], "router-write-restricted");
                        assert_eq!(params["approvalsReviewer"], "auto_review");
                        state = "idle";
                        json!({"thread":{"id":"managed","status":{"type":state}}})
                    }
                    "thread/approveGuardianDeniedAction" => {
                        assert_eq!(params["event"], command.event);
                        json!({})
                    }
                    "thread/turns/list" => json!({"data":[{"id":"running","status":"inProgress"}]}),
                    "turn/steer" => {
                        assert_eq!(params["expectedTurnId"], "running");
                        if reject {
                            state = after;
                            reply["error"] = json!({"code":-32600,"message":"turn ended"});
                        }
                        json!({"turnId":"running"})
                    }
                    "turn/start" => {
                        assert_eq!(params["approvalsReviewer"], "auto_review");
                        assert!(
                            params["input"][0]["text"]
                                .as_str()
                                .unwrap()
                                .contains("file edit")
                        );
                        json!({"turn":{"id":"new"}})
                    }
                    _ => panic!("unexpected method {method}"),
                };
                if reply.get("error").is_none() {
                    reply["result"] = result;
                }
                wire.send(Message::text(reply.to_string())).await.unwrap();
            }
        };
        let (outcome, ()) = tokio::join!(delivery.submit(), peer);
        if reject && after == "active" {
            assert!(matches!(outcome, Err(("steer race", _))));
        } else {
            assert_eq!(outcome.unwrap().as_deref(), expected);
        }
    }
}
