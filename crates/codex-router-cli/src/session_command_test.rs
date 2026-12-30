use std::{collections::HashMap, ffi::OsString, path::PathBuf};

use codex_router_host::{
    AdmittedSessionSummary, AppServerCondition, ExecutableRelation, HostPhase, HostSnapshot,
    HostSnapshotDimensions, HostTerminalResponse, OperatorRequest, PendingSessionAdmissionSummary,
    RecoveryBudget, RemoteControlCondition, RouterCondition, TerminalClassification,
};

use super::{
    ResolvedAdmission, SessionAdmitArguments, SessionCommand, SessionCommandError,
    resolve_admission, run_session_admit,
};
use crate::session_test_host::{
    APPROVAL, APPROVAL_URL, WORKSPACE, enrolled_operator_socket_root, operator_socket_root,
};

fn arguments(raw: &[&str]) -> Vec<OsString> {
    raw.iter().map(OsString::from).collect()
}

fn admit(session: Option<&str>, harness: Option<&str>) -> SessionAdmitArguments {
    SessionAdmitArguments {
        workspace_id: Some(WORKSPACE.to_owned()),
        session_id: session.map(str::to_owned),
        harness: harness.map(str::to_owned),
        approval_id: None,
        wait: false,
        router_root: None,
        json: false,
    }
}

/// A clock no admission without `--wait` ever reads.
fn idle_clock() -> router_clock::ManualClock {
    router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)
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
fn admit_accepts_omitted_workspace_and_both_wait_resume_orders() {
    let parsed = SessionCommand::parse(arguments(&[
        "admit",
        "--workspace",
        WORKSPACE,
        "--session",
        "chat-1",
        "--harness",
        "cursor",
        "--approval-id",
        APPROVAL,
        "--router-root",
        "/tmp/router",
        "--json",
    ]))
    .unwrap();
    assert_eq!(
        parsed,
        SessionCommand::Admit(SessionAdmitArguments {
            workspace_id: Some(WORKSPACE.to_owned()),
            session_id: Some("chat-1".to_owned()),
            harness: Some("cursor".to_owned()),
            approval_id: Some(APPROVAL.to_owned()),
            wait: false,
            router_root: Some(PathBuf::from("/tmp/router")),
            json: true,
        })
    );
    assert_eq!(
        SessionCommand::parse(arguments(&["admit", "--workspace", WORKSPACE, "--wait"])).unwrap(),
        SessionCommand::Admit(SessionAdmitArguments {
            wait: true,
            ..admit(None, None)
        })
    );
    for flags in [
        vec!["admit", "--wait", "--approval-id", APPROVAL],
        vec!["admit", "--approval-id", APPROVAL, "--wait"],
    ] {
        assert_eq!(
            SessionCommand::parse(arguments(&flags)).unwrap(),
            SessionCommand::Admit(SessionAdmitArguments {
                workspace_id: None,
                wait: true,
                approval_id: Some(APPROVAL.into()),
                ..admit(None, None)
            })
        );
    }
    assert_eq!(
        SessionCommand::parse(arguments(&["admit"])).unwrap(),
        SessionCommand::Admit(SessionAdmitArguments {
            workspace_id: None,
            ..admit(None, None)
        })
    );
    for refused in [
        arguments(&["admit", "--workspace", "--wait"]),
        arguments(&["admit", "--workspace", WORKSPACE, "--wait", "--wait"]),
        arguments(&["admit", "--workspace", WORKSPACE, "--approval-id"]),
        arguments(&[
            "admit",
            "--workspace",
            WORKSPACE,
            "--approval-id",
            APPROVAL,
            "--approval-id",
            APPROVAL,
        ]),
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
    let server = crate::session_test_host::serve_script(
        root,
        vec![Box::new(crate::session_test_host::select), Box::new(answer)],
    );
    tokio::spawn(async move { server.await.unwrap().pop().unwrap() })
}

#[tokio::test]
async fn admit_sends_the_resolved_chat_over_the_operator_socket_and_prints_json() {
    for wait in [false, true] {
        immediate_admission_json(wait).await;
    }
}

async fn immediate_admission_json(wait: bool) {
    let root = operator_socket_root();
    let summary = admitted_summary(root.path());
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
            wait,
            ..admit(None, None)
        },
        &context,
        &idle_clock(),
        &mut stdout,
    )
    .await
    .unwrap();

    assert_eq!(
        server.await.unwrap(),
        OperatorRequest::AdmitSession {
            selection: Box::new(crate::session_test_host::selection(false)),
            session_id: "chat-9".to_owned(),
            workspace_id: WORKSPACE.to_owned(),
            harness: Some("claude".to_owned()),
            approval_id: None,
        }
    );
    let mut value: serde_json::Value = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(
        value
            .as_object_mut()
            .unwrap()
            .remove("workspaceSource")
            .unwrap(),
        "explicit"
    );
    let printed: AdmittedSessionSummary = serde_json::from_value(value).unwrap();
    assert_eq!(printed, summary);
    let printed: serde_json::Value = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(printed["machineId"], MACHINE);
    assert_eq!(
        printed["dmAddress"],
        serde_json::json!({"machineId": MACHINE, "sessionId": "chat-9"})
    );
}

