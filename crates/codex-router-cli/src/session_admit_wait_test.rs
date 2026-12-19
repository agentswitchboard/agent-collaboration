//! `admit --wait` (D122): after raising the owner's approval the admit reads
//! it through the Host until Central reports it settled, waiting on its one
//! injected clock between reads, and finishes the admission only when the
//! owner approved it.
use codex_router_host::{
    AdmittedSessionSummary, HostTerminalResponse, OperatorRequest, PendingSessionAdmissionSummary,
    SessionApprovalAction, SessionApprovalStanding, TerminalClassification, WorkspaceReply,
    WorkspaceSelectionError,
};

use super::{SessionAdmitArguments, run_session_admit};
use crate::session_command_contract::SessionCommandError;
use crate::session_test_host::{
    APPROVAL, APPROVAL_URL, ScriptedAnswer, WORKSPACE, approval, enrolled_operator_socket_root,
    manual_clock, serve_script, snapshot, with_socket_polls_driven,
};

const ADMISSION: SessionApprovalAction = SessionApprovalAction::SessionAdmission;

fn answer_approval(approval: codex_router_host::SessionApprovalSummary) -> ScriptedAnswer {
    Box::new(move |request| {
        HostTerminalResponse::new(
            request,
            TerminalClassification::Succeeded,
            snapshot(),
            "approval".into(),
        )
        .with_workspace_reply(WorkspaceReply::Approval { approval })
    })
}

fn answer_refusal(reason: WorkspaceSelectionError) -> ScriptedAnswer {
    Box::new(move |request| {
        HostTerminalResponse::new(
            request,
            TerminalClassification::Succeeded,
            snapshot(),
            "workspace".into(),
        )
        .with_workspace_reply(WorkspaceReply::Refused { reason })
    })
}

fn pending_admission() -> ScriptedAnswer {
    Box::new(|request| {
        HostTerminalResponse::new(
            request,
            TerminalClassification::Succeeded,
            snapshot(),
            "pending".to_owned(),
        )
        .with_pending_session_admission(PendingSessionAdmissionSummary {
            approval_id: APPROVAL.to_owned(),
            session_id: "chat-9".to_owned(),
            workspace_id: WORKSPACE.to_owned(),
            harness: "claude".to_owned(),
            endpoint_id: "claude-local".to_owned(),
            expires_at: "2030-03-17T18:01:40.000Z".to_owned(),
        })
    })
}

fn admitted(root: &std::path::Path, already_admitted: bool) -> ScriptedAnswer {
    let summary = AdmittedSessionSummary {
        session_id: "chat-9".to_owned(),
        central_session_id: "019f0000-0000-7000-8000-000000000999".to_owned(),
        workspace_id: WORKSPACE.to_owned(),
        harness: "claude".to_owned(),
        endpoint_id: "claude-local".to_owned(),
        token_file_path: root.join("mcp-tokens/chat-9"),
        already_admitted,
        machine_id: None,
        dm_address: None,
    };
    Box::new(move |request| {
        HostTerminalResponse::new(
            request,
            TerminalClassification::Succeeded,
            snapshot(),
            "admitted".to_owned(),
        )
        .with_admitted_session(summary)
    })
}

fn admit_request(approval_id: Option<&str>) -> OperatorRequest {
    OperatorRequest::AdmitSession {
        selection: Box::new(crate::session_test_host::selection(approval_id.is_some())),
        session_id: "chat-9".to_owned(),
        workspace_id: WORKSPACE.to_owned(),
        harness: Some("claude".to_owned()),
        approval_id: approval_id.map(str::to_owned),
    }
}

fn check_request() -> OperatorRequest {
    OperatorRequest::SessionWorkspace {
        action: codex_router_host::WorkspaceAction::Poll {
            session_id: "chat-9".into(),
            harness: "claude".into(),
            workspace_id: WORKSPACE.parse().unwrap(),
            approval_id: APPROVAL.parse().unwrap(),
        },
    }
}

