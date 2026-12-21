//! `codex-router session request-full-access` (D119 P1, D122): it raises
//! exactly the named create or elevation through the Host, prints the owner's
//! Switchboard link, and with `--wait` reports the decision without ever
//! using the approval itself.
use codex_router_host::{
    FullAccessTargetRequest, HostTerminalResponse, OperatorRequest, SessionApprovalAction,
    SessionApprovalStanding, TerminalClassification,
};

use super::{FullAccessRequestArguments, run_request_full_access};
use crate::session_command_contract::SessionCommandError;
use crate::session_test_host::{
    APPROVAL, APPROVAL_URL, WORKSPACE, answer_approval, approval, enrolled_operator_socket_root,
    manual_clock, operator_socket_root, serve_script, serve_socket_script, snapshot,
    with_socket_polls_driven,
};

const FULL_ACCESS: SessionApprovalAction = SessionApprovalAction::SessionFullAccess;
const CENTRAL_SESSION: &str = "019f0000-0000-7000-8000-000000000b01";

fn parse(raw: &[&str]) -> Result<Option<FullAccessRequestArguments>, SessionCommandError> {
    FullAccessRequestArguments::parse(raw.iter().map(|flag| (*flag).to_owned()).collect())
}

fn create_arguments(wait: bool, root: &std::path::Path) -> FullAccessRequestArguments {
    FullAccessRequestArguments {
        workspace_id: WORKSPACE.to_owned(),
        harness: "claude".to_owned(),
        target: FullAccessTargetRequest::Create {
            operation_id: "create-op-1".to_owned(),
        },
        note: None,
        wait,
        router_root: Some(root.to_owned()),
        json: false,
    }
}

#[test]
fn it_parses_one_create_or_one_elevation_and_nothing_else() {
    let create = parse(&[
        "--workspace",
        WORKSPACE,
        "--create",
        "create-op-1",
        "--wait",
    ])
    .unwrap()
    .expect("a full-access request");
    assert_eq!(
        create.target,
        FullAccessTargetRequest::Create {
            operation_id: "create-op-1".to_owned()
        }
    );
    assert_eq!(create.harness, "claude");
    assert!(create.wait);
    let elevate = parse(&[
        "--workspace",
        WORKSPACE,
        "--elevate",
        CENTRAL_SESSION,
        "--session",
        "chat-1",
        "--note",
        "release",
    ])
    .unwrap()
    .expect("a full-access request");
    assert!(parse(&["--help"]).unwrap().is_none());
    assert_eq!(
        elevate.target,
        FullAccessTargetRequest::Elevate {
            central_session_id: CENTRAL_SESSION.to_owned(),
            session_id: "chat-1".to_owned(),
        }
    );
    assert_eq!(elevate.note.as_deref(), Some("release"));
    for refused in [
        &["--create", "create-op-1"][..],
        &["--workspace", WORKSPACE][..],
        &["--workspace", WORKSPACE, "--elevate", CENTRAL_SESSION][..],
        &[
            "--workspace",
            WORKSPACE,
            "--create",
            "op",
            "--elevate",
            CENTRAL_SESSION,
            "--session",
            "chat-1",
        ][..],
        &[
            "--workspace",
            WORKSPACE,
            "--create",
            "op",
            "--session",
            "chat-1",
        ][..],
        &["--workspace", WORKSPACE, "--create", "op", "--bogus"][..],
    ] {
        assert!(
            matches!(parse(refused), Err(SessionCommandError::Usage(_))),
            "{refused:?}"
        );
    }
}

#[tokio::test]
async fn a_request_prints_the_owners_link_and_the_id_to_pass() {
    let root = enrolled_operator_socket_root().await;
    let server = serve_script(
        root.path(),
        vec![answer_approval(approval(
            FULL_ACCESS,
            SessionApprovalStanding::Pending,
        ))],
    );
    let mut stdout = Vec::new();
    run_request_full_access(
        create_arguments(false, root.path()),
        &manual_clock(),
        &mut stdout,
    )
    .await
    .unwrap();
    assert_eq!(
        server.await.unwrap(),
        vec![OperatorRequest::RequestFullAccess {
            workspace_id: WORKSPACE.to_owned(),
            harness: "claude".to_owned(),
            target: FullAccessTargetRequest::Create {
                operation_id: "create-op-1".to_owned(),
            },
            note: None,
        }]
    );
    let printed = String::from_utf8(stdout).unwrap();
    assert!(
        printed.contains(&format!("  approve in Switchboard: {APPROVAL_URL}\n")),
        "{printed}"
    );
    assert!(
        printed.contains(&format!(
            "pass fullAccessApprovalId {APPROVAL} on that exact conversation_create"
        )),
        "{printed}"
    );
}

#[tokio::test]
async fn a_request_without_an_enrolled_origin_can_print_only_the_json_summary() {
    assert_no_raise(false).await;
    let root = operator_socket_root();
    let pending = approval(FULL_ACCESS, SessionApprovalStanding::Pending);
    let server = serve_script(root.path(), vec![answer_approval(pending.clone())]);
    let mut arguments = create_arguments(false, root.path());
    arguments.json = true;
    let mut stdout = Vec::new();
    run_request_full_access(arguments, &manual_clock(), &mut stdout)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&stdout).unwrap(),
        serde_json::to_value(pending).unwrap()
    );
    assert!(matches!(
        server.await.unwrap().as_slice(),
        [OperatorRequest::RequestFullAccess { .. }]
    ));
}

