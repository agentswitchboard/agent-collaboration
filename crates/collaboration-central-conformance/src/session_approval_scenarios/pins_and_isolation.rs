//! Session approval guards beyond the happy path (`initiative/D119`, P1): the
//! Sign-in revisions an approval pins when it is raised, and the Ask-to-Join
//! calls that share its store yet never see it.
use central_link_protocol::person_link_rpc::{
    JoinRequestDecision, PersonSessionApprovalOp, PersonSessionApprovalRefusal,
    PersonSessionApprovalReply, SessionFullAccessTarget, WorkspaceJoinRequestOp,
    WorkspaceJoinRequestRefusal, WorkspaceJoinRequestReply,
};
use central_link_protocol::session_action_approval_rpc::{
    SessionActionApprovalOp, SessionActionApprovalRefusal, SessionActionApprovalReply,
};
use central_link_protocol::session_lifecycle_rpc::RegisterFleetSessionRpc;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use fleet_identity_protocol::{
    OrganizationId, RegisterFleetSession, RegisterFleetSessionReply, RegisterSessionRefusal,
};
use reqwest_websocket::WebSocket;
use workspace_ids::{JoinRequestId, PersonId, SessionApprovalId};
use workspace_model::workspace_membership::JoinRequestState;

use super::{
    OTHER_WORKSPACE, SessionApprovalPeople, admission, admitted_register, create_target, decide,
    full_access, machine, pending, refused_machine, refused_person, request_id,
};
use crate::{
    ConformanceResult as Result,
    session_link_scenarios::{SESSION_WORKSPACE, answer, call, workspace_member_batch},
};

/// Session approvals share `durable_action_approvals` with Ask-to-Join, but
/// the join-request calls never see them: withdrawing or deciding a real
/// `session_admission` or `session_full_access` id as its own owner, a
/// Workspace Manager with a fresh second factor, answers `JoinRequestNotFound`.
pub async fn check_session_approvals_are_not_join_requests(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    people: &SessionApprovalPeople,
    apply: impl AsyncFn(StatementBatch) -> std::result::Result<BatchOutcome, StoreFailure>,
    join: impl AsyncFn(&PersonId, WorkspaceJoinRequestOp) -> Result<WorkspaceJoinRequestReply>,
) -> Result<()> {
    apply(workspace_member_batch(
        SESSION_WORKSPACE,
        people.owner.as_str(),
    ))
    .await?;
    let admission_id =
        pending(machine(socket, organization, admission("join-chat", 0xb1_01)?).await?)?
            .approval_id;
    let full_access_id = pending(
        machine(
            socket,
            organization,
            full_access(create_target("join-create-op")?, 0xb1_02)?,
        )
        .await?,
    )?
    .approval_id;
    let not_found = WorkspaceJoinRequestReply::Refused {
        reason: WorkspaceJoinRequestRefusal::JoinRequestNotFound {},
    };
    for (index, approval_id) in [admission_id, full_access_id].into_iter().enumerate() {
        let join_request_id: JoinRequestId = approval_id.as_str().parse()?;
        let op = 0xb1_10 + 2 * index as u64;
        let withdrawn = WorkspaceJoinRequestOp::WithdrawJoinRequest {
            operation_id: request_id(op)?,
            join_request_id: join_request_id.clone(),
        };
        assert_eq!(join(&people.owner, withdrawn).await?, not_found);
        let decided = WorkspaceJoinRequestOp::DecideJoinRequest {
            operation_id: request_id(op + 1)?,
            workspace_id: SESSION_WORKSPACE.parse()?,
            join_request_id,
            decision: JoinRequestDecision::Approve,
        };
        assert_eq!(join(&people.owner, decided).await?, not_found);
    }
    Ok(())
}

/// A later, still active Sign-in floor revision the host delivers for the
/// owner's organization or for the owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnerFloorRevision {
    Organization(u32),
    Owner(u32),
}

