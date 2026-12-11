#![forbid(unsafe_code)]
//! The body of one private portal call, as both hosts receive it after their
//! entry check: decoded strictly, addressed to this organization only, and
//! run under the central turn. The host frames the typed answer.

use central_link_protocol::mcp_control_plane_rpc::{McpPortalReply, McpPortalRequest};
use central_storage::StoreFailure;
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};

use crate::WorkspaceRuntime;
use crate::mcp_control_plane::McpControlPlane;

/// What a host answers one portal call with.
#[derive(Debug, PartialEq)]
pub enum McpPortalEntryAnswer {
    /// `200` with this reply as JSON.
    Answered(Box<McpPortalReply>),
    /// `400`: the body is not one portal call, or names another organization.
    BadRequest,
    /// `503`: Central could not answer; whether a write committed is unknown,
    /// so the caller repeats the same call (each is idempotent or fenced).
    Unavailable,
}

impl<H: CentralStore, S: WorkspaceStores> WorkspaceRuntime<H, S> {
    pub async fn handle_mcp_portal_body(
        &self,
        organization: &OrganizationId,
        body: &[u8],
    ) -> McpPortalEntryAnswer {
        let Ok(request) = serde_json::from_slice::<McpPortalRequest>(body) else {
            return McpPortalEntryAnswer::BadRequest;
        };
        if &request.organization_id != organization
            || request.organization_id != *self.execution.organization()
        {
            return McpPortalEntryAnswer::BadRequest;
        }
        match self.execute_mcp_portal_call(request).await {
            Ok(reply) => McpPortalEntryAnswer::Answered(Box::new(reply)),
            Err(_) => McpPortalEntryAnswer::Unavailable,
        }
    }

    async fn execute_mcp_portal_call(
        &self,
        request: McpPortalRequest,
    ) -> Result<McpPortalReply, StoreFailure> {
        let turn = self.execution.take_central_turn().await;
        let now = self.execution.now()?;
        let ids = self.execution.shared_ids();
        let plane = McpControlPlane::new(
            self.execution.statement_host(),
            ids.as_ref(),
            self.execution.organization(),
        );
        let reply = plane.execute_portal_op(request.call, now).await;
        drop(turn);
        let _ = self.after_event().await;
        reply
    }
}
