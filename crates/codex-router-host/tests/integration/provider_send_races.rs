//! Send races through the real Host (D1 spec R12, R13, R15; V24, V25 and the
//! Host part of V28). The fixture changes the turn at a forced point; every
//! send still ends steered, queued or prompted under its one operation ID,
//! with one submission at the agent, no active-turn Busy and no cancel. A
//! reused request ID names its waiting or steered operation, or is refused.

#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "A Host or fixture that cannot start or answer must fail its test."
)]

use codex_router_host::{
    CollaborationRuntime, CollaborationRuntimeInputs, ExternalProviderLaunchBinding,
    ExternalProviderRuntime, ExternalProviderStartup, ExternalProviderSupervisor,
    ProviderAcpDeliveryRoute,
};
use collaboration_client::{
    ClientError, CollaborationAccess, CollaborationClient, ConversationActor, ConversationClient,
    ConversationClientError, ConversationOperationResult, ConversationPromptInput,
    ConversationSettlementDetail,
};
use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_protocol::ConversationAdmissionState as Admission;
use collaboration_protocol::MessageDelivery;
use collaboration_protocol::{
    ConversationCancelRequest, ConversationCreateRequest, ConversationOperationFailure,
    ConversationOperationFailureKind, ConversationOperationQueueState,
    ConversationOperationSettlement, ConversationOperationShowRequest,
    ConversationOperationSnapshot, ConversationOperationSubmission,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest, ConversationPromptRequest,
    EndpointRef, OperationId, PositiveSeconds, ProviderBindingIdentity, ProviderIdentity,
    ProviderOperationEffect, ProviderOperationStage, ProviderRequestedPolicy, ProviderSettingName,
    ProviderSettingsResult, ProviderSettingsSetRequest, ProviderWorkingDirectory, RouterAccess,
    SessionId, SessionRef,
};
use serde_json::Value;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use switchboard_session_store::ProviderOperationStore;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::provider_acp_message_fifo_support::{
    NoLivePeer, available_directory, provider_binding, target,
};
use crate::provider_conversation_submission::submit_provider_create;
use crate::provider_fixture_launch;

mod direct_supervisor;
mod own_turns;
use direct_supervisor::DirectSupervisor;

/// How long a prompt call waits for its settlement before answering with what
/// it knows: a product argument. The test runner bounds each case
/// (`.config/nextest.toml`); test code never waits on a clock.
const SETTLE_WAIT: Duration = Duration::from_secs(20);

/// The message each test's running turn starts with.
const FIRST: &str = "first";
/// The message sent while that turn runs: the send under test.
const SECOND: &str = "second";

type PromptAnswer = Result<ConversationOperationResult, ConversationClientError>;

/// The frames the send-race fixture read with `method`, and with `value` at
/// `pointer` when one is named.
fn matching(receipt: &Path, method: &str, field: Option<(&str, &str)>) -> usize {
    fn text<'frame>(frame: &'frame Value, pointer: &str) -> Option<&'frame str> {
        frame.pointer(pointer).and_then(Value::as_str)
    }
    std::fs::read(receipt)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<Value>>(&bytes).ok())
        .unwrap_or_default()
        .iter()
        .filter(|frame| text(frame, "/method") == Some(method))
        .filter(|frame| field.is_none_or(|(pointer, value)| text(frame, pointer) == Some(value)))
        .count()
}

fn recorded(receipt: &Path, method: &str) -> usize {
    matching(receipt, method, None)
}

/// The frames with `method` whose prompt text is `text`.
fn carrying(receipt: &Path, method: &str, text: &str) -> usize {
    matching(receipt, method, Some(("/params/prompt/0/text", text)))
}

/// Every submission of `text`: prompts and steers.
fn submissions(receipt: &Path, text: &str) -> usize {
    carrying(receipt, "session/prompt", text) + carrying(receipt, "_session/steering", text)
}

/// Yields until `condition` holds; the runner bounds the case.
async fn until(mut condition: impl FnMut() -> bool) {
    while !condition() {
        tokio::task::yield_now().await;
    }
}

/// Lets the fixture answer what it holds behind `<receipt>.<name>`.
fn release(receipt: &Path, name: &str) {
    node_test_fixture::release_fixture(receipt, &format!(".{name}")).expect("release file");
}

fn human(id: &str) -> ProviderIdentity {
    serde_json::from_value(serde_json::json!({"kind":"human","humanId":id})).expect("human")
}

fn send_race_arguments(receipt: &Path, behaviours: &[&str]) -> Vec<String> {
    let mut arguments = vec!["send-race".to_owned(), receipt.display().to_string()];
    arguments.extend(behaviours.iter().map(|behaviour| (*behaviour).to_owned()));
    arguments
}

/// How one send ended, as its caller saw it.
#[derive(Debug, Eq, PartialEq)]
enum SendEnd {
    Prompted,
    Steered,
    Other(String),
}

