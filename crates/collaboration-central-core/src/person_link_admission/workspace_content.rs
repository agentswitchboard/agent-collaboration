//! Person link frames for bilateral workspace collaborations and Workspace
//! bots, gated on the caller's live workspace membership
//! (`workspace-collaboration/DEL-04`; `data-and-access-spec` DA-R2, DA-R7,
//! DA-R10; `initiative/D123`). Membership is checked before any request-log
//! replay, so a removed person loses retained answers at once. A workspace or
//! bot the caller may not see answers exactly like a missing one.
use super::PersonLinkReply;
use super::replies::{committed_write_reply, organization_read_reply, person_call_reply};
use crate::WorkspaceRuntime;
use crate::workspace_bot_store::read_workspace_bot_by_id;
use crate::workspace_governance_store::workspace_access::{
    ActiveWorkspaces, holds_workspace_permission,
};
use central_link_protocol::{
    LinkCallRefusal, TypedCallResult,
    person_link_rpc::{WorkspaceBotRpc, WorkspaceCollaborationRpc},
};
use central_person_link::{PersonFrame, PersonSocketAttachment};
use central_storage::StoreFailure;
use fleet_runtime::TurnGuard;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_signin::{
    FleetPermission,
    authorization_floor_store::{organization_guard, person_guard},
    person_proof::{OrganizationFloor, PersonFloor},
};
use workspace_ids::{WorkspaceBotId, WorkspaceId};
use workspace_model::workspace_bot_wire::{
    WorkspaceBotCommand, WorkspaceBotOperation, WorkspaceBotRefusal, WorkspaceBotResult,
};
use workspace_model::workspace_collaboration_wire::{
    CollaborationCaller, WorkspaceCollaborationCommand, WorkspaceCollaborationOperation,
};
use workspace_model::workspace_membership::WorkspacePermission;

/// The workspace one collaboration operation acts for, and whether it reads.
fn collaboration_scope(operation: &WorkspaceCollaborationOperation) -> (&WorkspaceId, bool) {
    use WorkspaceCollaborationOperation as Op;
    match operation {
        Op::Propose {
            proposing_workspace_id,
            ..
        } => (proposing_workspace_id, false),
        Op::Accept {
            accepting_workspace_id,
            ..
        } => (accepting_workspace_id, false),
        Op::Revoke {
            revoking_workspace_id,
            ..
        } => (revoking_workspace_id, false),
        Op::InviteWorkspaceToThread {
            host_workspace_id, ..
        }
        | Op::RevokeSharedThreadInvitation {
            host_workspace_id, ..
        } => (host_workspace_id, false),
        Op::List { workspace_id, .. } | Op::ListSharedThreads { workspace_id, .. } => {
            (workspace_id, true)
        }
    }
}

/// The bot a bot write acts on, when it names one.
fn written_bot(operation: &WorkspaceBotOperation) -> Option<&WorkspaceBotId> {
    use WorkspaceBotOperation as Op;
    match operation {
        Op::RevokeBot { bot_id, .. }
        | Op::StartInternalSession { bot_id, .. }
        | Op::EndInternalSession { bot_id, .. }
        | Op::RaiseBotApproval { bot_id, .. } => Some(bot_id),
        Op::RegisterBot { .. }
        | Op::GetBot { .. }
        | Op::ListBots { .. }
        | Op::ListInternalSessions { .. }
        | Op::ListBotApprovals { .. } => None,
    }
}

/// What the membership gate decided for one bot write.
enum BotWriteGate {
    Proceed,
    /// The caller may not act here; refused at the link.
    NotPermitted,
    /// The bot is in a workspace the caller cannot see: answered like a missing bot.
    Hidden(WorkspaceBotId),
}

