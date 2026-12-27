//! Who may make each person write, decided on rows read now. Each write's own
//! method asks these predicates before it plans, and `execute_person_write`
//! asks them before it consults the request log (authorize, then replay, as
//! `workspace_governance/replay.rs` does), so a retried write never returns
//! an answer its caller could no longer get fresh: a Manager who lost the
//! role, an approver who left the workspace or lost `ApproveToolCalls`.
use super::catalog_rows::{AccountRow, ConnectorRow, read_account, read_connector};
use super::control_plane::McpControlPlane;
use super::governance_catalog::CatalogAuthority;
use super::proposal_rows::read_proposal;
use super::tool_approval_rows::read_tool_approval;
use super::workspace_policy_rows::read_attachment;
use crate::workspace_governance_store::workspace_access::holds_workspace_permission;
use central_link_protocol::mcp_control_plane_rpc::{
    AccountOwnership, ConnectorScope, McpPersonOp, McpPersonRefusal, McpPersonReply,
};
use central_storage::StoreFailure;
use fleet_runtime_ports::CentralStore;
use workspace_ids::{PersonId, WorkspaceId};
use workspace_model::workspace_membership::WorkspacePermission;

fn refused(reason: McpPersonRefusal) -> Option<McpPersonReply> {
    Some(McpPersonReply::Refused { reason })
}

/// Who may write `account` (disconnect): its owner, or for an org-shared
/// account an Org Owner or Manager (D12).
pub(super) fn may_write_account(
    person: &PersonId,
    authority: CatalogAuthority,
    account: &AccountRow,
) -> bool {
    match account.owner() {
        Some(owner) => owner == person,
        None => authority.manages_organization,
    }
}

