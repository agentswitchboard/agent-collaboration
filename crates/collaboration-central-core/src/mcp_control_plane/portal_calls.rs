//! One private `x-central-entry: private-mcp-portal` call from the Dispatch &
//! Vault Worker. Each call proves itself with exactly its own credential:
//! a poll with its operation-bound poll token, a settle with its dispatch
//! lease, the account sagas with their ceremony and generation fences.
//!
//! Only the caller verified at entry can reach live tool policy.
use super::caller_standing::VerifiedMcpCaller;
use super::control_plane::McpControlPlane;
use central_link_protocol::mcp_control_plane_rpc::{McpPortalOp, McpPortalRefusal, McpPortalReply};
use central_storage::StoreFailure;
use fleet_runtime_ports::CentralStore;
use workspace_model::Timestamp;

impl<Host: CentralStore> McpControlPlane<'_, Host> {
    pub(crate) async fn execute_portal_op(
        &self,
        operation: McpPortalOp,
        verified_caller: Option<&VerifiedMcpCaller>,
        now: Timestamp,
    ) -> Result<McpPortalReply, StoreFailure> {
        let unauthenticated = || {
            Ok(McpPortalReply::Refused {
                reason: McpPortalRefusal::Unauthenticated,
            })
        };
        match operation {
            McpPortalOp::ListTools { workspace_id, .. } => {
                let Some(caller) =
                    verified_caller.filter(|caller| caller.workspace == workspace_id)
                else {
                    return unauthenticated();
                };
                self.list_tools(caller).await
            }
            McpPortalOp::EvaluateAndStart {
                workspace_id,
                exposed_tool_name,
                arguments,
                operation_key,
                ..
            } => {
                let Some(caller) =
                    verified_caller.filter(|caller| caller.workspace == workspace_id)
                else {
                    return unauthenticated();
                };
                let started = self
                    .evaluate_and_start(caller, &exposed_tool_name, arguments, operation_key, now)
                    .await?;
                Ok(started.reply)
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

#[cfg(test)]
#[path = "portal_calls_test.rs"]
mod tests;
