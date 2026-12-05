use std::{collections::HashMap, ffi::OsString, path::PathBuf};

use codex_router_host::{
    AdmittedSessionSummary, AppServerCondition, ExecutableRelation, HostCoordinationPaths,
    HostPhase, HostSnapshot, HostSnapshotDimensions, HostTerminalResponse, OperatorFrame,
    OperatorRequest, RecoveryBudget, RemoteControlCondition, RouterCondition,
    TerminalClassification, decode_operator_request, encode_operator_frame,
};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::{
    ResolvedAdmission, SessionAdmitArguments, SessionCommand, SessionCommandError,
    resolve_admission, run_session_admit,
};

const WORKSPACE: &str = "019f0000-0000-7000-8000-000000000701";

fn arguments(raw: &[&str]) -> Vec<OsString> {
    raw.iter().map(OsString::from).collect()
}

fn admit(session: Option<&str>, harness: Option<&str>) -> SessionAdmitArguments {
    SessionAdmitArguments {
        workspace_id: WORKSPACE.to_owned(),
        session_id: session.map(str::to_owned),
        harness: harness.map(str::to_owned),
        router_root: None,
        json: false,
    }
}

fn resolve(
    arguments: &SessionAdmitArguments,
    environment: &[(&str, &str)],
) -> Result<ResolvedAdmission, SessionCommandError> {
    let environment = environment.iter().copied().collect::<HashMap<_, _>>();
    resolve_admission(arguments, |name| environment.get(name).copied())
}

fn resolved(session_id: &str, harness: &str) -> ResolvedAdmission {
    ResolvedAdmission {
        session_id: session_id.to_owned(),
        harness: harness.to_owned(),
    }
}

#[test]
fn admit_parses_every_flag_and_requires_a_workspace() {
    let parsed = SessionCommand::parse(arguments(&[
        "admit",
        "--workspace",
        WORKSPACE,
        "--session",
        "chat-1",
        "--harness",
        "cursor",
        "--router-root",
        "/tmp/router",
        "--json",
    ]))
    .unwrap();
    assert_eq!(
        parsed,
        SessionCommand::Admit(SessionAdmitArguments {
            workspace_id: WORKSPACE.to_owned(),
            session_id: Some("chat-1".to_owned()),
            harness: Some("cursor".to_owned()),
            router_root: Some(PathBuf::from("/tmp/router")),
            json: true,
        })
    );
    for refused in [
        arguments(&["admit"]),
        arguments(&["admit", "--workspace"]),
        arguments(&["admit", "--workspace", WORKSPACE, "--workspace", WORKSPACE]),
        arguments(&["admit", "--workspace", WORKSPACE, "--bogus"]),
        arguments(&["revoke"]),
    ] {
        assert!(
            matches!(
                SessionCommand::parse(refused.clone()),
                Err(SessionCommandError::Usage(_))
            ),
            "{refused:?} must be a usage error"
        );
    }
    assert_eq!(
        SessionCommand::parse(arguments(&[])).unwrap(),
        SessionCommand::Help
    );
}

#[test]
fn each_harness_variable_names_the_session_and_its_harness() {
    for (variable, harness) in [
        ("ANTIGRAVITY_CONVERSATION_ID", "antigravity"),
        ("CLAUDE_CODE_SESSION_ID", "claude"),
        ("CODEX_THREAD_ID", "codex"),
        ("CURSOR_CONVERSATION_ID", "cursor"),
    ] {
        assert_eq!(
            resolve(&admit(None, None), &[(variable, "chat-7")]).unwrap(),
            resolved("chat-7", harness)
        );
    }
}

#[test]
fn explicit_flags_and_switchboard_session_id_take_precedence() {
    let environment = [
        ("CLAUDE_CODE_SESSION_ID", "from-claude"),
        ("SWITCHBOARD_SESSION_ID", "from-switchboard"),
    ];
    assert_eq!(
        resolve(&admit(None, None), &environment).unwrap(),
        resolved("from-switchboard", "claude")
    );
    assert_eq!(
        resolve(&admit(Some("explicit"), Some("codex")), &environment).unwrap(),
        resolved("explicit", "codex")
    );
}