/// Sign-in revision pins: an approval pins the owner's organization and
/// person revisions when it is raised. A later revision, even one that stays
/// active, fails the decision, the full-access use and the admission
/// registration closed. Starts from the hosts' delivered floors: organization
/// revision 3, owner revision 4.
pub async fn check_session_approval_revision_pins(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    people: &SessionApprovalPeople,
    apply: impl AsyncFn(StatementBatch) -> std::result::Result<BatchOutcome, StoreFailure>,
    person: impl AsyncFn(&PersonId, bool, PersonSessionApprovalOp) -> Result<PersonSessionApprovalReply>,
    deliver_floor: impl AsyncFn(OwnerFloorRevision) -> Result<()>,
) -> Result<()> {
    apply(workspace_member_batch(
        SESSION_WORKSPACE,
        people.owner.as_str(),
    ))
    .await?;

    // Decide: the owner's person revision moves after the raise.
    let raised = pending(machine(socket, organization, admission("pin-chat-1", 0xa1_01)?).await?)?;
    let approved_chat = "person-revision-approved";
    let approved =
        pending(machine(socket, organization, admission(approved_chat, 0xa1_20)?).await?)?;
    assert!(matches!(
        person(&people.owner, true, decide(&approved.approval_id, 0xa1_21)?).await?,
        PersonSessionApprovalReply::Decided { .. }
    ));
    deliver_floor(OwnerFloorRevision::Owner(5)).await?;
    assert_eq!(
        person(&people.owner, true, decide(&raised.approval_id, 0xa1_02)?).await?,
        refused_person(PersonSessionApprovalRefusal::NotPermitted {})
    );

    for (chat, old, op) in [
        ("pin-chat-1", &raised.approval_id, 0xa1_22),
        (approved_chat, &approved.approval_id, 0xa1_24),
    ] {
        let fresh = pending(machine(socket, organization, admission(chat, op)?).await?)?;
        assert_ne!(&fresh.approval_id, old);
        assert!(matches!(
            person(&people.owner, true, decide(&fresh.approval_id, op + 1)?).await?,
            PersonSessionApprovalReply::Decided { .. }
        ));
    }

    // Registration: approved at the live revisions, then the organization moves.
    let chat = "pin-chat-2";
    let raised = pending(machine(socket, organization, admission(chat, 0xa1_03)?).await?)?;
    assert!(matches!(
        person(&people.owner, true, decide(&raised.approval_id, 0xa1_04)?).await?,
        PersonSessionApprovalReply::Decided { .. }
    ));
    let waiting_chat = "org-revision-pending";
    let waiting = pending(machine(socket, organization, admission(waiting_chat, 0xa1_26)?).await?)?;
    deliver_floor(OwnerFloorRevision::Organization(4)).await?;
    for (session, old, op) in [
        (chat, &raised.approval_id, 0xa1_27),
        (waiting_chat, &waiting.approval_id, 0xa1_29),
    ] {
        let fresh = pending(machine(socket, organization, admission(session, op)?).await?)?;
        assert_ne!(&fresh.approval_id, old);
        assert!(matches!(
            person(&people.owner, true, decide(&fresh.approval_id, op + 1)?).await?,
            PersonSessionApprovalReply::Decided { .. }
        ));
    }
    let registered = call::<RegisterFleetSessionRpc>(
        socket,
        organization,
        admitted_register(chat, &raised.approval_id)?,
    )
    .await?;
    assert_eq!(
        answer::<RegisterFleetSessionRpc>(registered, organization)?,
        RegisterFleetSessionReply::Refused {
            reason: RegisterSessionRefusal::CreatorNotAllowed {}
        }
    );

    // Full-access use: approved at the live revisions, then the person moves.
    let target = create_target("pin-create-op")?;
    let raised =
        pending(machine(socket, organization, full_access(target.clone(), 0xa1_05)?).await?)?;
    assert!(matches!(
        person(&people.owner, true, decide(&raised.approval_id, 0xa1_06)?).await?,
        PersonSessionApprovalReply::Decided { .. }
    ));
    deliver_floor(OwnerFloorRevision::Owner(6)).await?;
    assert_eq!(
        machine(
            socket,
            organization,
            consume(&raised.approval_id, &target, 0xa1_07)?
        )
        .await?,
        refused_machine(SessionActionApprovalRefusal::MachineOwnerStandingInactive {})
    );
    check_full_access_use_guards(socket, organization, people, &apply, &person).await?;
    check_admission_registration_guards(socket, organization, people, &apply, &person).await
}

