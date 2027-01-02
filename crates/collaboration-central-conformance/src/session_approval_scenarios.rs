//! Session approvals on both hosts (`initiative/D119`, owner decision P1):
//! an enrolled Mac raises `session_admission` and `session_full_access`
//! approvals over its machine link; only its enrolled owner who is an active
//! `UseMachines` member, with a fresh second factor, decides them; the Mac
//! uses an approved one exactly once; Central's injected clock expires a
//! pending one at 24 hours. The host supplies the person calls and clock.
use central_link_protocol::person_link_rpc::{
    JoinRequestDecision, PersonSessionApprovalOp, PersonSessionApprovalRefusal,
    PersonSessionApprovalReply, SessionActionApprovalRecord, SessionFullAccessTarget,
};
use central_link_protocol::session_action_approval_rpc::{
    SESSION_APPROVAL_LIFETIME_SECONDS, SessionActionApprovalOp, SessionActionApprovalRefusal,
    SessionActionApprovalReply, SessionActionApprovalRpc,
};
use central_link_protocol::session_lifecycle_rpc::RegisterFleetSessionRpc;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, ReadOutcome, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use fleet_identity_protocol::{
    HarnessKind, OrganizationId, RegisterFleetSession, RegisterFleetSessionReply, RegisterMode,
    RegisterSessionRefusal, SessionCreator, SessionKind,
};
use reqwest_websocket::WebSocket;
use std::num::NonZeroU32;
use workspace_ids::{PersonId, RequestId, SessionApprovalId};
use workspace_model::workspace_membership::{JoinRequestResolution, JoinRequestState};

use crate::{
    ConformanceResult as Result,
    session_link_scenarios::{SESSION_WORKSPACE, answer, call, workspace_member_batch},
};

mod admission_recovery;
mod admission_retries;
mod full_access;
mod pins_and_isolation;
mod push;
pub use admission_recovery::check_session_admission_crash_recovery;
pub use full_access::check_session_full_access;
pub use pins_and_isolation::{
    OwnerFloorRevision, check_session_approval_revision_pins,
    check_session_approvals_are_not_join_requests,
};
pub use push::{check_change_approval, check_session_admission_push};

/// The enrolled machine's owner and another active member of the workspace.
pub struct SessionApprovalPeople {
    pub owner: PersonId,
    pub member: PersonId,
}

const AT: &str = "2030-03-17T17:46:40.000Z";

/// A workspace no session approval in these scenarios names.
const OTHER_WORKSPACE: &str = "019f0000-0000-7000-8000-00000000e1f6";

fn request_id(number: u64) -> Result<RequestId> {
    Ok(format!("019f0000-0000-7000-8000-{number:012x}").parse()?)
}

fn text(value: &str) -> SqlValue {
    SqlValue::Text(value.to_owned())
}

fn membership(person: &PersonId, active: bool) -> StatementBatch {
    let sql = if active {
        "UPDATE workspace_members SET state='active',removed_at=NULL,removed_by_person_id=NULL,updated_at=?3 WHERE workspace_id=?1 AND person_id=?2"
    } else {
        "UPDATE workspace_members SET state='removed',removed_at=?3,removed_by_person_id=?2,updated_at=?3 WHERE workspace_id=?1 AND person_id=?2"
    };
    StatementBatch {
        statements: vec![GuardedStatement {
            statement: Statement {
                sql,
                args: vec![text(SESSION_WORKSPACE), text(person.as_str()), text(AT)],
            },
            expect: RowExpectation::Exactly(1),
        }],
        alarm: AlarmUpdate::Unchanged,
    }
}

async fn machine(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    op: SessionActionApprovalOp,
) -> Result<SessionActionApprovalReply> {
    let result = call::<SessionActionApprovalRpc>(socket, organization, op).await?;
    answer::<SessionActionApprovalRpc>(result, organization)
}

fn pending(reply: SessionActionApprovalReply) -> Result<SessionActionApprovalRecord> {
    match reply {
        SessionActionApprovalReply::Pending { approval } => Ok(*approval),
        other => Err(format!("expected a pending approval, got {other:?}").into()),
    }
}

