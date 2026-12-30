//! In-process ACP peers for the mock Antigravity account doors.
#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "A malformed mock ACP frame or broken fixture barrier must fail its test."
)]
use super::super::{ExternalProviderBinding, HarnessConnectionTestSupport};
use crate::{
    ConnectionShutdown, HarnessConnection, PromptRefusal,
    external_provider_supervisor::{AccountDoorStarter, StartedAccountDoor},
    host_request_policy::{HostRequestPayloads, HostRequestPolicy},
    session_owner_ingress::SessionOwnerIngress,
    session_owner_lifecycle_reports::SessionHarnessProvider,
};
use acp_client_runtime::{
    AgentSessionClient, ProviderCapabilityReport, owner_acp_binding::OwnerAcpProvider,
};
use acp_provider_adapters::antigravity_profile_adapter::{
    AntigravityCliPort, Probe, Usage, UsageBucket,
};
use codex_router_antigravity_pool::{DoorEpoch, PoolError};
use collaboration_protocol::{OperationId, ProviderBindingIdentity};
use provider_session_machines::{ProviderSettingKind, session_owner::RequestFuture};
use router_clock::RuntimeClock;
use serde_json::{Value, json};
use session_event_model::{
    CapabilityReport, ExternalProviderApprovalRefusalReason, PreparedPrompt, ProviderTurnInput,
};
use std::path::Path;
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream},
    sync::{mpsc, oneshot},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

pub(crate) type ConnectMockAcp = fn(
    DuplexStream,
    tokio::task::JoinHandle<()>,
    Arc<dyn provider_session_machines::session_owner::RequestPolicy<HostRequestPayloads>>,
    Arc<dyn acp_client_runtime::SessionEventSink>,
    Arc<dyn RuntimeClock>,
) -> Pin<
    Box<
        dyn Future<
                Output = Result<
                    AgentSessionClient<HostRequestPayloads>,
                    acp_client_runtime::ExternalProviderRuntimeError,
                >,
            > + Send,
    >,
>;

#[derive(Debug)]
pub struct ChildStart {
    pub account: Uuid,
    pub epoch: DoorEpoch,
    pub retirement: CancellationToken,
    pub release: oneshot::Sender<()>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderFrame {
    pub account: Uuid,
    pub method: String,
    pub session: String,
    pub text: Option<String>,
}

#[derive(Default)]
pub(super) struct MockProviderControls {
    pub(super) spawn_count: AtomicUsize,
    pub(super) created_sessions: AtomicUsize,
    pub(super) pause_start: Mutex<Option<oneshot::Sender<ChildStart>>>,
    pub(super) fail_start: Mutex<HashSet<Uuid>>,
    pub(super) held_prompts: Mutex<HashMap<String, oneshot::Sender<()>>>,
    models: Mutex<HashMap<String, String>>,
}

pub(super) struct MockAccountStarter {
    pub(super) controls: Arc<MockProviderControls>,
    pub(super) clock: Arc<dyn RuntimeClock>,
    pub(super) provider_frames: mpsc::UnboundedSender<ProviderFrame>,
    pub(super) child_stopped: mpsc::UnboundedSender<Uuid>,
    pub(super) connect: ConnectMockAcp,
}

impl AccountDoorStarter for MockAccountStarter {
    fn start_account_door(
        &self,
        account_id: Uuid,
        door_epoch: DoorEpoch,
    ) -> Pin<Box<dyn Future<Output = Result<StartedAccountDoor, PoolError>> + Send + '_>> {
        Box::pin(async move {
            if self
                .controls
                .fail_start
                .lock()
                .expect("start failure")
                .remove(&account_id)
            {
                return Err(PoolError::Unavailable);
            }
            let (started_door, retirement) = self.start_connection(account_id).await?;
            let pause = self
                .controls
                .pause_start
                .lock()
                .expect("start pause")
                .take();
            if let Some(started) = pause {
                let (release, resume) = oneshot::channel();
                started
                    .send(ChildStart {
                        account: account_id,
                        epoch: door_epoch,
                        retirement,
                        release,
                    })
                    .map_err(|_| PoolError::Unavailable)?;
                resume.await.map_err(|_| PoolError::Unavailable)?;
            }
            Ok(started_door)
        })
    }
}

