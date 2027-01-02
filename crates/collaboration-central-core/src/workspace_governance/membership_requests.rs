//! Person `WorkspaceMembership` calls (`workspace-collaboration/DEL-04`,
//! program design sections 4 to 6). Order: organization permission and second
//! factor, then the caller's live membership and role, then the 24-hour
//! replay, then the workspace, then the target. An unknown workspace and an
//! unjoined one answer the same `notMember`.
use super::replay::{Retained, digest};
use crate::WorkspaceRuntime;
use crate::workspace_governance_store::caller::{GovernanceCaller, second_factor_window};
use crate::workspace_governance_store::join_request_store::GovernanceActor;
use crate::workspace_governance_store::membership_store::{
    MemberRow, other_org_active_managers, plan_member_event, read_member_page,
    read_workspace_members,
};
use central_link_protocol::person_link_rpc::{
    MembershipCursor, PersonWorkspacePageLimit, WorkspaceMembershipRefusal as Refusal,
    WorkspaceMembershipReply as Reply, WorkspaceMembershipRequest as Request,
};
use central_storage::{GuardedStatement, StoreFailure};
use fleet_contracts::WorkspaceDirectory;
use fleet_runtime_ports::{CentralStore, WorkspaceStores, workspace_decode_error::corrupt};
use fleet_signin::{
    FleetPermission, authorization_floor_store::read_person_floor, person_proof::PersonFloorState,
};
use fleet_workspace_directory::CentralWorkspaceDirectory;
use workspace_ids::{PersonId, RequestId, WorkspaceId};
use workspace_model::workspace_membership::WorkspacePermission;
use workspace_model::{Timestamp, WorkspaceState};
use workspace_rules::workspace_join_request_machine::SupersedeCause;
use workspace_rules::workspace_membership_machine::{
    MembershipCell, MembershipEffect, MembershipEvent, MembershipRefusal,
    WorkspaceMembershipMachine,
};

fn refused(reason: Refusal) -> Reply {
    Reply::Refused { reason }
}

/// The refusal an organization-level check gives, before any workspace read.
fn organization_refusal(
    caller: &GovernanceCaller,
    request: &Request,
) -> Result<Option<Refusal>, StoreFailure> {
    if !caller.permits(FleetPermission::ViewOrganization) {
        return Ok(Some(Refusal::NotPermitted {}));
    }
    let (admin_write, owner_only, assigned) = match request {
        Request::AddMember { role, .. } | Request::UpdateMemberRole { role, .. } => {
            (true, false, Some(*role))
        }
        Request::RemoveMember { .. } => (true, false, None),
        Request::JoinWorkspaceAsOwner { .. } => (true, true, None),
        Request::LeaveWorkspace { .. } | Request::ListMembers { .. } => (false, false, None),
    };
    // The reserved preset is refused like any role the caller may not grant.
    if (owner_only && !caller.permits(FleetPermission::JoinAnyWorkspace))
        || assigned.is_some_and(|role| !role.is_assignable())
    {
        return Ok(Some(Refusal::NotPermitted {}));
    }
    if admin_write && !caller.has_fresh_second_factor() {
        return Ok(Some(Refusal::SecondFactorRequired {
            within_seconds: second_factor_window()?,
        }));
    }
    Ok(None)
}

/// The operation and workspace of a write; reads have no operation.
fn write_target(request: &Request) -> Option<(&RequestId, &WorkspaceId)> {
    match request {
        Request::AddMember {
            operation_id,
            workspace_id,
            ..
        }
        | Request::UpdateMemberRole {
            operation_id,
            workspace_id,
            ..
        }
        | Request::RemoveMember {
            operation_id,
            workspace_id,
            ..
        }
        | Request::LeaveWorkspace {
            operation_id,
            workspace_id,
        }
        | Request::JoinWorkspaceAsOwner {
            operation_id,
            workspace_id,
        } => Some((operation_id, workspace_id)),
        Request::ListMembers { .. } => None,
    }
}

