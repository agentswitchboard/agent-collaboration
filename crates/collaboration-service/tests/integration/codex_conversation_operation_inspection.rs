use codex_acp_adapter::ConversationOperationRecorder;
use collaboration_protocol::{
    CodexGeneration, EndpointId, EndpointRef, NonEmptyText, OperationId, SessionId, SessionRef,
    UuidIdentity,
};
use collaboration_runtime::CodexConversationOperationRecorder;
use collaboration_service::ApplicationFixture;

use crate::served_api;
use serde_json::{Value, json};
use std::sync::Arc;
use switchboard_session_store::ProviderOperationStore;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

macro_rules! check_eq {
    ($left:expr, $right:expr) => {{
        let left = &$left;
        let right = &$right;
        if left != right {
            return Err(format!(
                "assertion failed: {} == {}: left={left:?}, right={right:?}",
                stringify!($left),
                stringify!($right)
            )
            .into());
        }
    }};
    ($left:expr, $right:expr, $message:expr) => {{
        let left = &$left;
        let right = &$right;
        if left != right {
            return Err(format!(
                "assertion failed: {} == {}: left={left:?}, right={right:?}: {}",
                stringify!($left),
                stringify!($right),
                $message
            )
            .into());
        }
    }};
}

async fn call(served: &served_api::ServedApi, tool: &str, params: Value) -> TestResult<Value> {
    Ok(served.call(tool, params).await?)
}