/// `admit --wait` against a Host scripted by `script`: what it sent, printed
/// and answered.
async fn admit_waiting(
    script: impl FnOnce(&std::path::Path) -> Vec<ScriptedAnswer>,
) -> (
    tokio::task::JoinHandle<Vec<OperatorRequest>>,
    String,
    Result<(), crate::CliError>,
) {
    let root = enrolled_operator_socket_root().await;
    let mut answers = script(root.path());
    answers.insert(0, Box::new(crate::session_test_host::select));
    let server = serve_script(root.path(), answers);
    let clock = manual_clock();
    let mut stdout = Vec::new();
    let answered = with_socket_polls_driven(
        &clock,
        run_session_admit(
            SessionAdmitArguments {
                workspace_id: Some(WORKSPACE.to_owned()),
                session_id: Some("chat-9".to_owned()),
                harness: Some("claude".to_owned()),
                approval_id: None,
                wait: true,
                router_root: Some(root.path().to_owned()),
                json: false,
            },
            &crate::CliContext::new(Vec::new()),
            &clock,
            &mut stdout,
        ),
    )
    .await;
    (server, String::from_utf8(stdout).unwrap(), answered)
}

async fn requests_after_selection(
    server: tokio::task::JoinHandle<Vec<OperatorRequest>>,
) -> Vec<OperatorRequest> {
    let mut received = server.await.unwrap();
    assert!(matches!(
        received.remove(0),
        OperatorRequest::SessionWorkspace {
            action: codex_router_host::WorkspaceAction::Select { .. }
        }
    ));
    received
}

#[tokio::test]
async fn admit_wait_finishes_the_admission_with_the_approved_id() {
    let (server, printed, answered) = admit_waiting(|root| {
        vec![
            pending_admission(),
            answer_approval(approval(ADMISSION, SessionApprovalStanding::Pending)),
            answer_approval(approval(ADMISSION, SessionApprovalStanding::Approved)),
            admitted(root, false),
        ]
    })
    .await;
    answered.unwrap();
    assert_eq!(
        requests_after_selection(server).await,
        vec![
            admit_request(None),
            check_request(),
            check_request(),
            admit_request(Some(APPROVAL)),
        ]
    );
    assert!(
        printed.contains(&format!("  approve in Switchboard: {APPROVAL_URL}\n")),
        "{printed}"
    );
    assert!(
        printed.contains("Waiting for the owner's decision"),
        "{printed}"
    );
    assert!(printed.contains("Admitted session chat-9."), "{printed}");
}

#[tokio::test]
async fn admit_wait_retries_typed_central_failures_and_confirms_an_auto_claimed_admission() {
    let (server, printed, answered) = admit_waiting(|root| {
        vec![
            pending_admission(),
            answer_refusal(WorkspaceSelectionError::CentralLinkUnavailable),
            answer_refusal(WorkspaceSelectionError::NotReached),
            answer_refusal(WorkspaceSelectionError::AnswerLost),
            answer_refusal(WorkspaceSelectionError::Stopping),
            answer_approval(approval(ADMISSION, SessionApprovalStanding::Used)),
            admitted(root, true),
        ]
    })
    .await;

    answered.unwrap();
    assert_eq!(
        requests_after_selection(server).await,
        vec![
            admit_request(None),
            check_request(),
            check_request(),
            check_request(),
            check_request(),
            check_request(),
            admit_request(Some(APPROVAL)),
        ]
    );
    assert!(
        printed.contains("Session chat-9 was already admitted."),
        "{printed}"
    );
}

#[tokio::test]
async fn admit_wait_stops_on_a_permanent_enrollment_refusal() {
    let (server, printed, answered) = admit_waiting(|_| {
        vec![
            pending_admission(),
            answer_refusal(WorkspaceSelectionError::EnrollmentMismatch),
        ]
    })
    .await;

    assert!(matches!(
        answered,
        Err(crate::CliError::Session(SessionCommandError::Selection(
            WorkspaceSelectionError::EnrollmentMismatch
        )))
    ));
    assert_eq!(
        requests_after_selection(server).await,
        vec![admit_request(None), check_request()]
    );
    assert!(!printed.contains("Admitted session"), "{printed}");
}

#[tokio::test]
async fn admit_wait_admits_nothing_when_the_owner_declines_or_it_expires() {
    for standing in [
        SessionApprovalStanding::Declined,
        SessionApprovalStanding::Expired,
    ] {
        let (server, printed, answered) = admit_waiting(|_| {
            vec![
                pending_admission(),
                answer_approval(approval(ADMISSION, standing)),
            ]
        })
        .await;
        let refused = answered.unwrap_err().to_string();
        assert!(
            refused.contains(&format!(
                "approval {APPROVAL} is {standing:?}, not approved"
            )),
            "{refused}"
        );
        // No second admission is ever sent.
        assert_eq!(
            requests_after_selection(server).await,
            vec![admit_request(None), check_request()]
        );
        assert!(!printed.contains("Admitted session"), "{printed}");
    }
}