/// An admission approval registers its chat only while it is approved, only
/// into its own workspace, and only while its approver is still the Mac's
/// enrolled owner. The one approval refused for the wrong workspace and for
/// the changed owner then registers once the owner is restored.
async fn check_admission_registration_guards(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    people: &SessionApprovalPeople,
    apply: &impl AsyncFn(StatementBatch) -> std::result::Result<BatchOutcome, StoreFailure>,
    person: &impl AsyncFn(
        &PersonId,
        bool,
        PersonSessionApprovalOp,
    ) -> Result<PersonSessionApprovalReply>,
) -> Result<()> {
    let not_usable = RegisterFleetSessionReply::Refused {
        reason: RegisterSessionRefusal::AdmissionApprovalNotUsable {},
    };

    // Declined: decided by the owner, so the refusal comes from its state.
    let chat = "declined-chat";
    let raised = pending(machine(socket, organization, admission(chat, 0xa1_10)?).await?)?;
    let declined = PersonSessionApprovalOp::DecideSessionApproval {
        operation_id: request_id(0xa1_11)?,
        approval_id: raised.approval_id.clone(),
        decision: JoinRequestDecision::Decline,
    };
    let PersonSessionApprovalReply::Decided { approval } =
        person(&people.owner, true, declined).await?
    else {
        return Err("the owner could not decline the admission approval".into());
    };
    assert_eq!(approval.state, JoinRequestState::Declined);
    assert_eq!(approval.decided_by_person_id.as_ref(), Some(&people.owner));
    let request = admitted_register(chat, &raised.approval_id)?;
    assert_eq!(register(socket, organization, request).await?, not_usable);

    let replacement = pending(machine(socket, organization, admission(chat, 0xa1_30)?).await?)?;
    assert_ne!(replacement.approval_id, raised.approval_id);
    applied(
        apply(approval_enrollment(
            &replacement.approval_id,
            OTHER_ENROLLMENT,
        ))
        .await?,
    )?;
    let current = pending(machine(socket, organization, admission(chat, 0xa1_31)?).await?)?;
    assert_ne!(current.approval_id, replacement.approval_id);
    assert_eq!(current.enrollment_id, raised.enrollment_id);

    // Approved for the session workspace, presented for another one.
    let chat = "moved-owner-chat";
    let raised = pending(machine(socket, organization, admission(chat, 0xa1_12)?).await?)?;
    assert!(matches!(
        person(&people.owner, true, decide(&raised.approval_id, 0xa1_13)?).await?,
        PersonSessionApprovalReply::Decided { .. }
    ));
    let mut elsewhere = admitted_register(chat, &raised.approval_id)?;
    elsewhere.workspace_id = Some(OTHER_WORKSPACE.parse()?);
    assert_eq!(register(socket, organization, elsewhere).await?, not_usable);

    // A decision by someone else cannot be reused. Restoring the original
    // decision leaves two candidates and the usable approval wins.
    let change_decider = |person: &PersonId| {
        one_row(
            "UPDATE durable_action_approvals SET decided_by_person_id=?2 WHERE approval_id=?1",
            vec![
                super::text(raised.approval_id.as_str()),
                super::text(person.as_str()),
            ],
        )
    };
    applied(apply(change_decider(&people.member)).await?)?;
    let other = pending(machine(socket, organization, admission(chat, 0xa132)?).await?)?;
    assert_ne!(other.approval_id, raised.approval_id);
    applied(apply(change_decider(&people.owner)).await?)?;
    let retry = machine(socket, organization, admission(chat, 0xa1_33)?).await?;
    assert!(
        matches!(retry, SessionActionApprovalReply::Status { approval }
        if approval.approval_id == raised.approval_id && approval.consumed_at.is_none())
    );

    // The Mac's enrolled owner is now someone other than the approver.
    let enrollment = raised.enrollment_id.as_str();
    applied(apply(enrolled_owner(enrollment, &people.member)).await?)?;
    assert_eq!(
        register(
            socket,
            organization,
            admitted_register(chat, &raised.approval_id)?
        )
        .await?,
        RegisterFleetSessionReply::Refused {
            reason: RegisterSessionRefusal::CreatorNotAllowed {}
        }
    );
    applied(apply(enrolled_owner(enrollment, &people.owner)).await?)?;
    assert!(matches!(
        register(
            socket,
            organization,
            admitted_register(chat, &raised.approval_id)?
        )
        .await?,
        RegisterFleetSessionReply::Registered { .. }
    ));
    Ok(())
}

async fn register(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    request: RegisterFleetSession,
) -> Result<RegisterFleetSessionReply> {
    let reply = call::<RegisterFleetSessionRpc>(socket, organization, request).await?;
    answer::<RegisterFleetSessionRpc>(reply, organization)
}

/// Record `owner` as the person who enrolled the Mac under `enrollment`.
fn enrolled_owner(enrollment: &str, owner: &PersonId) -> StatementBatch {
    one_row(
        "UPDATE login_machine_approvals SET approved_by_person_id=?2 WHERE approval_id=?1 AND state='enrolled'",
        vec![
            SqlValue::Text(enrollment.to_owned()),
            SqlValue::Text(owner.as_str().to_owned()),
        ],
    )
}