#[tokio::test]
async fn codex_create_operation_is_inspectable_and_reconcilable_through_the_api() -> TestResult {
    let path = std::env::temp_dir().join(format!(
        "codex-operation-inspection-{}.sqlite",
        OperationId::generate().as_str()
    ));
    let store = Arc::new(tokio::sync::Mutex::new(
        ProviderOperationStore::open(&path).await?,
    ));
    let service_id = UuidIdentity::try_from("019f0000-0000-7000-8000-000000000001".to_owned())?;
    let endpoint = EndpointRef {
        service_id: service_id.clone(),
        endpoint_id: EndpointId::try_from("codex-local".to_owned())?,
    };
    let recorder = Arc::new(CodexConversationOperationRecorder::new(
        Arc::clone(&store),
        endpoint.clone(),
        NonEmptyText::try_from("/tmp/codex-acp.sock".to_owned())?,
    ));
    let identity = ApplicationFixture::new(
        &String::from(service_id),
        "019f0000-0000-7000-8000-000000000002",
    )?
    .with_provider_operation_store(Arc::clone(&store))
    .with_codex_conversation_recorder(Arc::clone(&recorder));
    let served = served_api::ServedApi::start(identity)?;

    let generation: CodexGeneration = serde_json::from_value(
        json!({"serviceEpoch":"019f0000-0000-7000-8000-000000000002","generation":1}),
    )?;
    let operation_id = OperationId::generate();
    recorder.admit_create(&operation_id, &generation).await?;
    recorder.before_native_dispatch(&operation_id).await?;
    let shown = call(
        &served,
        "conversation_operation_show",
        json!({"operationId":operation_id}),
    )
    .await?;
    check_eq!(shown["result"]["stage"], "mayHaveDispatched");
    check_eq!(shown["result"]["binding"]["kind"], "codexAcp");
    let pending = call(
        &served,
        "conversation_operation_wait",
        json!({"operationId":operation_id,"timeoutSeconds":1}),
    )
    .await?;
    check_eq!(pending["result"]["output"]["kind"], "pending");

    let session_id = SessionId::try_from("created-thread".to_owned())?;
    recorder
        .record_created(&operation_id, &session_id, &permission_mode_report())
        .await?;
    let settled = call(
        &served,
        "conversation_operation_wait",
        json!({"operationId":operation_id,"timeoutSeconds":1}),
    )
    .await?;
    check_eq!(
        settled["result"]["operation"]["target"]["sessionId"],
        "created-thread",
        "{settled}"
    );
    check_eq!(
        settled["result"]["operation"]["reconciliation"],
        "confirmed"
    );
    let reconciled = call(
        &served,
        "conversation_operation_reconcile",
        json!({"operationId":operation_id}),
    )
    .await?;
    check_eq!(reconciled["result"]["reconciliation"], "confirmed");

    let recovered_id = OperationId::generate();
    recorder.admit_create(&recovered_id, &generation).await?;
    recorder.before_native_dispatch(&recovered_id).await?;
    store
        .lock()
        .await
        .record_target(
            &recovered_id,
            &SessionRef {
                endpoint,
                session_id: SessionId::try_from("recovered-thread".to_owned())?,
            },
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    recorder.record_failure(&recovered_id, false).await?;
    let recovered = call(
        &served,
        "conversation_operation_reconcile",
        json!({"operationId":recovered_id}),
    )
    .await?;
    check_eq!(recovered["result"]["effect"], "applied");
    check_eq!(recovered["result"]["reconciliation"], "confirmed");
    check_eq!(
        recovered["result"]["target"]["sessionId"],
        "recovered-thread"
    );

    let unknown_id = OperationId::generate();
    recorder.admit_create(&unknown_id, &generation).await?;
    recorder.before_native_dispatch(&unknown_id).await?;
    recorder.record_failure(&unknown_id, false).await?;
    let unknown = call(
        &served,
        "conversation_operation_reconcile",
        json!({"operationId":unknown_id}),
    )
    .await?;
    check_eq!(unknown["result"]["effect"], "unknown");
    check_eq!(unknown["result"]["reconciliation"], "notReconcilable");

    served.stop().await?;
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    Ok(())
}

/// A create-time permission-mode report for recorder tests that only need one.
pub(crate) fn permission_mode_report() -> collaboration_protocol::CodexPermissionModeReport {
    collaboration_protocol::CodexPermissionModeReport {
        access: collaboration_protocol::RouterAccess::WorkspaceWrite,
        requested_mode: None,
        actual: Some("auto".to_owned()),
        reason: None,
    }
}

use collaboration_protocol::{
    ConversationCloseRequest, ConversationOperationFailureKind as FailureKind,
    ConversationReopenRequest, ProviderIdentity,
};
use collaboration_service::collaboration_application::{
    ConversationFailure, ConversationOperations, SavedSessionChange, SavedSessionControl,
    SavedSessionControlPort,
};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Replace only the registration call. Real service admission, generation
/// checks, operation persistence and restart replay remain under test.
struct RecordedControl {
    changes: AtomicUsize,
    live: Option<CodexGeneration>,
}

impl SavedSessionControlPort for RecordedControl {
    fn require_open<'a>(
        &'a self,
        _: &'a SessionRef,
    ) -> futures_util::future::BoxFuture<'a, Result<(), FailureKind>> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn codex_binding<'a>(
        &'a self,
        _: &'a SessionRef,
    ) -> futures_util::future::BoxFuture<'a, Option<(CodexGeneration, NonEmptyText)>> {
        let path = NonEmptyText::try_from("codex-acp.sock".to_owned()).ok();
        Box::pin(std::future::ready(self.live.clone().zip(path)))
    }
    fn release(&self, _: &SessionRef) {}
    fn change(
        &self,
        _: SavedSessionChange,
        _: OperationId,
        _: SessionRef,
        _: ProviderIdentity,
    ) -> collaboration_contracts::ProviderConversationFuture<'_, ()> {
        self.changes.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(Ok(())))
    }
}

const CONTROL_SERVICE_ID: &str = "019f0000-0000-7000-8000-000000000001";
const CONTROL_SERVICE_EPOCH: &str = "019f0000-0000-7000-8000-000000000002";

async fn saved_controls(
    path: &std::path::Path,
    port: Arc<RecordedControl>,
) -> TestResult<ConversationOperations> {
    let identity = ApplicationFixture::new(CONTROL_SERVICE_ID, CONTROL_SERVICE_EPOCH)?;
    let store = ProviderOperationStore::open(path).await?;
    Ok(ConversationOperations::new(
        identity.router_identity(),
        None,
        Some(Arc::new(tokio::sync::Mutex::new(store))),
        None,
        identity.endpoint_directory(),
    )
    .with_saved_session_control(SavedSessionControl {
        port,
        close_provider: None,
        clock: Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        tasks: tokio_util::task::TaskTracker::new(),
        hub: None,
    }))
}

