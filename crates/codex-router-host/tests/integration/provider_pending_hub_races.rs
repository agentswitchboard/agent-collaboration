//! Real Host, scripted ACP process, and Session hub race proof.

use codex_router_host::{
    CollaborationRuntime, CollaborationRuntimeInputs, ExternalProviderLaunchBinding,
    ExternalProviderStartup,
};
use collaboration_client::{ClientError, CollaborationClient};
use collaboration_protocol::{
    BoundedObservationRequest, BoundedObservationResult, ChannelDescription, CodexGeneration,
    ConversationCancelRequest, ConversationCreateRequest, ConversationOperationSettlement,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest, ConversationPromptRequest,
    EndpointAvailability, EndpointId, EndpointRef, MessageContent, MessageText, NativeSessionScope,
    NativeSessionSource, NativeSessionView, ObservationEventNotification, OperationId,
    PositiveSeconds, ProviderIdentity, ProviderRequestedPolicy, ProviderSessionListParams,
    ProviderSessionState, ProviderWorkingDirectory, RouterAccess, SessionId, SessionRef,
};
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt as _, path::Path, time::Duration};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

use crate::provider_conversation_submission;
use provider_conversation_submission::{
    spawn_provider_prompt, submit_provider_cancel, submit_provider_create,
};

#[path = "provider_pending_hub_races/human_mcp_control_test.rs"]
mod human_mcp_control_test;

async fn start_host(root: &Path) -> TestResult<CollaborationRuntime> {
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700))?;
    let provider = root.join("pending-hub-provider.ts");
    node_test_fixture::write_node_fixture(
        &provider,
        "pending-hub-provider-agent.ts",
        &serde_json::Value::Null,
    )?;
    std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o700))?;
    Ok(
        CollaborationRuntime::start_isolated_fixture_without_central_auth(
            CollaborationRuntimeInputs {
                mcp_stdio_bridge: None,
                owner_human_id: None,
                directory: root.to_owned(),
                codex_home: root.to_owned(),
                backend_socket: root.join("backend.sock"),
                mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
                native_schema: None,
                peer_registry_directory: None,
                remote_control_server_name: None,
            },
            vec![ExternalProviderStartup::Launch({
                let mut binding = ExternalProviderLaunchBinding::claude(
                    provider,
                    vec![root.join("exit.sock").display().to_string()],
                )?;
                codex_router_test_support::global_claude_fixture::declare_global_claude_fixture(
                    root,
                    &mut binding.launch.environment,
                )?;
                binding
            })],
        )
        .await?,
    )
}

async fn create_session(
    client: &CollaborationClient,
    root: &Path,
) -> TestResult<(SessionRef, SessionRef, ProviderIdentity, CodexGeneration)> {
    let inventory = client.list_endpoints().await?;
    let provider = inventory
        .endpoints
        .iter()
        .find(|entry| String::from(entry.endpoint.endpoint_id.clone()) == "claude-local")
        .ok_or("provider endpoint missing")?;
    let generation = provider
        .channels
        .iter()
        .find_map(|channel| match channel {
            ChannelDescription::ExternalProvider {
                binding_generation, ..
            } => Some(CodexGeneration {
                service_epoch: inventory.service_epoch.clone(),
                generation: *binding_generation,
            }),
            _ => None,
        })
        .ok_or("provider generation missing")?;
    let actor = SessionRef {
        endpoint: EndpointRef {
            service_id: provider.endpoint.service_id.clone(),
            endpoint_id: EndpointId::try_from("codex-local".to_owned())?,
        },
        session_id: SessionId::try_from("race-caller".to_owned())?,
    };
    let approver: ProviderIdentity = serde_json::from_value(json!({"humanId":"race-human"}))?;
    let operation_id = OperationId::generate();
    submit_provider_create(
        client,
        ConversationCreateRequest {
            session_kind: None,
            work_roots: Vec::new(),
            settings: Some(collaboration_protocol::ProviderRequestedSettings {
                mode: Some("auto".into()),
                ..collaboration_protocol::ProviderRequestedSettings::default()
            }),
            operation_id: operation_id.clone(),
            endpoint: provider.endpoint.clone(),
            generation: Some(generation.clone()),
            working_directory: ProviderWorkingDirectory::try_from(root.display().to_string())?,
            created_by: actor.clone().into(),
            approver: approver.clone(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },

            target_machine_id: None,
            full_access_approval_id: None,
        },
    )
    .await?;
    let result = client
        .wait_for_provider_conversation_operation(ConversationOperationWaitRequest {
            operation_id,
            timeout_seconds: PositiveSeconds::try_from(3)?,
        })
        .await?;
    let ConversationOperationWaitOutput::Available {
        settlement: ConversationOperationSettlement::Created { target, .. },
    } = result.output
    else {
        return Err(format!("create did not settle: {:?}", result.output).into());
    };
    Ok((target, actor, approver, generation))
}