fn send_end(answer: &PromptAnswer, operation_id: &OperationId) -> SendEnd {
    match answer {
        Ok(ConversationOperationResult::Completed {
            operation_id: Some(settled),
            settlement,
            ..
        }) if settled == operation_id => match settlement.detail {
            ConversationSettlementDetail::ProviderPrompt { .. } => SendEnd::Prompted,
            ConversationSettlementDetail::ProviderSteered { .. } => SendEnd::Steered,
            ref other => SendEnd::Other(format!("{other:?}")),
        },
        other => SendEnd::Other(format!("{other:?}")),
    }
}

fn router_queued(snapshot: Option<&ConversationOperationSnapshot>) -> bool {
    snapshot.is_some_and(|snapshot| {
        snapshot.queue_state == Some(ConversationOperationQueueState::RouterQueued)
    })
}

/// The delivery this suite's sends ask for: an agent that can't steer is
/// sent an explicit queue (D1 R12: auto would say cannot steer); any other
/// agent gets auto.
fn delivery_for(behaviours: &[&str]) -> MessageDelivery {
    if behaviours.contains(&"no-steering") {
        MessageDelivery::Queue
    } else {
        MessageDelivery::Auto
    }
}

/// A real Host whose one provider is the send-race fixture, driven through
/// the real client, API and supervisor.
struct ComposedHost {
    root: tempfile::TempDir,
    receipt: PathBuf,
    runtime: CollaborationRuntime,
    client: CollaborationClient,
    endpoint: EndpointRef,
    delivery: MessageDelivery,
}

impl ComposedHost {
    async fn start(behaviours: &[&str]) -> Self {
        let root = tempfile::tempdir().expect("runtime root");
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
            .expect("private runtime root");
        let receipt = root.path().join("wire.json");
        let mut arguments = vec![
            node_test_fixture::fixture_program("provider-steering-agent.ts")
                .to_string_lossy()
                .into_owned(),
        ];
        arguments.extend(send_race_arguments(&receipt, behaviours));
        let mut binding = ExternalProviderLaunchBinding::claude(
            node_test_fixture::node_executable().expect("Node"),
            arguments,
        )
        .expect("Claude binding");
        codex_router_test_support::global_claude_fixture::declare_global_claude_fixture(
            root.path(),
            &mut binding.launch.environment,
        )
        .expect("declare test-owned global Claude executable");
        let runtime = Box::pin(
            CollaborationRuntime::start_isolated_fixture_without_central_auth(
                CollaborationRuntimeInputs {
                    mcp_stdio_bridge: None,
                    directory: root.path().to_owned(),
                    codex_home: root.path().to_owned(),
                    backend_socket: root.path().join("backend.sock"),
                    mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
                    native_schema: None,
                    peer_registry_directory: None,
                    remote_control_server_name: None,
                    owner_human_id: Some(
                        message_board::HumanId::try_from("race-owner".to_owned())
                            .expect("owner human id"),
                    ),
                },
                vec![ExternalProviderStartup::Launch(binding)],
            ),
        )
        .await
        .expect("collaboration runtime");
        let client = CollaborationClient::connect(root.path(), "send-races", "1")
            .await
            .expect("collaboration API client");
        let endpoint = client
            .list_endpoints()
            .await
            .expect("endpoint inventory")
            .endpoints
            .into_iter()
            .find(|endpoint| String::from(endpoint.endpoint.endpoint_id.clone()) == "claude-local")
            .expect("provider endpoint")
            .endpoint;
        Self {
            root,
            receipt,
            runtime,
            client,
            endpoint,
            delivery: delivery_for(behaviours),
        }
    }

