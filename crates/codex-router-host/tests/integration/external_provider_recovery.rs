use codex_router_host::{
    ExternalProviderLaunch, ExternalProviderRuntime, ExternalProviderSupervisor,
};
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    CodexGeneration, ConversationAdmissionState, ConversationCreateRequest,
    ConversationLoadRequest, ConversationOperationReconcileRequest,
    ConversationOperationShowRequest, EndpointId, EndpointRef, GenerationNumber, NonEmptyText,
    OperationId, ProviderBindingId, ProviderBindingIdentity, ProviderCapabilities,
    ProviderCapability, ProviderCapabilityEvidence, ProviderCapabilityName,
    ProviderCapabilityStatus, ProviderKind, ProviderOperationEffect, ProviderOperationKind,
    ProviderOperationStage, ProviderReconciliationState, ProviderRequestedPolicy,
    ProviderRuntimeIdentity, ProviderTransport, ProviderWorkingDirectory, RouterAccess, SessionId,
    SessionRef, UuidIdentity,
};
use std::{path::Path, path::PathBuf, process::Command, sync::Arc};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderOperationAdmission;
use tokio::sync::Mutex;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const CHILD_MODE: &str = "CODEX_ROUTER_PROVIDER_RECOVERY_CHILD";
const DATABASE_PATH: &str = "CODEX_ROUTER_PROVIDER_RECOVERY_DATABASE";
const DISPATCH_LOG_PATH: &str = "CODEX_ROUTER_PROVIDER_RECOVERY_DISPATCH_LOG";
const OPERATION_ID: &str = "CODEX_ROUTER_PROVIDER_RECOVERY_OPERATION_ID";

macro_rules! ensure {
    ($condition:expr) => {
        if !$condition {
            return Err(format!("assertion failed: {}", stringify!($condition)).into());
        }
    };
}

macro_rules! ensure_eq {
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
}

fn endpoint() -> TestResult<EndpointRef> {
    Ok(EndpointRef {
        service_id: UuidIdentity::try_from("0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89".to_owned())?,
        endpoint_id: EndpointId::try_from("claude-local".to_owned())?,
    })
}

fn generation() -> TestResult<CodexGeneration> {
    Ok(CodexGeneration {
        service_epoch: UuidIdentity::try_from("1ff962c5-7fa3-4c18-a5ca-1bbe8db09e80".to_owned())?,
        generation: GenerationNumber::try_from(1)?,
    })
}

fn binding() -> TestResult<ProviderBindingIdentity> {
    Ok(ProviderBindingIdentity {
        endpoint: endpoint()?,
        binding_id: ProviderBindingId::try_from("claude-recovery-binding".to_owned())?,
        runtime: ProviderRuntimeIdentity {
            provider: ProviderKind::ClaudeCode,
            runtime_name: NonEmptyText::try_from("recovery-fixture".to_owned())?,
            runtime_version: Some(NonEmptyText::try_from("1".to_owned())?),
        },
        transport: ProviderTransport::StdioAcp,
        generation: generation()?,
        capabilities: ProviderCapabilities::try_from(vec![
            ProviderCapability {
                name: ProviderCapabilityName::Create,
                status: ProviderCapabilityStatus::Supported,
                evidence: ProviderCapabilityEvidence::Advertised,
            },
            ProviderCapability {
                name: ProviderCapabilityName::Load,
                status: ProviderCapabilityStatus::Supported,
                evidence: ProviderCapabilityEvidence::Advertised,
            },
        ])?,
    })
}

fn restarted_binding() -> TestResult<ProviderBindingIdentity> {
    let mut restarted = binding()?;
    restarted.binding_id =
        ProviderBindingId::try_from("claude-recovery-binding-after-restart".to_owned())?;
    restarted.generation.generation = GenerationNumber::try_from(2)?;
    Ok(restarted)
}

fn requester() -> TestResult<SessionRef> {
    Ok(SessionRef {
        endpoint: endpoint()?,
        session_id: SessionId::try_from("recovery-requester".to_owned())?,
    })
}