type PromptTask = tokio::task::JoinHandle<
    Result<
        collaboration_client::ConversationOperationResult,
        collaboration_client::ConversationClientError,
    >,
>;

/// Prompts in the background: the prompt stays pending on its approval while the test acts.
fn prompt(
    client: &CollaborationClient,
    target: &SessionRef,
    actor: &SessionRef,
    approver: &ProviderIdentity,
    generation: &CodexGeneration,
) -> TestResult<(OperationId, PromptTask)> {
    let operation_id = OperationId::generate();
    let task = spawn_provider_prompt(
        client,
        ConversationPromptRequest {
            delivery: collaboration_protocol::MessageDelivery::Auto,
            input_id: None,
            operation_id: operation_id.clone(),
            target: target.clone(),
            generation: Some(generation.clone()),
            requested_by: actor.clone().into(),
            approver: approver.clone(),
            prompt: MessageContent::HumanUser {
                text: MessageText::try_from("request permission".to_owned())?,
            },
        },
    );
    Ok((operation_id, task))
}

/// Streams one attached observation so retirement cannot invalidate history between reads.
struct HubEventFollow {
    epoch: Option<u64>,
    after_sequence: Option<u64>,
    events: tokio::sync::mpsc::UnboundedReceiver<ObservationEventNotification>,
    call: tokio::task::JoinHandle<Result<BoundedObservationResult, ClientError>>,
}

impl HubEventFollow {
    fn new(client: &CollaborationClient, target: &SessionRef) -> Self {
        let client = client.clone();
        let target = target.clone();
        let (observed, events) = tokio::sync::mpsc::unbounded_channel();
        let call = tokio::spawn(async move {
            client
                .observe_provider_session_streaming(
                    BoundedObservationRequest {
                        target,
                        timeout_seconds: 1,
                        max_events: 64,
                        max_bytes: 1_048_576,
                        after_sequence: None,
                        epoch: None,
                        service_epoch: None,
                    },
                    Some(observed),
                )
                .await
        });
        Self {
            epoch: None,
            after_sequence: None,
            events,
            call,
        }
    }

    async fn next_message(&mut self) -> TestResult<Value> {
        while let Some(notification) = self.events.recv().await {
            if let Some(cursor) = notification.cursor {
                self.epoch = Some(cursor.epoch);
                self.after_sequence = Some(cursor.after_sequence);
            }
            if notification.event.get("kind").and_then(Value::as_str) != Some("snapshotEnd") {
                return Ok(notification.event);
            }
        }
        let result = (&mut self.call).await??;
        Err(format!(
            "observation ended before the expected event: {:?}",
            result.end_reason
        )
        .into())
    }
}

impl Drop for HubEventFollow {
    fn drop(&mut self) {
        self.call.abort();
    }
}

