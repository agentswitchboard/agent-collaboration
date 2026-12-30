//! Host content admission preserves actor authority and ACP block order.

use codex_router_host::{
    ExternalProviderLaunch, ExternalProviderRuntime, ExternalProviderSupervisor,
    ProviderAcpDeliveryRoute, ProviderPromptContentsError, ProviderQueueAdmissionError,
};
use collaboration_protocol::{
    ProviderRequestedPolicy, ProviderWorkingDirectory, RouterAccess, SessionId,
};
use session_event_model::{InputId, PromptContent};
use std::{path::PathBuf, sync::Arc};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderSessionRecord;

use crate::provider_acp_message_fifo_support as support;
use support::{NoLivePeer, available_directory, provider_binding, target};

fn two_block_fixture() -> ExternalProviderLaunch {
    let script = node_test_fixture::fixture_program("provider-content-command-agent.ts");
    ExternalProviderLaunch {
        env_policy: Default::default(),
        persistence_target: acp_client_runtime::ProviderPersistenceTarget::Unspecified,
        executable: PathBuf::from("node"),
        arguments: vec![script.to_string_lossy().into_owned(), "content".to_owned()],
        environment: Vec::new(),
    }
}

#[tokio::test]
async fn non_creator_content_prompt_is_accepted_after_capability_validation() {
    let fixture_clock = crate::provider_test_clock();
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("provider root");
    let target = target();
    let binding = provider_binding(&target);
    let runtime = ExternalProviderRuntime::initialize(
        two_block_fixture(),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        fixture_clock.clone(),
    )
    .await
    .expect("fixture provider");
    let store = Arc::new(tokio::sync::Mutex::new(
        ProviderOperationStore::open(&root.path().join("operations.sqlite"))
            .await
            .expect("store"),
    ));
    store
        .lock()
        .await
        .record_session(&ProviderSessionRecord {
            desired_state: Default::default(),
            antigravity_account_id: None,
            target: target.clone(),
            working_directory: ProviderWorkingDirectory::try_from("/tmp".to_owned()).expect("cwd"),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: target.clone().into(),
            approver: target.clone().into(),
            updated_at_ms: 1,
            resume: Default::default(),
        })
        .await
        .expect("session record");
    let supervisor = Arc::new(
        ExternalProviderSupervisor::new(
            vec![runtime.into_binding(binding.clone())],
            Arc::clone(&store),
            fixture_clock.clone(),
        )
        .expect("supervisor"),
    );
    let created = supervisor
        .open_provider_fixture(&target.endpoint, PathBuf::from("/tmp"))
        .await
        .expect("session/new");
    assert_eq!(created, String::from(target.session_id.clone()));
    let route = ProviderAcpDeliveryRoute::new(
        target.endpoint.service_id.clone(),
        std::iter::once(target.endpoint.clone()).collect(),
        available_directory(&target, &binding),
        Arc::clone(&supervisor),
        store,
        Arc::new(NoLivePeer),
        fixture_clock.clone(),
    );
    let contents = || {
        vec![
            PromptContent::text("Read".into()).expect("text"),
            PromptContent::resource_link(
                "https://example.test/context".into(),
                "context".into(),
                None,
            )
            .expect("resource link"),
        ]
    };
    let mut other_actor = target.clone();
    other_actor.session_id = SessionId::try_from("other-session".to_owned()).expect("actor ID");
    let unsupported = route
        .prompt_contents(
            target.clone(),
            other_actor.clone().into(),
            InputId::generate(),
            session_event_model::ProviderSubmission::plain(vec![
                PromptContent::image("image/png".into(), "aGVsbG8=".into(), None).expect("image"),
            ]),
        )
        .await;
    assert!(matches!(
        unsupported,
        Err(ProviderPromptContentsError::Admission(
            ProviderQueueAdmissionError::UnsupportedContent {
                content_type: "image"
            }
        ))
    ));
    let submitted = route
        .prompt_contents(
            target.clone(),
            other_actor.into(),
            InputId::generate(),
            session_event_model::ProviderSubmission::plain(contents()),
        )
        .await
        .expect("two blocks admitted");
    let settled = collaboration_contracts::ProviderConversationBackend::wait(
        supervisor.as_ref(),
        collaboration_protocol::ConversationOperationWaitRequest {
            operation_id: submitted.operation.operation_id,
            timeout_seconds: collaboration_protocol::PositiveSeconds::try_from(2)
                .expect("wait seconds"),
        },
    )
    .await
    .expect("two-block prompt settles");
    assert!(matches!(
        settled.output,
        collaboration_protocol::ConversationOperationWaitOutput::Available { .. }
    ));
    route.shutdown_queue().await;
    supervisor.shutdown().await.expect("supervisor shutdown");
}

fn cancellable_prompt_fixture(
    dispatch_log: &std::path::Path,
    signal_path: &std::path::Path,
) -> ExternalProviderLaunch {
    let script = node_test_fixture::fixture_program("provider-content-command-agent.ts");
    ExternalProviderLaunch {
        env_policy: Default::default(),
        persistence_target: acp_client_runtime::ProviderPersistenceTarget::Unspecified,
        executable: PathBuf::from("node"),
        arguments: vec![
            script.to_string_lossy().into_owned(),
            "cancel".to_owned(),
            dispatch_log.to_string_lossy().into_owned(),
            signal_path.to_string_lossy().into_owned(),
        ],
        environment: Vec::new(),
    }
}