#[test]
fn missing_ambiguous_or_unknown_inputs_are_refused_not_guessed() {
    assert!(matches!(
        resolve(&admit(None, None), &[]),
        Err(SessionCommandError::SessionMissing)
    ));
    assert!(matches!(
        resolve(
            &admit(None, None),
            &[("CODEX_THREAD_ID", "t"), ("CURSOR_CONVERSATION_ID", "c")]
        ),
        Err(SessionCommandError::SessionAmbiguous(variables))
            if variables == "CODEX_THREAD_ID, CURSOR_CONVERSATION_ID"
    ));
    assert!(matches!(
        resolve(&admit(None, None), &[("SWITCHBOARD_SESSION_ID", "s")]),
        Err(SessionCommandError::HarnessMissing)
    ));
    assert!(matches!(
        resolve(&admit(Some("s"), Some("gemini")), &[]),
        Err(SessionCommandError::HarnessUnknown(name)) if name == "gemini"
    ));
    assert!(matches!(
        resolve(&admit(None, None), &[("CLAUDE_CODE_SESSION_ID", "  ")]),
        Err(SessionCommandError::SessionMissing)
    ));
}

fn snapshot() -> HostSnapshot {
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

/// Serves one operator exchange on `<root>/host.sock`, answering with `answer(request)`.
fn serve_one_exchange(
    root: &std::path::Path,
    answer: impl FnOnce(OperatorRequest) -> HostTerminalResponse + Send + 'static,
) -> tokio::task::JoinHandle<OperatorRequest> {
    let paths = HostCoordinationPaths::for_router_root(root);
    let listener = tokio::net::UnixListener::bind(paths.operator_socket()).unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).await.unwrap();
        let request = decode_operator_request(&bytes).unwrap();
        let frame = OperatorFrame::terminal(answer(request.clone()));
        stream
            .write_all(&encode_operator_frame(&frame).unwrap())
            .await
            .unwrap();
        stream.shutdown().await.unwrap();
        request
    })
}

#[tokio::test]
async fn admit_sends_the_resolved_chat_over_the_operator_socket_and_prints_json() {
    let root = tempfile::Builder::new()
        .prefix("admit-")
        .tempdir_in("/tmp")
        .unwrap();
    let summary = AdmittedSessionSummary {
        session_id: "chat-9".to_owned(),
        central_session_id: "019f0000-0000-7000-8000-000000000999".to_owned(),
        workspace_id: WORKSPACE.to_owned(),
        harness: "claude".to_owned(),
        endpoint_id: "claude-local".to_owned(),
        token_file_path: root.path().join("mcp-tokens/chat-9"),
        already_admitted: false,
    };
    let answered = summary.clone();
    let server = serve_one_exchange(root.path(), move |request| {
        HostTerminalResponse::new(
            request,
            TerminalClassification::Succeeded,
            snapshot(),
            "admitted session chat-9".to_owned(),
        )
        .with_admitted_session(answered)
    });
    let context = crate::CliContext::new(vec![(
        "CLAUDE_CODE_SESSION_ID".to_owned(),
        "chat-9".to_owned(),
    )]);
    let mut stdout = Vec::new();

    run_session_admit(
        SessionAdmitArguments {
            router_root: Some(root.path().to_owned()),
            json: true,
            ..admit(None, None)
        },
        &context,
        &mut stdout,
    )
    .await
    .unwrap();

    assert_eq!(
        server.await.unwrap(),
        OperatorRequest::AdmitSession {
            session_id: "chat-9".to_owned(),
            workspace_id: WORKSPACE.to_owned(),
            harness: Some("claude".to_owned()),
        }
    );
    let printed: AdmittedSessionSummary = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(printed, summary);
}

#[tokio::test]
async fn a_host_refusal_is_reported_as_not_admitted_with_its_reason() {
    let root = tempfile::Builder::new()
        .prefix("admit-")
        .tempdir_in("/tmp")
        .unwrap();
    let server = serve_one_exchange(root.path(), |request| {
        HostTerminalResponse::new(
            request,
            TerminalClassification::Failed,
            snapshot(),
            "this session is already admitted to workspace 019f0000-0000-7000-8000-000000000702"
                .to_owned(),
        )
    });
    let context = crate::CliContext::new(Vec::new());
    let mut stdout = Vec::new();

    let error = run_session_admit(
        SessionAdmitArguments {
            router_root: Some(root.path().to_owned()),
            ..admit(Some("chat-9"), Some("codex"))
        },
        &context,
        &mut stdout,
    )
    .await
    .unwrap_err();

    server.await.unwrap();
    assert_eq!(
        error.to_string(),
        "session not admitted: this session is already admitted to workspace 019f0000-0000-7000-8000-000000000702"
    );
    assert!(stdout.is_empty());
}