    async fn create(&self, approver: &ProviderIdentity) -> SessionRef {
        let operation_id = OperationId::generate();
        submit_provider_create(
            &self.client,
            ConversationCreateRequest {
                session_kind: None,
                work_roots: Vec::new(),
                settings: Some(collaboration_protocol::ProviderRequestedSettings {
                    mode: Some("auto".into()),
                    ..collaboration_protocol::ProviderRequestedSettings::default()
                }),
                operation_id: operation_id.clone(),
                endpoint: self.endpoint.clone(),
                generation: None,
                working_directory: ProviderWorkingDirectory::try_from(
                    self.root.path().display().to_string(),
                )
                .expect("working directory"),
                created_by: approver.clone(),
                approver: approver.clone(),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },

                target_machine_id: None,
                full_access_approval_id: None,
            },
        )
        .await
        .expect("create admitted");
        match self.settled(&operation_id).await {
            Ok(ConversationOperationSettlement::Created { target, .. }) => target,
            other => panic!("expected a created session: {other:?}"),
        }
    }

    /// One API prompt as `approver` on its own task, answered after at most
    /// `SETTLE_WAIT`.
    fn spawn_prompt(
        &self,
        target: &SessionRef,
        approver: &ProviderIdentity,
        operation_id: &OperationId,
        text: &str,
    ) -> JoinHandle<PromptAnswer> {
        let directory = self.client.directory().to_owned();
        let input = ConversationPromptInput {
            delivery: self.delivery,
            operation_id: Some(operation_id.clone()),
            target: target.clone(),
            working_directory: None,
            requested_by: ConversationActor::Typed(approver.to_board_identity().expect("actor")),
            approver: Some(approver.clone()),
            message: serde_json::from_value(serde_json::json!({"kind":"humanUser","text":text}))
                .expect("prompt content"),
            effort: None,
            generation: None,
        };
        let endpoint = target.endpoint.clone();
        tokio::spawn(async move {
            ConversationClient::connect(&CollaborationAccess::api(&directory), &endpoint)
                .await?
                .prompt(input, SETTLE_WAIT, CancellationToken::new())
                .await
        })
    }

    /// The operation's snapshot, once the Host admitted it.
    async fn show(&self, operation_id: &OperationId) -> Option<ConversationOperationSnapshot> {
        self.client
            .show_provider_conversation_operation(ConversationOperationShowRequest {
                operation_id: operation_id.clone(),
            })
            .await
            .ok()
    }

    /// Waits until the operation waits in its session's line, or its caller
    /// was answered; says whether it was seen waiting.
    async fn until_queued_or_answered(
        &self,
        operation_id: &OperationId,
        answer: &JoinHandle<PromptAnswer>,
    ) -> bool {
        loop {
            if router_queued(self.show(operation_id).await.as_ref()) {
                return true;
            }
            if answer.is_finished() {
                return false;
            }
            tokio::task::yield_now().await;
        }
    }

    /// The operation's settlement, once it settles.
    async fn settled(
        &self,
        operation_id: &OperationId,
    ) -> Result<ConversationOperationSettlement, ClientError> {
        let request = ConversationOperationWaitRequest {
            operation_id: operation_id.clone(),
            timeout_seconds: PositiveSeconds::try_from(10).expect("timeout"),
        };
        loop {
            let waited = self
                .client
                .wait_for_provider_conversation_operation(request.clone())
                .await?;
            if let ConversationOperationWaitOutput::Available { settlement } = waited.output {
                return Ok(settlement);
            }
        }
    }

    /// Changes the session's effort to high on its own task.
    fn spawn_effort_change(
        &self,
        target: &SessionRef,
        actor: &ProviderIdentity,
    ) -> JoinHandle<Result<ProviderSettingsResult, ClientError>> {
        let directory = self.client.directory().to_owned();
        let request = ProviderSettingsSetRequest {
            target: target.clone(),
            actor: actor.clone(),
            setting: ProviderSettingName::Effort,
            full_access_approval_id: None,
            value: "high".to_owned(),
        };
        tokio::spawn(async move {
            CollaborationClient::connect(&directory, "send-races-settings", "1")
                .await?
                .set_provider_conversation_setting(request)
                .await
        })
    }

    async fn shutdown(self) -> StoppedHost {
        let Self { root, runtime, .. } = self;
        let stopped = runtime
            .shutdown()
            .await
            .map_err(|error| format!("{error:?}"));
        StoppedHost { root, stopped }
    }
}

/// A stopped Host's folder, kept so its receipt holds every frame the agent
/// read, and how its shutdown went.
struct StoppedHost {
    root: tempfile::TempDir,
    stopped: Result<(), String>,
}

impl StoppedHost {
    fn receipt(&self) -> PathBuf {
        self.root.path().join("wire.json")
    }

    fn assert_stopped(&self) {
        assert!(self.stopped.is_ok(), "Host shutdown: {:?}", self.stopped);
    }
}

/// The send-race fixture's `index`th session (from 1).
fn fixture_session(index: usize) -> SessionRef {
    let mut session = target();
    if index > 1 {
        session.session_id =
            SessionId::try_from(format!("fixture-session-{index}")).expect("session");
    }
    session
}

const REUSED_ID: &str = "request ID already used for a different request";

type Submitted = Result<ConversationOperationSubmission, ConversationOperationFailure>;

fn admitted(submitted: &Submitted, operation_id: &OperationId, admission: Admission) -> bool {
    matches!(submitted, Ok(submission)
        if submission.admission == admission && &submission.operation.operation_id == operation_id)
}

fn refused_as_reused(submitted: &Submitted) -> bool {
    matches!(submitted, Err(failure)
        if failure.kind == ConversationOperationFailureKind::InvalidRequest
            && String::from(failure.message.clone()) == REUSED_ID)
}

fn prompt_completed(settlement: &ConversationOperationSettlement) -> bool {
    matches!(
        settlement,
        ConversationOperationSettlement::PromptCompleted { .. }
    )
}

#[path = "provider_dispatch_races.rs"]
mod provider_dispatch_races;