fn target() -> TestResult<SessionRef> {
    Ok(SessionRef {
        endpoint: endpoint()?,
        session_id: SessionId::try_from("known-provider-session".to_owned())?,
    })
}

fn policy() -> ProviderRequestedPolicy {
    ProviderRequestedPolicy {
        access: RouterAccess::WriteRestricted,
    }
}

fn working_directory() -> TestResult<ProviderWorkingDirectory> {
    Ok(ProviderWorkingDirectory::try_from("/tmp".to_owned())?)
}

fn launch(arguments: Vec<String>) -> ExternalProviderLaunch {
    let script = node_test_fixture::fixture_program("provider-recovery-agent.ts");
    ExternalProviderLaunch {
        env_policy: Default::default(),
        persistence_target: acp_client_runtime::ProviderPersistenceTarget::Unspecified,
        executable: PathBuf::from("node"),
        arguments: std::iter::once(script.to_string_lossy().into_owned())
            .chain(arguments)
            .collect(),
        environment: vec![],
    }
}

fn held_dispatch_fixture(
    dispatch_log: &Path,
    expected_method: &str,
    signal_path: &Path,
) -> ExternalProviderLaunch {
    let process_id_path = dispatch_log.with_extension("pid");
    launch(vec![
        "held".to_owned(),
        dispatch_log.to_string_lossy().into_owned(),
        process_id_path.to_string_lossy().into_owned(),
        expected_method.to_owned(),
        signal_path.to_string_lossy().into_owned(),
    ])
}

fn reopened_provider_fixture(dispatch_log: &Path) -> ExternalProviderLaunch {
    launch(vec![
        "reopened".to_owned(),
        dispatch_log.to_string_lossy().into_owned(),
    ])
}

async fn supervisor(
    database_path: &Path,
    runtime: ExternalProviderRuntime,
    fixture_clock: Arc<router_clock::ManualClock>,
) -> TestResult<ExternalProviderSupervisor> {
    supervisor_with_binding(database_path, runtime, binding()?, fixture_clock).await
}

async fn supervisor_with_binding(
    database_path: &Path,
    runtime: ExternalProviderRuntime,
    binding: ProviderBindingIdentity,
    fixture_clock: Arc<router_clock::ManualClock>,
) -> TestResult<ExternalProviderSupervisor> {
    let store = ProviderOperationStore::open(database_path).await?;
    Ok(ExternalProviderSupervisor::new(
        vec![runtime.into_binding(binding)],
        Arc::new(Mutex::new(store)),
        fixture_clock,
    )?)
}

#[cfg(unix)]
#[tokio::test]
async fn crash_child_records_durable_boundary() -> TestResult {
    let fixture_clock = crate::provider_test_clock();
    let Ok(mode) = std::env::var(CHILD_MODE) else {
        return Ok(());
    };
    let database_path = PathBuf::from(std::env::var(DATABASE_PATH)?);
    let dispatch_log = PathBuf::from(std::env::var(DISPATCH_LOG_PATH)?);
    let operation_id = OperationId::try_from(std::env::var(OPERATION_ID)?)?;

    if mode == "admission" {
        let mut store = ProviderOperationStore::open(&database_path).await?;
        store
            .admit(ProviderOperationAdmission {
                operation_id,
                operation_kind: ProviderOperationKind::ConversationCreate,
                binding: collaboration_protocol::ConversationBindingIdentity::ExternalProvider {
                    binding: binding()?,
                },
                admitted_at_ms: 1,
            })
            .await?;
        std::process::exit(71);
    }

    let expected_method = if mode == "create" {
        "session/new"
    } else {
        "session/load"
    };
    let signal_path = dispatch_log.with_extension("sock");
    let dispatch_events = tokio::net::UnixListener::bind(&signal_path)?;
    let runtime = ExternalProviderRuntime::initialize(
        held_dispatch_fixture(&dispatch_log, expected_method, &signal_path),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        fixture_clock.clone(),
    )
    .await?;
    let fixture_retirement = runtime.retirement();
    let backend = supervisor(&database_path, runtime, fixture_clock).await?;
    let actor = requester()?;
    if mode == "create" {
        backend
            .create(ConversationCreateRequest {
                session_kind: None,
                work_roots: Vec::new(),
                settings: Some(collaboration_protocol::ProviderRequestedSettings {
                    mode: Some("auto".into()),
                    ..collaboration_protocol::ProviderRequestedSettings::default()
                }),
                operation_id,
                endpoint: endpoint()?,
                generation: Some(generation()?),
                working_directory: working_directory()?,
                created_by: (actor.clone()).into(),
                approver: (actor.clone()).into(),
                requested_policy: policy(),

                target_machine_id: None,
                full_access_approval_id: None,
            })
            .await
            .map_err(|error| format!("create admission failed: {error:?}"))?;
    } else {
        backend
            .load(ConversationLoadRequest {
                operation_id,
                target: target()?,
                generation: Some(generation()?),
                working_directory: working_directory()?,
                requested_by: (actor.clone()).into(),
                approver: (actor.clone()).into(),
                requested_policy: policy(),
            })
            .await
            .map_err(|error| format!("load admission failed: {error:?}"))?;
    }
    use tokio::io::AsyncReadExt as _;
    let (mut notice, _) =
        crate::provider_socket_event(&dispatch_events, &fixture_retirement).await?;
    let mut sent = String::new();
    notice.read_to_string(&mut sent).await?;
    ensure_eq!(sent, expected_method);
    std::process::exit(72);
}

