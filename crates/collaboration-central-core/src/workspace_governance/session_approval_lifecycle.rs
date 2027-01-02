//! How a session approval moves (`initiative/D119`, owner decision P1) and the
//! one gate every decision and use passes: the person is the machine's
//! enrolled owner, both their organization and person stand active in
//! Sign-in, and they hold an active membership with `UseMachines` in the
//! approval's workspace. Each move writes the row's new outcome and one
//! governance audit event; an expiry is recorded at `expires_at` by whichever
//! turn first reads the due row, as `system_clock`.
use crate::WorkspaceRuntime;
use crate::governance_list_turn::{ExpiryPass, ListTurn};
use crate::workspace_governance_store::join_request_store::{
    GovernanceActor, GovernanceSubject, plan_governance_event,
};
use crate::workspace_governance_store::session_approval_store::{
    SessionApprovalRow, plan_change, read_owner_pending,
};
use crate::workspace_governance_store::workspace_access::holds_workspace_permission;
use central_storage::{GuardedStatement, Statement, StoreFailure};
use fleet_identity_protocol::EnrollmentId;
use fleet_runtime_ports::{
    CentralStore, WorkspaceStores, guarded_statements::text, stored_values::string,
    workspace_decode_error::corrupt,
};
use fleet_signin::authorization_floor_store::{read_organization_floor, read_person_floor};
use fleet_signin::person_proof::{OrganizationFloorState, PersonFloorState};
use workspace_ids::{MachineId, PersonId, WorkspaceId};
use workspace_model::Timestamp;
use workspace_model::workspace_membership::WorkspacePermission;
use workspace_rules::session_approval_machine::{
    SessionApprovalEvent, SessionApprovalMachine, SessionApprovalRefusal, SessionApprovalStatus,
};

/// The machine's enrolled owner, while that exact enrollment stands.
pub(crate) async fn enrolled_machine_owner(
    host: &impl CentralStore,
    machine: &MachineId,
    enrollment: &EnrollmentId,
) -> Result<Option<PersonId>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: "SELECT approved_by_person_id FROM login_machine_approvals WHERE approval_id=? AND machine_id=? AND state='enrolled'",
            args: vec![text(enrollment.as_str()), text(machine)],
        })
        .await?;
    match rows.rows.as_slice() {
        [] => Ok(None),
        [row] => string(&rows, row, "approved_by_person_id")?
            .parse()
            .map(Some)
            .map_err(|_| corrupt("login_machine_approvals.approved_by_person_id")),
        _ => Err(corrupt("login_machine_approvals.machine_id")),
    }
}

/// Where a person stands against the dual gate for one machine and workspace.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OwnerStanding {
    /// Owner, active in Sign-in, and an active `UseMachines` member, with the
    /// organization and person revisions read now.
    Stands {
        org_revision: i64,
        person_revision: i64,
    },
    NotMachineOwner,
    StandingInactive,
    NotMember,
}

