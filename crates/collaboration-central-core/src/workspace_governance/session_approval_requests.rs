//! The machine link's session approval calls (`initiative/D119`, P1). An
//! enrolled Mac raises approvals for its own owner, reads them back, and uses
//! an approved full-access approval once. The machine and enrollment come from
//! the authenticated link; the owner is the enrollment's approving person.
//! A retry reuses a waiting request or an approved admission that the Mac
//! can still use. Registration remains the sole consumer of an admission.
use super::session_approval_lifecycle::{OwnerStanding, enrolled_machine_owner, owner_standing};
use crate::workspace_collaboration_store::read_machine_workspace_allowance;
use crate::workspace_governance_store::join_request_store::{
    GovernanceActor, GovernanceSubject, plan_governance_event,
};
use crate::workspace_governance_store::session_approval_store::{
    SessionApprovalRow, plan_insert, read_open_for, read_session_approval, stored_kind,
};
use crate::{ValidatedMachineConnection, WorkspaceRuntime};
use central_link_protocol::person_link_rpc::{SessionApprovalKind, SessionApprovalSubject};
use central_link_protocol::session_action_approval_rpc::{
    SESSION_APPROVAL_LIFETIME_SECONDS, SessionActionApprovalOp as Op,
    SessionActionApprovalRefusal as Refusal, SessionActionApprovalReply as Reply,
};
use central_link_protocol::{LiveTopic, LiveTopicSet};
use central_storage::{GuardedStatement, StoreFailure};
use fleet_contracts::WorkspaceDirectory;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_workspace_directory::CentralWorkspaceDirectory;
use workspace_ids::{PersonId, WorkspaceId};
use workspace_model::workspace_membership::GovernanceEventAction;
use workspace_model::{ResourceName, Timestamp, WorkspaceState};
use workspace_rules::session_approval_machine::{
    SessionApprovalEvent, SessionApprovalRefusal, SessionApprovalStatus,
};
use workspace_rules::workspace_collaboration_checkpoints::MachineWorkspaceAllowance;