#[cfg(unix)]
fn run_crash_child(
    mode: &str,
    database_path: &Path,
    dispatch_log: &Path,
    operation_id: &OperationId,
) -> TestResult {
    let status = Command::new(std::env::current_exe()?)
        .arg("--exact")
        .arg(crate::child_test_selector(
            module_path!(),
            "crash_child_records_durable_boundary",
        ))
        .arg("--nocapture")
        .env(CHILD_MODE, mode)
        .env(DATABASE_PATH, database_path)
        .env(DISPATCH_LOG_PATH, dispatch_log)
        .env(OPERATION_ID, operation_id.as_str())
        .status()?;
    ensure_eq!(
        status.code(),
        Some(if mode == "admission" { 71 } else { 72 })
    );
    if mode != "admission" {
        assert_provider_process_exited(&dispatch_log.with_extension("pid"))?;
    }
    Ok(())
}

#[cfg(unix)]
fn assert_provider_process_exited(process_id_path: &Path) -> TestResult {
    let process_id = std::fs::read_to_string(process_id_path)?.parse::<i32>()?;
    let process_id = rustix::process::Pid::from_raw(process_id).ok_or("invalid provider PID")?;
    if matches!(
        rustix::process::test_kill_process(process_id),
        Err(rustix::io::Errno::SRCH)
    ) {
        return Ok(());
    }
    observe_fixture_exit(process_id)
}

#[cfg(target_os = "macos")]
fn observe_fixture_exit(process_id: rustix::process::Pid) -> TestResult {
    use nix::sys::event::{EventFilter, EventFlag, FilterFlag, KEvent, Kqueue};
    let queue = Kqueue::new()?;
    let subject = usize::try_from(process_id.as_raw_nonzero().get())?;
    let watch = KEvent::new(
        subject,
        EventFilter::EVFILT_PROC,
        EventFlag::EV_ADD | EventFlag::EV_ONESHOT,
        FilterFlag::NOTE_EXIT,
        0,
        0,
    );
    match queue.kevent(&[watch], &mut [], None) {
        Ok(_) => {}
        Err(nix::errno::Errno::ESRCH) => return Ok(()),
        Err(error) => return Err(error.into()),
    }
    let mut events = [watch];
    let received = queue.kevent(&[], &mut events, None)?;
    let [event] = events;
    ensure_eq!(received, 1);
    ensure_eq!(event.ident(), subject);
    ensure!(event.fflags().contains(FilterFlag::NOTE_EXIT));
    Ok(())
}

