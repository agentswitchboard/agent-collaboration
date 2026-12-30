// The provider store is populated before the new reader or the session owner exists.
use super::compose_provider_startup;
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    EndpointRef, ProviderIdentity, ProviderRequestedPolicy, ProviderTransport, RouterAccess,
    SessionRef,
};
use futures_util::{SinkExt, StreamExt};
use provider_session_machines::session_owner::{RestoreDisposition, SessionOwnerReply};
use serde_json::{Value, json};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{path::Path, sync::Arc};
use switchboard_session_events::{SessionLogWriter, session_log_key};
use switchboard_session_log::{ItemCut, PlaceWindow, SessionLogKey};
use switchboard_session_store::ProviderOperationStore;
use tokio::{
    net::{UnixListener, UnixStream},
    sync::Mutex,
};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

pub(crate) const THREAD: &str = "019f0000-0000-7000-8000-00000000ce01";
const TURN: &str = "019f0000-0000-7000-8000-00000000ce02";
const SERVICE: &str = "019f0000-0000-7000-8000-00000000ce03";

async fn seed_previous_release(path: &Path, dir: &Path) {
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    let all = sqlx::migrate!("../switchboard-session-store/migrations");
    sqlx::migrate::Migrator::with_migrations(
        all.iter()
            .filter(|m| m.version <= 20261229000001)
            .cloned()
            .collect(),
    )
    .run(&mut db)
    .await
    .unwrap();
    let actor =
        serde_json::to_string(&ProviderIdentity::try_human("mac-owner".into()).unwrap()).unwrap();
    let policy = serde_json::to_string(&ProviderRequestedPolicy {
        access: RouterAccess::WorkspaceWrite,
    })
    .unwrap();
    sqlx::query("INSERT INTO provider_session_records(target_service_id,target_endpoint_id,target_session_id,working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms,requested_mode) VALUES (?,'codex-local',?,?,?,?,?,1,'auto')")
        .bind(SERVICE).bind(THREAD).bind(dir.to_str().unwrap()).bind(policy).bind(&actor).bind(&actor).execute(&mut db).await.unwrap();
    db.close().await.unwrap();
}

pub(crate) struct Peer(WebSocketStream<UnixStream>);
impl Peer {
    async fn receive(&mut self) -> Value {
        let frame = self.0.next().await.unwrap().unwrap();
        serde_json::from_str(frame.to_text().unwrap()).unwrap()
    }
    async fn read(&mut self, method: &str) -> Value {
        let frame = self.0.next().await.unwrap().unwrap();
        let call: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
        assert_eq!(call["method"], method);
        call
    }
    async fn send(&mut self, frame: Value) {
        self.0
            .send(Message::Text(frame.to_string().into()))
            .await
            .unwrap();
    }
    async fn answer(&mut self, method: &str, result: Value) {
        let call = self.read(method).await;
        self.send(json!({"id":call["id"],"result": result})).await;
    }
    async fn catalogue(&mut self) {
        self.answer("model/list",json!({"data":[{"id":"fixture","model":"fixture","description":"Fixture","hidden":false,
         "displayName":"Fixture","isDefault":true,
        "inputModalities":["text","image"],"defaultReasoningEffort":"low",
        "supportedReasoningEfforts":[{"reasoningEffort":"low","description":"Low"},
                                      {"reasoningEffort":"high","description":"High"}]}],"nextCursor":null})).await;
        self.answer(
            "collaborationMode/list",
            json!({"data":[{"mode":"default","name":"Default"},{"mode":"plan","name":"Plan"}]}),
        )
        .await;
    }
    async fn accept(listener: &UnixListener, locked: bool) -> Self {
        let mut peer = Self(
            tokio_tungstenite::accept_async(listener.accept().await.unwrap().0)
                .await
                .unwrap(),
        );
        peer.answer("initialize", json!({})).await;
        peer.read("initialized").await;
        peer.catalogue().await;
        let resume = peer.read("thread/resume").await;
        assert_eq!(resume["params"]["threadId"], THREAD);
        assert_eq!(resume["params"]["sandbox"], "workspace-write");
        assert_eq!(resume["params"]["approvalPolicy"], "on-request");
        if locked {
            peer.send(json!({"id":resume["id"],"error":{"code":-32600,"message":"already has an active writer"}})).await;
            peer.answer(
                "thread/read",
                json!({"thread":{"id":THREAD,"status":{"type":"notLoaded"}}}),
            )
            .await;
        } else {
            peer.send(json!({"id":resume["id"],"result":{"thread":{"id":THREAD}}}))
                .await;
        }
        peer.answer(
            "thread/turns/list",
            json!({"data":[{"id":TURN,"status":"completed"}],"nextCursor":null}),
        )
        .await;
        peer.answer("thread/items/list",json!({"data":[{"turnId":TURN,"item":{"id":"answer","type":"agentMessage","text":"previous answer"}}],"nextCursor":"prior"})).await;
        peer.answer("thread/items/list",json!({"data":[{"turnId":TURN,"item":{"id":"question","type":"userMessage","content":[{"text":"previous question"}]}}],"nextCursor":null})).await;
        if !locked {
            peer.answer("account/read", json!({"account":null})).await;
            peer.answer("skills/list", json!({"data":[]})).await;
        }
        peer
    }
}

