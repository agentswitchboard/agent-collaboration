//! One signed-in Person's `/ws/web` MCP call against the control plane. The
//! person link has already checked the organization and the floors; every
//! permission (Manager, F-35 owner pin, D12 split) is decided here, in the
//! plane's own calls, so the person always gets a typed refusal.
use super::control_plane::McpControlPlane;
use super::governance_attachments::AttachRequest;
use super::governance_catalog::{CatalogAuthority, ConnectorRegistration};
use central_link_protocol::mcp_control_plane_rpc::{McpPersonOp, McpPersonReply};
use central_storage::StoreFailure;
use fleet_runtime_ports::CentralStore;
use workspace_ids::PersonId;
use workspace_model::Timestamp;

impl<Host: CentralStore> McpControlPlane<'_, Host> {
    /// Run one person call. `operation_id`s are carried for the person's
    /// retry; the plane's CAS guards make a repeated write refuse rather than
    /// apply twice.
    pub async fn execute_person_op(
        &self,
        person: &PersonId,
        authority: CatalogAuthority,
        operation: McpPersonOp,
        now: Timestamp,
    ) -> Result<McpPersonReply, StoreFailure> {
        match operation {
            McpPersonOp::RegisterConnector {
                operation_id: _,
                scope,
                display_name,
                endpoint_url,
                backend_kind,
                auth_mode,
                defaults,
                org_hard_ceiling,
                tools,
            } => {
                self.register_connector(
                    person,
                    authority,
                    ConnectorRegistration {
                        scope,
                        display_name,
                        endpoint_url,
                        backend_kind,
                        auth_mode,
                        defaults,
                        org_hard_ceiling,
                        tools,
                    },
                    now,
                )
                .await
            }
            McpPersonOp::UpdateConnectorTools {
                operation_id: _,
                connector_id,
                expected_catalog_revision,
                tools,
            } => {
                self.update_connector_tools(
                    person,
                    authority,
                    &connector_id,
                    expected_catalog_revision,
                    tools,
                    now,
                )
                .await
            }
            McpPersonOp::ListConnectors { workspace_id } => {
                self.list_connectors(person, workspace_id.as_ref()).await
            }
            McpPersonOp::StartAccountConnect {
                operation_id: _,
                connector_id,
                ownership,
                reconnect_account_id,
            } => {
                self.start_account_connect(
                    person,
                    authority,
                    &connector_id,
                    ownership,
                    reconnect_account_id.as_ref(),
                    now,
                )
                .await
            }
            McpPersonOp::DisconnectAccount {
                operation_id: _,
                account_id,
            } => {
                self.disconnect_account(person, authority, &account_id, now)
                    .await
            }
            McpPersonOp::ListAccounts {} => self.list_accounts(person).await,
            McpPersonOp::AttachConnector {
                operation_id: _,
                workspace_id,
                connector_id,
                binding,
                alias,
                workspace_manager_ceiling,
                subject_policy,
                loading_mode,
            } => {
                self.attach_connector(
                    person,
                    AttachRequest {
                        workspace: workspace_id,
                        connector: connector_id,
                        binding,
                        alias,
                        ceiling: workspace_manager_ceiling,
                        subject_policy,
                        loading_mode,
                    },
                    now,
                )
                .await
            }
            McpPersonOp::BindPersonalAccount {
                operation_id: _,
                attachment_id,
                account_id,
            } => {
                self.bind_personal_account(person, &attachment_id, &account_id, now)
                    .await
            }
            McpPersonOp::SetAttachmentCeiling {
                operation_id: _,
                attachment_id,
                workspace_manager_ceiling,
            } => {
                self.set_attachment_ceiling(person, &attachment_id, workspace_manager_ceiling, now)
                    .await
            }
            McpPersonOp::SetOwnerPersonalDefault {
                operation_id: _,
                attachment_id,
                owner_personal_default,
            } => {
                self.set_owner_personal_default(person, &attachment_id, owner_personal_default, now)
                    .await
            }
            McpPersonOp::SetAttachmentState {
                operation_id: _,
                attachment_id,
                state,
            } => {
                self.set_attachment_state(person, &attachment_id, state, now)
                    .await
            }
            McpPersonOp::SetSubjectGrant {
                operation_id: _,
                attachment_id,
                subject_kind,
                subject_id,
                ceiling,
                state,
            } => {
                self.set_subject_grant(
                    person,
                    &attachment_id,
                    subject_kind,
                    &subject_id,
                    ceiling,
                    state,
                    now,
                )
                .await
            }
            McpPersonOp::PreviewPolicyChange {
                operation_id: _,
                attachment_id,
                rules,
            } => {
                self.preview_policy_change(person, &attachment_id, rules, now)
                    .await
            }
            McpPersonOp::ConfirmPolicyProposal {
                operation_id: _,
                proposal_id,
            } => {
                self.confirm_policy_proposal(person, &proposal_id, now)
                    .await
            }
            McpPersonOp::ReadWorkspaceMcp { workspace_id } => {
                self.read_workspace_mcp(person, &workspace_id).await
            }
            McpPersonOp::ListMcpToolApprovals {
                workspace_id,
                after,
                limit,
            } => {
                self.list_tool_approvals(person, workspace_id.as_ref(), after.as_ref(), limit)
                    .await
            }
            McpPersonOp::ReadMcpToolApproval { approval_id } => {
                self.read_tool_approval_card(person, &approval_id).await
            }
            McpPersonOp::DecideMcpToolApproval {
                operation_id: _,
                approval_id,
                decision,
            } => {
                self.decide_tool_approval(person, &approval_id, decision, now)
                    .await
            }
        }
    }
}
