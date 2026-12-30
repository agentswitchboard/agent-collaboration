#![forbid(unsafe_code)]
//! The body of one private portal call, as both hosts receive it after their
//! entry check: decoded strictly, addressed to this organization only, and
//! run under the central turn. The host frames the typed answer.

use central_link_protocol::mcp_control_plane_rpc::{
    McpPortalOp, McpPortalRefusal, McpPortalReply, McpPortalRequest,
};
use central_storage::StoreFailure;
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_signin::mcp_portal_token::{McpPortalTokenRefusal, VerifiedMcpPortalToken};

use crate::WorkspaceRuntime;
use crate::mcp_control_plane::{McpControlPlane, VerifiedMcpCaller};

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
    ) -> fleet_engine::Answer<McpPortalEntryAnswer> {
        let mut completed = false;
        let turns = fleet_runtime::ReplyTurns::default();
        let answer = self
            .apply_mcp_portal_body(organization, body, &mut completed, &turns)
            .await;
        let after_reply = if completed {
            self.prepare_after_reply()
                .await
                .map(|work| work.with_turns(turns))
        } else {
            None
        };
        fleet_engine::Answer {
            answer,
            after_reply,
        }
    }
    async fn apply_mcp_portal_body(
        &self,
        organization: &OrganizationId,
        body: &[u8],
        completed: &mut bool,
        turns: &fleet_runtime::ReplyTurns,
    ) -> McpPortalEntryAnswer {
        let Ok(request) = serde_json::from_slice::<McpPortalRequest>(body) else {
            return McpPortalEntryAnswer::BadRequest;
        };
        if &request.organization_id != organization
            || request.organization_id != *self.execution.organization()
        {
            return McpPortalEntryAnswer::BadRequest;
        }
        // Issuer key I/O must never occupy the organization's turn.
        let proof = match &request.call {
            McpPortalOp::ListTools {
                caller_token,
                workspace_id,
            }
            | McpPortalOp::EvaluateAndStart {
                caller_token,
                workspace_id,
                ..
            } => {
                let Some(check) = self.signin_authority.check() else {
                    return McpPortalEntryAnswer::Unavailable;
                };
                match check
                    .verify_mcp_portal_token(caller_token, organization, workspace_id)
                    .await
                {
                    Ok(proof) => Some(proof),
                    Err(McpPortalTokenRefusal::Unavailable) => {
                        return McpPortalEntryAnswer::Unavailable;
                    }
                    Err(
                        McpPortalTokenRefusal::Rejected
                        | McpPortalTokenRefusal::WrongOrganization
                        | McpPortalTokenRefusal::WrongWorkspace
                        | McpPortalTokenRefusal::Unconfigured,
                    ) => {
                        return McpPortalEntryAnswer::Answered(Box::new(McpPortalReply::Refused {
                            reason: McpPortalRefusal::Unauthenticated,
                        }));
                    }
                }
            }
            McpPortalOp::PollDecision { .. }
            | McpPortalOp::SettleOperation { .. }
            | McpPortalOp::ActivateAccount { .. }
            | McpPortalOp::CompleteDisconnect { .. }
            | McpPortalOp::ProjectCredentialHealth { .. } => None,
        };
        match self
            .execute_mcp_portal_call(request, proof, completed, turns)
            .await
        {
            Ok(reply) => McpPortalEntryAnswer::Answered(Box::new(reply)),
            Err(_) => McpPortalEntryAnswer::Unavailable,
        }
    }

    async fn execute_mcp_portal_call(
        &self,
        request: McpPortalRequest,
        proof: Option<VerifiedMcpPortalToken>,
        completed: &mut bool,
        turns: &fleet_runtime::ReplyTurns,
    ) -> Result<McpPortalReply, StoreFailure> {
        let turn = self.execution.take_central_turn().await.before_reply(turns);
        let now = self.execution.now()?;
        let verified_caller = proof
            .filter(|token| now.timestamp() < token.expires_at().0)
            .map(|token| VerifiedMcpCaller {
                workspace: token.workspace_id().clone(),
                identity: token.into_caller(),
            });
        let ids = self.execution.shared_ids();
        let plane = McpControlPlane::new(
            self.execution.statement_host(),
            ids.as_ref(),
            self.execution.organization(),
        )
        .with_live_changes(&self.live_changes);
        let reply = plane
            .execute_portal_op(request.call, verified_caller.as_ref(), now)
            .await;
        drop(turn);
        *completed = true;
        reply
    }
}