impl<Host: CentralStore> McpControlPlane<'_, Host> {
    /// Who may register or update a connector in `scope`: Org Owners and
    /// Managers for org connectors, the owner for a personal one, a
    /// Workspace Manager for a workspace-private one.
    pub(super) async fn may_write_catalog(
        &self,
        person: &PersonId,
        authority: CatalogAuthority,
        scope: &ConnectorScope,
    ) -> Result<bool, StoreFailure> {
        Ok(match scope {
            ConnectorScope::Org {} => authority.manages_organization,
            ConnectorScope::Personal { owner_person_id } => owner_person_id == person,
            ConnectorScope::WorkspacePrivate { workspace_id } => {
                self.manages(person, workspace_id).await?
            }
        })
    }

    /// Who may start a connect ceremony on `connector` for `ownership`: only
    /// the owner binds a personal account; an org account needs an Org Owner
    /// or Manager and an org connector (D12).
    pub(super) async fn may_connect(
        &self,
        person: &PersonId,
        authority: CatalogAuthority,
        connector: &ConnectorRow,
        ownership: &AccountOwnership,
    ) -> Result<bool, StoreFailure> {
        Ok(match ownership {
            AccountOwnership::OrgShared {} => {
                authority.manages_organization
                    && matches!(connector.scope(), ConnectorScope::Org {})
            }
            AccountOwnership::PersonalOwnerOnly { owner_person_id } => {
                owner_person_id == person && self.sees_connector(person, connector).await?
            }
        })
    }

    /// Who may attach `connector` in `workspace` (C1, R2): a private connector
    /// only in its own workspace and a personal one only by its owner;
    /// everything else needs a Workspace Manager.
    pub(super) async fn may_attach(
        &self,
        person: &PersonId,
        connector: &ConnectorRow,
        workspace: &WorkspaceId,
    ) -> Result<bool, StoreFailure> {
        Ok(match connector.scope() {
            ConnectorScope::Org {} => self.manages(person, workspace).await?,
            ConnectorScope::WorkspacePrivate { workspace_id } => {
                workspace_id == workspace && self.manages(person, workspace).await?
            }
            ConnectorScope::Personal { owner_person_id } => {
                owner_person_id == person && self.is_member(person, workspace).await?
            }
        })
    }

    /// The refusal `person` gets for `operation` now, on its live authority,
    /// or `None` when they may make it. A target that no longer exists is
    /// `NotFound`. Reads are not asked here.
    pub(super) async fn person_write_refusal(
        &self,
        person: &PersonId,
        authority: CatalogAuthority,
        operation: &McpPersonOp,
    ) -> Result<Option<McpPersonReply>, StoreFailure> {
        let permitted = match operation {
            McpPersonOp::RegisterConnector { scope, .. } => {
                self.may_write_catalog(person, authority, scope).await?
            }
            McpPersonOp::UpdateConnectorTools { connector_id, .. } => {
                let Some(connector) = read_connector(self.host, connector_id).await? else {
                    return Ok(refused(McpPersonRefusal::NotFound));
                };
                self.may_write_catalog(person, authority, connector.scope())
                    .await?
            }
            McpPersonOp::StartAccountConnect {
                connector_id,
                ownership,
                ..
            } => {
                let Some(connector) = read_connector(self.host, connector_id).await? else {
                    return Ok(refused(McpPersonRefusal::NotFound));
                };
                self.may_connect(person, authority, &connector, ownership)
                    .await?
            }
            McpPersonOp::DisconnectAccount { account_id, .. } => {
                let Some(account) = read_account(self.host, account_id).await? else {
                    return Ok(refused(McpPersonRefusal::NotFound));
                };
                may_write_account(person, authority, &account)
            }
            McpPersonOp::AttachConnector {
                workspace_id,
                connector_id,
                ..
            } => {
                let Some(connector) = read_connector(self.host, connector_id).await? else {
                    return Ok(refused(McpPersonRefusal::NotFound));
                };
                self.may_attach(person, &connector, workspace_id).await?
            }
            McpPersonOp::BindPersonalAccount { attachment_id, .. }
            | McpPersonOp::SetOwnerPersonalDefault { attachment_id, .. } => {
                let Some(read) = read_attachment(self.host, attachment_id).await? else {
                    return Ok(refused(McpPersonRefusal::NotFound));
                };
                read.personal_owner() == Some(person)
            }
            McpPersonOp::SetAttachmentCeiling { attachment_id, .. }
            | McpPersonOp::SetSubjectGrant { attachment_id, .. } => {
                let Some(read) = read_attachment(self.host, attachment_id).await? else {
                    return Ok(refused(McpPersonRefusal::NotFound));
                };
                self.manages(person, &read.view.workspace_id).await?
            }
            McpPersonOp::SetAttachmentState { attachment_id, .. } => {
                let Some(read) = read_attachment(self.host, attachment_id).await? else {
                    return Ok(refused(McpPersonRefusal::NotFound));
                };
                read.personal_owner() == Some(person)
                    || self.manages(person, &read.view.workspace_id).await?
            }
            McpPersonOp::PreviewPolicyChange { attachment_id, .. } => {
                let Some(read) = read_attachment(self.host, attachment_id).await? else {
                    return Ok(refused(McpPersonRefusal::NotFound));
                };
                self.may_set_rules(person, &read).await?
            }
            McpPersonOp::ConfirmPolicyProposal { proposal_id, .. } => {
                let Some(draft) = read_proposal(self.host, proposal_id).await? else {
                    return Ok(refused(McpPersonRefusal::NotFound));
                };
                let Some(read) = read_attachment(self.host, &draft.attachment_id).await? else {
                    return Ok(refused(McpPersonRefusal::NotFound));
                };
                self.may_set_rules(person, &read).await?
            }
            McpPersonOp::DecideMcpToolApproval { approval_id, .. } => {
                let Some(approval) = read_tool_approval(self.host, approval_id).await? else {
                    return Ok(refused(McpPersonRefusal::NotFound));
                };
                self.may_decide(
                    person,
                    &approval.workspace,
                    approval.required_approver.as_ref(),
                )
                .await?
            }
            McpPersonOp::ListConnectors { .. }
            | McpPersonOp::ListAccounts {}
            | McpPersonOp::ReadWorkspaceMcp { .. }
            | McpPersonOp::ListMcpToolApprovals { .. }
            | McpPersonOp::ReadMcpToolApproval { .. }
            | McpPersonOp::ReadMcpToolArguments { .. } => true,
        };
        Ok(if permitted {
            None
        } else {
            refused(McpPersonRefusal::NotPermitted)
        })
    }

    /// A Workspace Manager of `workspace` now.
    pub(super) async fn manages(
        &self,
        person: &PersonId,
        workspace: &WorkspaceId,
    ) -> Result<bool, StoreFailure> {
        holds_workspace_permission(
            self.host,
            self.organization.as_str(),
            workspace,
            person,
            WorkspacePermission::ManageWorkspace,
        )
        .await
    }
}