/// A full-access approval is used only by the enrollment that raised it, and
/// only while that Mac is still allowed in the approval's workspace. Each
/// refusal is followed by restoring what was changed and using the same
/// approval, so the refusal can only have come from that one change.
async fn check_full_access_use_guards(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    people: &SessionApprovalPeople,
    apply: &impl AsyncFn(StatementBatch) -> std::result::Result<BatchOutcome, StoreFailure>,
    person: &impl AsyncFn(
        &PersonId,
        bool,
        PersonSessionApprovalOp,
    ) -> Result<PersonSessionApprovalReply>,
) -> Result<()> {
    // Same Mac, another enrollment: the row no longer names the caller.
    let target = create_target("stale-enrollment-op")?;
    let raised =
        pending(machine(socket, organization, full_access(target.clone(), 0xa1_08)?).await?)?;
    assert!(matches!(
        person(&people.owner, true, decide(&raised.approval_id, 0xa1_09)?).await?,
        PersonSessionApprovalReply::Decided { .. }
    ));
    let raised_enrollment = raised.enrollment_id.as_str();
    applied(apply(approval_enrollment(&raised.approval_id, OTHER_ENROLLMENT)).await?)?;
    assert_eq!(
        machine(
            socket,
            organization,
            consume(&raised.approval_id, &target, 0xa1_0a)?
        )
        .await?,
        refused_machine(SessionActionApprovalRefusal::ApprovalNotFound {})
    );
    applied(apply(approval_enrollment(&raised.approval_id, raised_enrollment)).await?)?;
    assert!(matches!(
        machine(
            socket,
            organization,
            consume(&raised.approval_id, &target, 0xa1_0b)?
        )
        .await?,
        SessionActionApprovalReply::Consumed { .. }
    ));

    // The Mac's allowance in the workspace is withdrawn after the approval.
    let target = create_target("withdrawn-allowance-op")?;
    let raised =
        pending(machine(socket, organization, full_access(target.clone(), 0xa1_0c)?).await?)?;
    assert!(matches!(
        person(&people.owner, true, decide(&raised.approval_id, 0xa1_0d)?).await?,
        PersonSessionApprovalReply::Decided { .. }
    ));
    let mac = raised.machine_id.as_str();
    applied(apply(machine_allowance(mac, "withdrawn")).await?)?;
    assert_eq!(
        machine(
            socket,
            organization,
            consume(&raised.approval_id, &target, 0xa1_0e)?
        )
        .await?,
        refused_machine(SessionActionApprovalRefusal::WorkspaceNotAllowed {})
    );
    applied(apply(machine_allowance(mac, "active")).await?)?;
    assert!(matches!(
        machine(
            socket,
            organization,
            consume(&raised.approval_id, &target, 0xa1_0f)?
        )
        .await?,
        SessionActionApprovalReply::Consumed { .. }
    ));
    Ok(())
}

/// Another enrollment of the same Mac, as Sign-in would issue after a re-enroll.
const OTHER_ENROLLMENT: &str = "019f0000-0000-7000-8000-00000000e1f5";

fn consume(
    approval_id: &SessionApprovalId,
    target: &SessionFullAccessTarget,
    op: u64,
) -> Result<SessionActionApprovalOp> {
    Ok(SessionActionApprovalOp::ConsumeSessionFullAccess {
        operation_id: request_id(op)?,
        approval_id: approval_id.clone(),
        workspace_id: SESSION_WORKSPACE.parse()?,
        target: target.clone(),
    })
}

fn applied(outcome: BatchOutcome) -> Result<()> {
    match outcome {
        BatchOutcome::Applied { .. } => Ok(()),
        other => Err(format!("the fixture change was not applied: {other:?}").into()),
    }
}

/// Rewrite the enrollment a stored approval names, leaving its machine alone.
fn approval_enrollment(approval_id: &SessionApprovalId, enrollment: &str) -> StatementBatch {
    one_row(
        "UPDATE durable_action_approvals SET detail_json=json_set(detail_json,'$.enrollmentId',?2) WHERE approval_id=?1",
        vec![
            SqlValue::Text(approval_id.as_str().to_owned()),
            SqlValue::Text(enrollment.to_owned()),
        ],
    )
}

/// Set `machine_id`'s allowance in the session workspace to `state`.
fn machine_allowance(machine_id: &str, state: &str) -> StatementBatch {
    one_row(
        "UPDATE login_machine_allowances SET state=?3 WHERE machine_id=?1 AND workspace_id=?2",
        vec![
            SqlValue::Text(machine_id.to_owned()),
            SqlValue::Text(SESSION_WORKSPACE.to_owned()),
            SqlValue::Text(state.to_owned()),
        ],
    )
}

fn one_row(sql: &'static str, args: Vec<SqlValue>) -> StatementBatch {
    StatementBatch {
        statements: vec![GuardedStatement {
            statement: Statement { sql, args },
            expect: RowExpectation::Exactly(1),
        }],
        alarm: AlarmUpdate::Unchanged,
    }
}
