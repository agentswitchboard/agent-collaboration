//! One anonymous socket and one start in a child of the Host integration test.
use super::JoinedRegistration;
use crate::joined_remote_create_stack::fixture::{EnrolledFixtureKey, claude_binding, peer_launch};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use codex_router_host::{
    ExternalProviderRuntime, ExternalProviderSupervisor, HostSessionCommandPort,
    LiveSessionOwnership, LiveSessionOwnershipCheck, ProviderAcpDeliveryRoute,
};
use collaboration_contracts::{
    CommandFailure, CreateSessionCommand, DeliveryFuture, ProviderModelEntry, SessionCommandPort,
    SessionModelCatalog, SessionModelCatalogError,
};
use collaboration_protocol::{EndpointRef, OperationId, SessionRef};
use collaboration_runtime::{ProviderAcpSessionRoute, RouterSessionAppServerContext};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{os::fd::OwnedFd, path::PathBuf, process::Stdio, sync::Arc};
use switchboard_session_events::ProviderSessionEventHub;
use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};
use switchboard_session_store::ProviderOperationStore;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    sync::Mutex,
};
use tokio_tungstenite::{client_async, tungstenite::Message};
use tokio_util::sync::CancellationToken;

struct NoLivePeer;
impl LiveSessionOwnershipCheck for NoLivePeer {
    fn check<'a>(&'a self, _: &'a SessionRef) -> DeliveryFuture<'a, LiveSessionOwnership> {
        Box::pin(async { Ok(LiveSessionOwnership::NotLive) })
    }
}
struct Catalog(Arc<ExternalProviderSupervisor>);
impl SessionModelCatalog for Catalog {
    fn read_models(
        &self,
        session: message_board::SessionRef,
    ) -> std::pin::Pin<
        Box<
            dyn Future<Output = Result<Vec<ProviderModelEntry>, SessionModelCatalogError>>
                + Send
                + '_,
        >,
    > {
        Box::pin(async move {
            let target = serde_json::to_value(session)
                .and_then(serde_json::from_value)
                .unwrap();
            self.0.session_model_catalog(&target).await
        })
    }
}

struct FaceHost {
    stack: JoinedRegistration,
    supervisor: Arc<ExternalProviderSupervisor>,
    hub: Arc<ProviderSessionEventHub>,
    store: Arc<Mutex<ProviderOperationStore>>,
    endpoint: EndpointRef,
    capture: PathBuf,
    _root: tempfile::TempDir,
}