impl MockAccountStarter {
    pub(super) async fn start_connection(
        &self,
        account: Uuid,
    ) -> Result<(StartedAccountDoor, CancellationToken), PoolError> {
        self.controls.spawn_count.fetch_add(1, Ordering::SeqCst);
        let (wire, agent_wire) = tokio::io::duplex(64 * 1024);
        let stopped = CancellationToken::new();
        let agent = tokio::spawn(serve_agent(
            agent_wire,
            account,
            self.controls.clone(),
            self.provider_frames.clone(),
            stopped.clone(),
        ));
        let ingress = Arc::new(SessionOwnerIngress::default());
        let client = (self.connect)(
            wire,
            agent,
            Arc::new(HostRequestPolicy(ingress.clone())),
            Arc::new(acp_client_runtime::HarnessCallbackEventSink::new(
                ingress.clone(),
            )),
            self.clock.clone(),
        )
        .await
        .map_err(|_| PoolError::Unavailable)?;
        let child_stopped = self.child_stopped.clone();
        let child_retirement = client.retirement();
        Ok((
            Box::new(move |identity: ProviderBindingIdentity| {
                let retirement = client.retirement();
                ExternalProviderBinding::new(
                    identity,
                    Arc::new(MockConnection {
                        client,
                        stopped,
                        account,
                        child_stopped,
                    }),
                    retirement,
                    ingress,
                    HarnessConnectionTestSupport {
                        hold_writer_capacity: None,
                        preparation_fixture: Arc::default(),
                        owner_door_slot: Arc::default(),
                    },
                    #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
                    acp_client_runtime::work_call_observation::host_work_observation_sink(),
                )
            }),
            child_retirement,
        ))
    }
}

struct MockConnection {
    client: AgentSessionClient<HostRequestPayloads>,
    stopped: CancellationToken,
    account: Uuid,
    child_stopped: mpsc::UnboundedSender<Uuid>,
}

impl MockConnection {
    async fn merge_capabilities(
        &self,
        observed: Option<CapabilityReport>,
    ) -> ProviderCapabilityReport {
        let capabilities = self.client.connection_capability_report().await;
        match observed {
            Some(observed) => capabilities.with_session_model(&observed),
            None => capabilities,
        }
    }
}

impl HarnessConnection for MockConnection {
    fn session_provider(&self, tasks: TaskTracker) -> Arc<SessionHarnessProvider> {
        Arc::new(OwnerAcpProvider::new(
            self.client.owner_wire(),
            self.client.owner_approval_bindings(),
            self.client.runtime_clock(),
            tasks,
            self.client.retirement(),
        ))
    }

    fn capabilities(
        &self,
        observed: Option<CapabilityReport>,
    ) -> RequestFuture<'_, CapabilityReport> {
        Box::pin(async move { self.merge_capabilities(observed).await.to_session_model() })
    }

    fn prepare_prompt(
        &self,
        input: ProviderTurnInput,
        observed: Option<CapabilityReport>,
    ) -> RequestFuture<'_, Result<PreparedPrompt, PromptRefusal>> {
        Box::pin(async move {
            self.client
                .prepare_owner_prompt(input, &self.merge_capabilities(observed).await)
                .map_err(|_| PromptRefusal::Unclassified)
        })
    }

    fn take_permission_refusal(
        &self,
        operation: &OperationId,
    ) -> Option<ExternalProviderApprovalRefusalReason> {
        self.client.take_permission_refusal(operation)
    }

    fn reuses_setting_confirmation(&self, kind: ProviderSettingKind) -> bool {
        self.client.can_reuse_setting_confirmation(kind)
    }

    fn ended_on_oversized_message(&self) -> bool {
        self.client.frame_limit_exceeded()
    }

    fn shutdown(&self) -> RequestFuture<'_, ConnectionShutdown> {
        Box::pin(async move {
            self.stopped.cancel();
            self.client.shutdown().await;
            let _ended = self.child_stopped.send(self.account);
            if self.client.shutdown_failed() {
                ConnectionShutdown::OwnerFailedToJoin
            } else {
                ConnectionShutdown::Stopped
            }
        })
    }
}