const MACHINE: &str = "019f0000-0000-7000-8000-000000000555";

fn admitted_summary(root: &std::path::Path) -> AdmittedSessionSummary {
    AdmittedSessionSummary {
        session_id: "chat-9".to_owned(),
        central_session_id: "019f0000-0000-7000-8000-000000000999".to_owned(),
        workspace_id: WORKSPACE.to_owned(),
        harness: "claude".to_owned(),
        endpoint_id: "claude-local".to_owned(),
        token_file_path: root.join("mcp-tokens/chat-9"),
        already_admitted: false,
        machine_id: Some(MACHINE.to_owned()),
        dm_address: Some(
            serde_json::from_value(
                serde_json::json!({"machineId": MACHINE, "sessionId": "chat-9"}),
            )
            .unwrap(),
        ),
    }
}

/// Runs a text-mode admission against a Host that answers `summary`, and answers stdout.
async fn admit_as_text(summary: AdmittedSessionSummary) -> String {
    let root = operator_socket_root();
    let server = serve_one_exchange(root.path(), move |request| {
        HostTerminalResponse::new(
            request,
            TerminalClassification::Succeeded,
            snapshot(),
            "admitted session chat-9".to_owned(),
        )
        .with_admitted_session(summary)
    });
    let mut stdout = Vec::new();
    run_session_admit(
        SessionAdmitArguments {
            router_root: Some(root.path().to_owned()),
            ..admit(Some("chat-9"), Some("claude"))
        },
        &crate::CliContext::new(Vec::new()),
        &idle_clock(),
        &mut stdout,
    )
    .await
    .unwrap();
    server.await.unwrap();
    String::from_utf8(stdout).unwrap()
}

