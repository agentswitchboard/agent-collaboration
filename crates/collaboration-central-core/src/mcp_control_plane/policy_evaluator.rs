//! The conjunctive E21 assessment of one tool call (`switchboard-mcp-portal`
//! program design §5; R2, R3, D8, D12, D15). Pure: the caller reads the rows
//! and the live standing first, and the same evaluation runs again at arming.
//!
//! 1. Belonging and subject grants: bots are default-deny per attachment, an
//!    allowlist admits only granted subjects, a ceiling of deny hides the
//!    attachment, and a personal attachment needs its owner still a member.
//! 2. The attachment is enabled and the exact tool is reviewed at the tool's
//!    current descriptor `schema_revision`; anything else fails closed.
//! 3. Account health: connected, every required scope granted, credential
//!    active (degraded is retryable).
//! 4. Effective mode, purely monotonic `deny > ask > auto_decide > allow`: the strictest of
//!    the org ceiling, the manager ceiling, the rule (or its inherited
//!    default) and the subject's grant ceiling.
//! 5. A personal account's approval is pinned to its owner (F-35).
use super::catalog_rows::{AccountRow, ConnectorRow};
use super::workspace_policy_rows::AttachmentRow;
use central_link_protocol::mcp_control_plane_rpc::{
    AttachmentBinding, SubjectGrantView, ToolRuleSetting, ToolRuleView,
};
use serde::{Deserialize, Serialize};
use workspace_ids::{MachineId, PersonId, WorkspaceBotId};
use workspace_model::mcp_control_plane::{
    AccountAccessState, AccountCredentialState, AttachmentState, AttachmentSubjectPolicy,
    ConnectorState, GrantState, GrantSubjectKind, McpToolName, ToolRuleMode,
};

/// The verified, live subject a call is evaluated for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PolicySubject {
    Person(PersonId),
    Machine(MachineId),
    WorkspaceBot(WorkspaceBotId),
}

impl PolicySubject {
    fn grant_key(&self) -> (GrantSubjectKind, &str) {
        match self {
            Self::Person(person) => (GrantSubjectKind::Person, person.as_str()),
            Self::Machine(machine) => (GrantSubjectKind::Machine, machine.as_str()),
            Self::WorkspaceBot(bot) => (GrantSubjectKind::WorkspaceBot, bot.as_str()),
        }
    }
}

/// Everything one evaluation reads.
pub(crate) struct PolicyInputs<'inputs> {
    pub subject: &'inputs PolicySubject,
    pub attachment: &'inputs AttachmentRow,
    pub grants: &'inputs [SubjectGrantView],
    pub connector: &'inputs ConnectorRow,
    pub account: Option<&'inputs AccountRow>,
    pub rule: Option<&'inputs ToolRuleView>,
    pub tool: &'inputs McpToolName,
    /// For a personal attachment: whether its owner is an active member now.
    pub personal_owner_active: bool,
}

/// The outcome of one evaluation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PolicyVerdict {
    /// Gate 1: hidden from tools/list and refused.
    NotPermitted,
    /// Gate 2: the attachment exposes no such tool now.
    UnknownTool,
    /// Gate 2 or 4: denied, with no approval raised.
    Denied,
    /// Gate 3: connect or reauthorize first.
    AccountUnavailable,
    RetryableUnavailable,
    Allow {
        revisions: AdmissionRevisions,
    },
    Ask {
        revisions: AdmissionRevisions,
        /// The personal account's owner (F-35), or `None`.
        required_approver: Option<PersonId>,
    },
}

/// The revision tuple an approval and its arming are pinned to. Background
/// token refresh changes none of these (Vault owns `credential_version`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AdmissionRevisions {
    pub workspace_policy_revision: i64,
    pub catalog_revision: i64,
    pub tool_schema_revision: i64,
    pub attachment_revision: i64,
    pub account_generation: i64,
    /// The caller's own fence: a person's membership generation, a machine's
    /// allowance generation, or 1 for a Workspace Bot.
    pub membership_generation: i64,
    /// A portable session can return to the same machine on a later attachment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment_generation: Option<i64>,
}

/// Gate 1's subject-grant ceiling: `None` when the subject may not use the
/// attachment at all.
fn subject_ceiling(inputs: &PolicyInputs<'_>) -> Option<Option<ToolRuleMode>> {
    let (kind, id) = inputs.subject.grant_key();
    let grant = inputs.grants.iter().find(|grant| {
        grant.subject_kind == kind && grant.subject_id == id && grant.state == GrantState::Active
    });
    let granted = grant.map(|grant| grant.ceiling.cap());
    let admitted_without_grant = match (inputs.subject, inputs.attachment.view.subject_policy) {
        // Workspace Bots are default-deny: only an explicit grant admits one.
        (PolicySubject::WorkspaceBot(_), _) => false,
        (_, AttachmentSubjectPolicy::AllMembersAndMachines) => true,
        (PolicySubject::Person(person), AttachmentSubjectPolicy::OwnerOnly) => {
            inputs.attachment.personal_owner() == Some(person)
        }
        (_, AttachmentSubjectPolicy::ExplicitAllowlist | AttachmentSubjectPolicy::OwnerOnly) => {
            false
        }
    };
    let ceiling = match (granted, admitted_without_grant) {
        (Some(cap), _) => cap,
        (None, true) => None,
        (None, false) => return None,
    };
    // A ceiling of deny hides the attachment from this subject entirely.
    if ceiling == Some(ToolRuleMode::Deny) {
        return None;
    }
    Some(ceiling)
}