#[tokio::test]
async fn offline_control_replays_across_restart_but_cannot_satisfy_a_live_generation_fence()
-> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("operations.sqlite");
    let port = Arc::new(RecordedControl {
        changes: AtomicUsize::new(0),
        live: None,
    });
    let old = saved_controls(&path, port.clone()).await?;
    let current: CodexGeneration =
        serde_json::from_value(json!({"serviceEpoch":CONTROL_SERVICE_EPOCH,"generation":2}))?;
    let target = SessionRef {
        endpoint: EndpointRef {
            service_id: UuidIdentity::try_from(CONTROL_SERVICE_ID.to_owned())?,
            endpoint_id: EndpointId::try_from("codex-local".to_owned())?,
        },
        session_id: SessionId::try_from("sleeping".to_owned())?,
    };
    let owner = ProviderIdentity::try_human("owner".to_owned())?;
    let mut close = ConversationCloseRequest {
        target: target.clone(),
        operation_id: OperationId::generate(),
        generation: Some(current.clone()),
        requested_by: owner.clone(),
        approver: owner.clone(),
    };
    let mut foreign = close.clone();
    foreign.target.endpoint.service_id = current.service_epoch.clone();
    let rejected = old.conversation_close(foreign).await;
    check_eq!(
        matches!(&rejected, Err(ConversationFailure::Operation(error)) if error.kind == FailureKind::InvalidRequest),
        true,
        format!("a foreign service must fail before examining its generation: {rejected:?}")
    );
    let fenced = old.conversation_close(close.clone()).await;
    check_eq!(
        matches!(&fenced, Err(ConversationFailure::Operation(error)) if error.kind == FailureKind::StaleGeneration),
        true,
        format!("an offline session cannot satisfy a live generation: {fenced:?}")
    );
    check_eq!(port.changes.load(Ordering::SeqCst), 0);
    close.generation = None;
    let first = old.conversation_close(close.clone()).await?;
    check_eq!(
        first.operation.binding,
        collaboration_protocol::ConversationBindingIdentity::SavedSession {
            endpoint: target.endpoint.clone()
        }
    );
    drop(old);
    let new = saved_controls(&path, port.clone()).await?;
    close.generation = Some(current.clone());
    let replay = new.conversation_close(close.clone()).await?;
    check_eq!(
        replay.admission,
        collaboration_protocol::ConversationAdmissionState::Existing
    );
    check_eq!(replay.operation.binding, first.operation.binding);
    close.target.session_id = SessionId::try_from("different".to_owned())?;
    check_eq!(
        matches!(new.conversation_close(close).await, Err(ConversationFailure::Operation(error)) if error.kind == FailureKind::InvalidRequest),
        true
    );
    check_eq!(port.changes.load(Ordering::SeqCst), 1);
    let reopen = ConversationReopenRequest {
        target: target.clone(),
        operation_id: OperationId::generate(),
        generation: None,
        requested_by: owner.clone(),
        approver: owner,
    };
    let _ = new.conversation_reopen(reopen.clone()).await?;
    drop(new);
    let restarted = saved_controls(&path, port.clone()).await?;
    let wait = restarted
        .operation_wait(collaboration_protocol::ConversationOperationWaitRequest {
            operation_id: reopen.operation_id,
            timeout_seconds: collaboration_protocol::PositiveSeconds::DEFAULT_SUMMARY_TIMEOUT,
        })
        .await?;
    check_eq!(
        matches!(wait.output, collaboration_protocol::ConversationOperationWaitOutput::Available {
            settlement: collaboration_protocol::ConversationOperationSettlement::Reopened { target: actual }
        } if actual == target),
        true
    );
    check_eq!(port.changes.load(Ordering::SeqCst), 2);
    drop(restarted);

    let live = Arc::new(RecordedControl {
        changes: AtomicUsize::new(0),
        live: Some(current.clone()),
    });
    let service = saved_controls(&path, live.clone()).await?;
    let mut request = ConversationReopenRequest {
        operation_id: OperationId::generate(),
        generation: Some(CodexGeneration {
            generation: 1u64.try_into()?,
            ..current.clone()
        }),
        ..reopen
    };
    check_eq!(
        matches!(service.conversation_reopen(request.clone()).await, Err(ConversationFailure::Operation(error)) if error.kind == FailureKind::StaleGeneration),
        true
    );
    request.generation = Some(current.clone());
    let accepted = service.conversation_reopen(request).await?;
    check_eq!(
        matches!(accepted.operation.binding, collaboration_protocol::ConversationBindingIdentity::CodexAcp { generation, .. } if generation == current),
        true
    );
    check_eq!(live.changes.load(Ordering::SeqCst), 1);
    Ok(())
}
