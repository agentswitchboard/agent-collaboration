//! E8 standing-rule proposals: `preview -> confirm`. A preview pins the
//! revision vector it was computed on; a confirm writes its rules, bumps the
//! policy revision and appends history in one batch only while that vector
//! still holds, and otherwise supersedes the proposal with no rule change.
//! Org and no-auth rules belong to the workspace's Managers; a personal
//! attachment's rules belong to its owner alone (D12).
use super::catalog_rows::read_connector;
use super::control_plane::{Committed, McpControlPlane};
use super::proposal_rows::{
    is_valid_change, plan_end_proposal, plan_insert_proposal, read_proposal,
};
use super::sql_columns::{integer_value, text_value};
use super::workspace_policy_rows::{AttachmentRow, plan_put_rule, read_attachment, read_rules};
use central_link_protocol::mcp_control_plane_rpc::{
    AttachmentView, McpPersonRefusal, McpPersonReply, PolicyProposalView, RequestedToolRule,
    ToolRuleChange, ToolRuleSetting, ToolRuleView,
};
use central_storage::StoreFailure;
use fleet_runtime_ports::CentralStore;
use fleet_runtime_ports::guarded_statements::exact;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_ids::PersonId;
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::{
    McpAttachmentId, McpPolicyProposalId, PermissionChangeKind, PolicyProposalState,
};

/// How long a previewed proposal may wait for its confirm.
pub const MCP_PROPOSAL_TTL_MS: i64 = 15 * 60 * 1000;

fn refused(reason: McpPersonRefusal) -> McpPersonReply {
    McpPersonReply::Refused { reason }
}

