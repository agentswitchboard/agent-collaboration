//! Session approvals on both hosts (`initiative/D119`, owner decision P1):
//! an enrolled Mac raises `session_admission` and `session_full_access`
//! approvals over its machine link; only its enrolled owner who is an active
//! `UseMachines` member, with a fresh second factor, decides them; the Mac
//! uses an approved one exactly once; Central's injected clock expires a
//! pending one at 15 minutes. The host supplies the person calls and clock.
use central_link_protocol::person_link_rpc::{
    JoinRequestDecision, PersonSessionApprovalOp, PersonSessionApprovalRefusal,
    PersonSessionApprovalReply, SessionActionApprovalRecord, SessionFullAccessTarget,
};
use central_link_protocol::session_action_approval_rpc::{
    SessionActionApprovalOp, SessionActionApprovalRefusal, SessionActionApprovalReply,
    SessionActionApprovalRpc,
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
mod pins_and_isolation;
pub use admission_recovery::check_session_admission_crash_recovery;
pub use pins_and_isolation::{
    OwnerFloorRevision, check_session_approval_revision_pins,
    check_session_approvals_are_not_join_requests,
};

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
    })
}

fn refused_person(reason: PersonSessionApprovalRefusal) -> PersonSessionApprovalReply {
    PersonSessionApprovalReply::Refused { reason }
}

fn refused_machine(reason: SessionActionApprovalRefusal) -> SessionActionApprovalReply {
    SessionActionApprovalReply::Refused { reason }
}

/// `session_admission`: raise, gate, approve, register once, refuse a replay,
/// then expire a second request at exactly 15 minutes on Central's clock.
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
            within_seconds: NonZeroU32::new(900).ok_or("window")?,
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

    // A second request waits exactly 15 minutes on Central's clock. The
    // machine's link token lapses meanwhile, so the owner reads it.
    let waiting =
        pending(machine(socket, organization, admission("approval-chat-2", 0xd1_08)?).await?)?;
    advance(std::time::Duration::from_millis(15 * 60 * 1000 - 1)).await?;
    let still = owner_view(&person, &people.owner, &waiting.approval_id).await?;
    assert_eq!(still.state, JoinRequestState::Pending);
    advance(std::time::Duration::from_millis(1)).await?;
    let expired = owner_view(&person, &people.owner, &waiting.approval_id).await?;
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