async fn serve_agent(
    wire: DuplexStream,
    account: Uuid,
    controls: Arc<MockProviderControls>,
    received: mpsc::UnboundedSender<ProviderFrame>,
    stopped: CancellationToken,
) {
    let (read, mut write) = tokio::io::split(wire);
    let mut lines = BufReader::new(read).lines();
    let (answers, mut completed) = mpsc::unbounded_channel();
    let held = TaskTracker::new();
    loop {
        let answer = tokio::select! {
            biased;
            () = stopped.cancelled() => break,
            answer = completed.recv() => answer.expect("hold answers"),
            line = lines.next_line() => {
                let Ok(Some(line)) = line else { break };
                let frame: Value = serde_json::from_str(&line).expect("ACP input frame");
                let Some(id) = frame.get("id") else { continue };
                let method = frame.get("method").and_then(Value::as_str).expect("ACP method");
                let session = frame.pointer("/params/sessionId").and_then(Value::as_str).unwrap_or_default();
                let output = match method {
                    "initialize" => json!({
                        "protocolVersion": 1,
                        "agentInfo": {"name":"agy-mock", "version":"1"},
                        "agentCapabilities": {
                            "loadSession":true,
                            "sessionCapabilities":{"resume":{},"close":{}}
                        }
                    }),
                    "session/new" => {
                        controls.created_sessions.fetch_add(1, Ordering::SeqCst);
                        setup(&controls, &Uuid::now_v7().to_string())
                    }
                    "session/load" | "session/resume" => {
                        observe(&received, account, method, session, None);
                        setup(&controls, session)
                    }
                    "session/prompt" => {
                        let text = frame.pointer("/params/prompt/0/text")
                            .and_then(Value::as_str).unwrap_or_default();
                        if text == "hold busy turn" {
                            let (release, held_until) = oneshot::channel();
                            controls.held_prompts.lock().expect("prompt holds").insert(session.to_owned(), release);
                            let answers = answers.clone();
                            let stopped = stopped.clone();
                            let answer = response(id, json!({"stopReason":"end_turn"}));
                            held.spawn(async move {
                                tokio::select! {
                                    () = stopped.cancelled() => {}
                                    result = held_until => {
                                        if result.is_ok() { let _receiver_closed = answers.send(answer); }
                                    }
                                }
                            });
                            observe(&received, account, method, session, Some(text));
                            continue;
                        }
                        observe(&received, account, method, session, Some(text));
                        json!({"stopReason":"end_turn"})
                    }
                    "session/set_config_option" => {
                        let value = frame.pointer("/params/value").and_then(Value::as_str).expect("config value");
                        controls.models.lock().expect("models").insert(session.to_owned(), value.to_owned());
                        json!({"configOptions": model_options(value)})
                    }
                    "session/set_mode" | "session/close" => json!({}),
                    other => panic!("unexpected mock ACP method {other}"),
                };
                response(id, output)
            }
        };
        if write
            .write_all(format!("{answer}\n").as_bytes())
            .await
            .is_err()
        {
            break;
        }
    }
    stopped.cancel();
    held.close();
    held.wait().await;
}

fn response(id: &Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}

fn observe(
    received: &mpsc::UnboundedSender<ProviderFrame>,
    account: Uuid,
    method: &str,
    session: &str,
    text: Option<&str>,
) {
    let _ended = received.send(ProviderFrame {
        account,
        method: method.to_owned(),
        session: session.to_owned(),
        text: text.map(str::to_owned),
    });
}

fn setup(controls: &MockProviderControls, session: &str) -> Value {
    let models = controls.models.lock().expect("models");
    let model = models.get(session).map_or("gemini-4-neon", String::as_str);
    json!({
        "sessionId":session,
        "configOptions":model_options(model),
        "modes":{
            "currentModeId":"auto",
            "availableModes":[{"id":"auto","name":"Auto"},{"id":"default","name":"Default"}]
        }
    })
}

fn model_options(current: &str) -> Value {
    json!([{
        "type":"select","id":"model","name":"Model","category":"model","currentValue":current,
        "options":[{"value":"gemini-4-neon","name":"Gemini"},{"value":"claude-opus","name":"Opus"}]
    }])
}

#[derive(Default)]
pub(super) struct Cli {
    pub(super) status_checks: AtomicUsize,
    /// Receives the release of the next account check, which then waits for it.
    pub(super) pause_status: Mutex<Option<oneshot::Sender<oneshot::Sender<()>>>>,
}
impl AntigravityCliPort for Cli {
    fn status<'a>(&'a self, home: &'a Path) -> Probe<'a, Option<String>> {
        self.status_checks.fetch_add(1, Ordering::SeqCst);
        let pause = self.pause_status.lock().expect("status pause").take();
        Box::pin(async move {
            if let Some(reached) = pause {
                let (release, resume) = oneshot::channel();
                reached.send(release).expect("announce account check");
                resume.await.expect("release account check");
            }
            Ok(home
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned))
        })
    }
    fn usage<'a>(&'a self, _: &'a Path) -> Probe<'a, Usage> {
        Box::pin(async {
            let bucket = |id: &str| {
                Some(vec![UsageBucket {
                    id: id.to_owned(),
                    window: "weekly".into(),
                    remaining_fraction: 0.9,
                    reset_time: None,
                    disabled: false,
                }])
            };
            Ok(Usage {
                gemini: bucket("gemini"),
                third_party: bucket("opus"),
            })
        })
    }
}

impl crate::external_provider_supervisor::harness_connection::HostConnection for MockConnection {
    fn attach_approval_custody(
        &self,
        attachment: crate::external_provider_supervisor::harness_connection::HostApprovalAttachment,
    ) {
        self.client.attach_approval_custody(attachment.acp);
    }
}