pub(crate) struct Host {
    pub(crate) directory: collaboration_runtime::EndpointDirectory,
    _root: tempfile::TempDir,
    pub(crate) publication: crate::BackendPublication,
    pub(crate) supervisor: Arc<crate::ExternalProviderSupervisor>,
    pub(crate) target: SessionRef,
    pub(crate) listener: Arc<UnixListener>,
    log: Arc<SessionLogWriter>,
    key: SessionLogKey,
    pub(crate) clock: Arc<router_clock::ManualClock>,
}

impl Host {
    pub(crate) async fn open() -> Self {
        Self::starting(false).await
    }
    async fn starting(stale: bool) -> Self {
        Self::with_clock(
            stale,
            crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
        )
        .await
    }
    pub(crate) async fn with_clock(stale: bool, clock: Arc<router_clock::ManualClock>) -> Self {
        let root = tempfile::tempdir_in("/tmp").unwrap();
        seed_previous_release(&root.path().join("provider-operations.sqlite"), root.path()).await;
        Self::boot(root, stale, clock, "app.sock").await
    }

    async fn boot(
        root: tempfile::TempDir,
        stale: bool,
        clock: Arc<router_clock::ManualClock>,
        name: &str,
    ) -> Self {
        let socket = root.path().join(name);
        let listener = UnixListener::bind(&socket).unwrap();
        let path = root.path().join("provider-operations.sqlite");
        let mut store = ProviderOperationStore::open(&path).await.unwrap();
        let endpoint: EndpointRef =
            serde_json::from_value(json!({"serviceId":SERVICE,"endpointId":"codex-local"}))
                .unwrap();
        let target = SessionRef {
            endpoint: endpoint.clone(),
            session_id: THREAD.to_owned().try_into().unwrap(),
        };
        let saved = store.session_record(&target).await.unwrap().unwrap();
        assert_eq!(saved.resume.requested_mode.as_deref(), Some("auto"));
        assert!(saved.resume.requested_model.is_none() && saved.resume.requested_effort.is_none());
        let log_path = root.path().join("session-log.sqlite");
        if stale {
            paired_client::seed_interrupted_approval(&log_path, &target, clock.clone()).await;
        }
        let log = SessionLogWriter::open_running_for_test(&log_path, clock.clone())
            .await
            .unwrap();
        let service = endpoint.service_id.clone();
        let directory = collaboration_runtime::EndpointDirectory::new(service.clone());
        let mut publication = crate::BackendPublication::new(
            directory.clone(),
            endpoint.clone(),
            service.clone(),
            socket,
        )
        .unwrap();
        publication
            .ready(
                "2026-12-30T00:00:00Z".to_owned().try_into().unwrap(),
                None,
                None,
            )
            .unwrap();
        let startup = compose_provider_startup(
            Some((endpoint.clone(), publication.admission_gate())),
            vec![],
            None,
            None,
            log.clone(),
            Some(Arc::new(Mutex::new(store))),
            &service,
            &service,
            &[acp_client_runtime::McpHttpServer::new(
                "router",
                "http://127.0.0.1:8080/mcp",
            )],
            None,
            Arc::new(collaboration_service::SessionMcpTokenRegistry::new()),
            clock.clone(),
        )
        .await
        .unwrap();
        assert!(startup.endpoints.is_empty());
        assert_eq!(directory.inventory().unwrap().endpoints.len(), 1);
        let supervisor = startup.supervisor.unwrap();
        assert!(supervisor.live_binding(&target).is_none());
        assert_eq!(
            supervisor.binding(&endpoint).unwrap().transport,
            ProviderTransport::LocalProtocol
        );
        let key = session_log_key(&ProviderIdentity::session_to_board(&target).unwrap());
        Self {
            _root: root,
            publication,
            directory,
            supervisor,
            target,
            listener: Arc::new(listener),
            log,
            key,
            clock,
        }
    }
    pub(crate) async fn restore(&self, locked: bool, attempt: u128) -> Peer {
        let owner = self.supervisor.session_owner_for(&self.target).unwrap();
        let (result, peer) = tokio::join!(
            async {
                owner
                    .restore_for_delivery(uuid::Uuid::from_u128(
                        0x019f0000000070008000000000010000 | attempt,
                    ))
                    .await
                    .unwrap()
            },
            Peer::accept(&self.listener, locked)
        );
        let SessionOwnerReply::RestoreFinished(result) = result.reply else {
            panic!("missing restore result")
        };
        assert_eq!(
            matches!(result.disposition, RestoreDisposition::Restored { .. }),
            !locked
        );
        assert_eq!(
            self.supervisor
                .has_live_owner(&self.target.endpoint, THREAD),
            !locked
        );
        assert_eq!(
            self.supervisor.live_binding(&self.target).is_some(),
            !locked
        );
        peer
    }
    async fn saved(&self, count: u64) -> Vec<String> {
        let mut stream = self.log.subscribe_live(&self.key).unwrap();
        loop {
            if let Some(head) = self.log.head(&self.key).await.unwrap()
                && head.last_item_place >= count
            {
                let items = self
                    .log
                    .items_as_of(
                        &head.history_id,
                        ItemCut {
                            event_number: head.newest_event_number,
                            last_item_place: head.last_item_place,
                        },
                        PlaceWindow::Newer {
                            after: 0,
                            limit: 32,
                        },
                    )
                    .await
                    .unwrap();
                return items
                    .iter()
                    .map(|row| format!("{:?}", row.item.body))
                    .collect();
            }
            stream.changes.recv().await.unwrap();
        }
    }
}

