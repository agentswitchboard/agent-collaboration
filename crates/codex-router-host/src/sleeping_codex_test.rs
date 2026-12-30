//! Exercise the Host tiers on real unloaded threads with isolated state and a loopback model.
use super::*;
use crate::{
    composite_wake_delivery::tests::unrestricted_directory,
    push_delivery_test_support::mail_target_for,
};
use codex_native_integration::{
    NativeOperation, NativePayloadSchemas, NativeProtocolConnection as Connection,
    NativeSchemaBundle,
};
use collaboration_runtime::{
    EndpointDirectory, NativeControlBackend, NativeGenerationGate, UnmaterializedThreadHolder,
};
use serde_json::{Value, json};
use std::{
    path::Path,
    process::Stdio,
    sync::atomic::{AtomicUsize, Ordering},
};
use switchboard_message_system::approval_notice_driver::ApprovalNoticeDelivery as Answer;
use tokio::{
    process::{Child, Command},
    sync::Notify,
};

#[derive(Default)]
struct Loopback {
    calls: AtomicUsize,
    held: Notify,
    release: Notify,
}

impl Loopback {
    async fn respond(&self) -> String {
        let index = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if matches!(index, 5 | 7) {
            self.held.notify_one();
            self.release.notified().await;
        }
        let id = format!("resp_{index}");
        let item = json!({"type":"message","role":"assistant","id":format!("msg_{index}"),"status":"completed",
            "content":[{"type":"output_text","text":format!("answer-{index}")}]});
        [
            json!({"type":"response.created","response":{"id":id,"status":"in_progress","output":[]}}),
            json!({"type":"response.output_item.done","output_index":0,"item":item}),
            json!({"type":"response.completed","response":{"id":id,"status":"completed","output":[item],
                "usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2}}})
        ].iter().map(|event|format!("event: {}\ndata: {event}\n\n",event["type"].as_str().unwrap())).collect()
    }
}

fn command(root: &Path) -> Command {
    let mut child = Command::new("codex");
    child
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", root)
        .env("CODEX_HOME", root.join("home"))
        .env("CODEX_INTERNAL_APP_SERVER_REMOTE_CONTROL_DISABLED", "1")
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .kill_on_drop(true);
    child
}

struct Server {
    child: Child,
    client: Connection,
    route: Arc<CodexAppServerDeliveryRoute>,
    holder: Arc<UnmaterializedThreadHolder>,
}

impl Server {
    async fn start(root: &Path, schemas: Arc<NativePayloadSchemas>, index: u32) -> Self {
        let path = root.join(format!("server-{index}.sock"));
        let mut child = command(root)
            .args(["app-server", "--listen"])
            .arg(format!("unix://{}", path.display()))
            .spawn()
            .unwrap();
        let client = loop {
            assert!(
                child.try_wait().unwrap().is_none(),
                "isolated app-server exited"
            );
            if path.exists()
                && let Ok(client) = Connection::connect(&path).await
            {
                break client;
            }
            tokio::task::yield_now().await;
        };
        let endpoint = codex_endpoint();
        let generation = json!({"serviceEpoch":endpoint.service_id,"generation":index});
        let directory = EndpointDirectory::new(endpoint.service_id.clone());
        directory.publish(serde_json::from_value(json!({"endpoint":endpoint,"label":"isolated","availability":{"state":"available","observedAt":"2026-09-06T00:00:00Z"},"channels":[{"kind":"nativeCodex","transport":"unixWebSocket","path":"native.sock","schemaDigest":schemas.schema_digest(),"generation":generation}]})).unwrap()).unwrap();
        let gate = NativeGenerationGate::default();
        gate.activate(
            serde_json::from_value(generation).unwrap(),
            path,
            Some(schemas),
        )
        .unwrap();
        let holder = Arc::new(UnmaterializedThreadHolder::new());
        let route = Arc::new(CodexAppServerDeliveryRoute::new(
            endpoint.service_id.clone(),
            directory,
            NativeControlBackend {
                endpoint,
                gate,
                codex_home: root.join("home"),
            },
            holder.clone(),
        ));
        Self {
            child,
            client,
            route,
            holder,
        }
    }
    fn adapters(
        &self,
        rex: Option<RexServices>,
    ) -> (CodexAppServerNoticeAdapter, CodexAppServerWakeAdapter) {
        let create = || {
            CodexAppServerNoticeAdapter::new(
                Arc::new(GuardedCodexRoute {
                    route: self.route.clone(),
                    directory: unrestricted_directory(),
                    rex: rex.clone(),
                }),
                codex_endpoint(),
                MACHINE.parse().unwrap(),
                manual_clock(),
            )
        };
        (
            create(),
            CodexAppServerWakeAdapter {
                codex: create(),
                label: "Fixture".to_owned().try_into().unwrap(),
            },
        )
    }
    async fn history(&mut self, id: &str) -> Value {
        self.client
            .request("thread/read", json!({"threadId":id,"includeTurns":true}))
            .await
            .unwrap()["thread"]
            .clone()
    }
    async fn completed(&mut self, id: &str) {
        loop {
            let msg = self.client.next_message().await.unwrap();
            if msg["method"] == "turn/completed" && msg["params"]["threadId"] == id {
                assert_eq!(msg["params"]["turn"]["status"], "completed");
                return;
            }
        }
    }
}

async fn prepare(
    root: &Path,
    model: &Arc<Loopback>,
) -> (Arc<NativePayloadSchemas>, tokio::task::JoinHandle<()>) {
    use axum::{Router, http::header, routing::post};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let responses = model.clone();
    let app = Router::new().route(
        "/v1/responses",
        post(move || async move {
            (
                [(header::CONTENT_TYPE, "text/event-stream")],
                responses.respond().await,
            )
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    std::fs::create_dir(root.join("home")).unwrap();
    std::fs::write(
        root.join("home/config.toml"),
        format!(
            r#"
model="gpt-5.4"
model_provider="loopback"
approval_policy="on-request"
sandbox_mode="workspace-write"
[model_providers.loopback]
name="fixture"
base_url="http://{address}/v1"
wire_api="responses"
requires_openai_auth=false
supports_websockets=false
[projects.{root:?}]
trust_level="trusted"
"#
        ),
    )
    .unwrap();
    let out = root.join("export");
    std::fs::create_dir(&out).unwrap();
    assert!(
        command(root)
            .args([
                "app-server",
                "generate-json-schema",
                "--experimental",
                "--out"
            ])
            .arg(&out)
            .status()
            .await
            .unwrap()
            .success()
    );
    let bundle = NativeSchemaBundle::from_export_directory(&out).unwrap();
    let schemas = NativePayloadSchemas::from_bundle(&bundle).unwrap();
    assert!(schemas.supports_operation(NativeOperation::QueueAdd));
    (Arc::new(schemas), server)
}

#[tokio::test]
async fn sleeping_codex_real_wake_inbox_approval_writer_and_busy_queue() {
    let root = tempfile::tempdir().unwrap();
    let root_path = root.path().canonicalize().unwrap();
    let model = Arc::new(Loopback::default());
    let (schemas, server) = prepare(&root_path, &model).await;
    let mut owner = Server::start(&root_path, schemas.clone(), 1).await;
    let created = owner
        .client
        .request(
            "thread/start",
            json!({"cwd":root_path,"approvalPolicy":"untrusted","sandbox":"read-only"}),
        )
        .await
        .unwrap();
    let id = created["thread"]["id"].as_str().unwrap();
    let input = |text: &str| json!({"threadId":id,"input":[{"type":"text","text":text}]});
    owner
        .client
        .request("turn/start", input("bootstrap"))
        .await
        .unwrap();
    owner.completed(id).await;
    let mail = mail_target_for(MACHINE, id);
    let mut wake = wake_request(MessageDelivery::Queue, false);
    wake.target = mail.clone();
    let mut other = Server::start(&root_path, schemas.clone(), 2).await;
    assert_eq!(other.history(id).await["status"]["type"], "notLoaded");
    let target = SessionRef {
        endpoint: codex_endpoint(),
        session_id: id.to_owned().try_into().unwrap(),
    };
    let result = other
        .route
        .deliver_host_text(
            target,
            "must not arrive".to_owned().try_into().unwrap(),
            NativeMessageDelivery::Auto,
            SESSION.to_owned().try_into().unwrap(),
            SESSION.to_owned().try_into().unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        result.unsent_cause(),
        Some(UnsentCause::for_rejection(
            collaboration_protocol::DeliveryRejectionReason::LiveElsewhere
        ))
    );
    assert_eq!(
        other
            .client
            .request("thread/loaded/list", json!({}))
            .await
            .unwrap()["data"],
        json!([])
    );
    assert_eq!(
        owner.history(id).await["turns"].as_array().unwrap().len(),
        1
    );
    other.child.kill().await.unwrap();
    owner.child.kill().await.unwrap();
    for (index, needle) in [
        (3, "check the build"),
        (4, "message_inbox"),
        (5, "approval-id"),
    ] {
        let mut app = Server::start(&root_path, schemas.clone(), index).await;
        assert_eq!(app.history(id).await["status"]["type"], "notLoaded");
        if index == 3 {
            check_live_terminal(&mut app, &wake, id).await;
        }
        let (notice, wakes) = app.adapters(None);
        match index {
            3 => assert!(matches!(
                wakes.offer_wake(&wake).await,
                WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Accepted { .. }))
            )),
            4 => {
                let (claim, _authority) = claimed_notice(&manual_clock(), mail.clone());
                let run = notice.ready(&mail).await.unwrap();
                assert!(matches!(
                    run.offer(claim).await,
                    NoticeWriteOutcome::Written { .. }
                ));
            }
            _ => assert_eq!(
                notice.approval(&mail, needle.into()).await,
                Answer::Received
            ),
        }
        app.holder.drain_host_tasks().await;
        let history = app.history(id).await;
        let turns = history["turns"].as_array().unwrap();
        assert_eq!(turns.len(), index as usize - 1);
        assert_eq!(turns.last().unwrap()["status"], "completed");
        assert_eq!(
            turns
                .iter()
                .filter(|turn| turn.to_string().contains(needle))
                .count(),
            1
        );
        assert!(
            turns
                .last()
                .unwrap()
                .to_string()
                .contains(&format!("answer-{}", index - 1))
        );
        let settings = app
            .client
            .request("thread/resume", json!({"threadId":id}))
            .await
            .unwrap();
        assert_eq!(settings["approvalPolicy"], "untrusted");
        assert_eq!(
            settings["sandbox"],
            json!({"type":"readOnly","networkAccess":false})
        );
        if index == 5 {
            app.client
                .request("turn/start", input("hold queue"))
                .await
                .unwrap();
            model.held.notified().await;
            assert_eq!(app.history(id).await["status"]["type"], "active");
            wake.text = "after busy".to_owned().try_into().unwrap();
            assert!(matches!(
                wakes.offer_wake(&wake).await,
                WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Accepted { .. }))
            ));
            model.release.notify_one();
            app.completed(id).await;
            app.completed(id).await;
            let history = app.history(id).await;
            let turns = history["turns"].as_array().unwrap();
            assert_eq!(turns.len(), 6);
            assert_eq!(
                turns
                    .iter()
                    .filter(|t| t.to_string().contains("after busy"))
                    .count(),
                1
            );
            assert!(turns.last().unwrap().to_string().contains("after busy"));
            assert_eq!(model.calls.load(Ordering::SeqCst), 6);
        }
        app.child.kill().await.unwrap();
    }
    check_without_queue(&root_path, &model, &mut wake, id).await;
    server.abort();
}

async fn check_live_terminal(app: &mut Server, request: &WakeDeliveryRequest, id: &str) {
    use switchboard_rex_delivery::{
        binding_registry::RexBindingRegistry,
        domain::RexInteractiveHarness,
        registrar::{RexBindRequest, RexBindingRegistrar},
        test_support::FakeRex,
    };
    let fake = Arc::new(FakeRex::default());
    let services = || RexServices {
        registry: RexBindingRegistry::new(fake.clone()),
        delivery: fake.clone(),
        process: fake.clone(),
        admission: fake.clone(),
        open_chat: fake.clone(),
        clock: manual_clock(),
    };
    let registrar = RexBindingRegistrar {
        services: services(),
        enabled: true,
    };
    registrar
        .bind(RexBindRequest {
            session: request.target.clone(),
            harness: RexInteractiveHarness::Codex,
            server: "unix:///private/test.sock",
            block: "block:019f0000-0000-7000-8000-000000000001",
            peer_uid: 501,
            peer_pid: 41,
        })
        .await
        .unwrap();
    let (notice, wakes) = app.adapters(Some(services()));
    fake.state().failure = Some("load");
    assert_eq!(
        notice.ready(&request.target).await.err(),
        Some(NoticeDeferred::WaitingForSession)
    );
    assert_eq!(
        notice.approval(&request.target, "approval".into()).await,
        Answer::Failed
    );
    assert_eq!(
        wakes.offer_wake(request).await,
        WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Deferred))
    );
    fake.state().failure = None;
    assert_eq!(
        notice.ready(&request.target).await.err(),
        Some(NoticeDeferred::NotOpen)
    );
    assert_eq!(
        notice.approval(&request.target, "approval".into()).await,
        Answer::NotHere
    );
    assert_eq!(wakes.offer_wake(request).await, WakeTierOutcome::NotMine);
    assert_eq!(app.history(id).await["status"]["type"], "notLoaded");
}

