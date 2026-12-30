//! A scripted stand-in for the running Host's `host.sock`, for the CLI's
//! session tests: it answers one operator exchange after another from a
//! script, records each request, and leaves time to the test's own clock.
use codex_router_host::{
    AppServerCondition, ExecutableRelation, HostCoordinationPaths, HostPhase, HostSnapshot,
    HostSnapshotDimensions, HostTerminalResponse, OperatorFrame, OperatorRequest, RecoveryBudget,
    RemoteControlCondition, RouterCondition, SessionApprovalAction, SessionApprovalStanding,
    SessionApprovalSummary, TerminalClassification, decode_operator_request, encode_operator_frame,
};
use codex_router_secret_store::{
    data_key_custody::{DataKeyCreation, KeyDurability, PooledCredentialDataKey},
    model::SecretStoreError,
};
use router_clock::RuntimeClock as _;
use std::{path::Path, sync::Arc};
use switchboard_machine_enrollment::{
    BindingGeneration, ConditionalWrite, CredentialStore as _, EnrollmentBinding,
    EnrollmentContext, RefreshCredential, SecretValue, SignInDeployment,
};
use switchboard_machine_enrollment_store::{DataKeyCustody, MachineEnrollmentStore};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

pub(crate) const WORKSPACE: &str = "019f0000-0000-7000-8000-000000000701";
pub(crate) const APPROVAL: &str = "019f0000-0000-7000-8000-000000000a01";
pub(crate) const APPROVAL_URL: &str =
    "https://sign-in.example/approvals/019f0000-0000-7000-8000-000000000a01";

/// One scripted Host answer to the request it received.
pub(crate) type ScriptedAnswer = Box<dyn FnOnce(OperatorRequest) -> HostTerminalResponse + Send>;

pub(crate) fn operator_socket_root() -> tempfile::TempDir {
    // Leave room for host.sock when TMPDIR itself is deep.
    tempfile::Builder::new()
        .prefix("")
        .rand_bytes(4)
        .tempdir_in("/tmp")
        .unwrap()
}

struct InMemoryFixtureCustody;

impl DataKeyCustody for InMemoryFixtureCustody {
    fn load(
        &self,
        _: DataKeyCreation,
    ) -> impl Future<Output = Result<PooledCredentialDataKey, SecretStoreError>> + Send {
        std::future::ready(Ok(PooledCredentialDataKey::from_bytes([0x71; 32])))
    }

    fn durability(&self) -> KeyDurability {
        KeyDurability::MemoryOnly
    }
}

pub(crate) async fn write_approval_enrollment(root: &Path) -> MachineEnrollmentStore {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let clock = Arc::new(manual_clock());
    let machine = switchboard_credentials_store::load_or_create_machine_id_with_clock(
        root,
        clock.as_ref(),
        clock.utc_now().timestamp_millis(),
    )
    .await
    .unwrap();
    let store = MachineEnrollmentStore::open(
        &root.join(switchboard_credentials_store::CREDENTIALS_DATABASE),
        InMemoryFixtureCustody,
        machine.clone(),
        clock,
    )
    .await
    .unwrap();
    let binding = EnrollmentBinding {
        context: EnrollmentContext {
            machine_id: machine,
            organization_id: "019f0000-0000-7000-8000-000000000557".parse().unwrap(),
            deployment: SignInDeployment::new("https://sign-in.example/".parse().unwrap()).unwrap(),
        },
        generation: BindingGeneration::from_persisted(1).unwrap(),
        credential: RefreshCredential {
            enrollment_id: "019f0000-0000-7000-8000-000000000556".parse().unwrap(),
            refresh_token: SecretValue::new("fixture-first-refresh".to_owned()).unwrap(),
        },
        owner_person_id: None,
    };
    assert_eq!(
        store
            .replace(BindingGeneration::EMPTY, &binding)
            .await
            .unwrap(),
        ConditionalWrite::Applied
    );
    store
}

pub(crate) async fn enrolled_operator_socket_root() -> tempfile::TempDir {
    let root = operator_socket_root();
    write_approval_enrollment(root.path())
        .await
        .close()
        .await
        .unwrap();
    root
}

pub(crate) fn snapshot() -> HostSnapshot {
    HostSnapshot::new(HostSnapshotDimensions {
        phase: HostPhase::Steady,
        router: RouterCondition::ExternalReachable,
        app_server: AppServerCondition::Absent,
        remote_control: RemoteControlCondition::Unavailable,
        remote_control_identity: None,
        executable_relation: ExecutableRelation::Unknown,
        router_executable_relation: codex_router_host::RouterExecutableRelation::Unknown {
            reason: "fixture".to_owned(),
        },
        recovery_budget: RecoveryBudget::Available,
        last_lifecycle_outcome: None,
    })
}