fn admission(chat: &str, op: u64) -> Result<SessionActionApprovalOp> {
    Ok(SessionActionApprovalOp::RequestSessionAdmission {
        operation_id: request_id(op)?,
        workspace_id: SESSION_WORKSPACE.parse()?,
        agent_session_id: chat.parse()?,
        harness: HarnessKind::Codex,
    })
}

fn create_target(operation: &str) -> Result<SessionFullAccessTarget> {
    Ok(SessionFullAccessTarget::CreateSession {
        endpoint_id: "claude-local".to_owned().try_into()?,
        operation_id: operation.to_owned().try_into()?,
        mode: "bypassPermissions".to_owned().try_into()?,
    })
}

fn full_access(target: SessionFullAccessTarget, op: u64) -> Result<SessionActionApprovalOp> {
    Ok(SessionActionApprovalOp::RequestSessionFullAccess {
        operation_id: request_id(op)?,
        workspace_id: SESSION_WORKSPACE.parse()?,
        target,
        requested_by_session_id: None,
        note: None,
    })
}

fn decide(approval: &SessionApprovalId, op: u64) -> Result<PersonSessionApprovalOp> {
    Ok(PersonSessionApprovalOp::DecideSessionApproval {
        operation_id: request_id(op)?,
        approval_id: approval.clone(),
        decision: JoinRequestDecision::Approve,
    })
}

fn admitted_register(chat: &str, approval: &SessionApprovalId) -> Result<RegisterFleetSession> {
    Ok(RegisterFleetSession {
        agent_session_id: chat.parse()?,
        workspace_id: Some(SESSION_WORKSPACE.parse()?),
        agent_program: HarnessKind::Codex,
        session_kind: SessionKind::Ordinary {},
        creator: SessionCreator::SessionAdmissionApproval {
            approval_id: approval.clone(),
        },
        mode: RegisterMode::Initial {},
        title: None,
        working_folder: None,
        summary: None,
    })
}

fn refused_person(reason: PersonSessionApprovalRefusal) -> PersonSessionApprovalReply {
    PersonSessionApprovalReply::Refused { reason }
}

fn refused_machine(reason: SessionActionApprovalRefusal) -> SessionActionApprovalReply {
    SessionActionApprovalReply::Refused { reason }
}