/// `session_full_access`: used once for exactly its target by the Mac that
/// raised it; a replay, another target, an unapproved approval, another of the
/// owner's enrolled Macs, or an owner no longer a member is refused, and the
/// approval lives exactly 15 minutes on Central's clock. `other_machine` is a
/// second Mac the same owner enrolled, allowed to use [`SESSION_WORKSPACE`];
/// `advance` moves Central's one clock; `reconnect` answers a welcomed link
/// for the same Mac and enrollment under a newly granted token.
#[expect(
    clippy::too_many_arguments,
    reason = "each argument is one capability the host under test supplies"
)]
pub async fn check_session_full_access(
    socket: &mut WebSocket,
    other_machine: &mut WebSocket,
    organization: &OrganizationId,
    people: &SessionApprovalPeople,
    apply: impl AsyncFn(StatementBatch) -> std::result::Result<BatchOutcome, StoreFailure>,
    person: impl AsyncFn(&PersonId, bool, PersonSessionApprovalOp) -> Result<PersonSessionApprovalReply>,
    advance: impl AsyncFn(std::time::Duration) -> Result<()>,
    reconnect: impl AsyncFn() -> Result<WebSocket>,
) -> Result<()> {
    for who in [&people.owner, &people.member] {
        apply(workspace_member_batch(SESSION_WORKSPACE, who.as_str())).await?;
    }
    let consume_in =
        |workspace: &str, id: &SessionApprovalId, target: SessionFullAccessTarget, op: u64| {
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(
                SessionActionApprovalOp::ConsumeSessionFullAccess {
                    operation_id: request_id(op)?,
                    approval_id: id.clone(),
                    workspace_id: workspace.parse()?,
                    target,
                },
            )
        };
    let consume = |id: &SessionApprovalId, target: SessionFullAccessTarget, op: u64| {
        consume_in(SESSION_WORKSPACE, id, target, op)
    };
    let target = create_target("create-op-1")?;
    let raised =
        pending(machine(socket, organization, full_access(target.clone(), 0xf1_01)?).await?)?;
    let id = raised.approval_id;
    // Unapproved: nothing to use.
    assert_eq!(
        machine(socket, organization, consume(&id, target.clone(), 0xf1_02)?).await?,
        refused_machine(SessionActionApprovalRefusal::ApprovalNotApproved {})
    );
    assert!(matches!(
        person(&people.owner, true, decide(&id, 0xf1_03)?).await?,
        PersonSessionApprovalReply::Decided { .. }
    ));
    assert_eq!(
        machine(
            socket,
            organization,
            consume(&id, create_target("create-op-2")?, 0xf1_04)?
        )
        .await?,
        refused_machine(SessionActionApprovalRefusal::ApprovalTargetMismatch {})
    );
    // The exact target, executing in a workspace the owner did not approve.
    assert_eq!(
        machine(
            socket,
            organization,
            consume_in(OTHER_WORKSPACE, &id, target.clone(), 0xf1_20)?
        )
        .await?,
        refused_machine(SessionActionApprovalRefusal::ApprovalTargetMismatch {})
    );
    // Another of the owner's Macs, with the exact target, never finds it.
    assert_eq!(
        machine(
            other_machine,
            organization,
            consume(&id, target.clone(), 0xf1_0c)?
        )
        .await?,
        refused_machine(SessionActionApprovalRefusal::ApprovalNotFound {})
    );
    let SessionActionApprovalReply::Consumed {
        approval_id,
        approved_by_person_id,
        ..
    } = machine(socket, organization, consume(&id, target.clone(), 0xf1_05)?).await?
    else {
        return Err("the approved full access was not used".into());
    };
    assert_eq!(
        (approval_id, approved_by_person_id),
        (id.clone(), people.owner.clone())
    );
    assert_eq!(
        machine(socket, organization, consume(&id, target, 0xf1_06)?).await?,
        refused_machine(SessionActionApprovalRefusal::ApprovalAlreadyConsumed {})
    );
    let unknown: SessionApprovalId = "019f0000-0000-7000-8000-0000000f1fff".parse()?;
    assert_eq!(
        machine(
            socket,
            organization,
            consume(&unknown, create_target("x")?, 0xf1_07)?
        )
        .await?,
        refused_machine(SessionActionApprovalRefusal::ApprovalNotFound {})
    );

    // An owner removed from the workspace cannot decide it.
    let later = create_target("create-op-3")?;
    let raised =
        pending(machine(socket, organization, full_access(later.clone(), 0xf1_08)?).await?)?;
    apply(membership(&people.owner, false)).await?;
    assert_eq!(
        person(&people.owner, true, decide(&raised.approval_id, 0xf1_0d)?).await?,
        refused_person(PersonSessionApprovalRefusal::NotMember {})
    );
    apply(membership(&people.owner, true)).await?;
    // Restored, they approve it; removed again after approving, it is refused at use.
    assert!(matches!(
        person(&people.owner, true, decide(&raised.approval_id, 0xf1_09)?).await?,
        PersonSessionApprovalReply::Decided { .. }
    ));
    apply(membership(&people.owner, false)).await?;
    assert_eq!(
        machine(
            socket,
            organization,
            consume(&raised.approval_id, later.clone(), 0xf1_0a)?
        )
        .await?,
        refused_machine(SessionActionApprovalRefusal::MachineOwnerNotMember {})
    );
    apply(membership(&people.owner, true)).await?;
    // Restored, the same approval is still usable exactly once.
    assert!(matches!(
        machine(
            socket,
            organization,
            consume(&raised.approval_id, later, 0xf1_0b)?
        )
        .await?,
        SessionActionApprovalReply::Consumed { .. }
    ));

    // The 15-minute window on Central's clock. One millisecond before it both
    // approvals still wait and one is approved; at 15 minutes the pending one
    // has expired and the approved one can no longer be used. The link's
    // token lapses meanwhile, so the Mac reads over a freshly granted link.
    let edge = create_target("create-op-4")?;
    let approved =
        pending(machine(socket, organization, full_access(edge.clone(), 0xf1_0e)?).await?)?;
    let waiting = pending(
        machine(
            socket,
            organization,
            full_access(create_target("create-op-5")?, 0xf1_0f)?,
        )
        .await?,
    )?;
    // An admission approved at the last millisecond cannot register at 15 minutes.
    let late_chat = "expiry-chat";
    let late = pending(machine(socket, organization, admission(late_chat, 0xf1_12)?).await?)?;
    advance(std::time::Duration::from_millis(15 * 60 * 1000 - 1)).await?;
    let still = owner_view(&person, &people.owner, &waiting.approval_id).await?;
    assert_eq!(still.state, JoinRequestState::Pending);
    for (id, op) in [
        (&approved.approval_id, 0xf1_10),
        (&late.approval_id, 0xf1_13),
    ] {
        assert!(matches!(
            person(&people.owner, true, decide(id, op)?).await?,
            PersonSessionApprovalReply::Decided { .. }
        ));
    }
    advance(std::time::Duration::from_millis(1)).await?;
    let mut fresh = reconnect().await?;
    let registered = call::<RegisterFleetSessionRpc>(
        &mut fresh,
        organization,
        admitted_register(late_chat, &late.approval_id)?,
    )
    .await?;
    assert_eq!(
        answer::<RegisterFleetSessionRpc>(registered, organization)?,
        RegisterFleetSessionReply::Refused {
            reason: RegisterSessionRefusal::AdmissionApprovalNotUsable {}
        }
    );
    let SessionActionApprovalReply::Status { approval: expired } = machine(
        &mut fresh,
        organization,
        SessionActionApprovalOp::CheckSessionActionApproval {
            approval_id: waiting.approval_id,
        },
    )
    .await?
    else {
        return Err("the expired full-access approval was not readable".into());
    };
    assert_eq!(
        (expired.state, expired.resolution_reason),
        (
            JoinRequestState::Expired,
            Some(JoinRequestResolution::Expired)
        )
    );
    assert_eq!(
        machine(
            &mut fresh,
            organization,
            consume(&approved.approval_id, edge, 0xf1_11)?
        )
        .await?,
        refused_machine(SessionActionApprovalRefusal::ApprovalExpired {})
    );
    Ok(())
}