#[tokio::test]
async fn active_control_turn_cancel_uses_operation_bound_path_and_settles_after_agent_stop() {
    let fixture_clock = crate::provider_test_clock();
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("provider root");
    let dispatch_log = root.path().join("cancel.log");
    let signal_path = root.path().join("cancel-events.sock");
    let dispatch_events = tokio::net::UnixListener::bind(&signal_path).expect("dispatch events");
    let target = target();
    let binding = provider_binding(&target);
    let runtime = ExternalProviderRuntime::initialize(
        cancellable_prompt_fixture(&dispatch_log, &signal_path),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        fixture_clock.clone(),
    )
    .await
    .expect("fixture provider");
    let fixture_retirement = runtime.retirement();
    let store = Arc::new(tokio::sync::Mutex::new(
        ProviderOperationStore::open(&root.path().join("operations.sqlite"))
            .await
            .expect("store"),
    ));
    store
        .lock()
        .await
        .record_session(&ProviderSessionRecord {
            desired_state: Default::default(),
            antigravity_account_id: None,
            target: target.clone(),
            working_directory: ProviderWorkingDirectory::try_from("/tmp".to_owned()).expect("cwd"),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: target.clone().into(),
            approver: target.clone().into(),
            updated_at_ms: 1,
            resume: Default::default(),
        })
        .await
        .expect("session record");
    let supervisor = Arc::new(
        ExternalProviderSupervisor::new(
            vec![runtime.into_binding(binding.clone())],
            Arc::clone(&store),
            fixture_clock.clone(),
        )
        .expect("supervisor"),
    );
    let created = supervisor
        .open_provider_fixture(&target.endpoint, PathBuf::from("/tmp"))
        .await
        .expect("session/new");
    assert_eq!(created, String::from(target.session_id.clone()));
    let route = ProviderAcpDeliveryRoute::new(
        target.endpoint.service_id.clone(),
        std::iter::once(target.endpoint.clone()).collect(),
        available_directory(&target, &binding),
        Arc::clone(&supervisor),
        store,
        Arc::new(NoLivePeer),
        fixture_clock.clone(),
    );
    let idle_cancel = route
        .cancel_active_turn(
            target.clone(),
            target.clone().into(),
            collaboration_contracts::CancelTurn::Current,
        )
        .await;
    assert!(matches!(
        idle_cancel,
        Err(codex_router_host::ProviderCancelActiveTurnError::NoActiveTurn)
    ));
    let prompt = collaboration_contracts::ProviderConversationBackend::prompt(
        supervisor.as_ref(),
        collaboration_protocol::ConversationPromptRequest {
            delivery: collaboration_protocol::MessageDelivery::Auto,
            input_id: None,
            operation_id: collaboration_protocol::OperationId::generate(),
            target: target.clone(),
            generation: Some(binding.generation),
            requested_by: target.clone().into(),
            approver: target.clone().into(),
            prompt: collaboration_protocol::MessageContent::HumanUser {
                text: collaboration_protocol::MessageText::try_from("hold".to_owned())
                    .expect("prompt text"),
            },
        },
    )
    .await
    .expect("Control prompt admitted");
    use tokio::io::AsyncReadExt as _;
    let (mut event, _) = crate::provider_socket_event(&dispatch_events, &fixture_retirement)
        .await
        .expect("agent receives Control prompt");
    let mut dispatched = Vec::new();
    event
        .read_to_end(&mut dispatched)
        .await
        .expect("prompt marker");
    assert_eq!(dispatched, b"prompt");
    let mut other_actor = target.clone();
    other_actor.session_id = SessionId::try_from("other-session".to_owned()).expect("actor ID");
    let cancel = route
        .cancel_active_turn(
            target.clone(),
            other_actor.into(),
            collaboration_contracts::CancelTurn::Current,
        )
        .await
        .expect("active turn cancel admitted");
    let cancelled = collaboration_contracts::ProviderConversationBackend::wait(
        supervisor.as_ref(),
        collaboration_protocol::ConversationOperationWaitRequest {
            operation_id: cancel.operation.operation_id,
            timeout_seconds: collaboration_protocol::PositiveSeconds::try_from(2)
                .expect("wait seconds"),
        },
    )
    .await
    .expect("cancel operation settles");
    assert!(matches!(
        cancelled.output,
        collaboration_protocol::ConversationOperationWaitOutput::Available {
            settlement: collaboration_protocol::ConversationOperationSettlement::CancelRequested { .. }
        }
    ));
    let turn = collaboration_contracts::ProviderConversationBackend::wait(
        supervisor.as_ref(),
        collaboration_protocol::ConversationOperationWaitRequest {
            operation_id: prompt.operation.operation_id,
            timeout_seconds: collaboration_protocol::PositiveSeconds::try_from(2)
                .expect("wait seconds"),
        },
    )
    .await
    .expect("cancelled turn settles");
    assert!(matches!(
        turn.output,
        collaboration_protocol::ConversationOperationWaitOutput::Available {
            settlement: collaboration_protocol::ConversationOperationSettlement::PromptCompleted {
                stop_reason: collaboration_protocol::ProviderPromptStopReason::Cancelled,
                ..
            }
        }
    ));
    assert_eq!(
        std::fs::read_to_string(dispatch_log).expect("dispatch log"),
        "prompt\ncancel\n"
    );
    assert!(matches!(
        route
            .cancel_active_turn(
                target.clone(),
                target.into(),
                collaboration_contracts::CancelTurn::Current
            )
            .await,
        Err(codex_router_host::ProviderCancelActiveTurnError::NoActiveTurn)
    ));
    route.shutdown_queue().await;
    supervisor.shutdown().await.expect("supervisor shutdown");
}