/// Answers one exchange per scripted answer on `<root>/host.sock`, in order,
/// and returns every request received.
pub(crate) fn serve_script(
    root: &std::path::Path,
    script: Vec<ScriptedAnswer>,
) -> tokio::task::JoinHandle<Vec<OperatorRequest>> {
    serve_socket_script(root, script.into_iter().map(Some).collect())
}

/// A missing answer closes that exchange before a terminal frame is sent.
pub(crate) fn serve_socket_script(
    root: &std::path::Path,
    script: Vec<Option<ScriptedAnswer>>,
) -> tokio::task::JoinHandle<Vec<OperatorRequest>> {
    let paths = HostCoordinationPaths::for_router_root(root);
    let listener = tokio::net::UnixListener::bind(paths.operator_socket()).unwrap();
    tokio::spawn(async move {
        let mut received = Vec::new();
        for answer in script {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes).await.unwrap();
            let request = decode_operator_request(&bytes).unwrap();
            if let Some(answer) = answer {
                let frame = OperatorFrame::terminal(answer(request.clone()));
                stream
                    .write_all(&encode_operator_frame(&frame).unwrap())
                    .await
                    .unwrap();
            }
            stream.shutdown().await.unwrap();
            received.push(request);
        }
        received
    })
}

/// Moves the clock only when a poll pause is pending, leaving socket I/O
/// enough time to complete without competing with a ticking fake clock.
pub(crate) async fn with_socket_polls_driven<Output>(
    clock: &router_clock::ManualClock,
    waiting: impl Future<Output = Output>,
) -> Output {
    let interval = crate::session_approval_wait::APPROVAL_POLL_INTERVAL;
    let driving = async {
        loop {
            clock
                .not_due_check_now(clock.monotonic_now().after(interval))
                .await;
            clock.advance(interval).unwrap();
        }
    };
    tokio::select! {
        output = waiting => output,
        () = driving => panic!("the clock driver never ends"),
    }
}

/// A succeeded answer that carries `approval`.
pub(crate) fn answer_approval(approval: SessionApprovalSummary) -> ScriptedAnswer {
    Box::new(move |request| {
        HostTerminalResponse::new(
            request,
            TerminalClassification::Succeeded,
            snapshot(),
            "session approval".to_owned(),
        )
        .with_session_approval(approval)
    })
}

/// The approval [`APPROVAL`] of `action`, standing as `standing`.
pub(crate) fn approval(
    action: SessionApprovalAction,
    standing: SessionApprovalStanding,
) -> SessionApprovalSummary {
    SessionApprovalSummary {
        approval_id: APPROVAL.to_owned(),
        action,
        standing,
        workspace_id: WORKSPACE.to_owned(),
        expires_at: "2030-03-17T18:01:40.000Z".to_owned(),
    }
}

/// A clock that only moves when the test moves it.
pub(crate) fn manual_clock() -> router_clock::ManualClock {
    router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)
}

/// Runs `waiting` while moving `clock` one poll interval at a time, so each
/// wait between reads ends only when this test advances the clock.
pub(crate) async fn with_clock_driven<Output>(
    clock: &router_clock::ManualClock,
    waiting: impl Future<Output = Output>,
) -> Output {
    let driving = async {
        loop {
            tokio::task::yield_now().await;
            clock
                .advance(crate::session_approval_wait::APPROVAL_POLL_INTERVAL)
                .unwrap();
        }
    };
    tokio::select! {
        output = waiting => output,
        () = driving => panic!("the clock driver never ends"),
    }
}

pub(crate) fn selection(resume: bool) -> codex_router_host::AdmissionSelection {
    let mut selection:codex_router_host::AdmissionSelection=serde_json::from_str(r#"{"choice":{"workspaceId":"019f0000-0000-7000-8000-000000000701","workspaceSource":"explicit"},"machineId":"019f0000-0000-7000-8000-000000000555","enrollmentId":"019f0000-0000-7000-8000-000000000556","organizationId":"019f0000-0000-7000-8000-000000000557"}"#).unwrap();
    if resume {
        selection.choice.workspace_source = codex_router_host::WorkspaceSource::Approval;
    }
    selection
}
pub(crate) fn select(request: OperatorRequest) -> HostTerminalResponse {
    let OperatorRequest::SessionWorkspace {
        action:
            codex_router_host::WorkspaceAction::Select {
                workspace_id,
                approval_id,
                ..
            },
    } = &request
    else {
        panic!("expected read-only selection")
    };
    let selection = selection(approval_id.is_some());
    assert_eq!(workspace_id.as_ref(), Some(&selection.choice.workspace_id));
    HostTerminalResponse::new(
        request,
        TerminalClassification::Succeeded,
        snapshot(),
        "selected".into(),
    )
    .with_workspace_reply(codex_router_host::WorkspaceReply::Selected { selection })
}