async fn watch_turn(
    observer: &mut HubEventFollow,
    terminal: &'static str,
    mut events: Vec<Value>,
) -> TestResult<Vec<Value>> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let notification = tokio::time::timeout_at(deadline, observer.next_message())
            .await
            .map_err(|_| format!("hub did not publish {terminal}; observed: {events:?}"))??;
        let event = notification
            .get("event")
            .cloned()
            .ok_or_else(|| format!("missing hub event: {notification:?}; observed: {events:?}"))?;
        let done = event.get("kind").and_then(Value::as_str) == Some(terminal);
        events.push(event);
        if done {
            break Ok(events);
        }
    }
}

fn assert_no_interaction_events(events: &[Value]) -> TestResult {
    if events.iter().any(|event| {
        matches!(
            event["kind"].as_str(),
            Some("interactionRequested" | "interactionResolved")
        )
    }) {
        return Err("a held provider operation published an interaction".into());
    }
    Ok(())
}

async fn listed_state(
    client: &CollaborationClient,
    target: &SessionRef,
) -> TestResult<ProviderSessionState> {
    let listing = client
        .list_provider_sessions(ProviderSessionListParams {
            endpoint: target.endpoint.clone(),
            view: NativeSessionView::Stored,
            scope: NativeSessionScope::Any,
            source: NativeSessionSource::All,
            query: None,
            page_size: 10,
            cursor: None,
        })
        .await?;
    let summary = listing
        .sessions
        .into_iter()
        .find(|session| session.target() == target)
        .ok_or("target omitted from provider session list")?;
    match summary {
        collaboration_protocol::ProviderSessionSummary::HostedProvider { state, .. } => Ok(state),
        collaboration_protocol::ProviderSessionSummary::ClaudeCodeInteractive { .. }
        | collaboration_protocol::ProviderSessionSummary::ClaudeCodeBackground { .. } => {
            Err("expected a Router-hosted provider session".into())
        }
    }
}