/// `session_admission`: raise, gate, approve, register once, refuse a replay,
/// then expire a second request at exactly 24 hours on Central's clock.
pub async fn check_session_admission(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    people: &SessionApprovalPeople,
    read: impl AsyncFn(Statement) -> std::result::Result<ReadOutcome, StoreFailure>,
    apply: impl AsyncFn(StatementBatch) -> std::result::Result<BatchOutcome, StoreFailure>,
    person: impl AsyncFn(&PersonId, bool, PersonSessionApprovalOp) -> Result<PersonSessionApprovalReply>,
    advance: impl AsyncFn(std::time::Duration) -> Result<()>,
) -> Result<()> {
    for who in [&people.owner, &people.member] {
        let added = apply(workspace_member_batch(SESSION_WORKSPACE, who.as_str())).await?;
        if !matches!(added, BatchOutcome::Applied { .. }) {
            return Err(format!("membership fixture for {who} was not stored").into());
        }
    }
    let chat = "approval-chat-1";
    let raised = pending(machine(socket, organization, admission(chat, 0xd1_01)?).await?)?;
    assert_eq!(raised.owner_person_id, people.owner);
    assert_eq!(raised.state, JoinRequestState::Pending);
    assert_eq!(raised.workspace_name.as_str(), "Fixture session workspace");
    let point = |approval_id: &SessionApprovalId| PersonSessionApprovalOp::ReadSessionApproval {
        approval_id: approval_id.clone(),
    };
    assert_eq!(
        person(&people.owner, false, point(&raised.approval_id)).await?,
        PersonSessionApprovalReply::Approval {
            approval: Box::new(raised.clone())
        }
    );
    let missing = "019f0000-0000-7000-8000-00000000eeee".parse()?;
    for (caller, target) in [
        (&people.owner, &missing),
        (&people.member, &raised.approval_id),
    ] {
        assert_eq!(
            person(caller, true, point(target)).await?,
            refused_person(PersonSessionApprovalRefusal::ApprovalNotFound {})
        );
    }
    // A repeat while it waits answers the same approval.
    let again = pending(machine(socket, organization, admission(chat, 0xd1_02)?).await?)?;
    assert_eq!(again.approval_id, raised.approval_id);
    let id = raised.approval_id.clone();

    // Only the Mac owner who is an active member, with a fresh second factor.
    assert_eq!(
        person(&people.member, true, decide(&id, 0xd1_03)?).await?,
        refused_person(PersonSessionApprovalRefusal::NotMachineOwner {})
    );
    apply(membership(&people.owner, false)).await?;
    assert_eq!(
        person(&people.owner, true, decide(&id, 0xd1_04)?).await?,
        refused_person(PersonSessionApprovalRefusal::NotMember {})
    );
    apply(membership(&people.owner, true)).await?;
    assert_eq!(
        person(&people.owner, false, decide(&id, 0xd1_05)?).await?,
        refused_person(PersonSessionApprovalRefusal::SecondFactorRequired {
            within_seconds: NonZeroU32::new(3_600).ok_or("window")?,
        })
    );
    let listed = person(
        &people.owner,
        true,
        PersonSessionApprovalOp::ListMyMachineSessionApprovals {
            workspace_id: Some(SESSION_WORKSPACE.parse()?),
            kind: None,
            after: None,
            limit: serde_json::from_value(serde_json::json!(10))?,
        },
    )
    .await?;
    let PersonSessionApprovalReply::Page { approvals, .. } = listed else {
        return Err("the owner's list was not a page".into());
    };
    assert_eq!(approvals, vec![raised.clone()]);
    let PersonSessionApprovalReply::Decided { approval } =
        person(&people.owner, true, decide(&id, 0xd1_06)?).await?
    else {
        return Err("the owner's approval was not decided".into());
    };
    assert_eq!(approval.workspace_name, raised.workspace_name);
    assert_eq!(
        (
            approval.state,
            approval.resolution_reason,
            approval.decided_by_person_id
        ),
        (
            JoinRequestState::Approved,
            Some(JoinRequestResolution::ManagerApproved),
            Some(people.owner.clone())
        )
    );

    admission_retries::check_approved_retry(socket, organization, chat, &id, &read).await?;

    // Registration uses it once, recording the approving person as creator.
    let registered =
        call::<RegisterFleetSessionRpc>(socket, organization, admitted_register(chat, &id)?)
            .await?;
    let RegisterFleetSessionReply::Registered {
        central_session_id, ..
    } = answer::<RegisterFleetSessionRpc>(registered, organization)?
    else {
        return Err("the approved admission did not register".into());
    };
    let creator = read(Statement {
        sql: "SELECT creator_kind,created_by_person_id FROM actor_machine_sessions WHERE central_session_id=?",
        args: vec![text(central_session_id.as_str())],
    })
    .await?;
    assert_eq!(
        creator.rows,
        vec![vec![text("person"), text(people.owner.as_str())]]
    );
    let replay =
        call::<RegisterFleetSessionRpc>(socket, organization, admitted_register(chat, &id)?)
            .await?;
    assert_eq!(
        answer::<RegisterFleetSessionRpc>(replay, organization)?,
        RegisterFleetSessionReply::Refused {
            reason: RegisterSessionRefusal::AdmissionApprovalNotUsable {}
        }
    );
    let SessionActionApprovalReply::Status { approval: used } = machine(
        socket,
        organization,
        SessionActionApprovalOp::CheckSessionActionApproval {
            approval_id: id.clone(),
        },
    )
    .await?
    else {
        return Err("the used approval was not readable".into());
    };
    assert!(used.consumed_at.is_some());
    assert_eq!(used.workspace_name, raised.workspace_name);
    let next = pending(machine(socket, organization, admission(chat, 0xd1_21)?).await?)?;
    assert_ne!(next.approval_id, id);
    admission_retries::check_distinct_requests(
        socket,
        organization,
        &people.owner,
        &next,
        &apply,
        &person,
    )
    .await?;
    // An admission approval is never a full-access approval.
    assert_eq!(
        machine(
            socket,
            organization,
            SessionActionApprovalOp::ConsumeSessionFullAccess {
                operation_id: request_id(0xd1_07)?,
                approval_id: id,
                workspace_id: SESSION_WORKSPACE.parse()?,
                target: create_target("admission-as-full-access")?,
            },
        )
        .await?,
        refused_machine(SessionActionApprovalRefusal::ApprovalNotFound {})
    );

    // An owner removed from the workspace after approving cannot have it
    // registered; restored, the same approval registers the chat once.
    let removed_chat = "approval-chat-3";
    let removed = pending(machine(socket, organization, admission(removed_chat, 0xd1_09)?).await?)?;
    assert!(matches!(
        person(&people.owner, true, decide(&removed.approval_id, 0xd1_0a)?).await?,
        PersonSessionApprovalReply::Decided { .. }
    ));
    let register = admitted_register(removed_chat, &removed.approval_id)?;
    apply(membership(&people.owner, false)).await?;
    let refused = call::<RegisterFleetSessionRpc>(socket, organization, register.clone()).await?;
    assert_eq!(
        answer::<RegisterFleetSessionRpc>(refused, organization)?,
        RegisterFleetSessionReply::Refused {
            reason: RegisterSessionRefusal::CreatorNotAllowed {}
        }
    );
    apply(membership(&people.owner, true)).await?;
    let restored = call::<RegisterFleetSessionRpc>(socket, organization, register).await?;
    assert!(matches!(
        answer::<RegisterFleetSessionRpc>(restored, organization)?,
        RegisterFleetSessionReply::Registered { .. }
    ));

    // A second request waits exactly 24 hours on Central's clock. The
    // machine's link token lapses meanwhile, so the owner reads it.
    let waiting =
        pending(machine(socket, organization, admission("approval-chat-2", 0xd1_08)?).await?)?;
    assert_eq!(
        (waiting.expires_at - waiting.created_at).num_milliseconds(),
        86_400_000
    );
    let untouched = pending(
        machine(
            socket,
            organization,
            admission("another-due-chat", 0xd1_77)?,
        )
        .await?,
    )?;
    assert_eq!(untouched.expires_at, waiting.expires_at);
    advance(std::time::Duration::from_millis(
        u64::try_from(SESSION_APPROVAL_LIFETIME_SECONDS)? * 1000 - 1,
    ))
    .await?;
    let still = owner_view(&person, &people.owner, &waiting.approval_id).await?;
    assert_eq!(still.state, JoinRequestState::Pending);
    advance(std::time::Duration::from_millis(1)).await?;
    let PersonSessionApprovalReply::Approval { approval: expired } =
        person(&people.owner, false, point(&waiting.approval_id)).await?
    else {
        return Err("missing approval on expiry".into());
    };
    let untouched_state = read(Statement {
        sql: "SELECT state FROM durable_action_approvals WHERE approval_id=?",
        args: vec![text(untouched.approval_id.as_str())],
    })
    .await?;
    assert_eq!(untouched_state.rows, vec![vec![text("pending")]]);
    assert_eq!(
        *expired,
        owner_view(&person, &people.owner, &waiting.approval_id).await?
    );
    assert_eq!(
        (expired.state, expired.resolution_reason),
        (
            JoinRequestState::Expired,
            Some(JoinRequestResolution::Expired)
        )
    );
    let audit = read(Statement {
        sql: "SELECT actor_kind FROM workspace_governance_events WHERE join_request_id=? AND action='session_approval_expired'",
        args: vec![text(waiting.approval_id.as_str())],
    })
    .await?;
    assert_eq!(audit.rows, vec![vec![text("system_clock")]]);
    Ok(())
}

/// One approval as the owner's list shows it now; listing ends due ones.
async fn owner_view(
    person: &impl AsyncFn(
        &PersonId,
        bool,
        PersonSessionApprovalOp,
    ) -> Result<PersonSessionApprovalReply>,
    owner: &PersonId,
    id: &SessionApprovalId,
) -> Result<SessionActionApprovalRecord> {
    let listed = person(
        owner,
        true,
        PersonSessionApprovalOp::ListMyMachineSessionApprovals {
            workspace_id: None,
            kind: None,
            after: None,
            limit: serde_json::from_value(serde_json::json!(100))?,
        },
    )
    .await?;
    let PersonSessionApprovalReply::Page { approvals, .. } = listed else {
        return Err("the owner's list was not a page".into());
    };
    approvals
        .into_iter()
        .find(|approval| &approval.approval_id == id)
        .ok_or_else(|| "the owner's list did not show the approval".into())
}
