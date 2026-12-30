//! The selected workspace must survive the loss of the raise response.
use codex_router_host::{
    AdmissionSelection, AppServerCondition, ExecutableRelation, HostCoordinationPaths, HostPhase,
    HostSnapshot, HostSnapshotDimensions, HostTerminalResponse, OperatorFrame, OperatorRequest,
    RecoveryBudget, RemoteControlCondition, RouterCondition, TerminalClassification,
    WorkspaceAction, WorkspaceReply, decode_operator_request, encode_operator_frame,
};
use std::{path::Path, process::Stdio};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

fn command(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_codex-router"));
    command
        .args(["session", "admit", "--json", "--router-root"])
        .arg(root)
        .env("HOME", root)
        .env("CODEX_THREAD_ID", "d136-direct")
        .env_remove("SWITCHBOARD_SESSION_ID")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env("OTEL_SDK_DISABLED", "true")
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    command
}

#[tokio::test]
async fn d136_lost_raise_reports_the_pinned_workspace() {
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .unwrap();
    let paths = HostCoordinationPaths::for_router_root(root.path());
    let socket = tokio::net::UnixListener::bind(paths.operator_socket()).unwrap();
    let child = command(root.path()).spawn().unwrap();
    let read_request = async || {
        let (mut stream, _) = socket.accept().await.unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).await.unwrap();
        (stream, decode_operator_request(&bytes).unwrap())
    };
    let (mut stream, request) = read_request().await;
    assert!(matches!(
        &request,
        OperatorRequest::SessionWorkspace {
            action: WorkspaceAction::Select {
                workspace_id: None,
                approval_id: None,
                ..
            }
        }
    ));
    let selection:AdmissionSelection=serde_json::from_value(serde_json::json!({
        "choice":{"workspaceId":"019f0000-0000-7000-8000-000000000701","workspaceSource":"folderDefault"},
        "machineId":"019f0000-0000-7000-8000-000000000555",
        "enrollmentId":"019f0000-0000-7000-8000-000000000556",
        "organizationId":"019f0000-0000-7000-8000-000000000557"
    })).unwrap();
    let snapshot = HostSnapshot::new(HostSnapshotDimensions {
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
    });
    let reply = HostTerminalResponse::new(
        request,
        TerminalClassification::Succeeded,
        snapshot,
        "selected".into(),
    )
    .with_workspace_reply(WorkspaceReply::Selected {
        selection: selection.clone(),
    });
    stream
        .write_all(&encode_operator_frame(&OperatorFrame::terminal(reply)).unwrap())
        .await
        .unwrap();
    stream.shutdown().await.unwrap();
    let (stream, request) = read_request().await;
    let OperatorRequest::AdmitSession {
        selection: sent,
        workspace_id,
        approval_id: None,
        ..
    } = request
    else {
        panic!("expected a raise")
    };
    assert_eq!(*sent, selection);
    assert_eq!(workspace_id, selection.choice.workspace_id.as_str());
    drop(stream);
    let output = child.wait_with_output().await.unwrap();
    assert!(!output.status.success());
    let answer: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(answer["stage"], "raise");
    assert_eq!(answer["outcome"], "uncertain");
    assert_eq!(answer["workspaceId"], workspace_id);
    assert_eq!(answer["workspaceSource"], "folderDefault");
    assert!(
        answer["message"]
            .as_str()
            .unwrap()
            .contains(&format!("--workspace {workspace_id}"))
    );
}

#[tokio::test]
async fn d136_losing_the_read_only_selection_never_submits_a_raise() {
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .unwrap();
    let paths = HostCoordinationPaths::for_router_root(root.path());
    let listener = tokio::net::UnixListener::bind(paths.operator_socket()).unwrap();
    let child = command(root.path()).spawn().unwrap();
    let (mut stream, _) = listener.accept().await.unwrap();
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).await.unwrap();
    assert!(matches!(
        decode_operator_request(&bytes).unwrap(),
        OperatorRequest::SessionWorkspace {
            action: WorkspaceAction::Select { .. }
        }
    ));
    drop(stream);
    tokio::select! {
        biased;
        _ = listener.accept() => panic!("the CLI issued another request after losing selection"),
        result = child.wait_with_output() => {
            let output = result.unwrap();
            assert!(!output.status.success());
            assert!(output.stdout.is_empty());
        }
    }
}