fn refused(reason: Refusal) -> Reply {
    Reply::Refused { reason }
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// Answer one machine session approval call under the organization turn.
    pub(crate) async fn execute_session_action_approval_held(
        &self,
        machine: &ValidatedMachineConnection,
        op: Op,
        now: Timestamp,
    ) -> Result<Reply, StoreFailure> {
        let host = self.execution.statement_host();
        let Some(owner) =
            enrolled_machine_owner(host, machine.machine_id(), machine.enrollment_id()).await?
        else {
            return Ok(refused(Refusal::MachineNotEnrolled {}));
        };
        match op {
            Op::RequestSessionAdmission {
                workspace_id,
                agent_session_id,
                harness,
                ..
            } => {
                let subject = SessionApprovalSubject::SessionAdmission {
                    agent_session_id,
                    harness,
                };
                self.raise(machine, &owner, workspace_id, subject, now)
                    .await
            }
            Op::RequestSessionFullAccess {
                workspace_id,
                target,
                requested_by_session_id,
                note,
                ..
            } => {
                let subject = SessionApprovalSubject::SessionFullAccess {
                    target,
                    requested_by_session_id,
                    note,
                };
                self.raise(machine, &owner, workspace_id, subject, now)
                    .await
            }
            Op::CheckSessionActionApproval { approval_id } => {
                let Some(row) = read_session_approval(host, &approval_id)
                    .await?
                    .filter(|row| Self::raised_by(row, machine) && row.owner == owner)
                else {
                    return Ok(refused(Refusal::ApprovalNotFound {}));
                };
                let row = match row.is_due(now) {
                    true => match self.expire_session_approval(&row, now)? {
                        Some((expired, statements)) => {
                            self.run_governance_batch(
                                statements,
                                LiveTopicSet::from_iter([LiveTopic::Approvals]),
                            )
                            .await?;
                            self.notify_session_approval_change(&expired);
                            expired
                        }
                        None => row,
                    },
                    false => row,
                };
                Ok(Reply::Status {
                    approval: Box::new(row.record()),
                })
            }
            Op::ConsumeSessionFullAccess {
                approval_id,
                workspace_id,
                target,
                ..
            } => {
                let Some(row) = read_session_approval(host, &approval_id)
                    .await?
                    .filter(|row| {
                        Self::raised_by(row, machine)
                            && row.kind() == SessionApprovalKind::SessionFullAccess
                    })
                else {
                    return Ok(refused(Refusal::ApprovalNotFound {}));
                };
                self.consume_full_access(machine, row, &workspace_id, &target, now)
                    .await
            }
        }
    }

    fn raised_by(row: &SessionApprovalRow, machine: &ValidatedMachineConnection) -> bool {
        &row.machine_id == machine.machine_id() && &row.enrollment_id == machine.enrollment_id()
    }

    /// Return the current directory name only when the machine may use this workspace.
    async fn workspace_refusal(
        &self,
        machine: &ValidatedMachineConnection,
        workspace_id: &WorkspaceId,
    ) -> Result<Result<ResourceName, Refusal>, StoreFailure> {
        let host = self.execution.statement_host();
        let Some(workspace) = CentralWorkspaceDirectory::new(host)
            .read_by_id(workspace_id)
            .await?
        else {
            return Ok(Err(Refusal::WorkspaceNotFound {}));
        };
        if workspace.state == WorkspaceState::Archived {
            return Ok(Err(Refusal::WorkspaceArchived {}));
        }
        if read_machine_workspace_allowance(host, machine.machine_id(), workspace_id).await?
            != MachineWorkspaceAllowance::Active
        {
            return Ok(Err(Refusal::WorkspaceNotAllowed {}));
        }
        Ok(Ok(workspace.name))
    }

    /// The owner's standing against the dual gate, as a machine refusal.
    async fn standing(
        &self,
        machine: &ValidatedMachineConnection,
        workspace_id: &WorkspaceId,
        person: &PersonId,
    ) -> Result<Result<(i64, i64), Refusal>, StoreFailure> {
        Ok(
            match owner_standing(
                self.execution.statement_host(),
                machine.organization_id().as_str(),
                machine.machine_id(),
                machine.enrollment_id(),
                workspace_id,
                person,
            )
            .await?
            {
                OwnerStanding::Stands {
                    org_revision,
                    person_revision,
                } => Ok((org_revision, person_revision)),
                OwnerStanding::NotMachineOwner | OwnerStanding::StandingInactive => {
                    Err(Refusal::MachineOwnerStandingInactive {})
                }
                OwnerStanding::NotMember => Err(Refusal::MachineOwnerNotMember {}),
            },
        )
    }

    async fn raise(
        &self,
        machine: &ValidatedMachineConnection,
        owner: &PersonId,
        workspace_id: WorkspaceId,
        subject: SessionApprovalSubject,
        now: Timestamp,
    ) -> Result<Reply, StoreFailure> {
        let workspace_name = match self.workspace_refusal(machine, &workspace_id).await? {
            Ok(name) => name,
            Err(reason) => return Ok(refused(reason)),
        };
        let revisions = match self.standing(machine, &workspace_id, owner).await? {
            Ok(revisions) => revisions,
            Err(reason) => return Ok(refused(reason)),
        };
        let host = self.execution.statement_host();
        let mut statements: Vec<GuardedStatement> = Vec::new();
        let mut expired_rows = Vec::new();
        let mut waiting_pending = None;
        let mut reusable_approved = None;
        for row in read_open_for(host, owner, &workspace_id, stored_kind(subject.kind())).await? {
            if row.is_due(now) {
                if let Some((_, expired)) = self.expire_session_approval(&row, now)? {
                    statements.extend(expired);
                    expired_rows.push(row);
                }
                continue;
            }
            if !Self::raised_by(&row, machine)
                || row.subject != subject
                || !row.pins_revisions(revisions.0, revisions.1)
            {
                continue;
            }
            if row.status == SessionApprovalStatus::Pending && waiting_pending.is_none() {
                waiting_pending = Some(row);
            } else if row.kind() == SessionApprovalKind::SessionAdmission
                && matches!(
                    row.status,
                    SessionApprovalStatus::Approved { consumed: false }
                )
                && now < row.expires_at
                && row.decided_by.as_ref() == Some(owner)
                && reusable_approved.is_none()
            {
                reusable_approved = Some(row);
            }
        }
        // Finish the scan before answering so every due request expires in this turn.
        if let Some(row) = reusable_approved {
            if !statements.is_empty() {
                self.run_governance_batch(
                    statements,
                    LiveTopicSet::from_iter([LiveTopic::Approvals]),
                )
                .await?;
            }
            for expired in expired_rows {
                self.notify_session_approval_change(&expired);
            }
            return Ok(Reply::Status {
                approval: Box::new(row.record()),
            });
        }
        let row = match waiting_pending {
            Some(row) => row,
            None => {
                let row = SessionApprovalRow::pending(
                    self.execution.mint()?,
                    workspace_id,
                    workspace_name,
                    owner.clone(),
                    revisions,
                    machine.machine_id().clone(),
                    machine.enrollment_id().clone(),
                    subject,
                    now,
                    now + chrono::Duration::seconds(SESSION_APPROVAL_LIFETIME_SECONDS),
                );
                statements.push(plan_insert(&row)?);
                statements.push(plan_governance_event(
                    &self.execution.mint::<String>()?,
                    &row.workspace_id,
                    GovernanceActor::Person(owner),
                    GovernanceSubject::SessionApproval { id: &row.id, owner },
                    GovernanceEventAction::SessionApprovalRequested,
                    &serde_json::json!({ "kind": row.kind(), "machineId": row.machine_id }),
                    now,
                )?);
                row
            }
        };
        if !statements.is_empty() {
            self.run_governance_batch(statements, LiveTopicSet::from_iter([LiveTopic::Approvals]))
                .await?;
        }
        for expired in expired_rows {
            self.notify_session_approval_change(&expired);
        }
        Ok(Reply::Pending {
            approval: Box::new(row.record()),
        })
    }

    async fn consume_full_access(
        &self,
        machine: &ValidatedMachineConnection,
        row: SessionApprovalRow,
        workspace_id: &WorkspaceId,
        target: &central_link_protocol::person_link_rpc::SessionFullAccessTarget,
        now: Timestamp,
    ) -> Result<Reply, StoreFailure> {
        if row.is_due(now) {
            if let Some((_, statements)) = self.expire_session_approval(&row, now)? {
                self.run_governance_batch(
                    statements,
                    LiveTopicSet::from_iter([LiveTopic::Approvals]),
                )
                .await?;
                self.notify_session_approval_change(&row);
            }
            return Ok(refused(Refusal::ApprovalExpired {}));
        }
        match row.status {
            SessionApprovalStatus::Approved { consumed: true } => {
                return Ok(refused(Refusal::ApprovalAlreadyConsumed {}));
            }
            SessionApprovalStatus::Closed {
                state: workspace_model::workspace_membership::JoinRequestState::Expired,
                ..
            } => {
                return Ok(refused(Refusal::ApprovalExpired {}));
            }
            SessionApprovalStatus::Pending | SessionApprovalStatus::Closed { .. } => {
                return Ok(refused(Refusal::ApprovalNotApproved {}));
            }
            SessionApprovalStatus::Approved { consumed: false } => {}
        }
        // An approval is usable only inside its one 24-hour window.
        if now >= row.expires_at {
            return Ok(refused(Refusal::ApprovalExpired {}));
        }
        // The approval covers one operation in one workspace: the session must
        // execute in the workspace the owner approved, not merely any the
        // Mac may use.
        if &row.workspace_id != workspace_id
            || !matches!(
                &row.subject,
                SessionApprovalSubject::SessionFullAccess { target: approved, .. } if approved == target
            )
        {
            return Ok(refused(Refusal::ApprovalTargetMismatch {}));
        }
        let approver = row.decided_by.clone().ok_or_else(|| {
            fleet_runtime_ports::workspace_decode_error::corrupt(
                "durable_action_approvals.decided_by_person_id",
            )
        })?;
        if let Err(reason) = self.workspace_refusal(machine, &row.workspace_id).await? {
            return Ok(refused(reason));
        }
        match self.standing(machine, &row.workspace_id, &approver).await? {
            Err(reason) => return Ok(refused(reason)),
            // The Sign-in revisions pinned at raise must still be the live ones.
            Ok((org_revision, person_revision))
                if !row.pins_revisions(org_revision, person_revision) =>
            {
                return Ok(refused(Refusal::MachineOwnerStandingInactive {}));
            }
            Ok(_) => {}
        }
        match self.move_session_approval(
            &row,
            SessionApprovalEvent::Consume,
            GovernanceActor::Person(&approver),
            now,
        )? {
            Ok((used, statements)) => {
                self.run_governance_batch(
                    statements,
                    LiveTopicSet::from_iter([LiveTopic::Approvals]),
                )
                .await?;
                Ok(Reply::Consumed {
                    approval_id: used.id,
                    approved_by_person_id: approver,
                    consumed_at: now,
                })
            }
            Err(SessionApprovalRefusal::AlreadyConsumed) => {
                Ok(refused(Refusal::ApprovalAlreadyConsumed {}))
            }
            Err(SessionApprovalRefusal::NotApproved | SessionApprovalRefusal::AlreadyTerminal) => {
                Ok(refused(Refusal::ApprovalNotApproved {}))
            }
        }
    }
}