#[tokio::test]
async fn external_writer_backfills_once_and_stays_unloaded() {
    let host = Host::open().await;
    for attempt in [1, 2] {
        let _peer = host.restore(true, attempt).await;
        let items = host.saved(3).await;
        assert_eq!(items.len(), 3);
        assert!(items.first().unwrap().contains("previous question"));
        assert!(items.get(1).unwrap().contains("previous answer"));
        assert!(
            items
                .last()
                .unwrap()
                .contains("history is read-only until that terminal exits")
        );
    }
    host.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn saved_auto_replays_then_records_a_paired_turn() {
    let (root, clock, first) = {
        let host = Host::open().await;
        let _initial = host.restore(false, 1).await;
        let first = host.saved(2).await;
        host.supervisor.shutdown().await.unwrap();
        (host._root, host.clock, first)
    };
    let host = Host::boot(root, false, clock, "second.sock").await;
    let mut peer = host.restore(false, 2).await;
    let items = host.saved(2).await;
    assert_eq!(items, first);
    assert_eq!(items.len(), 2);
    assert!(items.first().unwrap().contains("previous question"));
    assert!(items.last().unwrap().contains("previous answer"));
    let next = "019f0000-0000-7000-8000-00000000ce04";
    let owner = host.supervisor.session_owner_for(&host.target).unwrap();
    let mut snapshots = owner.snapshots();
    peer.send(json!({"method":"turn/started","params":{"threadId":THREAD,"turn":{"id":next,"status":"inProgress","items":[]}}})).await;
    snapshots
        .wait_for(|s| s.unattributed_running)
        .await
        .unwrap();
    assert_no_queues(&host).await;
    for item in [
        json!({"type":"userMessage","id":"terminal-input","content":[{"text":"terminal question"}]}),
        json!({"type":"agentMessage","id":"terminal-output","text":"terminal answer"}),
    ] {
        peer.send(json!({"method":"item/completed","params":{"threadId":THREAD,"turnId":next,"item":item}})).await;
    }
    peer.send(json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":next,"status":"completed","items":[]}}})).await;
    snapshots
        .wait_for(|s| !s.unattributed_running)
        .await
        .unwrap();
    let items = host.saved(4).await;
    assert_eq!(items.len(), 4);
    assert!(items.get(2).unwrap().contains("terminal question"));
    assert!(items.last().unwrap().contains("terminal answer"));
    let parent = host.target.clone();
    let mut store =
        ProviderOperationStore::open(&host._root.path().join("provider-operations.sqlite"))
            .await
            .unwrap();
    let mut record = store.session_record(&parent).await.unwrap().unwrap();
    let view = host
        .supervisor
        .client_capabilities(record.clone(), true, true, true)
        .await
        .unwrap();
    use switchboard_session_payloads::session_client::{
        ActionAvailability, ClientSetting, SettingReason,
    };
    for action in [
        view.can.fork,
        view.can.compact,
        view.can.change_settings,
        view.can.attach,
    ] {
        assert!(matches!(action, ActionAvailability::Yes(_)));
    }
    assert!(view.attachments.measured);
    assert_eq!(view.attachments.media_types.len(), 4);
    assert!(
        view.attachments
            .media_types
            .iter()
            .all(|mime| mime.starts_with("image/"))
    );
    record.resume.requested_mode = None;
    assert_eq!(
        host.supervisor
            .bounded_fork_record(record)
            .unwrap()
            .resume
            .requested_mode
            .as_deref(),
        Some("default")
    );
    let actor = ProviderIdentity::try_human("mac-owner".into()).unwrap();
    let unauthorized = host
        .supervisor
        .change_client_setting(
            parent.clone(),
            actor.clone(),
            ClientSetting::Effort,
            "high".into(),
            Some("fixture".into()),
        )
        .await
        .unwrap_err();
    assert_eq!(unauthorized.reason, SettingReason::NeedsApproval);
    host.supervisor
        .set_owner_human_id("mac-owner".to_owned().try_into().unwrap());
    let rejected = host
        .supervisor
        .change_client_setting(
            parent.clone(),
            actor.clone(),
            ClientSetting::Effort,
            "not-an-effort".into(),
            Some("fixture".into()),
        )
        .await
        .unwrap_err();
    assert_eq!(rejected.reason, SettingReason::NotOffered);
    let settings = host
        .supervisor
        .change_client_setting(
            parent.clone(),
            actor.clone(),
            ClientSetting::Effort,
            "high".into(),
            Some("fixture".into()),
        )
        .await
        .unwrap();
    assert_eq!(settings.effort.as_deref(), Some("high"));
    let settings = host
        .supervisor
        .change_client_setting(parent, actor, ClientSetting::Mode, "plan".into(), None)
        .await
        .unwrap();
    assert_eq!(settings.mode.as_deref(), Some("plan"));
    app_follow_up(&host, &mut peer).await;
    host.supervisor.shutdown().await.unwrap();
}

#[path = "codex_paired_client.rs"]
mod paired_client;

async fn assert_no_queues(host: &Host) {
    use crate::external_provider_supervisor::{ProviderPromptContentsRequest, SessionQueuePlan};
    use collaboration_protocol::{ConversationOperationFailureKind, MessageDelivery, OperationId};
    let owner = host.supervisor.session_owner_for(&host.target).unwrap();
    assert!(
        host.supervisor
            .schedule_targets(host.target.session_id.clone())
            .next()
            .is_none()
    );
    assert!(
        host.supervisor
            .session_snapshots_for_id(host.target.session_id.clone())
            .next()
            .is_none()
    );
    let agent = host
        .supervisor
        .client_start_agents()
        .into_iter()
        .find(|agent| agent.endpoint.endpoint_id == "codex-local")
        .unwrap();
    assert_eq!(
        agent.catalogue,
        switchboard_session_payloads::session_client::Catalogue::LastSeen
    );
    let model = agent.models.iter().find(|m| m.id == "fixture").unwrap();
    assert_eq!(model.efforts, ["low", "high"]);
    assert!(
        agent
            .modes
            .iter()
            .any(|m| m.id == "plan" && !m.requires_full_access_approval)
    );
    let snapshots = owner.snapshots();
    let snapshot = snapshots.borrow().clone();
    let provider_session_machines::session_lifecycle_machine::SessionLifecycle::Live { generation } =
        snapshot.lifecycle
    else {
        panic!("not live")
    };
    let run = switchboard_harness_contracts::TransportRun {
        generation,
        incarnation: snapshot.owner.incarnation,
    };
    let actor = ProviderIdentity::try_human("mac-owner".into()).unwrap();
    for (operation, mode) in [
        (
            "019f0000-0000-7000-8000-00000000cf11",
            Some(MessageDelivery::Queue),
        ),
        ("019f0000-0000-7000-8000-00000000cf12", None),
        (
            "019f0000-0000-7000-8000-00000000cf13",
            Some(MessageDelivery::Auto),
        ),
    ] {
        let input = ProviderPromptContentsRequest::from_prepared_push(
            OperationId::try_from(operation.to_owned()).unwrap(),
            session_event_model::InputId::new(operation).unwrap(),
            host.target.clone(),
            actor.clone(),
            actor.clone(),
            &"must not queue".to_owned().try_into().unwrap(),
        )
        .unwrap();
        let result = match mode {
            Some(mode) => host.supervisor.submit_owned_delivery(input, mode).await,
            None => {
                host.supervisor
                    .submit_queued_on_run(input, SessionQueuePlan::OnRun(run))
                    .await
            }
        };
        let refusal = result.unwrap_err();
        assert_eq!(
            refusal.kind,
            ConversationOperationFailureKind::UnsupportedCapability
        );
        let detail = String::from(refusal.message);
        assert!(detail.contains("Steer") && detail.contains("wait"));
        assert!(snapshots.borrow().queue.is_empty());
    }
}

async fn app_follow_up(host: &Host, peer: &mut Peer) {
    use collaboration_protocol::{
        ConversationOperationSettlement, ConversationOperationWaitOutput,
        ConversationOperationWaitRequest, ConversationPromptRequest, MessageContent,
        MessageDelivery, OperationId,
    };
    let actor = ProviderIdentity::try_human("mac-owner".into()).unwrap();
    let operation_id =
        OperationId::try_from("019f0000-0000-7000-8000-00000000cf14".to_owned()).unwrap();
    let prompt = host.supervisor.prompt(ConversationPromptRequest {
        operation_id: operation_id.clone(),
        target: host.target.clone(),
        generation: None,
        requested_by: actor.clone(),
        approver: actor,
        delivery: MessageDelivery::Auto,
        input_id: None,
        prompt: MessageContent::HumanUser {
            text: "app follow up".to_owned().try_into().unwrap(),
        },
    });
    let wire = async {
        let call = peer.read("turn/start").await;
        assert_eq!(call["params"]["input"][0]["text"], "app follow up");
        assert_eq!(call["params"]["model"], "fixture");
        assert_eq!(call["params"]["effort"], "high");
        assert_eq!(call["params"]["collaborationMode"]["mode"], "plan");
        let id = "019f0000-0000-7000-8000-00000000cf15";
        peer.send(
            json!({"id":call["id"],"result":{"turn":{"id":id,"status":"inProgress","items":[]}}}),
        )
        .await;
        peer.send(json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":id,"status":"completed","items":[{"id":"done","type":"agentMessage","text":"app reply"}]}}})).await;
    };
    tokio::join!(
        async {
            prompt.await.unwrap();
        },
        wire
    );
    let settled = host
        .supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id,
            timeout_seconds: 30.try_into().unwrap(),
        })
        .await
        .unwrap();
    assert!(
        matches!(settled.output,ConversationOperationWaitOutput::Available{settlement: ConversationOperationSettlement::PromptCompleted{response:Some(text),..}} if text.as_str()=="app reply")
    );
}