async fn wait_for_retired_endpoint(
    client: &CollaborationClient,
    target: &SessionRef,
) -> TestResult {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let inventory = client.list_endpoints().await?;
            let endpoint = inventory
                .endpoints
                .iter()
                .find(|entry| entry.endpoint == target.endpoint)
                .ok_or("provider endpoint disappeared after exit")?;
            if matches!(
                endpoint.availability,
                EndpointAvailability::Unavailable { .. }
            ) {
                return Ok::<(), Box<dyn std::error::Error>>(());
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .map_err(|_| "provider endpoint did not publish retirement")?
}

#[tokio::test]
async fn provider_exit_projects_lost_turn_and_unloads_session() -> TestResult {
    let root = tempfile::tempdir()?;
    let runtime = start_host(root.path()).await?;
    let client = CollaborationClient::connect(root.path(), "exit-control", "1").await?;
    let (target, actor, approver, generation) = create_session(&client, root.path()).await?;
    let mut observer = HubEventFollow::new(&client, &target);
    let _prompt = prompt(&client, &target, &actor, &approver, &generation)?;
    let initial_events = watch_turn(&mut observer, "turnStarted", Vec::new()).await?;
    // The streamed turn-start event proves this call is attached before the exit.
    if observer.call.is_finished() {
        return Err("observation ended before provider exit".into());
    }
    let mut exit = tokio::net::UnixStream::connect(root.path().join("exit.sock")).await?;
    use tokio::io::AsyncWriteExt as _;
    exit.write_all(b"x").await?;
    let events = watch_turn(&mut observer, "turnEnded", initial_events).await?;
    assert_no_interaction_events(&events)?;
    let turn_ended = events
        .iter()
        .find(|event| event.get("kind").and_then(Value::as_str) == Some("turnEnded"))
        .ok_or("lost turn missing")?;
    if turn_ended.get("outcome") != Some(&json!({"kind":"lost","reason":"providerRetired"})) {
        return Err(format!("expected provider-retired lost turn: {turn_ended:?}").into());
    }
    let state = listed_state(&client, &target).await?;
    if state != ProviderSessionState::Unloaded {
        return Err(format!("retired Session remained in {state:?}").into());
    }
    drop(observer);
    runtime.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn observation_resume_after_provider_retirement_is_unavailable() -> TestResult {
    // Arrange: an attached observer has a cursor at the held turn.
    let root = tempfile::tempdir()?;
    let runtime = start_host(root.path()).await?;
    let client = CollaborationClient::connect(root.path(), "retired-observer", "1").await?;
    let (target, actor, approver, generation) = create_session(&client, root.path()).await?;
    let mut observer = HubEventFollow::new(&client, &target);
    let _prompt = prompt(&client, &target, &actor, &approver, &generation)?;
    watch_turn(&mut observer, "turnStarted", Vec::new()).await?;
    let request = BoundedObservationRequest {
        target: target.clone(),
        timeout_seconds: 1,
        max_events: 64,
        max_bytes: 1_048_576,
        after_sequence: Some(observer.after_sequence.ok_or("missing pending cursor")?),
        epoch: Some(observer.epoch.ok_or("missing observation epoch")?),
        service_epoch: None,
    };
    let mut exit = tokio::net::UnixStream::connect(root.path().join("exit.sock")).await?;
    use tokio::io::AsyncWriteExt as _;

    // Act: hold the continuation until retirement publication has won the race.
    exit.write_all(b"x").await?;
    wait_for_retired_endpoint(&client, &target).await?;
    drop(observer);
    let resumed = client.observe_provider_session(request).await;

    // Assert: the existing contract rejects attachment to the retired endpoint.
    let Err(ClientError::Rejected {
        code: -32050,
        data: Some(data),
    }) = resumed
    else {
        return Err(format!("unexpected retired observation response: {resumed:?}").into());
    };
    if data.get("kind") != Some(&json!("unavailable"))
        || data.get("stage") != Some(&json!("inspect"))
    {
        return Err(format!("unexpected retired observation rejection: {data:?}").into());
    }
    runtime.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn explicit_cancel_ends_held_turn_and_keeps_peer_session_usable() -> TestResult {
    let root = tempfile::tempdir()?;
    let runtime = start_host(root.path()).await?;
    let client = CollaborationClient::connect(root.path(), "cancel-control", "1").await?;
    let (target, actor, approver, generation) = create_session(&client, root.path()).await?;
    let (peer, _, _, _) = create_session(&client, root.path()).await?;
    let mut observer = HubEventFollow::new(&client, &target);
    let (prompt_id, _prompt) = prompt(&client, &target, &actor, &approver, &generation)?;
    let initial_events = watch_turn(&mut observer, "turnStarted", Vec::new()).await?;
    let cancel_id = OperationId::generate();
    submit_provider_cancel(
        &client,
        ConversationCancelRequest {
            operation_id: cancel_id.clone(),
            target_operation_id: prompt_id,
            target: target.clone(),
            generation: Some(generation.clone()),
            requested_by: actor.clone().into(),
            approver: approver.clone(),
        },
    )
    .await?;
    let mut release = tokio::net::UnixStream::connect(root.path().join("exit.sock")).await?;
    use tokio::io::AsyncWriteExt as _;
    release.write_all(b"c").await?;
    let events = watch_turn(&mut observer, "turnEnded", initial_events).await?;
    assert_no_interaction_events(&events)?;
    let state = listed_state(&client, &target).await?;
    if state != ProviderSessionState::Idle {
        return Err(format!("cancelled Session remained in {state:?}").into());
    }
    let (peer_prompt, peer_task) = prompt(&client, &peer, &actor, &approver, &generation)?;
    peer_task.await??;
    let peer_result = client
        .wait_for_provider_conversation_operation(ConversationOperationWaitRequest {
            operation_id: peer_prompt,
            timeout_seconds: PositiveSeconds::try_from(3)?,
        })
        .await?;
    if !matches!(
        peer_result.output,
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::PromptCompleted { .. }
        }
    ) {
        return Err(format!(
            "peer Session failed after explicit cancel: {:?}",
            peer_result.output
        )
        .into());
    }
    drop(observer);
    runtime.shutdown().await?;
    Ok(())
}
