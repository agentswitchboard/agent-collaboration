use std::sync::{Arc, OnceLock};

use collaboration_service::SessionMcpTokenRegistry;

use super::admit_interactive_session;
use crate::{
    AppServerCondition, ExecutableRelation, HostPhase, HostSnapshot, HostSnapshotDimensions,
    OperatorFrame, OperatorRequest, RecoveryBudget, RemoteControlCondition, RouterCondition,
    TerminalClassification,
};

fn snapshot() -> HostSnapshot {
    HostSnapshot::new(HostSnapshotDimensions {
        phase: HostPhase::Steady,
        router: RouterCondition::ExternalReachable,
        app_server: AppServerCondition::Absent,
        remote_control: RemoteControlCondition::Unavailable,
        remote_control_identity: None,
        executable_relation: ExecutableRelation::Unknown,
        router_executable_relation: crate::RouterExecutableRelation::Unknown {
            reason: "fixture".to_owned(),
        },
        recovery_budget: RecoveryBudget::Available,
        last_lifecycle_outcome: None,
    })
}

#[tokio::test]
async fn a_refused_admission_answers_one_failed_terminal_with_the_reason_and_no_session() {
    let root = tempfile::tempdir().unwrap();
    let admission = Arc::new(
        switchboard_session_registration::InteractiveSessionAdmissionService::new(
            Arc::new(OnceLock::new()),
            Arc::new(crate::HostInteractiveSessionBearers::new(
                Arc::new(SessionMcpTokenRegistry::new()),
                root.path().to_owned(),
            )),
            "019c0000-0000-7000-8000-000000000001"
                .to_owned()
                .try_into()
                .unwrap(),
            tokio_util::sync::CancellationToken::new(),
        ),
    );
    let request = OperatorRequest::AdmitSession {
        selection:serde_json::from_str(r#"{"choice":{"workspaceId":"019f0000-0000-7000-8000-000000000701","workspaceSource":"explicit"},"machineId":"019f0000-0000-7000-8000-000000000555","enrollmentId":"019f0000-0000-7000-8000-000000000556","organizationId":"019f0000-0000-7000-8000-000000000557"}"#).unwrap(),
        session_id: "chat-1".to_owned(),
        workspace_id: "019f0000-0000-7000-8000-000000000701".to_owned(),
        harness: Some("claude".to_owned()),
        approval_id: None,
    };
    let (sender, mut receiver) = tokio::sync::mpsc::channel(4);

    admit_interactive_session(
        admission,
        switchboard_session_registration::InteractiveAdmissionInput {
            session_id: "chat-1".to_owned(),
            workspace_id: "019f0000-0000-7000-8000-000000000701".to_owned(),
            harness: Some("claude".to_owned()),
            approval_id: None,
        },
        request.clone(),
        snapshot(),
        sender,
    )
    .await;

    let Some(OperatorFrame::Terminal(terminal)) = receiver.recv().await else {
        panic!("expected exactly one terminal frame");
    };
    assert_eq!(terminal.request(), &request);
    assert_eq!(terminal.classification(), TerminalClassification::Failed);
    assert!(
        terminal
            .message()
            .contains("codex-router host status` and `codex-router enrollment status"),
        "{}",
        terminal.message()
    );
    assert!(terminal.admitted_session().is_none());
    assert!(
        receiver.recv().await.is_none(),
        "no frame may follow the terminal"
    );
}