/// Read `person`'s standing against the dual gate.
pub(crate) async fn owner_standing(
    host: &impl CentralStore,
    organization: &str,
    machine: &MachineId,
    enrollment: &EnrollmentId,
    workspace: &WorkspaceId,
    person: &PersonId,
) -> Result<OwnerStanding, StoreFailure> {
    if enrolled_machine_owner(host, machine, enrollment)
        .await?
        .as_ref()
        != Some(person)
    {
        return Ok(OwnerStanding::NotMachineOwner);
    }
    let organization_floor = read_organization_floor(host, organization).await?;
    let person_floor = read_person_floor(host, organization, person.as_str()).await?;
    let (Some(organization_floor), Some(person_floor)) = (organization_floor, person_floor) else {
        return Ok(OwnerStanding::StandingInactive);
    };
    if organization_floor.state != OrganizationFloorState::Active
        || person_floor.state != PersonFloorState::Active
    {
        return Ok(OwnerStanding::StandingInactive);
    }
    if !holds_workspace_permission(
        host,
        organization,
        workspace,
        person,
        WorkspacePermission::UseMachines,
    )
    .await?
    {
        return Ok(OwnerStanding::NotMember);
    }
    Ok(OwnerStanding::Stands {
        org_revision: organization_floor.revision.get(),
        person_revision: person_floor.revision.get(),
    })
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// The row `event` moves `row` to and the statements that record it, or
    /// the machine's refusal. `actor` is the deciding or withdrawing person,
    /// the approver for a use, or the clock for an expiry.
    pub(super) fn move_session_approval(
        &self,
        row: &SessionApprovalRow,
        event: SessionApprovalEvent,
        actor: GovernanceActor<'_>,
        now: Timestamp,
    ) -> Result<
        Result<(SessionApprovalRow, Vec<GuardedStatement>), SessionApprovalRefusal>,
        StoreFailure,
    > {
        let (status, action) = match SessionApprovalMachine::apply(row.status, event) {
            Ok(moved) => moved,
            Err(refusal) => return Ok(Err(refusal)),
        };
        let mut next = row.moved_to(status, now);
        match (event, actor) {
            (SessionApprovalEvent::Decide(_), GovernanceActor::Person(person)) => {
                next.decided_by = Some(person.clone());
                next.decided_at = Some(now);
            }
            (SessionApprovalEvent::Decide(_), GovernanceActor::SystemClock) => {
                return Err(corrupt("durable_action_approvals.decided_by_person_id"));
            }
            // An expiry happened at `expires_at`, whichever turn records it.
            (SessionApprovalEvent::Expire, _) => next.decided_at = Some(row.expires_at),
            (SessionApprovalEvent::Withdraw, _) => next.decided_at = Some(now),
            (SessionApprovalEvent::Consume, _) => next.consumed_at = Some(now),
        }
        let statements = vec![
            plan_change(&next)?,
            plan_governance_event(
                &self.execution.mint::<String>()?,
                &next.workspace_id,
                actor,
                GovernanceSubject::SessionApproval {
                    id: &next.id,
                    owner: &next.owner,
                },
                action,
                &serde_json::json!({
                    "kind": next.kind(),
                    "state": next.status.state(),
                    "resolution": next.status.resolution(),
                    "machineId": next.machine_id,
                }),
                now,
            )?,
        ];
        Ok(Ok((next, statements)))
    }

    pub(super) fn notify_session_approval_change(&self, row: &SessionApprovalRow) {
        (self.machine_change_notice)(crate::CommittedMachineChangeNotice {
            target: crate::MachineChangeTarget::Machine {
                organization_id: self.execution.organization().clone(),
                machine_id: row.machine_id.clone(),
                enrollment_id: Some(row.enrollment_id.clone()),
            },
            topic: central_link_protocol::MachineChangeTopic::SessionApprovalChanged {
                approval_id: row.id.clone(),
            },
        });
    }

    /// The statements that expire `row`, which the caller found due.
    pub(super) fn expire_session_approval(
        &self,
        row: &SessionApprovalRow,
        now: Timestamp,
    ) -> Result<Option<(SessionApprovalRow, Vec<GuardedStatement>)>, StoreFailure> {
        Ok(self
            .move_session_approval(
                row,
                SessionApprovalEvent::Expire,
                GovernanceActor::SystemClock,
                now,
            )?
            .ok())
    }

    /// End every due pending approval raised for `owner`, in its own batch, in
    /// the organization turn (see [`ListTurn`]).
    pub(super) async fn expire_due_session_approvals(
        &self,
        owner: &PersonId,
        now: Timestamp,
        list_turn: ListTurn,
    ) -> Result<(), StoreFailure> {
        let host = self.execution.statement_host();
        let mut skipped = fleet_runtime_ports::SkippedStoredRows::default();
        let any_due = match list_turn {
            ListTurn::Held => true,
            ListTurn::NotHeld => read_owner_pending(&mut skipped, host, owner)
                .await?
                .iter()
                .any(|row| row.is_due(now)),
        };
        if skipped.count() > 0 {
            self.execution
                .observe(fleet_contracts::CentralObservation::UnreadableStoredRows {
                    list: fleet_contracts::StoredList::Approvals,
                    skipped,
                });
        }
        let mut skipped = fleet_runtime_ports::SkippedStoredRows::default();
        let ExpiryPass::Expire(_expiry_turn) = self.expiry_pass(list_turn, any_due).await else {
            return Ok(());
        };
        let mut statements = Vec::new();
        let mut expired_rows = Vec::new();
        for row in read_owner_pending(&mut skipped, host, owner).await? {
            if row.status != SessionApprovalStatus::Pending {
                return Err(corrupt("durable_action_approvals.state"));
            }
            if row.is_due(now)
                && let Some((_, expired)) = self.expire_session_approval(&row, now)?
            {
                statements.extend(expired);
                expired_rows.push(row);
            }
        }
        if skipped.count() > 0 {
            self.execution
                .observe(fleet_contracts::CentralObservation::UnreadableStoredRows {
                    list: fleet_contracts::StoredList::Approvals,
                    skipped,
                });
        }
        if statements.is_empty() {
            return Ok(());
        }
        #[cfg(feature = "test-support")]
        self.reached_governance_expiry_commit().await;
        self.run_governance_batch(statements, central_link_protocol::LiveTopicSet::default())
            .await?;
        for row in expired_rows {
            self.notify_session_approval_change(&row);
        }
        Ok(())
    }
}