fn without_queue() -> Arc<NativePayloadSchemas> {
    let mut v2 = serde_json::Map::new();
    for name in [
        "ThreadRead",
        "ThreadResume",
        "ThreadStart",
        "ThreadLoadedList",
        "TurnStart",
        "TurnSteer",
        "TurnInterrupt",
        "ThreadTurnsList",
    ] {
        for suffix in ["Params", "Response"] {
            v2.insert(format!("{name}{suffix}"), json!({"type":"object"}));
        }
    }
    let schema = json!({"definitions":{"v2":v2,"ServerRequest":{"type":"object"},"ServerNotification":{"type":"object"}}});
    let bundle = NativeSchemaBundle::from_documents(std::collections::BTreeMap::from([(
        "codex_app_server_protocol.schemas.json".into(),
        serde_json::to_vec(&schema).unwrap(),
    )]))
    .unwrap();
    let schemas = NativePayloadSchemas::from_bundle(&bundle).unwrap();
    assert!(!schemas.supports_operation(NativeOperation::QueueAdd));
    Arc::new(schemas)
}

async fn check_without_queue(
    root: &Path,
    model: &Loopback,
    wake: &mut WakeDeliveryRequest,
    id: &str,
) {
    let mut app = Server::start(root, without_queue(), 6).await;
    assert_eq!(app.history(id).await["status"]["type"], "notLoaded");
    let (notice, wakes) = app.adapters(None);
    let signal = app.route.wake_rescan();
    wake.text = "hold unsupported".to_owned().try_into().unwrap();
    assert!(matches!(
        wakes.offer_wake(wake).await,
        WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Accepted { .. }))
    ));
    model.held.notified().await;
    wake.text = "reoffer unsupported".to_owned().try_into().unwrap();
    assert_eq!(
        wakes.offer_wake(wake).await,
        WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Deferred))
    );
    model.release.notify_one();
    signal.notified().await;
    assert!(matches!(
        wakes.offer_wake(wake).await,
        WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Accepted { .. }))
    ));
    app.holder.drain_host_tasks().await;
    let history = app.history(id).await;
    let turns = history["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 8);
    assert_eq!(
        turns
            .iter()
            .filter(|turn| turn.to_string().contains("reoffer unsupported"))
            .count(),
        1
    );
    assert!(
        turns
            .last()
            .unwrap()
            .to_string()
            .contains("reoffer unsupported")
    );
    app.client
        .request("thread/archive", json!({"threadId":id}))
        .await
        .unwrap();
    assert_eq!(
        notice.ready(&wake.target).await.err(),
        Some(NoticeDeferred::NotOpen)
    );
    assert_eq!(
        notice.approval(&wake.target, "approval".into()).await,
        Answer::NotHere
    );
    assert_eq!(
        wakes.offer_wake(wake).await,
        WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Refused(
            MessageRefusal::SessionClosed
        )))
    );
    assert_eq!(app.history(id).await["status"]["type"], "notLoaded");
    assert_eq!(model.calls.load(Ordering::SeqCst), 8);
    app.child.kill().await.unwrap();
}
