//! One signed-in Person's `/ws/web` MCP call against the control plane. The
//! person link has already checked the organization and the floors; every
//! permission (Manager, F-35 owner pin, D12 split) is decided here, in the
//! plane's own calls, so the person always gets a typed refusal. Every write
//! goes through the organization request log (DA-R7): a retry with the same
//! `operationId` replays the committed answer instead of applying twice.
use super::connect_grant_redemption::GrantedConnect;
use super::control_plane::{McpControlPlane, PersonWrite};
use super::governance_attachments::AttachRequest;
use super::governance_catalog::{CatalogAuthority, ConnectorRegistration};
use crate::organization_request_replay::{Retained, digest, retained_answer};
use central_link_protocol::mcp_control_plane_rpc::{McpPersonOp, McpPersonRefusal, McpPersonReply};
use central_storage::StoreFailure;
use fleet_runtime_ports::CentralStore;
use fleet_signin::mcp_connect_grant_token::{McpConnectGrantRefusal, VerifiedMcpConnectGrant};
use fleet_workspace_access::ActorIdentityPlan;
use workspace_ids::PersonId;
use workspace_model::Timestamp;

impl<Host: CentralStore> McpControlPlane<'_, Host> {
    /// Run one person write as `actor`, through the request log. The caller's
    /// live authority for the operation is checked first; then the same actor
    /// and intent under a known `operationId` answer as before, another actor
    /// or intent under it is `OperationConflict`, and a fresh one runs and
    /// commits its answer in its own batch. A read runs as it is.
    pub(crate) async fn execute_person_write(
        &self,
        person: &PersonId,
        authority: CatalogAuthority,
        operation: McpPersonOp,
        actor: ActorIdentityPlan,
        now: Timestamp,
        grant: Option<Result<VerifiedMcpConnectGrant, McpConnectGrantRefusal>>,
    ) -> Result<McpPersonReply, StoreFailure> {
        let Some(operation_id) = operation.operation_id().cloned() else {
            return self
                .execute_person_op(person, authority, operation, now)
                .await;
        };
        // Authorize first, on live standing, then replay: a retried write never
        // returns an answer its caller could no longer get fresh.
        if let Some(refusal) = self
            .person_write_refusal(person, authority, &operation)
            .await?
        {
            return Ok(refusal);
        }
        let digest = digest(&operation)?;
        match retained_answer::<McpPersonReply>(
            self.host,
            &operation_id,
            &actor.actor,
            &digest,
            now,
        )
        .await?
        {
            Retained::Same(answer) => return Ok(answer),
            Retained::Conflict => {
                return Ok(McpPersonReply::Refused {
                    reason: McpPersonRefusal::OperationConflict,
                });
            }
            Retained::Absent => {}
        }
        self.set_person_write(Some(PersonWrite {
            operation: operation_id,
            actor,
            digest,
            now,
            answer: None,
        }))?;
        let answer = match operation {
            McpPersonOp::StartAccountConnect {
                operation_id,
                connector_id,
                ownership,
                reconnect_account_id,
                ..
            } => match grant {
                Some(Ok(proof)) => {
                    self.prepare_account_ceremony(
                        person,
                        authority,
                        GrantedConnect {
                            operation_id,
                            connector_id,
                            ownership,
                            reconnect_account_id,
                            proof,
                        },
                        now,
                    )
                    .await
                }
                Some(Err(McpConnectGrantRefusal::Unavailable)) => Ok(McpPersonReply::Refused {
                    reason: McpPersonRefusal::ConnectGrantUnavailable,
                }),
                None
                | Some(Err(
                    McpConnectGrantRefusal::Rejected
                    | McpConnectGrantRefusal::WrongPerson
                    | McpConnectGrantRefusal::WrongOrganization,
                )) => Ok(McpPersonReply::Refused {
                    reason: McpPersonRefusal::InvalidConnectGrant,
                }),
            },
            other => self.execute_person_op(person, authority, other, now).await,
        };
        self.set_person_write(None)?;
        answer
    }

    /// Run one person call without the request log. The person link runs
    /// writes through `execute_person_write`; this is its dispatcher, and the
    /// way reads and direct test drivers reach the plane.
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
            // Only the retained write path can provide a verified grant.
            McpPersonOp::StartAccountConnect { .. } => Ok(McpPersonReply::Refused {
                reason: McpPersonRefusal::InvalidConnectGrant,
            }),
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
                filter,
                cursor,
                limit,
            } => {
                self.list_tool_approvals(
                    person,
                    workspace_id.as_ref(),
                    filter,
                    cursor.as_ref(),
                    limit,
                    now,
                )
                .await
            }
            McpPersonOp::ReadMcpToolApproval { approval_id } => {
                self.read_tool_approval_card(person, &approval_id).await
            }
            McpPersonOp::ReadMcpToolArguments {
                approval_id,
                from_byte,
            } => {
                self.read_tool_approval_arguments(person, &approval_id, from_byte)
                    .await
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