#[tokio::test]
async fn admit_text_prints_the_machine_and_the_pasteable_dm_address() {
    // Arrange
    let summary = admitted_summary(std::path::Path::new("/router"));

    // Act
    let printed = admit_as_text(summary).await;

    // Assert
    let lines = printed.lines().collect::<Vec<_>>();
    assert_eq!(lines[0], "Admitted session chat-9.");
    assert_eq!(
        lines[3..6],
        [
            "  central session:    019f0000-0000-7000-8000-000000000999".to_owned(),
            format!("  machine:            {MACHINE}"),
            format!(r#"  dm address:         {{"machineId":"{MACHINE}","sessionId":"chat-9"}}"#),
        ]
    );
}

#[tokio::test]
async fn an_older_hosts_summary_without_the_address_still_reports_success() {
    // Arrange: the exact answer a Host that predates machineId and dmAddress sends.
    let older: AdmittedSessionSummary = serde_json::from_value(serde_json::json!({
        "sessionId": "chat-9",
        "centralSessionId": "019f0000-0000-7000-8000-000000000999",
        "workspaceId": WORKSPACE,
        "harness": "claude",
        "endpointId": "claude-local",
        "tokenFilePath": "/router/mcp-tokens/chat-9",
        "alreadyAdmitted": true
    }))
    .unwrap();

    // Act
    let printed = admit_as_text(older.clone()).await;

    // Assert
    assert_eq!(older.machine_id, None);
    assert_eq!(older.dm_address, None);
    assert!(
        printed.starts_with("Session chat-9 was already admitted.\n"),
        "{printed}"
    );
    assert!(!printed.contains("  machine:"), "{printed}");
    assert!(
        printed.contains(
            "\n  dm address:         unavailable (the running Host predates this field; run `agent-collaboration whoami` in the chat)\n"
        ),
        "{printed}"
    );
}

fn pending_summary() -> PendingSessionAdmissionSummary {
    PendingSessionAdmissionSummary {
        approval_id: APPROVAL.to_owned(),
        session_id: "chat-9".to_owned(),
        workspace_id: WORKSPACE.to_owned(),
        harness: "claude".to_owned(),
        endpoint_id: "claude-local".to_owned(),
        expires_at: "2030-03-17T18:01:40.000Z".to_owned(),
    }
}

/// An admit the Host answers with a pending owner approval, as `--json` or text.
async fn admit_pending(json: bool, enrolled: bool) -> (OperatorRequest, String) {
    let root = if enrolled {
        enrolled_operator_socket_root().await
    } else {
        operator_socket_root()
    };
    let server = serve_one_exchange(root.path(), |request| {
        HostTerminalResponse::new(
            request,
            TerminalClassification::Succeeded,
            snapshot(),
            "session chat-9 waits for its Mac owner's approval".to_owned(),
        )
        .with_pending_session_admission(pending_summary())
    });
    let mut stdout = Vec::new();
    run_session_admit(
        SessionAdmitArguments {
            router_root: Some(root.path().to_owned()),
            json,
            ..admit(Some("chat-9"), Some("claude"))
        },
        &crate::CliContext::new(Vec::new()),
        &idle_clock(),
        &mut stdout,
    )
    .await
    .unwrap();
    (server.await.unwrap(), String::from_utf8(stdout).unwrap())
}

/// A first admit prints the approval and how to finish it if needed.
#[tokio::test]
async fn a_pending_admission_prints_the_approval_and_the_next_command() {
    let (request, printed) = admit_pending(false, true).await;
    assert_eq!(
        request,
        OperatorRequest::AdmitSession {
            selection: Box::new(crate::session_test_host::selection(false)),
            session_id: "chat-9".to_owned(),
            workspace_id: WORKSPACE.to_owned(),
            harness: Some("claude".to_owned()),
            approval_id: None,
        }
    );
    assert!(
        printed.starts_with("Session chat-9 needs this Mac's owner to approve it.\n"),
        "{printed}"
    );
    assert!(
        printed.contains(&format!("  approval id:        {APPROVAL}\n")),
        "{printed}"
    );
    // D118, D122: the owner's clickable Switchboard link for this approval.
    assert!(
        printed.contains("The Host can then finish the admission automatically."),
        "{printed}"
    );
    assert!(
        printed.contains(&format!("  approve in Switchboard: {APPROVAL_URL}\n")),
        "{printed}"
    );
    assert!(
        printed.contains(&format!(
            "codex-router session admit --approval-id {APPROVAL} --wait --json\n"
        )),
        "{printed}"
    );
    assert!(!printed.contains("token file"), "{printed}");

    let (_, json) = admit_pending(true, true).await;
    let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(
        value
            .as_object_mut()
            .unwrap()
            .remove("workspaceSource")
            .unwrap(),
        "explicit"
    );
    assert_eq!(
        value
            .as_object_mut()
            .unwrap()
            .remove("approvalUrl")
            .unwrap(),
        APPROVAL_URL
    );
    let printed: PendingSessionAdmissionSummary = serde_json::from_value(value).unwrap();
    assert_eq!(printed, pending_summary());
}

/// The approved id travels to the Host exactly as given.
#[tokio::test]
async fn an_approval_id_is_sent_with_the_admission() {
    let root = operator_socket_root();
    let summary = admitted_summary(root.path());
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
    let mut stdout = Vec::new();
    run_session_admit(
        SessionAdmitArguments {
            router_root: Some(root.path().to_owned()),
            approval_id: Some(APPROVAL.to_owned()),
            ..admit(Some("chat-9"), Some("claude"))
        },
        &crate::CliContext::new(Vec::new()),
        &idle_clock(),
        &mut stdout,
    )
    .await
    .unwrap();
    assert_eq!(
        server.await.unwrap(),
        OperatorRequest::AdmitSession {
            selection: Box::new(crate::session_test_host::selection(true)),
            session_id: "chat-9".to_owned(),
            workspace_id: WORKSPACE.to_owned(),
            harness: Some("claude".to_owned()),
            approval_id: Some(APPROVAL.to_owned()),
        }
    );
    assert!(
        String::from_utf8(stdout)
            .unwrap()
            .starts_with("Admitted session chat-9.")
    );
}

#[tokio::test]
async fn a_host_refusal_is_reported_as_not_admitted_with_its_reason() {
    let root = operator_socket_root();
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
        &idle_clock(),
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

#[tokio::test]
async fn pending_admission_without_enrolled_origin_still_prints_approval_id_with_warning() {
    let (_, text) = admit_pending(false, false).await;
    assert!(text.contains(&format!("approval id:        {APPROVAL}")));
    assert!(text.contains("approve in Switchboard: unavailable (no active"));
    assert!(text.contains(&format!("--approval-id {APPROVAL} --wait")));
    let (_, json) = admit_pending(true, false).await;
    let report: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(report["approvalId"], APPROVAL);
    assert!(report.get("approvalUrl").is_none());
    assert_eq!(
        report["approvalUrlWarning"],
        SessionCommandError::MissingApprovalOrigin.to_string()
    );
}

#[tokio::test]
async fn rex_binding_is_a_second_exchange_and_an_old_hosts_eof_preserves_admission() {
    use crate::session_test_host::{select, serve_socket_script};
    let success = Some((TerminalClassification::Succeeded, "bound"));
    for (session, answer) in [
        (None, None),
        (None, success),
        (Some("chat-9"), success),
        (
            None,
            Some((TerminalClassification::Unavailable, "Rex was restarted")),
        ),
    ] {
        let accepted = matches!(answer, Some((TerminalClassification::Succeeded, _)));
        let root = operator_socket_root();
        let summary = admitted_summary(root.path());
        let bind = answer.map(
            |(classification, message)| -> crate::session_test_host::ScriptedAnswer {
                Box::new(move |request| {
                    HostTerminalResponse::new(request, classification, snapshot(), message.into())
                })
            },
        );
        let server = serve_socket_script(
            root.path(),
            vec![
                Some(Box::new(select)),
                Some(Box::new(move |request| {
                    HostTerminalResponse::new(
                        request,
                        TerminalClassification::Succeeded,
                        snapshot(),
                        "admitted".into(),
                    )
                    .with_admitted_session(summary)
                })),
                bind,
            ],
        );
        let context = crate::CliContext::new(vec![
            ("CLAUDE_CODE_SESSION_ID".into(), "chat-9".into()),
            ("REX_SERVER".into(), "unix:///private/rex.sock".into()),
            (
                "REX_BLOCK".into(),
                "block:019f0000-0000-7000-8000-000000000009".into(),
            ),
        ]);
        let mut stdout = Vec::new();
        run_session_admit(
            SessionAdmitArguments {
                router_root: Some(root.path().into()),
                json: true,
                ..admit(session, None)
            },
            &context,
            &idle_clock(),
            &mut stdout,
        )
        .await
        .unwrap();
        let requests = server.await.unwrap();
        assert!(
            matches!(requests.as_slice(),[OperatorRequest::SessionWorkspace{..},OperatorRequest::AdmitSession{..},OperatorRequest::BindRexSurface{session_id,harness,..}] if session_id=="chat-9" && harness=="claude")
        );
        let value: serde_json::Value = serde_json::from_slice(&stdout).unwrap();
        assert_eq!(value["rex_bound"], accepted);
        assert_eq!(value["rex_reason"].is_string(), !accepted);
        if matches!(answer, Some((TerminalClassification::Unavailable, _))) {
            assert_eq!(value["rex_reason"], "Rex was restarted");
        }
        assert_eq!(value["machineId"], MACHINE);
    }
}
/// The two CLIs share the sender of the request, and the Host owns its form.
#[tokio::test]
async fn the_host_reads_what_a_chats_commands_announce() {
    use tokio::io::AsyncReadExt;
    let root = operator_socket_root();
    let host = tokio::net::UnixListener::bind(
        codex_router_host::HostCoordinationPaths::for_router_root(root.path()).operator_socket(),
    )
    .unwrap();
    let context = crate::CliContext::new(vec![
        ("CODEX_THREAD_ID".into(), "chat-9".into()),
        ("HOME".into(), "/Users/tester".into()),
        ("REX_BLOCK".into(), "block:1".into()),
    ]);
    let hear = async {
        let (mut stream, _) = host.accept().await.unwrap();
        let mut heard = Vec::new();
        stream.read_to_end(&mut heard).await.unwrap();
        codex_router_host::decode_operator_request(&heard).unwrap()
    };
    let clock = idle_clock();
    let (request, ()) = tokio::join!(
        hear,
        super::announce_rex_pane(Some(root.path().into()), &context, &clock)
    );
    assert_eq!(
        request,
        OperatorRequest::BindRexSurface {
            session_id: "chat-9".into(),
            harness: "codex".into(),
            rex_server: "unix:///Users/tester/Library/Application%20Support/rex/server.sock".into(),
            rex_block: "block:1".into(),
        }
    );
}
#[test]
fn rex_binds_only_when_every_source_identifies_the_same_chat_in_one_pane() {
    for (missing, session, switchboard, harness, second_harness, binds) in [
        ("REX_SERVER", None, None, None, false, false),
        ("REX_BLOCK", None, None, None, false, false),
        ("", Some("chat-9"), None, None, false, true),
        ("", None, Some("chat-9"), None, false, true),
        ("", Some("other"), None, None, false, false),
        ("", None, Some("other"), None, false, false),
        ("", Some("chat-9"), Some("other"), None, false, false),
        ("", None, None, Some("codex"), false, false),
        ("", Some("chat-9"), None, Some("claude"), true, false),
    ] {
        let mut env = vec![
            ("CLAUDE_CODE_SESSION_ID", "chat-9"),
            ("REX_SERVER", "unix:///test"),
            ("REX_BLOCK", "block:1"),
        ];
        env.retain(|(key, _)| *key != missing);
        if let Some(id) = switchboard {
            env.push((super::SWITCHBOARD_SESSION_VARIABLE, id));
        }
        if second_harness {
            env.push(("CODEX_THREAD_ID", "chat-9"));
        }
        let context =
            crate::CliContext::new(env.into_iter().map(|(k, v)| (k.into(), v.into())).collect());
        let args = admit(session, harness);
        let resolved = resolve_admission(&args, |k| context.env_var(k)).unwrap();
        let request = super::rex_binding_request(&args, &resolved, &context);
        if binds {
            assert!(
                matches!(request, Some(OperatorRequest::BindRexSurface { session_id, harness, .. }) if session_id == "chat-9" && harness == "claude")
            );
        } else {
            assert_eq!(request, None);
        }
    }
}
#[test]
fn rex_pre_binding_codec_still_decodes_admit_but_refuses_the_new_variant() {
    #[derive(serde::Deserialize, serde::Serialize)]
    #[serde(rename_all = "snake_case", deny_unknown_fields)]
    enum Before {
        AdmitSession {
            selection: Box<codex_router_host::AdmissionSelection>,
            session_id: String,
            workspace_id: String,
            harness: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            approval_id: Option<String>,
        },
    }
    let old = Before::AdmitSession {
        selection: Box::new(crate::session_test_host::selection(false)),
        session_id: "chat-9".into(),
        workspace_id: WORKSPACE.into(),
        harness: Some("claude".into()),
        approval_id: None,
    };
    let frame = serde_json::json!({"protocol_version":1,"request":old});
    let bytes = format!("{frame}\n");
    let new = codex_router_host::decode_operator_request(bytes.as_bytes()).unwrap();
    assert!(matches!(new, OperatorRequest::AdmitSession { .. }));
    let encoded = codex_router_host::encode_operator_request(&new).unwrap();
    let roundtrip: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(roundtrip, frame);
    assert!(serde_json::from_value::<Before>(roundtrip["request"].clone()).is_ok());
    let bind = OperatorRequest::BindRexSurface {
        session_id: "chat-9".into(),
        harness: "claude".into(),
        rex_server: "unix:///test".into(),
        rex_block: "block:1".into(),
    };
    assert!(serde_json::from_value::<Before>(serde_json::to_value(bind).unwrap()).is_err());
}