#[cfg(target_os = "linux")]
fn observe_fixture_exit(process_id: rustix::process::Pid) -> TestResult {
    use rustix::{
        event::{PollFd, PollFlags, poll},
        process::{PidfdFlags, pidfd_open},
    };
    let descriptor = match pidfd_open(process_id, PidfdFlags::empty()) {
        Ok(descriptor) => descriptor,
        Err(rustix::io::Errno::SRCH) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let mut descriptors = [PollFd::new(&descriptor, PollFlags::IN)];
    let received = poll(&mut descriptors, None)?;
    let [event] = descriptors;
    ensure_eq!(received, 1);
    ensure!(event.revents().contains(PollFlags::IN));
    Ok(())
}

#[cfg(unix)]
async fn reopened_supervisor(
    database_path: &Path,
    replay_log: &Path,
) -> TestResult<ExternalProviderSupervisor> {
    let fixture_clock = crate::provider_test_clock();
    let runtime = ExternalProviderRuntime::initialize(
        reopened_provider_fixture(replay_log),
        std::sync::Arc::new(acp_provider_adapters::StandardAcpBehavior),
        fixture_clock.clone(),
    )
    .await?;
    supervisor_with_binding(database_path, runtime, restarted_binding()?, fixture_clock).await
}

#[cfg(unix)]
#[tokio::test]
async fn host_restart_preserves_admission_without_claiming_effect() -> TestResult {
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")?;
    let database_path = root.path().join("provider-operations.sqlite");
    let dispatch_log = root.path().join("dispatch.log");
    let replay_log = root.path().join("replay.log");
    let operation_id = OperationId::generate();
    run_crash_child("admission", &database_path, &dispatch_log, &operation_id)?;

    let backend = reopened_supervisor(&database_path, &replay_log).await?;
    let shown = backend
        .show(ConversationOperationShowRequest {
            operation_id: operation_id.clone(),
        })
        .await
        .map_err(|error| format!("show failed: {error:?}"))?;
    ensure_eq!(shown.stage, ProviderOperationStage::Admitted);
    ensure_eq!(shown.effect, ProviderOperationEffect::None);
    ensure_eq!(
        shown.reconciliation,
        ProviderReconciliationState::Unresolved
    );
    ensure!(shown.target.is_none());
    ensure!(!dispatch_log.exists());
    ensure!(!replay_log.exists());
    backend.shutdown().await?;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn crash_after_create_dispatch_reopens_unknown_and_never_replays() -> TestResult {
    verify_dispatched_crash("create", None).await
}

#[cfg(unix)]
#[tokio::test]
async fn crash_after_load_dispatch_retains_known_target_and_never_replays() -> TestResult {
    verify_dispatched_crash("load", Some(target()?)).await
}

#[cfg(unix)]
async fn verify_dispatched_crash(mode: &str, expected_target: Option<SessionRef>) -> TestResult {
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")?;
    let database_path = root.path().join("provider-operations.sqlite");
    let dispatch_log = root.path().join("dispatch.log");
    let replay_log = root.path().join("replay.log");
    let operation_id = OperationId::generate();
    run_crash_child(mode, &database_path, &dispatch_log, &operation_id)?;
    ensure_eq!(
        std::fs::read_to_string(&dispatch_log)?,
        format!("session/{mode}\n").replace("create", "new")
    );

    let backend = reopened_supervisor(&database_path, &replay_log).await?;
    let shown = backend
        .show(ConversationOperationShowRequest {
            operation_id: operation_id.clone(),
        })
        .await
        .map_err(|error| format!("show failed: {error:?}"))?;
    ensure_eq!(shown.stage, ProviderOperationStage::MayHaveDispatched);
    ensure_eq!(shown.effect, ProviderOperationEffect::Unknown);
    ensure_eq!(
        shown.reconciliation,
        ProviderReconciliationState::Unresolved
    );
    ensure_eq!(shown.target, expected_target);

    let actor = requester()?;
    let duplicate = if mode == "create" {
        backend
            .create(ConversationCreateRequest {
                session_kind: None,
                work_roots: Vec::new(),
                settings: Some(collaboration_protocol::ProviderRequestedSettings {
                    mode: Some("auto".into()),
                    ..collaboration_protocol::ProviderRequestedSettings::default()
                }),
                operation_id: operation_id.clone(),
                endpoint: endpoint()?,
                generation: Some(generation()?),
                working_directory: working_directory()?,
                created_by: (actor.clone()).into(),
                approver: (actor.clone()).into(),
                requested_policy: policy(),

                target_machine_id: None,
                full_access_approval_id: None,
            })
            .await
    } else {
        backend
            .load(ConversationLoadRequest {
                operation_id: operation_id.clone(),
                target: target()?,
                generation: Some(generation()?),
                working_directory: working_directory()?,
                requested_by: (actor.clone()).into(),
                approver: (actor.clone()).into(),
                requested_policy: policy(),
            })
            .await
    }
    .map_err(|error| format!("duplicate operation failed: {error:?}"))?;
    ensure_eq!(duplicate.admission, ConversationAdmissionState::Existing);

    let reconciled = backend
        .reconcile(ConversationOperationReconcileRequest {
            operation_id: operation_id.clone(),
        })
        .await
        .map_err(|error| format!("reconcile failed: {error:?}"))?;
    ensure_eq!(reconciled.operation_id, operation_id.clone());
    ensure_eq!(reconciled.effect, ProviderOperationEffect::Unknown);
    ensure_eq!(reconciled.target, expected_target);
    ensure_eq!(
        reconciled.reconciliation,
        ProviderReconciliationState::NotReconcilable
    );

    let after_reconcile = backend
        .show(ConversationOperationShowRequest {
            operation_id: operation_id.clone(),
        })
        .await
        .map_err(|error| format!("show after reconcile failed: {error:?}"))?;
    ensure_eq!(
        after_reconcile.reconciliation,
        ProviderReconciliationState::NotReconcilable
    );
    ensure_eq!(after_reconcile.effect, ProviderOperationEffect::Unknown);
    ensure!(!replay_log.exists());
    let fresh_operation_id = OperationId::generate();
    let restarted_generation = restarted_binding()?.generation;
    let fresh = if mode == "create" {
        backend
            .create(ConversationCreateRequest {
                session_kind: None,
                work_roots: Vec::new(),
                settings: Some(collaboration_protocol::ProviderRequestedSettings {
                    mode: Some("auto".into()),
                    ..collaboration_protocol::ProviderRequestedSettings::default()
                }),
                operation_id: fresh_operation_id.clone(),
                endpoint: endpoint()?,
                generation: Some(restarted_generation),
                working_directory: working_directory()?,
                created_by: (actor.clone()).into(),
                approver: (actor).into(),
                requested_policy: policy(),

                target_machine_id: None,
                full_access_approval_id: None,
            })
            .await
    } else {
        backend
            .load(ConversationLoadRequest {
                operation_id: fresh_operation_id.clone(),
                target: target()?,
                generation: Some(restarted_generation),
                working_directory: working_directory()?,
                requested_by: (actor.clone()).into(),
                approver: (actor).into(),
                requested_policy: policy(),
            })
            .await
    };
    let fresh =
        fresh.map_err(|failure| format!("new generation refused fresh operation: {failure:?}"))?;
    ensure_eq!(fresh.admission, ConversationAdmissionState::Admitted);
    let settled = backend
        .wait(collaboration_protocol::ConversationOperationWaitRequest {
            operation_id: fresh_operation_id,
            timeout_seconds: collaboration_protocol::PositiveSeconds::try_from(5)?,
        })
        .await
        .map_err(|failure| format!("fresh operation wait failed: {failure:?}"))?;
    ensure_eq!(settled.operation.effect, ProviderOperationEffect::Applied);
    let historical = backend
        .show(ConversationOperationShowRequest { operation_id })
        .await
        .map_err(|failure| format!("historical readback failed: {failure:?}"))?;
    ensure_eq!(
        serde_json::to_value(historical)?,
        serde_json::to_value(after_reconcile)?
    );
    backend.shutdown().await?;
    ensure_eq!(
        std::fs::read_to_string(replay_log)?,
        format!("session/{mode}\n").replace("create", "new")
    );
    Ok(())
}