impl FaceHost {
    async fn new() -> Self {
        let stack = JoinedRegistration::start().await;
        let root = tempfile::tempdir().unwrap();
        let capture = root.path().join("starts.jsonl");
        let binding = claude_binding(
            "019c0000-0000-7000-8000-00000000a901",
            "019c0000-0000-7000-8000-00000000a902",
        );
        let endpoint = binding.endpoint.clone();
        let runtime = ExternalProviderRuntime::initialize(
            peer_launch(&capture, &root.path().join("p")),
            Arc::new(acp_client_runtime::test_behavior::ClaudeLikeAutoBehavior),
            stack.clock.clone(),
        )
        .await
        .unwrap();
        let store = Arc::new(Mutex::new(
            ProviderOperationStore::open(&stack.session_database)
                .await
                .unwrap(),
        ));
        let hub = Arc::new(ProviderSessionEventHub::new(
            stack.clock.clone(),
            std::sync::Arc::new(collaboration_service::StoreRegistrationScopeLookup::new(
                std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
                    store.clone(),
                )),
            )),
        ));
        let supervisor = Arc::new(
            ExternalProviderSupervisor::new_with_mcp_tokens_for_test(
                vec![runtime.into_binding(binding)],
                store.clone(),
                hub.clone(),
                stack.clock.clone(),
                Arc::new(collaboration_service::SessionMcpTokenRegistry::new()),
            )
            .unwrap(),
        );
        let enrolled_root = stack.session_database.parent().unwrap();
        let credentials =
            switchboard_credentials_store::CredentialsStore::open_in_directory(enrolled_root)
                .await
                .unwrap();
        supervisor.require_central_start_authority_for_test(
            store.clone(),
            stack.mac.system.central_calls(),
            codex_router_secret_store::data_key_custody::KeychainDataKeyCustody::with_keychain(
                enrolled_root.join("secrets"),
                Arc::new(EnrolledFixtureKey),
            ),
            Arc::new(Mutex::new(credentials)),
            enrolled_root,
        );
        supervisor
            .start_central_registration_reconciliation_for_test(stack.mac.system.status())
            .await;
        Self {
            stack,
            supervisor,
            hub,
            store,
            endpoint,
            capture,
            _root: root,
        }
    }

    fn port(&self) -> HostSessionCommandPort {
        let service = self.endpoint.service_id.clone();
        let delivery = ProviderAcpDeliveryRoute::new(
            service.clone(),
            std::iter::once(self.endpoint.clone()).collect(),
            collaboration_runtime::EndpointDirectory::new(service),
            self.supervisor.clone(),
            self.store.clone(),
            Arc::new(NoLivePeer),
            self.stack.clock.clone(),
        );
        HostSessionCommandPort::new(
            self.supervisor.clone(),
            Arc::new(delivery),
            Arc::new(collaboration_service::JoinedSessionEventHub::new(
                self.hub.clone(),
                Arc::new(switchboard_session_store::SharedSessionStore::new(
                    self.store.clone(),
                )),
            )),
            self.store.clone(),
            self.stack.clock.clone(),
        )
    }

    fn create_from_router_launch(
        &self,
        expected: EndpointRef,
        cancelled: CancellationToken,
    ) -> HostSessionCommandPort {
        let supervisor = self.supervisor.clone();
        let calls = self.stack.mac.system.central_calls();
        let captured = self.stack.registered_link();
        let operation = std::sync::Mutex::new(Some(OperationId::generate()));
        self.port()
            .with_fixture_launch(Box::new(move |mut request| {
                let id = operation
                    .lock()
                    .unwrap()
                    .take()
                    .ok_or(CommandFailure::UnauthorizedActor)?;
                if request.endpoint != expected
                    || cancelled.is_cancelled()
                    || calls.registered_link().ok().as_ref() != Some(&captured)
                {
                    return Err(CommandFailure::UnauthorizedActor);
                }
                request.operation_id = id;
                supervisor
                    .admit_fixture_start_for_test(
                        request,
                        ProviderStartAuthority::Operator {
                            workspace: OperatorWorkspaceSelection::RouterDefault,
                        },
                    )
                    .map_err(|_| CommandFailure::UnauthorizedActor)
            }))
    }

    async fn redial(&self) {
        let calls = self.stack.mac.system.central_calls();
        let previous = self.stack.registered_link();
        use router_clock::RuntimeClock as _;
        use switchboard_message_system::test_support::DriverWait;
        let mut waits = self.stack.mac.driver_waits.clone();
        waits.borrow_and_update();
        calls.request_retirement(&previous);
        let next = calls.next_registered_link(Some(&previous));
        tokio::pin!(next);
        loop {
            tokio::select! {
                biased;
                connected = &mut next => {
                    assert_ne!(connected.unwrap().unwrap(), previous);
                    break;
                }
                changed = waits.changed() => {
                    changed.unwrap();
                    // Only advance a parked retry. Advancing on unrelated
                    // timers can expire the welcome while it is in flight.
                    let wait = *waits.borrow_and_update();
                    match wait {
                        DriverWait::SocketlessRetry { until } | DriverWait::RegistrationRetry { until } => {
                            let delay = until.saturating_duration_since(self.stack.clock.monotonic_now());
                            self.stack.clock.advance(delay).unwrap();
                        }
                        DriverWait::Busy | DriverWait::Idle => {}
                    }
                }
            }
        }
    }

    async fn standing(&self, role: &str) {
        let owner = self
            .stack
            .central
            .host
            .central(&self.stack.central.organization_id)
            .await
            .unwrap();
        assert!(matches!(
            owner
                .runtime()
                .statement_host()
                .run_batch(StatementBatch {
                    statements: vec![GuardedStatement {
                        statement: Statement {
                            sql: "UPDATE workspace_members SET role=? WHERE workspace_id=?",
                            args: vec![
                                SqlValue::Text(role.to_owned()),
                                SqlValue::Text(self.stack.workspace.to_string())
                            ]
                        },
                        expect: RowExpectation::Exactly(1)
                    }],
                    alarm: AlarmUpdate::Unchanged
                })
                .await
                .unwrap(),
            BatchOutcome::Applied { .. }
        ));
    }

    async fn launch(&self, acp: bool, case: u8) {
        let (server, child) = std::os::unix::net::UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let mut stream = UnixStream::from_std(server).unwrap();
        let mut endpoint = self.endpoint.clone();
        let stop = CancellationToken::new();
        if case == 2 {
            endpoint.endpoint_id = "cursor-local".to_owned().try_into().unwrap();
        }
        let port = Arc::new(if case == 5 {
            self.port()
        } else {
            self.create_from_router_launch(endpoint, stop.clone())
        });
        if case == 4 {
            self.redial().await;
        }
        if case == 3 {
            stop.cancel();
        }
        let selector = module_path!().split_once("::").unwrap().1;
        let process = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                &format!("{selector}::inherited_face_client"),
                "--nocapture",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::from(OwnedFd::from(child)))
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        stream.write_all(&[u8::from(acp), case]).await.unwrap();
        let endpoint =
            serde_json::from_value(serde_json::to_value(&self.endpoint).unwrap()).unwrap();
        let served = async {
            if acp {
                let route = ProviderAcpSessionRoute::new(
                    endpoint,
                    port,
                    Arc::new(collaboration_service::JoinedSessionEventHub::new(
                        self.hub.clone(),
                        std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
                            self.store.clone(),
                        )),
                    )),
                    self.stack.clock.clone(),
                );
                codex_acp_adapter::serve_acp_router_connection_until(
                    stream,
                    vec![Box::new(route)],
                    CancellationToken::new(),
                )
                .await
                .unwrap();
            } else {
                let context = RouterSessionAppServerContext::new(
                    endpoint,
                    message_board::Identity::Human {
                        human_id: "launch-owner".to_owned().try_into().unwrap(),
                    },
                    port,
                    Arc::new(collaboration_service::JoinedSessionEventHub::new(
                        self.hub.clone(),
                        std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
                            self.store.clone(),
                        )),
                    )),
                    Arc::new(Catalog(self.supervisor.clone())),
                );
                collaboration_runtime::serve_router_session_app_server_connection_with_policy(
                    stream,
                    Arc::new(context),
                    crate::operator_client::test_own_program_policy(),
                    Arc::new(switchboard_local_peer_auth::PeerVerificationTracker::new()),
                )
                .await
                .unwrap();
            }
        };
        let ((), output) = tokio::join!(served, process.wait_with_output());
        let output = output.unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("D136 client verified both replies")
        );
    }

    fn starts(&self) -> usize {
        std::fs::read_to_string(&self.capture).map_or(0, |text| text.lines().count())
    }
}

