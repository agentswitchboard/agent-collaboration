//! Person Ask-to-Join calls (`data-and-access-spec` DA-R3, DA-R7). A pending
//! request at or past `expires_at` is ended by the turn that reads it, with a
//! `system_clock` audit event, which frees the one-pending index.
use super::replay::{Retained, digest};
use crate::WorkspaceRuntime;
use crate::governance_list_turn::ListTurn;
use crate::workspace_governance_store::caller::{GovernanceCaller, second_factor_window};
use crate::workspace_governance_store::join_request_store::{
    GovernanceActor, GovernanceSubject, JOIN_REQUEST_LIFETIME_DAYS, JoinRequestRow,
    JoinRequestScope, plan_governance_event, plan_insert, read_join_request, read_request_page,
    read_requests_for,
};
use crate::workspace_governance_store::membership_store::{
    MemberRow, plan_member_event, read_workspace_members,
};
use central_link_protocol::person_link_rpc::{
    JoinRequestDecision, MyJoinRequestCursor, PersonWorkspacePageLimit, WorkspaceJoinRequestCursor,
    WorkspaceJoinRequestOp as Op, WorkspaceJoinRequestRefusal as Refusal,
    WorkspaceJoinRequestReply as Reply,
};
use central_storage::{GuardedStatement, StoreFailure};
use fleet_contracts::WorkspaceDirectory;
use fleet_runtime_ports::{CentralStore, WorkspaceStores, workspace_decode_error::corrupt};
use fleet_signin::{
    FleetPermission, authorization_floor_store::read_person_floor, person_proof::PersonFloorState,
};
use fleet_workspace_directory::CentralWorkspaceDirectory;
use workspace_ids::{JoinRequestId, PersonId, RequestId, WorkspaceId};
use workspace_model::workspace_membership::{JoinNote, WorkspacePermission, WorkspaceRole};
use workspace_model::{Timestamp, WorkspaceState};
use workspace_rules::workspace_join_request_machine::{
    JoinDecision, JoinRequestEvent, JoinRequestRefusal, JoinRequestStatus,
};
use workspace_rules::workspace_membership_machine::{
    MembershipCell, MembershipEffect, MembershipEvent, MembershipRefusal,
    WorkspaceMembershipMachine,
};

fn refused(reason: Refusal) -> Reply {
    Reply::Refused { reason }
}

