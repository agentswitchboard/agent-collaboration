//! The Person link frame for MCP control-plane calls (`switchboard-mcp-portal`
//! DEL-MP-1a, `/ws/web`). Authority, F-35 included, is decided in the plane's
//! calls, so the person gets typed refusals; this layer frames the answers.
//! A write whose commit may have happened answers nothing; the person
//! retries with the same `operationId` and gets the committed answer.
use super::PersonLinkReply;
use super::replies::{committed_write_reply, organization_read_reply};
use crate::WorkspaceRuntime;
use crate::mcp_control_plane::{CatalogAuthority, McpControlPlane};
use central_link_protocol::CorrelationId;
use central_link_protocol::mcp_control_plane_rpc::{McpPersonOp, McpPersonRpc};
use central_person_link::PersonSocketAttachment;
use central_storage::StoreFailure;
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use fleet_runtime::TurnGuard;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_signin::FleetPermission;

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn handle_mcp_person(
        &self,
        connection: &PersonSocketAttachment,
        turn: Option<TurnGuard<'_>>,
        correlation: CorrelationId,
        request: Envelope<OrganizationId, McpPersonOp>,
    ) -> Result<PersonLinkReply, StoreFailure> {
        let now = self.execution.now()?;
        if !connection.is_current(now.timestamp_millis()) {
            return Ok(PersonLinkReply::Reconnect);
        }
        let Envelope { target, body } = request;
        let mutates = body.mutates();
        let ids = self.execution.shared_ids();
        let plane = McpControlPlane::new(
            self.execution.statement_host(),
            ids.as_ref(),
            connection.organization(),
        );
        // Org connectors and org-shared accounts belong to the Org Owner and
        // Managers, who hold the org workspace-settings permission.
        let authority = CatalogAuthority {
            manages_organization: connection.permits(FleetPermission::ManageOrgWorkspaceSettings),
        };
        // A write is retained under its operation id in the organization
        // request log (DA-R7), so a retry after a lost answer replays it.
        let answer = if mutates {
            match self
                .plan_verified_person_actor(connection.person(), now)
                .await
            {
                Ok(actor) => {
                    plane
                        .execute_person_write(connection.person(), authority, body, actor, now)
                        .await
                }
                Err(failure) => Err(failure),
            }
        } else {
            plane
                .execute_person_op(connection.person(), authority, body, now)
                .await
        }
        .map(Box::new);
        drop(turn);
        let _ = self.after_event().await;
        if mutates {
            committed_write_reply::<McpPersonRpc>(correlation, target, answer)
        } else {
            Ok(organization_read_reply::<McpPersonRpc>(
                correlation,
                target,
                answer,
            ))
        }
    }
}
