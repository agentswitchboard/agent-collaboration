//! Admission retries on the authenticated machine link, shared by both hosts.
use super::{
    BatchOutcome, HarnessKind, JoinRequestState, OTHER_WORKSPACE, OrganizationId, PersonId,
    PersonSessionApprovalOp, PersonSessionApprovalReply, ReadOutcome, Result,
    SessionActionApprovalOp, SessionActionApprovalRecord, SessionActionApprovalReply,
    SessionApprovalId, Statement, StatementBatch, StoreFailure, WebSocket, admission, machine,
    pending, request_id, text, workspace_member_batch,
};
use crate::session_link_scenarios::served_workspace_batch;

pub(super) async fn check_approved_retry(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    chat: &str,
    id: &SessionApprovalId,
    read: &impl AsyncFn(Statement) -> std::result::Result<ReadOutcome, StoreFailure>,
) -> Result<()> {
    let reply = machine(socket, organization, admission(chat, 0xd1_20)?).await?;
    let SessionActionApprovalReply::Status { approval } = reply else {
        return Err(format!("expected the approved admission on retry, got {reply:?}").into());
    };
    assert_eq!(&approval.approval_id, id);
    assert_eq!(approval.state, JoinRequestState::Approved);
    assert_eq!(approval.consumed_at, None);
    for sql in [
        "SELECT approval_id FROM durable_action_approvals WHERE kind='session_admission'",
        "SELECT join_request_id FROM workspace_governance_events WHERE action='session_approval_requested'",
    ] {
        let records = read(Statement { sql, args: vec![] }).await?;
        assert_eq!(records.rows, vec![vec![text(id.as_str())]], "{sql}");
    }
    Ok(())
}

pub(super) async fn check_distinct_requests(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    owner: &PersonId,
    waiting: &SessionActionApprovalRecord,
    apply: &impl AsyncFn(StatementBatch) -> std::result::Result<BatchOutcome, StoreFailure>,
    person: &impl AsyncFn(
        &PersonId,
        bool,
        PersonSessionApprovalOp,
    ) -> Result<PersonSessionApprovalReply>,
) -> Result<()> {
    let chat = "approval-chat-1";
    for batch in [
        served_workspace_batch(OTHER_WORKSPACE, waiting.machine_id.as_str()),
        workspace_member_batch(OTHER_WORKSPACE, owner.as_str()),
    ] {
        assert!(matches!(apply(batch).await?, BatchOutcome::Applied { .. }));
    }
    for (op, workspace, harness, session) in [
        (0xd1_22, OTHER_WORKSPACE, HarnessKind::Codex, chat),
        (
            0xd1_23,
            waiting.workspace_id.as_str(),
            HarnessKind::Claude,
            chat,
        ),
        (
            0xd1_24,
            waiting.workspace_id.as_str(),
            HarnessKind::Codex,
            "distinct-chat",
        ),
    ] {
        let request = SessionActionApprovalOp::RequestSessionAdmission {
            operation_id: request_id(op)?,
            workspace_id: workspace.parse()?,
            agent_session_id: session.parse()?,
            harness,
        };
        let other = pending(machine(socket, organization, request).await?)?;
        assert_ne!(other.approval_id, waiting.approval_id);
        assert_eq!(other.workspace_id.as_str(), workspace);
    }
    let withdraw = PersonSessionApprovalOp::WithdrawSessionApproval {
        operation_id: request_id(0xd1_25)?,
        approval_id: waiting.approval_id.clone(),
    };
    assert_eq!(
        person(owner, true, withdraw).await?,
        PersonSessionApprovalReply::Withdrawn {
            approval_id: waiting.approval_id.clone(),
        }
    );
    let next = pending(machine(socket, organization, admission(chat, 0xd1_26)?).await?)?;
    assert_ne!(next.approval_id, waiting.approval_id);
    Ok(())
}