/// Caller authority over one workspace, as `ListWorkspaceJoinRequests` and
/// `DecideJoinRequest` require it.
fn manager_refusal(members: &[MemberRow], person: &PersonId) -> Option<Refusal> {
    let row = members
        .iter()
        .find(|row| &row.person_id == person && row.is_active());
    match row {
        None => Some(Refusal::NotMember {}),
        Some(row)
            if !row
                .role
                .permissions()
                .contains(WorkspacePermission::ManageWorkspace) =>
        {
            Some(Refusal::NotWorkspaceManager {})
        }
        Some(_) => None,
    }
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// Answer one Ask-to-Join call. A write runs in the organization turn its
    /// caller holds; a list says whether its caller holds it in `list_turn`.
    pub(crate) async fn execute_workspace_join_request_held(
        &self,
        caller: &GovernanceCaller,
        op: Op,
        now: Timestamp,
        list_turn: ListTurn,
    ) -> Result<Reply, StoreFailure> {
        match op {
            Op::RequestJoin {
                operation_id,
                workspace_id,
                requested_role,
                note,
            } => {
                if !caller.permits(FleetPermission::DiscoverWorkspaces)
                    || !requested_role.is_assignable()
                {
                    return Ok(refused(Refusal::NotPermitted {}));
                }
                let request = Op::RequestJoin {
                    operation_id: operation_id.clone(),
                    workspace_id: workspace_id.clone(),
                    requested_role,
                    note: note.clone(),
                };
                self.governance_write(caller, &operation_id, &request, now, async |statements| {
                    self.plan_request_join(
                        caller,
                        &workspace_id,
                        requested_role,
                        note,
                        now,
                        statements,
                    )
                    .await
                })
                .await
            }
            Op::WithdrawJoinRequest {
                operation_id,
                join_request_id,
            } => {
                if !caller.permits(FleetPermission::DiscoverWorkspaces) {
                    return Ok(refused(Refusal::NotPermitted {}));
                }
                // Ownership is the pre-replay guard (DA-R3, DA-R7): another
                // person's request answers exactly like a missing one, fresh
                // or retained, before the 24-hour log is consulted.
                let owned = read_join_request(self.execution.statement_host(), &join_request_id)
                    .await?
                    .is_some_and(|row| &row.requester == caller.person());
                if !owned {
                    return Ok(refused(Refusal::JoinRequestNotFound {}));
                }
                let request = Op::WithdrawJoinRequest {
                    operation_id: operation_id.clone(),
                    join_request_id: join_request_id.clone(),
                };
                self.governance_write(caller, &operation_id, &request, now, async |statements| {
                    self.plan_withdraw(caller, &join_request_id, now, statements)
                        .await
                })
                .await
            }
            Op::ListMyJoinRequests { after, limit } => {
                if !caller.permits(FleetPermission::DiscoverWorkspaces) {
                    return Ok(refused(Refusal::NotPermitted {}));
                }
                self.list_my_requests(caller, after, limit, now, list_turn)
                    .await
            }
            Op::ListWorkspaceJoinRequests {
                workspace_id,
                after,
                limit,
            } => {
                if !caller.permits(FleetPermission::ViewOrganization) {
                    return Ok(refused(Refusal::NotPermitted {}));
                }
                self.list_workspace_requests(caller, &workspace_id, after, limit, now, list_turn)
                    .await
            }
            op @ Op::DecideJoinRequest { .. } => self.decide(caller, op, now).await,
        }
    }

    /// Replay or plan, then commit one join-request write. `plan` returns the
    /// answer and its statements, given any statements the replay check needs.
    async fn governance_write(
        &self,
        caller: &GovernanceCaller,
        operation: &RequestId,
        request: &Op,
        now: Timestamp,
        plan: impl AsyncFnOnce(
            Vec<GuardedStatement>,
        ) -> Result<(Reply, Vec<GuardedStatement>), StoreFailure>,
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
        let mut statements = caller.floor_guards()?;
        statements.extend(actor.statements);
        let (answer, statements) = plan(statements).await?;
        let mut topics = central_link_protocol::LiveTopicSet::default();
        match &answer {
            Reply::Decided {
                membership: Some(_),
                ..
            } => {
                topics.insert(central_link_protocol::LiveTopic::Boards);
                topics.insert(central_link_protocol::LiveTopic::Inbox);
                topics.insert(central_link_protocol::LiveTopic::Workspaces);
            }
            Reply::Requested { .. }
            | Reply::Withdrawn { .. }
            | Reply::Decided {
                membership: None, ..
            } => {
                topics.insert(central_link_protocol::LiveTopic::Workspaces);
            }
            Reply::Refused { .. }
            | Reply::MyRequestsPage { .. }
            | Reply::WorkspaceRequestsPage { .. } => {}
        }
        self.commit_governance(
            operation,
            &actor.actor,
            &digest,
            &answer,
            now,
            statements,
            topics,
        )
        .await?;
        Ok(answer)
    }

    async fn plan_request_join(
        &self,
        caller: &GovernanceCaller,
        workspace_id: &WorkspaceId,
        requested_role: WorkspaceRole,
        note: Option<JoinNote>,
        now: Timestamp,
        mut statements: Vec<GuardedStatement>,
    ) -> Result<(Reply, Vec<GuardedStatement>), StoreFailure> {
        let host = self.execution.statement_host();
        let Some(workspace) = CentralWorkspaceDirectory::new(host)
            .read_by_id(workspace_id)
            .await?
        else {
            return Ok((refused(Refusal::WorkspaceNotFound {}), statements));
        };
        if workspace.state == WorkspaceState::Archived {
            return Ok((refused(Refusal::WorkspaceArchived {}), statements));
        }
        let members =
            read_workspace_members(host, caller.organization().as_str(), workspace_id).await?;
        if members
            .iter()
            .any(|row| &row.person_id == caller.person() && row.is_active())
        {
            return Ok((refused(Refusal::AlreadyMember {}), statements));
        }
        let mut pending = false;
        for row in read_requests_for(host, workspace_id, caller.person()).await? {
            if row.is_due(now) {
                statements.extend(self.expire_request(&row, now)?);
            } else if row.status == JoinRequestStatus::Pending {
                pending = true;
            }
        }
        if pending {
            return Ok((refused(Refusal::PendingRequestExists {}), statements));
        }
        let row = JoinRequestRow {
            id: self.execution.mint()?,
            workspace_id: workspace_id.clone(),
            requester: caller.person().clone(),
            org_revision: caller.organization_revision(),
            person_revision: caller.person_revision(),
            status: JoinRequestStatus::Pending,
            decided_by: None,
            decided_at: None,
            expires_at: now + chrono::Duration::days(JOIN_REQUEST_LIFETIME_DAYS),
            requested_role,
            note,
            created_at: now,
            updated_at: now,
        };
        statements.push(plan_insert(&row)?);
        statements.push(plan_governance_event(
            &self.execution.mint::<String>()?,
            workspace_id,
            GovernanceActor::Person(caller.person()),
            GovernanceSubject::JoinRequest(&row),
            workspace_model::workspace_membership::GovernanceEventAction::JoinRequested,
            &serde_json::json!({ "requestedRole": requested_role }),
            now,
        )?);
        Ok((
            Reply::Requested {
                request: row.mine(),
            },
            statements,
        ))
    }

    async fn plan_withdraw(
        &self,
        caller: &GovernanceCaller,
        id: &JoinRequestId,
        now: Timestamp,
        mut statements: Vec<GuardedStatement>,
    ) -> Result<(Reply, Vec<GuardedStatement>), StoreFailure> {
        // Another person's request answers exactly like a missing one.
        let Some(row) = read_join_request(self.execution.statement_host(), id)
            .await?
            .filter(|row| &row.requester == caller.person())
        else {
            return Ok((refused(Refusal::JoinRequestNotFound {}), statements));
        };
        if row.is_due(now) {
            statements.extend(self.expire_request(&row, now)?);
            return Ok((refused(Refusal::JoinRequestAlreadyTerminal {}), statements));
        }
        match self.end_request(
            &row,
            JoinRequestEvent::Withdraw,
            GovernanceActor::Person(caller.person()),
            now,
        )? {
            Ok(ended) => {
                statements.extend(ended.statements);
                Ok((
                    Reply::Withdrawn {
                        join_request_id: id.clone(),
                    },
                    statements,
                ))
            }
            Err(JoinRequestRefusal::AlreadyTerminal) => {
                Ok((refused(Refusal::JoinRequestAlreadyTerminal {}), statements))
            }
        }
    }

    async fn list_my_requests(
        &self,
        caller: &GovernanceCaller,
        after: Option<MyJoinRequestCursor>,
        limit: PersonWorkspacePageLimit,
        now: Timestamp,
        list_turn: ListTurn,
    ) -> Result<Reply, StoreFailure> {
        if after
            .as_ref()
            .is_some_and(|cursor| &cursor.requester_person_id != caller.person())
        {
            return Ok(refused(Refusal::InvalidCursor {}));
        }
        let scope = JoinRequestScope::Requester(caller.person());
        self.expire_due(&scope, now, list_turn).await?;
        let (requests, has_more) = self
            .request_page(
                &scope,
                after.as_ref().map(|cursor| &cursor.join_request_id),
                limit,
            )
            .await?;
        let next = requests
            .last()
            .filter(|_| has_more)
            .map(|row| MyJoinRequestCursor {
                requester_person_id: caller.person().clone(),
                join_request_id: row.id.clone(),
            });
        Ok(Reply::MyRequestsPage {
            requests: requests.iter().map(JoinRequestRow::mine).collect(),
            next,
        })
    }

    async fn list_workspace_requests(
        &self,
        caller: &GovernanceCaller,
        workspace_id: &WorkspaceId,
        after: Option<WorkspaceJoinRequestCursor>,
        limit: PersonWorkspacePageLimit,
        now: Timestamp,
        list_turn: ListTurn,
    ) -> Result<Reply, StoreFailure> {
        let host = self.execution.statement_host();
        let members =
            read_workspace_members(host, caller.organization().as_str(), workspace_id).await?;
        if let Some(reason) = manager_refusal(&members, caller.person()) {
            return Ok(refused(reason));
        }
        if after
            .as_ref()
            .is_some_and(|cursor| &cursor.workspace_id != workspace_id)
        {
            return Ok(refused(Refusal::InvalidCursor {}));
        }
        let scope = JoinRequestScope::Workspace(workspace_id);
        self.expire_due(&scope, now, list_turn).await?;
        let (requests, has_more) = self
            .request_page(
                &scope,
                after.as_ref().map(|cursor| &cursor.join_request_id),
                limit,
            )
            .await?;
        let next = requests
            .last()
            .filter(|_| has_more)
            .map(|row| WorkspaceJoinRequestCursor {
                workspace_id: workspace_id.clone(),
                join_request_id: row.id.clone(),
            });
        Ok(Reply::WorkspaceRequestsPage {
            requests: requests.iter().map(JoinRequestRow::managed).collect(),
            next,
        })
    }

    async fn request_page(
        &self,
        scope: &JoinRequestScope<'_>,
        after: Option<&JoinRequestId>,
        limit: PersonWorkspacePageLimit,
    ) -> Result<(Vec<JoinRequestRow>, bool), StoreFailure> {
        let limit = u16::from(limit);
        let mut page =
            read_request_page(self.execution.statement_host(), scope, after, limit).await?;
        let has_more = page.len() > usize::from(limit);
        page.truncate(usize::from(limit));
        Ok((page, has_more))
    }

    async fn decide(
        &self,
        caller: &GovernanceCaller,
        op: Op,
        now: Timestamp,
    ) -> Result<Reply, StoreFailure> {
        let Op::DecideJoinRequest {
            operation_id,
            workspace_id,
            join_request_id,
            decision,
        } = &op
        else {
            return Err(corrupt("durable_action_approvals.decide"));
        };
        if !caller.permits(FleetPermission::ViewOrganization) {
            return Ok(refused(Refusal::NotPermitted {}));
        }
        if !caller.has_fresh_second_factor() {
            return Ok(refused(Refusal::SecondFactorRequired {
                within_seconds: second_factor_window()?,
            }));
        }
        let host = self.execution.statement_host();
        let members =
            read_workspace_members(host, caller.organization().as_str(), workspace_id).await?;
        if let Some(reason) = manager_refusal(&members, caller.person()) {
            return Ok(refused(reason));
        }
        let decision = match decision {
            JoinRequestDecision::Approve => JoinDecision::Approve,
            JoinRequestDecision::Decline => JoinDecision::Decline,
        };
        self.governance_write(caller, operation_id, &op, now, async |statements| {
            self.plan_decision(
                caller,
                workspace_id,
                join_request_id,
                decision,
                &members,
                now,
                statements,
            )
            .await
        })
        .await
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "one decision reads its caller, request, workspace and roster"
    )]
    async fn plan_decision(
        &self,
        caller: &GovernanceCaller,
        workspace_id: &WorkspaceId,
        id: &JoinRequestId,
        decision: JoinDecision,
        members: &[MemberRow],
        now: Timestamp,
        mut statements: Vec<GuardedStatement>,
    ) -> Result<(Reply, Vec<GuardedStatement>), StoreFailure> {
        let host = self.execution.statement_host();
        let workspace = CentralWorkspaceDirectory::new(host)
            .read_by_id(workspace_id)
            .await?
            .ok_or_else(|| corrupt("workspace_members.workspace_id"))?;
        if workspace.state == WorkspaceState::Archived {
            return Ok((refused(Refusal::WorkspaceArchived {}), statements));
        }
        let Some(row) = read_join_request(host, id)
            .await?
            .filter(|row| &row.workspace_id == workspace_id)
        else {
            return Ok((refused(Refusal::JoinRequestNotFound {}), statements));
        };
        if row.is_due(now) {
            statements.extend(self.expire_request(&row, now)?);
            return Ok((refused(Refusal::JoinRequestAlreadyTerminal {}), statements));
        }
        // Sign-in moves the person fence on any role or standing change, so
        // a pin that no longer matches means the requester's consent is stale.
        let requester_floor =
            read_person_floor(host, caller.organization().as_str(), row.requester.as_str()).await?;
        let requester_standing_unchanged = caller.organization_revision() == row.org_revision
            && requester_floor.is_some_and(|floor| {
                floor.state == PersonFloorState::Active
                    && floor.revision.get() == row.person_revision
            });
        let event = JoinRequestEvent::Decide {
            decision,
            requester_standing_unchanged,
        };
        let ended =
            match self.end_request(&row, event, GovernanceActor::Person(caller.person()), now)? {
                Ok(ended) => ended,
                Err(JoinRequestRefusal::AlreadyTerminal) => {
                    return Ok((refused(Refusal::JoinRequestAlreadyTerminal {}), statements));
                }
            };
        let membership = if ended.enroll_requester {
            let existing = members
                .iter()
                .find(|member| member.person_id == row.requester);
            let cell = existing.map_or(MembershipCell::Absent, MemberRow::cell);
            let event = MembershipEvent::ApproveJoin {
                role: row.requested_role,
            };
            let (next, change) = match WorkspaceMembershipMachine::apply(&cell, event) {
                Ok((next, MembershipEffect::Changed(change))) => (next, change),
                // 2^53 reactivations: fail closed like a direct add, rather
                // than report a membership the requester does not hold.
                Err(MembershipRefusal::GenerationExhausted) => {
                    return Err(corrupt("workspace_members.membership_generation"));
                }
                Ok((_, MembershipEffect::Unchanged)) | Err(_) => {
                    return Ok((refused(Refusal::AlreadyMember {}), statements));
                }
            };
            let planned = self.plan_member_authority_write(
                existing,
                workspace_id,
                &row.requester,
                next,
                caller.person(),
                now,
            )?;
            statements.extend(planned.statements);
            statements.push(plan_member_event(
                &self.execution.mint::<String>()?,
                workspace_id,
                &row.requester,
                caller.person(),
                change,
                now,
            ));
            Some(planned.row.record())
        } else {
            None
        };
        statements.extend(ended.statements);
        Ok((
            Reply::Decided {
                request: ended.row.managed(),
                membership,
            },
            statements,
        ))
    }
}
