//! One private `x-central-entry: private-mcp-portal` call from the Dispatch &
//! Vault Worker. Each call proves itself with exactly its own credential:
//! a poll with its operation-bound poll token, a settle with its dispatch
//! lease, the account sagas with their ceremony and generation fences.
//!
//! `ListTools` and `EvaluateAndStart` carry the caller's raw Stage 1 JWT,
//! which Central must re-verify before it names a principal. Stage 1 (the
//! `aud = "switchboard-mcp-portal"` token sign-in mints) is not built, so
//! there is no claim set or issuer to verify against: both calls are held
//! and refused `Unauthenticated`. A call that shows no proof of who it is
//! does nothing.
use super::control_plane::McpControlPlane;
use central_link_protocol::mcp_control_plane_rpc::{McpPortalOp, McpPortalRefusal, McpPortalReply};
use central_storage::StoreFailure;
use fleet_runtime_ports::CentralStore;
use workspace_model::Timestamp;

impl<Host: CentralStore> McpControlPlane<'_, Host> {
    pub async fn execute_portal_op(
        &self,
        operation: McpPortalOp,
        now: Timestamp,
    ) -> Result<McpPortalReply, StoreFailure> {
        match operation {
            McpPortalOp::ListTools { .. } | McpPortalOp::EvaluateAndStart { .. } => {
                Ok(McpPortalReply::Refused {
                    reason: McpPortalRefusal::Unauthenticated,
                })
            }
            McpPortalOp::PollDecision {
                operation_id,
                central_poll_token,
            } => {
                self.poll_decision(&operation_id, &central_poll_token, now)
                    .await
            }
            McpPortalOp::SettleOperation {
                operation_id,
                dispatch_lease_id,
                outcome,
            } => {
                self.settle_operation(&operation_id, &dispatch_lease_id, outcome, now)
                    .await
            }
            McpPortalOp::ActivateAccount {
                account_id,
                ceremony_id,
                expected_prior_generation,
                target_generation,
                provider_subject,
                granted_scopes,
                pinned_hosts,
            } => {
                self.activate_account(
                    &account_id,
                    &ceremony_id,
                    expected_prior_generation,
                    target_generation,
                    &provider_subject,
                    &granted_scopes,
                    &pinned_hosts,
                    now,
                )
                .await
            }
            McpPortalOp::CompleteDisconnect {
                account_id,
                disconnect_generation,
            } => {
                self.complete_disconnect(&account_id, disconnect_generation, now)
                    .await
            }
            McpPortalOp::ProjectCredentialHealth {
                account_id,
                account_generation,
                credential_state,
            } => {
                self.project_credential_health(
                    &account_id,
                    account_generation,
                    credential_state,
                    now,
                )
                .await
            }
        }
    }
}