impl<Host: CentralStore> McpControlPlane<'_, Host> {
    /// Who may change an attachment's standing rules: its Managers for org
    /// and no-auth attachments, only its owner for a personal one (D12).
    pub(super) async fn may_set_rules(
        &self,
        person: &PersonId,
        attachment: &AttachmentRow,
    ) -> Result<bool, StoreFailure> {
        match attachment.personal_owner() {
            Some(owner) => Ok(owner == person
                && self
                    .is_member(person, &attachment.view.workspace_id)
                    .await?),
            None => self.manages(person, &attachment.view.workspace_id).await,
        }
    }

    /// E8 preview: compute the change against current rules and pin the
    /// revision vector it was computed on.
    pub async fn preview_policy_change(
        &self,
        person: &PersonId,
        attachment: &McpAttachmentId,
        requested: Vec<RequestedToolRule>,
        now: Timestamp,
    ) -> Result<McpPersonReply, StoreFailure> {
        let Some(read) = read_attachment(self.host, attachment).await? else {
            return Ok(refused(McpPersonRefusal::NotFound));
        };
        if !self.may_set_rules(person, &read).await? {
            return Ok(refused(McpPersonRefusal::NotPermitted));
        }
        let Some(connector) = read_connector(self.host, &read.view.connector_id).await? else {
            return Ok(refused(McpPersonRefusal::NotFound));
        };
        let current = read_rules(self.host, attachment).await?;
        let mut changes = Vec::new();
        for rule in requested {
            if let ToolRuleSetting::Explicit { mode } = &rule.setting
                && !mode.is_v1()
            {
                return Ok(refused(McpPersonRefusal::ModeNotAvailable));
            }
            let Some(descriptor) = connector.view.tools.find(&rule.tool_name) else {
                return Ok(refused(McpPersonRefusal::InvalidRequest));
            };
            changes.push(ToolRuleChange {
                before: current
                    .iter()
                    .find(|known| known.tool_name == rule.tool_name)
                    .cloned(),
                after: ToolRuleView {
                    tool_name: rule.tool_name.clone(),
                    setting: rule.setting,
                    reviewed_tool_schema_revision: i64::from(descriptor.schema_revision),
                },
                tool_name: rule.tool_name,
            });
        }
        if changes.is_empty() {
            return Ok(refused(McpPersonRefusal::InvalidRequest));
        }
        let proposal = PolicyProposalView {
            proposal_id: self.mint()?,
            workspace_id: read.view.workspace_id.clone(),
            attachment_id: attachment.clone(),
            created_by_person_id: person.clone(),
            expected_policy_revision: read.view.workspace_policy_revision,
            expected_catalog_revision: connector.view.catalog_revision,
            expected_attachment_revision: read.view.attachment_revision,
            changes,
            state: PolicyProposalState::Proposed,
            expires_at: now + chrono::Duration::milliseconds(MCP_PROPOSAL_TTL_MS),
        };
        let statement = plan_insert_proposal(&proposal, now)?;
        let answer = McpPersonReply::Proposal { proposal };
        self.stage_person_answer(&answer)?;
        if self.commit(vec![statement], false).await? == Committed::Raced {
            return Ok(refused(McpPersonRefusal::Conflict));
        }
        Ok(answer)
    }

    /// E8 confirm: one batch accepts the proposal, writes its rules, bumps the
    /// policy revision and appends history, only if the revision vector is
    /// still the previewed one; otherwise it is superseded with no rule change.
    pub async fn confirm_policy_proposal(
        &self,
        person: &PersonId,
        proposal: &McpPolicyProposalId,
        now: Timestamp,
    ) -> Result<McpPersonReply, StoreFailure> {
        let Some(draft) = read_proposal(self.host, proposal).await? else {
            return Ok(refused(McpPersonRefusal::NotFound));
        };
        let Some(read) = read_attachment(self.host, &draft.attachment_id).await? else {
            return Ok(refused(McpPersonRefusal::NotFound));
        };
        if !self.may_set_rules(person, &read).await? {
            return Ok(refused(McpPersonRefusal::NotPermitted));
        }
        if draft.state != PolicyProposalState::Proposed {
            return Ok(refused(McpPersonRefusal::AlreadyTerminal));
        }
        let catalog_revision = read_connector(self.host, &read.view.connector_id)
            .await?
            .map(|connector| connector.view.catalog_revision);
        let ending = if now >= draft.expires_at {
            Some(PolicyProposalState::Expired)
        } else if read.view.workspace_policy_revision != draft.expected_policy_revision
            || read.view.attachment_revision != draft.expected_attachment_revision
            || catalog_revision != Some(draft.expected_catalog_revision)
        {
            Some(PolicyProposalState::Superseded)
        } else {
            None
        };
        if let Some(state) = ending {
            let stale = refused(McpPersonRefusal::StaleRevision);
            self.stage_person_answer(&stale)?;
            self.commit(vec![plan_end_proposal(proposal, state, None, now)?], false)
                .await?;
            return Ok(stale);
        }
        let mut extra = vec![plan_end_proposal(
            proposal,
            PolicyProposalState::Accepted,
            Some(person),
            now,
        )?];
        // The catalog revision is guarded in SQL too: a connector edit between
        // this read and the commit stales the confirm.
        extra.push(exact(
            "UPDATE mcp_connector_catalog SET updated_at=updated_at WHERE connector_id=? AND catalog_revision=?",
            vec![
                text_value(&read.view.connector_id),
                integer_value(draft.expected_catalog_revision, "catalog_revision")?,
            ],
        ));
        for change in &draft.changes {
            // Never write a rule the rule reader would refuse.
            if !is_valid_change(change) {
                return Err(corrupt("mcp_policy_proposals.proposed_diff_json"));
            }
            extra.push(plan_put_rule(
                &self.mint()?,
                &read.view.workspace_id,
                &read.view.attachment_id,
                &change.after,
                person,
                now,
            )?);
        }
        let next = AttachmentView {
            workspace_policy_revision: read.view.workspace_policy_revision + 1,
            ..read.view.clone()
        };
        let accepted = McpPersonReply::Proposal {
            proposal: PolicyProposalView {
                state: PolicyProposalState::Accepted,
                ..draft
            },
        };
        self.change_attachment(
            &read,
            next,
            Some(person),
            PermissionChangeKind::RuleConfirmed,
            extra,
            Some(accepted),
            now,
        )
        .await
    }
}
