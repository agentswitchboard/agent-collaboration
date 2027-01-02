//! A Mac owner's session approval calls on the Person link (`initiative/D119`,
//! owner decision P1). Only the approval machine's enrolled owner who is also
//! an active `UseMachines` member of its workspace, standing active in Sign-in
//! with a fresh second factor, may decide one; anyone else is refused before
//! the 24-hour request log is consulted. Writes replay from that log.
use super::replay::{Retained, digest};
use super::session_approval_lifecycle::{OwnerStanding, owner_standing};
use crate::governance_list_turn::{ExpiryPass, ListTurn};
use crate::workspace_governance_store::caller::{GovernanceCaller, second_factor_window};
use crate::workspace_governance_store::join_request_store::GovernanceActor;
use crate::workspace_governance_store::session_approval_store::{
    SessionApprovalRow, read_for_owner, read_owner_page, read_session_approval,
};
use crate::{CommittedSessionAdmissionApproval, WorkspaceRuntime};
use central_link_protocol::person_link_rpc::{
    JoinRequestDecision, PersonSessionApprovalOp as Op, PersonSessionApprovalRefusal as Refusal,
    PersonSessionApprovalReply as Reply, SessionApprovalCursor, SessionApprovalSubject,
};
use central_storage::{GuardedStatement, StoreFailure};
use fleet_contracts::WorkspaceDirectory;
use fleet_runtime_ports::{CentralStore, WorkspaceStores, workspace_decode_error::corrupt};
use fleet_workspace_directory::CentralWorkspaceDirectory;
use workspace_ids::{RequestId, SessionApprovalId};
use workspace_model::{Timestamp, WorkspaceState};
use workspace_rules::session_approval_machine::{SessionApprovalDecision, SessionApprovalEvent};