#[tokio::test]
async fn d136_face_launch_only_the_inheriting_child_can_start_once() {
    let host = FaceHost::new().await;
    for acp in [true, false] {
        let before = host.starts();
        host.launch(acp, 2).await;
        host.launch(acp, 3).await;
        host.launch(acp, 4).await;
        host.launch(acp, 5).await;
        host.standing("workspace_member").await;
        host.launch(acp, 1).await;
        assert_eq!(host.starts(), before);
        host.standing("workspace_manager").await;
        host.launch(acp, 0).await;
        assert_eq!(host.starts(), before + 1);
    }
    let before = host.starts();
    let port = host.create_from_router_launch(host.endpoint.clone(), CancellationToken::new());
    let command = CreateSessionCommand {
        endpoint: serde_json::from_value(serde_json::to_value(&host.endpoint).unwrap()).unwrap(),
        working_directory: std::env::current_dir().unwrap(),
        settings: collaboration_contracts::SessionSettingsCommand {
            mode: Some("plan".to_owned()),
            ..Default::default()
        },
        actor: message_board::Identity::Human {
            human_id: "launch-owner".to_owned().try_into().unwrap(),
        },
    };
    let (first, competing) =
        tokio::join!(port.create(command.clone()), port.create(command.clone()));
    assert!(
        matches!(
            (&first, &competing),
            (Ok(_), Err(CommandFailure::UnauthorizedActor))
                | (Err(CommandFailure::UnauthorizedActor), Ok(_))
        ),
        "{first:?} {competing:?}"
    );
    assert_eq!(host.starts(), before + 1);
    drop(port);
    assert!(host.port().create(command).await.is_err());
    assert_eq!(host.starts(), before + 1);
    let owner = host
        .stack
        .central
        .host
        .central(&host.stack.central.organization_id)
        .await
        .unwrap();
    let directory =
        collaboration_central_conformance::router_managed_auto_join::maximum_directory_batch(
            host.stack
                .registered_link()
                .enrollment()
                .machine_id
                .as_str(),
        );
    assert!(matches!(
        owner
            .runtime()
            .statement_host()
            .run_batch(directory)
            .await
            .unwrap(),
        BatchOutcome::Applied { .. }
    ));
    for acp in [true, false] {
        host.launch(acp, 6).await;
        assert_eq!(host.starts(), before + 1);
    }
    use switchboard_message_system::workspace_default_store::{
        WorkspaceDefaultScope, WorkspaceDefaultStore,
    };
    let database = host
        .stack
        .session_database
        .parent()
        .unwrap()
        .join(switchboard_message_system::MACHINE_LOCAL_DATABASE);
    let mut store = WorkspaceDefaultStore::open(&database).await.unwrap();
    store
        .set(
            &WorkspaceDefaultScope::Mac,
            &"019f0000-0000-7000-8000-00000000df18".parse().unwrap(),
            "2030-03-17T17:46:40Z".parse().unwrap(),
        )
        .await
        .unwrap();
    for acp in [true, false] {
        host.launch(acp, 7).await;
        assert_eq!(host.starts(), before + 1);
    }
    host.supervisor.shutdown().await.unwrap();
    host.stack.close().await;
}

