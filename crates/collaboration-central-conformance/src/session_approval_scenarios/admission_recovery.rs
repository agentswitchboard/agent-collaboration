//! An approved admission keeps the owner-settled crash recovery (`D95`,
//! `rotate-never-used-secret`): when Central registered the chat but the Mac
//! never saved its secret, a crash-recovery register under the same approval
//! re-issues that session's secret while it was never confirmed. The approval
//! stays used exactly once, never admits another chat, and never rotates the
//! secret of a session that has used it.
use central_link_protocol::person_link_rpc::{PersonSessionApprovalOp, PersonSessionApprovalReply};
use central_link_protocol::session_action_approval_rpc::{
    SessionActionApprovalOp, SessionActionApprovalReply,
};
use central_link_protocol::session_lifecycle_rpc::RegisterFleetSessionRpc;
use central_storage::{BatchOutcome, StatementBatch, StoreFailure};
use fleet_identity_protocol::{
    OrganizationId, PresentedSessionSecret, RegisterFleetSession, RegisterFleetSessionReply,
    RegisterMode, RegisterSessionRefusal, SessionCreator, SessionKind, SessionSecret,
};
use reqwest_websocket::WebSocket;
use workspace_ids::{CentralSessionId, PersonId, SessionApprovalId};

use super::{SessionApprovalPeople, admission, admitted_register, decide, machine, pending};
use crate::{
    ConformanceResult as Result,
    session_link_scenarios::{SESSION_WORKSPACE, answer, call, workspace_member_batch},
};

async fn register(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    request: RegisterFleetSession,
) -> Result<RegisterFleetSessionReply> {
    let reply = call::<RegisterFleetSessionRpc>(socket, organization, request).await?;
    answer::<RegisterFleetSessionRpc>(reply, organization)
}

fn recovery(chat: &str, approval: &SessionApprovalId) -> Result<RegisterFleetSession> {
    Ok(RegisterFleetSession {
        mode: RegisterMode::CrashRecovery {},
        ..admitted_register(chat, approval)?
    })
}

fn registered(reply: RegisterFleetSessionReply) -> Result<(CentralSessionId, SessionSecret)> {
    match reply {
        RegisterFleetSessionReply::Registered {
            central_session_id,
            secret,
            ..
        } => Ok((central_session_id, secret)),
        other => Err(format!("expected a registered chat, got {other:?}").into()),
    }
}

async fn consumed_at(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    approval_id: &SessionApprovalId,
) -> Result<Option<workspace_model::Timestamp>> {
    let check = SessionActionApprovalOp::CheckSessionActionApproval {
        approval_id: approval_id.clone(),
    };
    match machine(socket, organization, check).await? {
        SessionActionApprovalReply::Status { approval } => Ok(approval.consumed_at),
        other => Err(format!("expected the approval's status, got {other:?}").into()),
    }
}

/// Central registers an approved chat and the Mac loses the answer (or fails
/// to save the secret); the same approval then recovers exactly that session.
pub async fn check_session_admission_crash_recovery(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    people: &SessionApprovalPeople,
    apply: impl AsyncFn(StatementBatch) -> std::result::Result<BatchOutcome, StoreFailure>,
    person: impl AsyncFn(&PersonId, bool, PersonSessionApprovalOp) -> Result<PersonSessionApprovalReply>,
) -> Result<()> {
    apply(workspace_member_batch(
        SESSION_WORKSPACE,
        people.owner.as_str(),
    ))
    .await?;
    let not_usable = RegisterFleetSessionReply::Refused {
        reason: RegisterSessionRefusal::AdmissionApprovalNotUsable {},
    };
    let chat = "recovered-chat";
    let raised = pending(machine(socket, organization, admission(chat, 0xc1_01)?).await?)?;
    let approval = raised.approval_id;
    assert!(matches!(
        person(&people.owner, true, decide(&approval, 0xc1_02)?).await?,
        PersonSessionApprovalReply::Decided { .. }
    ));
    // A recovery before the approval was ever used recovers nothing.
    assert_eq!(
        register(socket, organization, recovery(chat, &approval)?).await?,
        not_usable
    );
    // Central registers the chat; this answer is the one the Mac lost.
    let (central_session_id, lost_secret) =
        registered(register(socket, organization, admitted_register(chat, &approval)?).await?)?;
    let used_at = consumed_at(socket, organization, &approval).await?;
    assert!(used_at.is_some());
    // The spent approval never registers again as an initial register.
    assert_eq!(
        register(socket, organization, admitted_register(chat, &approval)?).await?,
        not_usable
    );
    // The same approval recovers the same session with a fresh secret, and
    // stays used exactly once.
    let (recovered_id, recovered_secret) =
        registered(register(socket, organization, recovery(chat, &approval)?).await?)?;
    assert_eq!(recovered_id, central_session_id);
    assert_ne!(
        recovered_secret.expose_secret(),
        lost_secret.expose_secret()
    );
    assert_eq!(consumed_at(socket, organization, &approval).await?, used_at);
    // It never recovers, or admits, another chat.
    for request in [
        recovery("another-chat", &approval)?,
        admitted_register("another-chat", &approval)?,
    ] {
        assert_eq!(register(socket, organization, request).await?, not_usable);
    }
    // Once the session uses its secret, here to start a delegate, nothing
    // rotates it again.
    let delegate = RegisterFleetSession {
        agent_session_id: "recovered-delegate".parse()?,
        workspace_id: Some(SESSION_WORKSPACE.parse()?),
        agent_program: fleet_identity_protocol::HarnessKind::Codex,
        session_kind: SessionKind::Delegate {
            parent: central_session_id.clone(),
        },
        creator: SessionCreator::Session {
            session_id: central_session_id,
            presented: PresentedSessionSecret::Secret {
                secret: recovered_secret,
            },
        },
        mode: RegisterMode::Initial {},
        title: None,
        working_folder: None,
        summary: None,
    };
    registered(register(socket, organization, delegate).await?)?;
    assert_eq!(
        register(socket, organization, recovery(chat, &approval)?).await?,
        not_usable
    );
    Ok(())
}
