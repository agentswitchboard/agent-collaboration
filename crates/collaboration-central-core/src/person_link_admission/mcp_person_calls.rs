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
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_signin::FleetPermission;
use fleet_signin::mcp_connect_grant_token::McpConnectGrantRefusal;

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn handle_mcp_person(
        &self,
        completed: &mut crate::person_event::PersonEvent,
        connection: &PersonSocketAttachment,
        correlation: CorrelationId,
        request: Envelope<OrganizationId, McpPersonOp>,
    ) -> Result<PersonLinkReply, StoreFailure> {
        let Envelope { target, body } = request;
        let mutates = body.mutates();
        // No issuer I/O under the turn. A retained answer can outlive its grant,
        // so defer acting on a verification refusal until after the replay lookup.
        let grant = if let McpPersonOp::StartAccountConnect {
            connect_grant_token,
            ..
        } = &body
        {
            Some(match self.signin_authority.check() {
                Some(check) => {
                    check
                        .verify_mcp_connect_grant(
                            connect_grant_token,
                            connection.organization(),
                            connection.person(),
                        )
                        .await
                }
                None => Err(McpConnectGrantRefusal::Unavailable),
            })
        } else {
            None
        };
        // A stamp that needs checking may fetch issuer keys too: settle it first.
        self.prepare_signin_authority().await?;
        let take_turn = async || {
            if mutates {
                Some(
                    self.execution
                        .take_central_turn()
                        .await
                        .before_reply(&completed.turns),
                )
            } else {
                None
            }
        };
        let mut turn = take_turn().await;
        if self
            .current_stored_person_link_floors(connection)
            .await?
            .is_none()
        {
            // The standing may have been invalidated while this call waited.
            // Settle it once more outside the turn, then judge stored state only.
            drop(turn);
            self.prepare_signin_authority().await?;
            turn = take_turn().await;
            if self
                .current_stored_person_link_floors(connection)
                .await?
                .is_none()
            {
                return Ok(PersonLinkReply::Reconnect);
            }
        }
        // Sampled after the last turn, so the grant's expiry is judged on it.
        let now = self.execution.now()?;
        if !connection.is_current(now.timestamp_millis()) {
            return Ok(PersonLinkReply::Reconnect);
        }
        let ids = self.execution.shared_ids();
        let plane = McpControlPlane::new(
            self.execution.statement_host(),
            ids.as_ref(),
            connection.organization(),
        )
        .with_live_changes(&self.live_changes);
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
                        .execute_person_write(
                            connection.person(),
                            authority,
                            body,
                            actor,
                            now,
                            grant,
                        )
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
        completed.committed = true;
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