fn grants(row: Option<&MemberRow>, permission: WorkspacePermission) -> bool {
    row.is_some_and(|row| row.is_active() && row.role.permissions().contains(permission))
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// Answer one membership call while holding the organization turn.
    pub(crate) async fn execute_workspace_membership_held(
        &self,
        caller: &GovernanceCaller,
        request: Request,
        now: Timestamp,
    ) -> Result<Reply, StoreFailure> {
        if let Some(reason) = organization_refusal(caller, &request)? {
            return Ok(refused(reason));
        }
        match request {
            Request::ListMembers {
                workspace_id,
                after,
                limit,
            } => self.list_members(caller, &workspace_id, after, limit).await,
            write => self.write_membership(caller, write, now).await,
        }
    }

    async fn list_members(
        &self,
        caller: &GovernanceCaller,
        workspace: &WorkspaceId,
        after: Option<MembershipCursor>,
        limit: PersonWorkspacePageLimit,
    ) -> Result<Reply, StoreFailure> {
        let host = self.execution.statement_host();
        let organization = caller.organization().as_str();
        let members = read_workspace_members(host, organization, workspace).await?;
        let caller_row = members.iter().find(|row| &row.person_id == caller.person());
        if !grants(caller_row, WorkspacePermission::ViewWorkspace) {
            return Ok(refused(Refusal::NotMember {}));
        }
        if after
            .as_ref()
            .is_some_and(|cursor| &cursor.workspace_id != workspace)
        {
            return Ok(refused(Refusal::InvalidCursor {}));
        }
        let limit = u16::from(limit);
        let mut page = read_member_page(
            host,
            organization,
            workspace,
            after.as_ref().map(|cursor| &cursor.membership_id),
            limit,
        )
        .await?;
        let has_more = page.len() > usize::from(limit);
        page.truncate(usize::from(limit));
        let next = page
            .last()
            .filter(|_| has_more)
            .map(|row| MembershipCursor {
                workspace_id: workspace.clone(),
                membership_id: row.membership_id.clone(),
            });
        Ok(Reply::MembersPage {
            members: page.iter().map(MemberRow::record).collect(),
            next,
        })
    }

    async fn write_membership(
        &self,
        caller: &GovernanceCaller,
        request: Request,
        now: Timestamp,
    ) -> Result<Reply, StoreFailure> {
        let (operation, workspace) = write_target(&request)
            .map(|(operation, workspace)| (operation.clone(), workspace.clone()))
            .ok_or_else(|| corrupt("workspace_members.read_in_write"))?;
        let host = self.execution.statement_host();
        let members =
            read_workspace_members(host, caller.organization().as_str(), &workspace).await?;
        let caller_row = members.iter().find(|row| &row.person_id == caller.person());
        let actor = self
            .plan_verified_person_actor(caller.person(), now)
            .await?;
        let digest = digest(&request)?;
        match &request {
            // The one exception to caller-first: a removed person retrying
            // their own leave gets back only its minimal receipt.
            Request::LeaveWorkspace { .. } if !caller_row.is_some_and(MemberRow::is_active) => {
                return Ok(
                    match self
                        .retained_governance_answer::<Reply>(&operation, &actor.actor, &digest, now)
                        .await?
                    {
                        Retained::Same(left @ Reply::Left { .. }) => left,
                        Retained::Same(_) | Retained::Conflict | Retained::Absent => {
                            refused(Refusal::NotMember {})
                        }
                    },
                );
            }
            Request::LeaveWorkspace { .. } | Request::JoinWorkspaceAsOwner { .. } => {}
            Request::AddMember { .. }
            | Request::UpdateMemberRole { .. }
            | Request::RemoveMember { .. } => {
                if !grants(caller_row, WorkspacePermission::ViewWorkspace) {
                    return Ok(refused(Refusal::NotMember {}));
                }
                if !grants(caller_row, WorkspacePermission::ManageWorkspace) {
                    return Ok(refused(Refusal::NotWorkspaceManager {}));
                }
            }
            Request::ListMembers { .. } => return Err(corrupt("workspace_members.read_in_write")),
        }
        match self
            .retained_governance_answer::<Reply>(&operation, &actor.actor, &digest, now)
            .await?
        {
            Retained::Same(answer) => return Ok(answer),
            Retained::Conflict => return Ok(refused(Refusal::OperationConflict {})),
            Retained::Absent => {}
        }
        let (answer, planned) = self
            .plan_membership(caller, &request, &workspace, &members, now)
            .await?;
        let mut topics = central_link_protocol::LiveTopicSet::default();
        if !planned.is_empty() {
            match &request {
                Request::AddMember { .. }
                | Request::JoinWorkspaceAsOwner { .. }
                | Request::RemoveMember { .. }
                | Request::LeaveWorkspace { .. } => {
                    topics.insert(central_link_protocol::LiveTopic::Boards);
                    topics.insert(central_link_protocol::LiveTopic::Inbox);
                    topics.insert(central_link_protocol::LiveTopic::Workspaces);
                }
                Request::UpdateMemberRole { .. } => {
                    topics.insert(central_link_protocol::LiveTopic::Workspaces);
                }
                Request::ListMembers { .. } => {}
            }
        }
        let mut statements = caller.floor_guards()?;
        statements.extend(actor.statements);
        statements.extend(planned);
        self.commit_governance(
            &operation,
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

    async fn plan_membership(
        &self,
        caller: &GovernanceCaller,
        request: &Request,
        workspace_id: &WorkspaceId,
        members: &[MemberRow],
        now: Timestamp,
    ) -> Result<(Reply, Vec<GuardedStatement>), StoreFailure> {
        let host = self.execution.statement_host();
        let Some(workspace) = CentralWorkspaceDirectory::new(host)
            .read_by_id(workspace_id)
            .await?
        else {
            // Only an Org Owner joining by id can ask about a missing workspace.
            return match request {
                Request::JoinWorkspaceAsOwner { .. } => {
                    Ok((refused(Refusal::WorkspaceNotFound {}), Vec::new()))
                }
                Request::AddMember { .. }
                | Request::UpdateMemberRole { .. }
                | Request::RemoveMember { .. }
                | Request::LeaveWorkspace { .. }
                | Request::ListMembers { .. } => Err(corrupt("workspace_members.workspace_id")),
            };
        };
        let opens = matches!(
            request,
            Request::AddMember { .. }
                | Request::UpdateMemberRole { .. }
                | Request::JoinWorkspaceAsOwner { .. }
        );
        if opens && workspace.state == WorkspaceState::Archived {
            return Ok((refused(Refusal::WorkspaceArchived {}), Vec::new()));
        }
        let (target, event) = match request {
            Request::AddMember {
                target_person_id,
                role,
                ..
            } => (target_person_id, MembershipEvent::Add { role: *role }),
            Request::UpdateMemberRole {
                target_person_id,
                role,
                ..
            } => (
                target_person_id,
                MembershipEvent::UpdateRole {
                    role: *role,
                    other_org_active_managers: other_org_active_managers(members, target_person_id),
                },
            ),
            Request::RemoveMember {
                target_person_id, ..
            } => (
                target_person_id,
                MembershipEvent::Remove {
                    other_org_active_managers: other_org_active_managers(members, target_person_id),
                },
            ),
            Request::LeaveWorkspace { .. } => (
                caller.person(),
                MembershipEvent::Leave {
                    other_org_active_managers: other_org_active_managers(members, caller.person()),
                },
            ),
            Request::JoinWorkspaceAsOwner { .. } => {
                (caller.person(), MembershipEvent::OwnerSelfJoin)
            }
            Request::ListMembers { .. } => return Err(corrupt("workspace_members.read_in_write")),
        };
        let checks_target = matches!(
            request,
            Request::AddMember { .. } | Request::UpdateMemberRole { .. }
        );
        if checks_target && !self.org_active(caller, target).await? {
            return Ok((refused(Refusal::TargetPersonInactive {}), Vec::new()));
        }
        let existing = members.iter().find(|row| &row.person_id == target);
        let cell = existing.map_or(MembershipCell::Absent, MemberRow::cell);
        let (next, effect) = match WorkspaceMembershipMachine::apply(&cell, event) {
            Ok(outcome) => outcome,
            Err(refusal) => return refusal_answer(refusal).map(|answer| (answer, Vec::new())),
        };
        let mut statements = Vec::new();
        let row = match (effect, existing) {
            (MembershipEffect::Unchanged, Some(row)) => row.clone(),
            (MembershipEffect::Unchanged, None) => {
                return Err(corrupt("workspace_members.unchanged"));
            }
            (MembershipEffect::Changed(change), existing) => {
                let planned = self.plan_member_authority_write(
                    existing,
                    workspace_id,
                    target,
                    next,
                    caller.person(),
                    now,
                )?;
                statements.extend(planned.statements);
                statements.push(plan_member_event(
                    &self.execution.mint::<String>()?,
                    workspace_id,
                    target,
                    caller.person(),
                    change,
                    now,
                ));
                let joins = !cell_is_active(cell) && cell_is_active(next);
                // D12: a personal MCP integration stops the moment its owner
                // is removed or leaves, in the same batch.
                if cell_is_active(cell) && !cell_is_active(next) {
                    let execution = &self.execution;
                    statements.extend(
                        crate::mcp_control_plane::plan_owner_left_autopause(
                            execution.statement_host(),
                            workspace_id,
                            target,
                            &mut || execution.mint(),
                            now,
                        )
                        .await?,
                    );
                }
                if joins {
                    statements.extend(
                        self.supersede_pending_requests(
                            workspace_id,
                            Some(target),
                            SupersedeCause::DirectEnrollment,
                            GovernanceActor::Person(caller.person()),
                            now,
                        )
                        .await?,
                    );
                }
                planned.row
            }
        };
        let answer = match request {
            Request::RemoveMember { .. } => Reply::Removed {
                workspace_id: workspace_id.clone(),
                person_id: target.clone(),
            },
            Request::LeaveWorkspace { .. } => Reply::Left {
                workspace_id: workspace_id.clone(),
                person_id: target.clone(),
            },
            Request::AddMember { .. }
            | Request::UpdateMemberRole { .. }
            | Request::JoinWorkspaceAsOwner { .. }
            | Request::ListMembers { .. } => Reply::Member {
                membership: row.record(),
            },
        };
        Ok((answer, statements))
    }

    /// The person's floor in this organization is present and active.
    async fn org_active(
        &self,
        caller: &GovernanceCaller,
        person: &PersonId,
    ) -> Result<bool, StoreFailure> {
        Ok(read_person_floor(
            self.execution.statement_host(),
            caller.organization().as_str(),
            person.as_str(),
        )
        .await?
        .is_some_and(|floor| floor.state == PersonFloorState::Active))
    }
}

fn cell_is_active(cell: MembershipCell) -> bool {
    matches!(cell, MembershipCell::Active { .. })
}

fn refusal_answer(refusal: MembershipRefusal) -> Result<Reply, StoreFailure> {
    Ok(refused(match refusal {
        MembershipRefusal::AlreadyMember => Refusal::AlreadyMember {},
        MembershipRefusal::TargetNotMember => Refusal::TargetNotMember {},
        MembershipRefusal::LastWorkspaceManager => Refusal::LastWorkspaceManager {},
        MembershipRefusal::RoleNotAssignable => Refusal::NotPermitted {},
        // 2^53 reactivations: fail closed rather than reuse an incarnation.
        MembershipRefusal::GenerationExhausted => {
            return Err(corrupt("workspace_members.membership_generation"));
        }
    }))
}
