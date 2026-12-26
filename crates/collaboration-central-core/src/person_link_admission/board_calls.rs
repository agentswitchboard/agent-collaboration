//! Person link frames for the Board and the private nudge
//! (`workspaces-boards-and-nudge/DEL-BN-1`, R1). Every call needs a current
//! link and `organization:view`; a read needs the workspace's `viewWorkspace`
//! and a write its `useBoard`, decided from the caller's live membership (a
//! nudge under the central turn). Neither needs a fresh second factor. A refused read is
//! `notPermitted` at the link; a refused write is a typed `notPermitted`. A
//! refusal writes nothing.
use super::PersonLinkReply;
use super::replies::{committed_write_reply, organization_read_reply, person_call_reply};
use crate::WorkspaceRuntime;
use crate::workspace_governance_store::workspace_access::{
    ActiveWorkspaces, holds_workspace_permission,
};
use central_link_protocol::{
    CorrelationId, LinkCallRefusal, TypedCallResult,
    person_link_rpc::{
        FetchPersonInboxRpc, ListThreadPostsRpc, ListWorkspaceThreadsRpc, PersonBoardRefusalReason,
        PersonDirectNudgeRefusalReason, PersonDirectNudgeReply, PersonPostToThreadReply,
        SendPersonDirectNudgeRpc,
    },
};
use central_person_link::{PersonBoardCall, PersonSocketAttachment};
use central_storage::StoreFailure;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_signin::{
    FleetPermission,
    authorization_floor_store::{organization_guard, person_guard},
    person_proof::{OrganizationFloor, PersonFloor},
};
use workspace_ids::WorkspaceId;
use workspace_model::{Timestamp, workspace_membership::WorkspacePermission};

pub(super) fn board_not_permitted() -> PersonPostToThreadReply {
    PersonPostToThreadReply::Refused {
        reason: PersonBoardRefusalReason::NotPermitted {},
    }
}

fn read_not_permitted(correlation: CorrelationId) -> PersonLinkReply {
    person_call_reply(
        correlation,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted,
        },
    )
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn handle_person_board(
        &self,
        completed: &mut crate::person_event::PersonEvent,
        connection: &PersonSocketAttachment,
        correlation: CorrelationId,
        call: PersonBoardCall,
    ) -> Result<PersonLinkReply, StoreFailure> {
        if let PersonBoardCall::PostToThread(request) = call {
            return self
                .handle_person_post_to_thread(completed, connection, correlation, request)
                .await;
        }
        // Only the nudge writes; Board reads answer from their own reads.
        let turn = match &call {
            PersonBoardCall::SendPersonDirectNudge(_) => Some(
                self.execution
                    .take_central_turn()
                    .await
                    .before_reply(&completed.turns),
            ),
            PersonBoardCall::ListWorkspaceThreads(_)
            | PersonBoardCall::ListThreadPosts(_)
            | PersonBoardCall::FetchPersonInbox(_)
            | PersonBoardCall::PostToThread(_) => None,
        };
        let Some((organization, person, _)) = self.board_link_standing(connection).await? else {
            return Ok(PersonLinkReply::Reconnect);
        };
        if !connection.permits(FleetPermission::ViewOrganization) {
            return Ok(match call {
                PersonBoardCall::SendPersonDirectNudge(request) => {
                    committed_write_reply::<SendPersonDirectNudgeRpc>(
                        correlation,
                        request.target,
                        Ok(PersonDirectNudgeReply::Refused {
                            reason: PersonDirectNudgeRefusalReason::NotPermitted {},
                        }),
                    )?
                }
                PersonBoardCall::ListWorkspaceThreads(_)
                | PersonBoardCall::ListThreadPosts(_)
                | PersonBoardCall::FetchPersonInbox(_)
                | PersonBoardCall::PostToThread(_) => read_not_permitted(correlation),
            });
        }
        Ok(match call {
            PersonBoardCall::ListWorkspaceThreads(request) => {
                if !self
                    .person_views_workspace(connection, &request.body.workspace_id)
                    .await?
                {
                    return Ok(read_not_permitted(correlation));
                }
                let page = self
                    .read_person_thread_page(request.body, &correlation, &request.target)
                    .await;
                organization_read_reply::<ListWorkspaceThreadsRpc>(
                    correlation,
                    request.target,
                    page,
                )
            }
            PersonBoardCall::ListThreadPosts(request) => {
                if !self
                    .person_views_workspace(connection, &request.body.workspace_id)
                    .await?
                {
                    return Ok(read_not_permitted(correlation));
                }
                let page = self
                    .read_person_post_page(request.body, &correlation, &request.target)
                    .await;
                organization_read_reply::<ListThreadPostsRpc>(correlation, request.target, page)
            }
            PersonBoardCall::FetchPersonInbox(request) => {
                let workspaces = match &request.body.workspace_id {
                    Some(workspace) => {
                        if !self.person_views_workspace(connection, workspace).await? {
                            return Ok(read_not_permitted(correlation));
                        }
                        vec![workspace.clone()]
                    }
                    None => ActiveWorkspaces::read(
                        self.execution.statement_host(),
                        connection.organization().as_str(),
                        connection.person(),
                    )
                    .await?
                    .holding(WorkspacePermission::ViewWorkspace)
                    .into_iter()
                    .collect(),
                };
                let page = super::board_inbox::read_person_inbox_page(
                    &self.execution,
                    connection.person(),
                    workspaces,
                    request.body.after,
                    request.body.limit.get(),
                    &correlation,
                    &request.target,
                )
                .await;
                organization_read_reply::<FetchPersonInboxRpc>(correlation, request.target, page)
            }
            PersonBoardCall::SendPersonDirectNudge(request) => {
                let organization_id = connection.organization().as_str();
                let floor_guards = vec![
                    organization_guard(organization_id, &organization)?,
                    person_guard(organization_id, connection.person().as_str(), &person)?,
                ];
                let answer = self
                    .send_direct_message_from_person_held(
                        connection.person(),
                        request.body,
                        floor_guards,
                    )
                    .await;
                drop(turn);
                completed.committed = true;
                committed_write_reply::<SendPersonDirectNudgeRpc>(
                    correlation,
                    request.target,
                    answer,
                )?
            }
            PersonBoardCall::PostToThread(_) => PersonLinkReply::ProtocolViolation {
                reason: central_person_link::UNSUPPORTED_PERSON_FRAME,
            },
        })
    }

    /// The person's link floors and Central's time, while the link is still
    /// current. A caller that writes holds the central turn.
    pub(super) async fn board_link_standing(
        &self,
        connection: &PersonSocketAttachment,
    ) -> Result<Option<(OrganizationFloor, PersonFloor, Timestamp)>, StoreFailure> {
        let Some((organization, person)) = self.current_person_link_floors(connection).await?
        else {
            return Ok(None);
        };
        let now = self.execution.now()?;
        Ok(connection
            .is_current(now.timestamp_millis())
            .then_some((organization, person, now)))
    }

    async fn person_views_workspace(
        &self,
        connection: &PersonSocketAttachment,
        workspace: &WorkspaceId,
    ) -> Result<bool, StoreFailure> {
        holds_workspace_permission(
            self.execution.statement_host(),
            connection.organization().as_str(),
            workspace,
            connection.person(),
            WorkspacePermission::ViewWorkspace,
        )
        .await
    }
}