#[tokio::test]
#[ignore = "only the integration harness supplies this inherited endpoint"]
async fn inherited_face_client() {
    use rustix::io::{FdFlags, dup, fcntl_setfd};
    let stdin = rustix::stdio::stdin();
    fcntl_setfd(stdin, FdFlags::CLOEXEC).unwrap();
    let client = std::os::unix::net::UnixStream::from(dup(stdin).unwrap());
    fcntl_setfd(&client, FdFlags::CLOEXEC).unwrap();
    client.set_nonblocking(true).unwrap();
    let selector = module_path!().split_once("::").unwrap().1;
    let result = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            &format!("{selector}::grandchild_has_no_face"),
            "--nocapture",
        ])
        .stdin(Stdio::inherit())
        .output()
        .await
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("no launch channel"));
    let mut stream = UnixStream::from_std(client).unwrap();
    let mut control = [0; 2];
    stream.read_exact(&mut control).await.unwrap();
    let [acp, case] = control;
    let cwd = std::env::current_dir().unwrap();
    let mut answers = Vec::new();
    if acp == 1 {
        let mut lines = BufReader::new(stream);
        for id in 1..=3 {
            let request = if id == 1 {
                json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
                "protocolVersion":1,"clientCapabilities":{},"_meta":{"router":{"actor":{"kind":"human","humanId":"launch-owner"}},"sessionProfile":{"version":1,"elements":[]}}}})
            } else {
                json!({"jsonrpc":"2.0","id":id,"method":"session/new","params":{"cwd":cwd,"mcpServers":[],"_meta":{"router":{"endpoint":"claude-local"}}}})
            };
            lines
                .get_mut()
                .write_all(format!("{request}\n").as_bytes())
                .await
                .unwrap();
            loop {
                let mut line = String::new();
                assert!(lines.read_line(&mut line).await.unwrap() > 0);
                let reply: Value = serde_json::from_str(&line).unwrap();
                if reply["id"] == id {
                    if id > 1 {
                        answers.push(reply);
                    }
                    break;
                }
            }
        }
    } else {
        let (mut socket, _) = client_async("ws://localhost/rpc", stream).await.unwrap();
        for id in [2, 3] {
            let request = json!({"id":id,"method":"thread/start","params":{"cwd":cwd,"model":"provider-default"}});
            socket
                .send(Message::Text(request.to_string().into()))
                .await
                .unwrap();
            loop {
                let message = socket.next().await.unwrap().unwrap();
                if let Ok(text) = message.to_text() {
                    let reply: Value = serde_json::from_str(text).unwrap();
                    if reply["id"] == id {
                        answers.push(reply);
                        break;
                    }
                }
            }
        }
        socket.close(None).await.unwrap();
    }
    assert_eq!(answers.len(), 2);
    let first = &answers[0];
    match case {
        0 => assert!(first.get("result").is_some(), "{first}"),
        1 => assert_eq!(
            first["error"]["data"]["kind"], "machineOwnerNotMember",
            "{first}"
        ),
        6 | 7 => assert_eq!(
            first["error"]["data"],
            json!({
                "kind":if case == 6 {"ambiguous"} else {"defaultNotAllowed"}, "allowedCount":512, "hint":"codex-router session default-workspace show"
            }),
            "{first}"
        ),
        _ => assert!(first.get("error").is_some(), "{first}"),
    }
    assert!(answers[1].get("error").is_some());
    println!("D136 client verified both replies");
}

#[test]
#[ignore = "only the face client launches this check"]
fn grandchild_has_no_face() {
    if let Ok(copy) = rustix::io::dup(rustix::stdio::stdin()) {
        let socket = std::os::unix::net::UnixStream::from(copy);
        assert!(socket.peer_addr().is_err());
    }
    println!("no launch channel");
}