fn not_permitted(correlation: central_link_protocol::CorrelationId) -> PersonLinkReply {
    person_call_reply(
        correlation,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted,
        },
    )
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn handle_workspace_content(
        &self,
        completed: &mut crate::person_event::PersonEvent,
        connection: &PersonSocketAttachment,
        turn: Option<TurnGuard<'_>>,
        frame: PersonFrame,
        organization: OrganizationFloor,
        person: PersonFloor,
    ) -> Result<PersonLinkReply, StoreFailure> {
        let now = self.execution.now()?;
        if !connection.is_current(now.timestamp_millis()) {
            return Ok(PersonLinkReply::Reconnect);
        }
        let caller = CollaborationCaller::Person {
            person_id: connection.person().clone(),
        };
        let organization_id = connection.organization().as_str();
        let host = self.execution.statement_host();
        match frame {
            PersonFrame::WorkspaceCollaboration {
                correlation,
                request,
            } => {
                let (workspace, is_read) = collaboration_scope(&request.body);
                // Reads need the workspace's view; writes need its management
                // and a fresh second factor (DA-R7).
                let permission = if is_read {
                    WorkspacePermission::ViewWorkspace
                } else {
                    WorkspacePermission::ManageWorkspace
                };
                let permitted = if is_read {
                    connection.permits(FleetPermission::ViewOrganization)
                } else {
                    connection.has_fresh_second_factor(now.timestamp_millis())
                };
                if !permitted
                    || !holds_workspace_permission(
                        host,
                        organization_id,
                        workspace,
                        connection.person(),
                        permission,
                    )
                    .await?
                {
                    return Ok(not_permitted(correlation));
                }
                let command = WorkspaceCollaborationCommand {
                    caller,
                    operation: request.body,
                };
                if is_read {
                    return Ok(organization_read_reply::<WorkspaceCollaborationRpc>(
                        correlation,
                        request.target,
                        self.execute_workspace_collaboration_held(command, Vec::new(), now)
                            .await
                            .map(Box::new),
                    ));
                }
                let floor_guards = vec![
                    organization_guard(organization_id, &organization)?,
                    person_guard(organization_id, connection.person().as_str(), &person)?,
                ];
                let answer = self
                    .execute_workspace_collaboration_held(command, floor_guards, now)
                    .await
                    .map(Box::new);
                drop(turn);
                completed.committed = true;
                committed_write_reply::<WorkspaceCollaborationRpc>(
                    correlation,
                    request.target,
                    answer,
                )
            }
            PersonFrame::WorkspaceBot {
                correlation,
                request,
            } => {
                if request.body.mutation_request_id().is_none() {
                    if !connection.permits(FleetPermission::ViewOrganization) {
                        return Ok(not_permitted(correlation));
                    }
                    let visible =
                        ActiveWorkspaces::read(host, organization_id, connection.person())
                            .await?
                            .holding(WorkspacePermission::UseWorkspaceBots);
                    let command = WorkspaceBotCommand {
                        caller,
                        operation: request.body,
                    };
                    return Ok(organization_read_reply::<WorkspaceBotRpc>(
                        correlation,
                        request.target,
                        self.execute_workspace_bot_held(command, Vec::new(), now, Some(&visible))
                            .await
                            .map(Box::new),
                    ));
                }
                if !connection.has_fresh_second_factor(now.timestamp_millis()) {
                    return Ok(not_permitted(correlation));
                }
                match self.gate_bot_write(connection, &request.body).await? {
                    BotWriteGate::Proceed => {}
                    BotWriteGate::NotPermitted => return Ok(not_permitted(correlation)),
                    BotWriteGate::Hidden(bot_id) => {
                        return committed_write_reply::<WorkspaceBotRpc>(
                            correlation,
                            request.target,
                            Ok(Box::new(WorkspaceBotResult::Refused {
                                refusal: WorkspaceBotRefusal::BotNotFound { bot_id },
                            })),
                        );
                    }
                }
                let floor_guards = vec![
                    organization_guard(organization_id, &organization)?,
                    person_guard(organization_id, connection.person().as_str(), &person)?,
                ];
                let command = WorkspaceBotCommand {
                    caller,
                    operation: request.body,
                };
                let answer = self
                    .execute_workspace_bot_held(command, floor_guards, now, None)
                    .await
                    .map(Box::new);
                drop(turn);
                completed.committed = true;
                committed_write_reply::<WorkspaceBotRpc>(correlation, request.target, answer)
            }
            PersonFrame::Reply(_)
            | PersonFrame::ProtocolViolation { .. }
            | PersonFrame::OwnerDecision { .. }
            | PersonFrame::CreateSession { .. }
            | PersonFrame::CreateWorkspace { .. }
            | PersonFrame::EngineRepair { .. }
            | PersonFrame::RevokeMachineEnrollment { .. }
            | PersonFrame::SetMachineWorkspaceAllowance { .. }
            | PersonFrame::ListMachines { .. }
            | PersonFrame::ListMachineHarnessSnapshots { .. }
            | PersonFrame::SetMachineProfilePolicy { .. }
            | PersonFrame::MachineOnboarding { .. }
            | PersonFrame::ReadWorkspaceHarnessUsage { .. }
            | PersonFrame::WorkspaceExtensions { .. }
            | PersonFrame::ListWorkspaces { .. }
            | PersonFrame::LookupWorkspace { .. }
            | PersonFrame::ReadChangeRecords { .. }
            | PersonFrame::WorkspaceMembership { .. }
            | PersonFrame::WorkspaceJoinRequest { .. }
            | PersonFrame::UpdateOrgWorkspaceSettings { .. }
            | PersonFrame::PersonSessionApproval { .. }
            | PersonFrame::AuthorizeSessionReattachment { .. }
            | PersonFrame::ListSessions { .. }
            | PersonFrame::OrganizationTicketSigningKeys { .. }
            | PersonFrame::IssueMachineCapabilityTicket { .. }
            | PersonFrame::SubscribeTicketAuthority(_)
            | PersonFrame::Board { .. }
            | PersonFrame::McpPerson { .. }
            | PersonFrame::Approval { .. } => Ok(PersonLinkReply::ProtocolViolation {
                reason: central_person_link::UNSUPPORTED_PERSON_FRAME,
            }),
        }
    }

    /// A bot write needs the workspace's management: in every home workspace
    /// to register, and in the bot's own workspace otherwise. A missing bot is
    /// left to the bot service's own `BotNotFound`.
    async fn gate_bot_write(
        &self,
        connection: &PersonSocketAttachment,
        operation: &WorkspaceBotOperation,
    ) -> Result<BotWriteGate, StoreFailure> {
        let host = self.execution.statement_host();
        let organization_id = connection.organization().as_str();
        let joined = ActiveWorkspaces::read(host, organization_id, connection.person()).await?;
        if let WorkspaceBotOperation::RegisterBot {
            home_workspaces, ..
        } = operation
        {
            // A registration names exactly one home. Any other shape is refused
            // by the bot service for its shape alone, which says nothing about
            // any workspace.
            return Ok(match home_workspaces.as_slice() {
                [home] if !joined.permits(home, WorkspacePermission::ManageWorkspace) => {
                    BotWriteGate::NotPermitted
                }
                _ => BotWriteGate::Proceed,
            });
        }
        let Some(bot_id) = written_bot(operation) else {
            return Ok(BotWriteGate::NotPermitted);
        };
        let Some(bot) = read_workspace_bot_by_id(host, bot_id).await? else {
            return Ok(BotWriteGate::Proceed);
        };
        Ok(
            if joined.permits(bot.workspace_id(), WorkspacePermission::ManageWorkspace) {
                BotWriteGate::Proceed
            } else if joined.permits(bot.workspace_id(), WorkspacePermission::UseWorkspaceBots) {
                BotWriteGate::NotPermitted
            } else {
                BotWriteGate::Hidden(bot_id.clone())
            },
        )
    }
}