fn refused(reason: Refusal) -> Reply {
    Reply::Refused { reason }
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// Answer one Mac owner session approval call. A decision runs in the
    /// organization turn its caller holds; a list says whether its caller
    /// holds it in `list_turn`.
    pub(crate) async fn execute_person_session_approval_held(
        &self,
        caller: &GovernanceCaller,
        op: Op,
        now: Timestamp,
        list_turn: ListTurn,
    ) -> Result<Reply, StoreFailure> {
        match op {
            Op::ReadSessionApproval { approval_id } => {
                self.read_owned_session_approval(caller, &approval_id, now, list_turn)
                    .await
            }
            Op::ListMyMachineSessionApprovals {
                workspace_id,
                kind,
                after,
                limit,
            } => {
                if after
                    .as_ref()
                    .is_some_and(|cursor| &cursor.owner_person_id != caller.person())
                {
                    return Ok(refused(Refusal::InvalidCursor {}));
                }
                self.expire_due_session_approvals(caller.person(), now, list_turn)
                    .await?;
                let limit = u16::from(limit);
                let mut skipped = fleet_runtime_ports::SkippedStoredRows::default();
                let mut page = read_owner_page(
                    &mut skipped,
                    self.execution.statement_host(),
                    caller.person(),
                    workspace_id.as_ref(),
                    kind,
                    after.as_ref().map(|cursor| &cursor.approval_id),
                    limit,
                )
                .await?;
                if skipped.count() > 0 {
                    self.execution.observe(
                        fleet_contracts::CentralObservation::UnreadableStoredRows {
                            list: fleet_contracts::StoredList::Approvals,
                            skipped,
                        },
                    );
                }
                let has_more = page.len() > usize::from(limit);
                page.truncate(usize::from(limit));
                let next = page
                    .last()
                    .filter(|_| has_more)
                    .map(|row| SessionApprovalCursor {
                        owner_person_id: caller.person().clone(),
                        approval_id: row.id.clone(),
                    });
                Ok(Reply::Page {
                    approvals: page.iter().map(SessionApprovalRow::record).collect(),
                    next,
                })
            }
            Op::DecideSessionApproval {
                ref operation_id,
                ref approval_id,
                decision,
            } => {
                let host = self.execution.statement_host();
                let Some(row) = read_session_approval(host, approval_id).await? else {
                    return Ok(refused(Refusal::ApprovalNotFound {}));
                };
                if let Some(reason) = self.decider_refusal(caller, &row).await? {
                    return Ok(refused(reason));
                }
                let event = SessionApprovalEvent::Decide(match decision {
                    JoinRequestDecision::Approve => SessionApprovalDecision::Approve,
                    JoinRequestDecision::Decline => SessionApprovalDecision::Decline,
                });
                let operation = operation_id.clone();
                self.session_approval_write(caller, &operation, &op, now, row, event)
                    .await
            }
            Op::WithdrawSessionApproval {
                ref operation_id,
                ref approval_id,
            } => {
                // Another person's approval answers exactly like a missing one.
                let Some(row) = read_session_approval(self.execution.statement_host(), approval_id)
                    .await?
                    .filter(|row| &row.owner == caller.person())
                else {
                    return Ok(refused(Refusal::ApprovalNotFound {}));
                };
                let operation = operation_id.clone();
                self.session_approval_write(
                    caller,
                    &operation,
                    &op,
                    now,
                    row,
                    SessionApprovalEvent::Withdraw,
                )
                .await
            }
        }
    }

    async fn read_owned_session_approval(
        &self,
        caller: &GovernanceCaller,
        id: &SessionApprovalId,
        now: Timestamp,
        list_turn: ListTurn,
    ) -> Result<Reply, StoreFailure> {
        let host = self.execution.statement_host();
        let answer = |row: &SessionApprovalRow| Reply::Approval {
            approval: Box::new(row.record()),
        };
        let Some(row) = read_for_owner(host, id, caller.person()).await? else {
            return Ok(refused(Refusal::ApprovalNotFound {}));
        };
        if !row.is_due(now) {
            return Ok(answer(&row));
        }
        let ExpiryPass::Expire(_expiry_turn) = self.expiry_pass(list_turn, true).await else {
            return Ok(answer(&row));
        };
        // A decision or withdrawal may have won while this read waited for the turn.
        let Some(current) = read_for_owner(host, id, caller.person()).await? else {
            return Ok(refused(Refusal::ApprovalNotFound {}));
        };
        if current.is_due(now)
            && let Some((expired, statements)) = self.expire_session_approval(&current, now)?
        {
            #[cfg(feature = "test-support")]
            self.reached_governance_expiry_commit().await;
            self.run_governance_batch(statements, central_link_protocol::LiveTopicSet::default())
                .await?;
            self.notify_session_approval_change(&expired);
            return Ok(answer(&expired));
        }
        Ok(answer(&current))
    }

    /// Why `caller` may not decide `row`: the dual gate, then the second factor.
    async fn decider_refusal(
        &self,
        caller: &GovernanceCaller,
        row: &SessionApprovalRow,
    ) -> Result<Option<Refusal>, StoreFailure> {
        let host = self.execution.statement_host();
        let workspace = CentralWorkspaceDirectory::new(host)
            .read_by_id(&row.workspace_id)
            .await?
            .ok_or_else(|| corrupt("durable_action_approvals.workspace_id"))?;
        let standing = owner_standing(
            host,
            caller.organization().as_str(),
            &row.machine_id,
            &row.enrollment_id,
            &row.workspace_id,
            caller.person(),
        )
        .await?;
        Ok(match standing {
            OwnerStanding::NotMachineOwner => Some(Refusal::NotMachineOwner {}),
            OwnerStanding::StandingInactive => Some(Refusal::NotPermitted {}),
            OwnerStanding::NotMember => Some(Refusal::NotMember {}),
            // The Sign-in revisions the approval pinned when it was raised must
            // still be the live ones.
            OwnerStanding::Stands {
                org_revision,
                person_revision,
            } if !row.pins_revisions(org_revision, person_revision) => {
                Some(Refusal::NotPermitted {})
            }
            OwnerStanding::Stands { .. } if workspace.state == WorkspaceState::Archived => {
                Some(Refusal::WorkspaceArchived {})
            }
            OwnerStanding::Stands { .. } if !caller.has_fresh_second_factor() => {
                Some(Refusal::SecondFactorRequired {
                    within_seconds: second_factor_window()?,
                })
            }
            OwnerStanding::Stands { .. } => None,
        })
    }

    /// Replay or move one approval, then commit it with its retained answer.
    async fn session_approval_write(
        &self,
        caller: &GovernanceCaller,
        operation: &RequestId,
        request: &Op,
        now: Timestamp,
        row: SessionApprovalRow,
        event: SessionApprovalEvent,
    ) -> Result<Reply, StoreFailure> {
        let actor = self
            .plan_verified_person_actor(caller.person(), now)
            .await?;
        let digest = digest(request)?;
        match self
            .retained_governance_answer::<Reply>(operation, &actor.actor, &digest, now)
            .await?
        {
            Retained::Same(answer) => return Ok(answer),
            Retained::Conflict => return Ok(refused(Refusal::OperationConflict {})),
            Retained::Absent => {}
        }
        let mut statements: Vec<GuardedStatement> = caller.floor_guards()?;
        statements.extend(actor.statements);
        let mut topic = None;
        let answer = if row.is_due(now) {
            if let Some((_, expired)) = self.expire_session_approval(&row, now)? {
                topic = Some(central_link_protocol::LiveTopic::Approvals);
                statements.extend(expired);
            }
            refused(Refusal::ApprovalAlreadyTerminal {})
        } else {
            match self.move_session_approval(
                &row,
                event,
                GovernanceActor::Person(caller.person()),
                now,
            )? {
                Ok((next, moved)) => {
                    topic = Some(central_link_protocol::LiveTopic::Approvals);
                    statements.extend(moved);
                    match event {
                        SessionApprovalEvent::Withdraw => Reply::Withdrawn {
                            approval_id: next.id,
                        },
                        SessionApprovalEvent::Decide(_)
                        | SessionApprovalEvent::Expire
                        | SessionApprovalEvent::Consume => Reply::Decided {
                            approval: Box::new(next.record()),
                        },
                    }
                }
                Err(_) => refused(Refusal::ApprovalAlreadyTerminal {}),
            }
        };
        self.commit_governance(
            operation,
            &actor.actor,
            &digest,
            &answer,
            now,
            statements,
            topic.into_iter().collect(),
        )
        .await?;
        if topic.is_some() {
            self.notify_session_approval_change(&row);
        }
        if let (
            SessionApprovalEvent::Decide(SessionApprovalDecision::Approve),
            Reply::Decided { approval },
        ) = (event, &answer)
            && matches!(
                &approval.subject,
                SessionApprovalSubject::SessionAdmission { .. }
            )
        {
            (self.session_admission_approved)(CommittedSessionAdmissionApproval {
                organization_id: caller.organization().clone(),
                machine_id: approval.machine_id.clone(),
                enrollment_id: approval.enrollment_id.clone(),
                approval_id: approval.approval_id.clone(),
            });
        }
        Ok(answer)
    }
}