#[tokio::test]
async fn corrupt_enrollment_prevents_full_access_raise_in_text_mode() {
    assert_no_raise(true).await;
}

async fn assert_no_raise(corrupt: bool) {
    let root = operator_socket_root();
    if corrupt {
        std::fs::write(
            root.path().join("credentials.sqlite"),
            b"invalid sqlite database",
        )
        .unwrap();
    }
    let paths = codex_router_host::HostCoordinationPaths::for_router_root(root.path());
    let listener = tokio::net::UnixListener::bind(paths.operator_socket()).unwrap();
    let mut stdout = Vec::new();
    let clock = manual_clock();
    let outcome = tokio::select! {
        biased;
        _ = listener.accept() => panic!("connected to the Host before validating enrollment"),
        result = run_request_full_access(create_arguments(false, root.path()), &clock, &mut stdout) => result,
    };
    assert!(stdout.is_empty());
    assert!(matches!(
        (corrupt, outcome),
        (
            false,
            Err(crate::CliError::Session(
                SessionCommandError::MissingApprovalOrigin
            ))
        ) | (
            true,
            Err(crate::CliError::Session(
                SessionCommandError::EnrollmentRead(_)
            ))
        )
    ));
}

#[tokio::test]
async fn wait_reports_approval_or_refuses_a_decline_without_using_it() {
    for (decision, approved) in [
        (SessionApprovalStanding::Approved, true),
        (SessionApprovalStanding::Declined, false),
        (SessionApprovalStanding::Expired, false),
    ] {
        let root = enrolled_operator_socket_root().await;
        let server = serve_script(
            root.path(),
            vec![
                answer_approval(approval(FULL_ACCESS, SessionApprovalStanding::Pending)),
                answer_approval(approval(FULL_ACCESS, SessionApprovalStanding::Pending)),
                answer_approval(approval(FULL_ACCESS, decision)),
            ],
        );
        let clock = manual_clock();
        let mut stdout = Vec::new();
        let answered = with_socket_polls_driven(
            &clock,
            run_request_full_access(create_arguments(true, root.path()), &clock, &mut stdout),
        )
        .await;
        if approved {
            answered.unwrap();
        } else {
            assert!(matches!(
                answered,
                Err(crate::CliError::Session(SessionCommandError::NotApproved { standing, .. })) if standing == decision
            ));
        }
        let received = server.await.unwrap();
        // One raise, then only reads: the CLI never uses the approval.
        assert!(matches!(
            received[0],
            OperatorRequest::RequestFullAccess { .. }
        ));
        assert!(received[1..].iter().all(|request| matches!(
            request,
            OperatorRequest::CheckSessionApproval { approval_id } if approval_id == APPROVAL
        )));
        assert_eq!(received.len(), 3);
        let printed = String::from_utf8(stdout).unwrap();
        assert_eq!(
            printed.contains(&format!("Approved. Pass fullAccessApprovalId {APPROVAL}")),
            approved,
            "{printed}"
        );
    }
}

#[tokio::test]
async fn wait_retries_an_interrupted_read_without_raising_again() {
    let root = enrolled_operator_socket_root().await;
    let server = serve_socket_script(
        root.path(),
        vec![
            Some(answer_approval(approval(
                FULL_ACCESS,
                SessionApprovalStanding::Pending,
            ))),
            None,
            Some(answer_approval(approval(
                FULL_ACCESS,
                SessionApprovalStanding::Approved,
            ))),
        ],
    );
    let clock = manual_clock();
    let mut stdout = Vec::new();

    with_socket_polls_driven(
        &clock,
        run_request_full_access(create_arguments(true, root.path()), &clock, &mut stdout),
    )
    .await
    .unwrap();

    let requests = server.await.unwrap();
    assert_eq!(requests.len(), 3);
    assert!(matches!(
        requests.first(),
        Some(OperatorRequest::RequestFullAccess { .. })
    ));
    assert!(requests.iter().skip(1).all(|request| matches!(
        request,
        OperatorRequest::CheckSessionApproval { approval_id } if approval_id == APPROVAL
    )));
    let printed = String::from_utf8(stdout).unwrap();
    assert!(
        printed.contains(&format!("Approved. Pass fullAccessApprovalId {APPROVAL}")),
        "{printed}"
    );
}

#[tokio::test]
async fn wait_surfaces_the_hosts_untyped_failure_as_an_approval_call_error() {
    let root = enrolled_operator_socket_root().await;
    let refusal = "Central temporarily unavailable";
    let server = serve_script(
        root.path(),
        vec![
            answer_approval(approval(FULL_ACCESS, SessionApprovalStanding::Pending)),
            Box::new(move |request| {
                HostTerminalResponse::new(
                    request,
                    TerminalClassification::Failed,
                    snapshot(),
                    refusal.into(),
                )
            }),
        ],
    );
    let clock = manual_clock();
    let mut stdout = Vec::new();

    let answered = with_socket_polls_driven(
        &clock,
        run_request_full_access(create_arguments(true, root.path()), &clock, &mut stdout),
    )
    .await;

    assert!(matches!(
        answered,
        Err(crate::CliError::Session(SessionCommandError::ApprovalCall(message))) if message == refusal
    ));
    let requests = server.await.unwrap();
    assert_eq!(requests.len(), 2);
    let printed = String::from_utf8(stdout).unwrap();
    assert!(!printed.contains("Approved. Pass"), "{printed}");
}