fn rule_mode(inputs: &PolicyInputs<'_>, rule: &ToolRuleView) -> ToolRuleMode {
    match (&rule.setting, &inputs.attachment.view.binding) {
        (ToolRuleSetting::Explicit { mode }, _) => *mode,
        (
            ToolRuleSetting::Inherit {},
            AttachmentBinding::PersonalOwnerOnly {
                owner_personal_default,
                ..
            },
        ) => *owner_personal_default,
        (
            ToolRuleSetting::Inherit {},
            AttachmentBinding::NoAuth {} | AttachmentBinding::OrgShared { .. },
        ) => {
            let defaults = &inputs.connector.view.defaults;
            defaults
                .per_tool
                .get(inputs.tool)
                .copied()
                .unwrap_or(defaults.default_mode)
        }
    }
}

/// Gate 3: the account behind the attachment can serve this tool now.
fn account_gate(
    inputs: &PolicyInputs<'_>,
    required_scopes: &[workspace_model::mcp_control_plane::McpScope],
) -> Result<i64, PolicyVerdict> {
    let binding = &inputs.attachment.view.binding;
    if matches!(binding, AttachmentBinding::NoAuth {}) {
        return Ok(0);
    }
    let Some(account) = inputs.account else {
        return Err(PolicyVerdict::AccountUnavailable);
    };
    if Some(&account.view.account_id) != inputs.attachment.account()
        || account.view.connector_id != inputs.connector.view.connector_id
        || account.owner() != inputs.attachment.personal_owner()
    {
        return Err(PolicyVerdict::NotPermitted);
    }
    if account.view.access_state != AccountAccessState::Connected
        || account.view.credential_state == AccountCredentialState::ReauthRequired
        || !required_scopes
            .iter()
            .all(|scope| account.view.granted_scopes.contains(scope))
    {
        return Err(PolicyVerdict::AccountUnavailable);
    }
    if account.view.credential_state == AccountCredentialState::Degraded {
        return Err(PolicyVerdict::RetryableUnavailable);
    }
    Ok(account.view.account_generation)
}

fn effective_mode(
    inputs: &PolicyInputs<'_>,
    rule: &ToolRuleView,
    grant_ceiling: Option<ToolRuleMode>,
) -> ToolRuleMode {
    let mut mode =
        rule_mode(inputs, rule).strictest(inputs.attachment.view.workspace_manager_ceiling);
    if let Some(ceiling) = inputs.connector.view.org_hard_ceiling {
        mode = mode.strictest(ceiling);
    }
    if let Some(ceiling) = grant_ceiling {
        mode = mode.strictest(ceiling);
    }
    mode
}

/// Pin the caller's live generations to the evaluated policy.
pub(crate) fn evaluate_tool_call(
    inputs: &PolicyInputs<'_>,
    membership_generation: i64,
    attachment_generation: Option<i64>,
) -> PolicyVerdict {
    // Gate 1: belonging and grants.
    let attachment = &inputs.attachment.view;
    if attachment.state == AttachmentState::Detached
        || inputs.connector.view.state == ConnectorState::Removed
        || (inputs.attachment.personal_owner().is_some() && !inputs.personal_owner_active)
    {
        return PolicyVerdict::NotPermitted;
    }
    let Some(grant_ceiling) = subject_ceiling(inputs) else {
        return PolicyVerdict::NotPermitted;
    };
    // Gate 2: enabled attachment and an exact tool reviewed at its revision.
    if attachment.state != AttachmentState::Enabled
        || inputs.connector.view.state != ConnectorState::Registered
    {
        return PolicyVerdict::UnknownTool;
    }
    let Some(descriptor) = inputs.connector.view.tools.find(inputs.tool) else {
        return PolicyVerdict::UnknownTool;
    };
    let Some(rule) = inputs
        .rule
        .filter(|rule| rule.reviewed_tool_schema_revision == i64::from(descriptor.schema_revision))
    else {
        return PolicyVerdict::Denied;
    };
    // Gate 3: account health.
    let account_generation = match account_gate(inputs, &descriptor.required_scopes) {
        Ok(generation) => generation,
        Err(verdict) => return verdict,
    };
    let mode = effective_mode(inputs, rule, grant_ceiling);
    let revisions = AdmissionRevisions {
        workspace_policy_revision: attachment.workspace_policy_revision,
        catalog_revision: inputs.connector.view.catalog_revision,
        tool_schema_revision: i64::from(descriptor.schema_revision),
        attachment_revision: attachment.attachment_revision,
        account_generation,
        membership_generation,
        attachment_generation,
    };
    match mode {
        ToolRuleMode::Allow => PolicyVerdict::Allow { revisions },
        // Gate 5: the F-35 approver pin. `auto_decide` never reaches v1 rows;
        // were it read, it escalates to a human ask.
        ToolRuleMode::Ask | ToolRuleMode::AutoDecide => PolicyVerdict::Ask {
            revisions,
            required_approver: inputs.attachment.personal_owner().cloned(),
        },
        ToolRuleMode::Deny => PolicyVerdict::Denied,
    }
}

#[cfg(test)]
#[path = "policy_evaluator_test.rs"]
mod tests;
