//! `workspace_mcp_attachments` (E3), `workspace_mcp_subject_grants`,
//! `workspace_tool_rules` (E5) and `permission_change_events`. An attachment
//! change is a CAS on its two revisions, so every grant, rule and history row
//! written beside it commits only against the attachment that was read.
use super::sql_columns::{
    StoredRow, decode_all, decode_one, integer_value, json_value, optional_text_value, text_value,
    time_value,
};
use central_link_protocol::mcp_control_plane_rpc::{
    AttachmentBinding, AttachmentView, SubjectGrantView, ToolRuleSetting, ToolRuleView,
};
use central_storage::{GuardedStatement, Statement, StoreFailure};
use fleet_runtime_ports::CentralStore;
use fleet_runtime_ports::guarded_statements::exact;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_ids::{PersonId, WorkspaceId};
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::{
    AttachmentBindingKind, AttachmentLoadingMode, AttachmentState, AttachmentSubjectPolicy,
    GrantCeilingMode, GrantState, GrantSubjectKind, McpAttachmentId, McpPermissionEventId,
    McpSubjectGrantId, McpToolName, McpToolRuleId, PermissionActorKind, PermissionChangeKind,
    RuleOverrideSource, ToolRuleMode,
};

/// One stored attachment.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AttachmentRow {
    pub view: AttachmentView,
    pub attached_by: PersonId,
    pub created_at: Timestamp,
}

impl AttachmentRow {
    /// The personal owner, for a `personal_owner_only` attachment (D12).
    pub fn personal_owner(&self) -> Option<&PersonId> {
        match &self.view.binding {
            AttachmentBinding::PersonalOwnerOnly {
                owner_person_id, ..
            } => Some(owner_person_id),
            AttachmentBinding::NoAuth {} | AttachmentBinding::OrgShared { .. } => None,
        }
    }

    pub fn account(&self) -> Option<&workspace_model::mcp_control_plane::McpAccountId> {
        match &self.view.binding {
            AttachmentBinding::NoAuth {} => None,
            AttachmentBinding::OrgShared { account_id } => Some(account_id),
            AttachmentBinding::PersonalOwnerOnly { account_id, .. } => account_id.as_ref(),
        }
    }
}

fn decode_attachment(row: &StoredRow<'_>) -> Result<AttachmentRow, StoreFailure> {
    let binding = match (
        row.code("binding_kind", AttachmentBindingKind::from_stored)?,
        row.optional_parsed("account_id")?,
        row.optional_parsed::<PersonId>("owner_person_id")?,
        row.optional_code("owner_personal_default", ToolRuleMode::from_stored)?,
    ) {
        (AttachmentBindingKind::NoAuth, None, None, None) => AttachmentBinding::NoAuth {},
        (AttachmentBindingKind::OrgShared, Some(account_id), None, None) => {
            AttachmentBinding::OrgShared { account_id }
        }
        (
            AttachmentBindingKind::PersonalOwnerOnly,
            account_id,
            Some(owner_person_id),
            Some(mode),
        ) if mode.is_v1() => AttachmentBinding::PersonalOwnerOnly {
            owner_person_id,
            account_id,
            owner_personal_default: mode,
        },
        _ => return Err(corrupt("workspace_mcp_attachments.binding_kind")),
    };
    let ceiling = row.code("workspace_manager_ceiling", ToolRuleMode::from_stored)?;
    if !ceiling.is_v1() {
        return Err(corrupt(
            "workspace_mcp_attachments.workspace_manager_ceiling",
        ));
    }
    Ok(AttachmentRow {
        view: AttachmentView {
            attachment_id: row.parsed("attachment_id")?,
            workspace_id: row.parsed("workspace_id")?,
            connector_id: row.parsed("connector_id")?,
            binding,
            workspace_manager_ceiling: ceiling,
            subject_policy: row.code("subject_policy", AttachmentSubjectPolicy::from_stored)?,
            alias: row.validated("attachment_alias")?,
            loading_mode: row.code("loading_mode", AttachmentLoadingMode::from_stored)?,
            state: row.code("state", AttachmentState::from_stored)?,
            attachment_revision: row.counter("attachment_revision")?,
            workspace_policy_revision: row.counter("workspace_policy_revision")?,
        },
        attached_by: row.parsed("attached_by_person_id")?,
        created_at: row.time("created_at")?,
    })
}

macro_rules! select_attachments {
    ($filter:literal) => {
        concat!(
            "SELECT attachment_id,workspace_id,connector_id,account_id,binding_kind,owner_person_id,workspace_manager_ceiling,owner_personal_default,subject_policy,attachment_alias,loading_mode,state,attachment_revision,workspace_policy_revision,attached_by_person_id,created_at,updated_at FROM workspace_mcp_attachments",
            $filter
        )
    };
}

pub(crate) async fn read_attachment(
    host: &impl CentralStore,
    attachment: &McpAttachmentId,
) -> Result<Option<AttachmentRow>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: select_attachments!(" WHERE attachment_id=?"),
            args: vec![text_value(attachment)],
        })
        .await?;
    decode_one(&rows, "workspace_mcp_attachments", decode_attachment)
}

/// Every attachment of one workspace, detached ones included, in alias order.
pub(crate) async fn read_workspace_attachments(
    host: &impl CentralStore,
    workspace: &WorkspaceId,
) -> Result<Vec<AttachmentRow>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: select_attachments!(" WHERE workspace_id=? ORDER BY attachment_alias"),
            args: vec![text_value(workspace)],
        })
        .await?;
    decode_all(&rows, "workspace_mcp_attachments", decode_attachment)
}

/// The enabled personal attachments `owner` holds in `workspace`.
pub(crate) async fn read_enabled_personal_attachments(
    host: &impl CentralStore,
    workspace: &WorkspaceId,
    owner: &PersonId,
) -> Result<Vec<AttachmentRow>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: select_attachments!(
                " WHERE workspace_id=? AND owner_person_id=? AND binding_kind='personal_owner_only' AND state='enabled' ORDER BY attachment_id"
            ),
            args: vec![text_value(workspace), text_value(owner)],
        })
        .await?;
    decode_all(&rows, "workspace_mcp_attachments", decode_attachment)
}

fn binding_columns(
    binding: &AttachmentBinding,
) -> (
    AttachmentBindingKind,
    Option<&workspace_model::mcp_control_plane::McpAccountId>,
    Option<&PersonId>,
    Option<ToolRuleMode>,
) {
    match binding {
        AttachmentBinding::NoAuth {} => (AttachmentBindingKind::NoAuth, None, None, None),
        AttachmentBinding::OrgShared { account_id } => (
            AttachmentBindingKind::OrgShared,
            Some(account_id),
            None,
            None,
        ),
        AttachmentBinding::PersonalOwnerOnly {
            owner_person_id,
            account_id,
            owner_personal_default,
        } => (
            AttachmentBindingKind::PersonalOwnerOnly,
            account_id.as_ref(),
            Some(owner_person_id),
            Some(*owner_personal_default),
        ),
    }
}

pub(crate) fn plan_insert_attachment(
    row: &AttachmentRow,
) -> Result<GuardedStatement, StoreFailure> {
    let view = &row.view;
    let (kind, account, owner, owner_default) = binding_columns(&view.binding);
    Ok(exact(
        "INSERT INTO workspace_mcp_attachments(attachment_id,workspace_id,connector_id,account_id,binding_kind,owner_person_id,workspace_manager_ceiling,owner_personal_default,subject_policy,attachment_alias,loading_mode,state,attachment_revision,workspace_policy_revision,attached_by_person_id,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        vec![
            text_value(&view.attachment_id),
            text_value(&view.workspace_id),
            text_value(&view.connector_id),
            optional_text_value(account),
            text_value(kind.as_stored()),
            optional_text_value(owner),
            text_value(view.workspace_manager_ceiling.as_stored()),
            optional_text_value(owner_default.map(ToolRuleMode::as_stored)),
            text_value(view.subject_policy.as_stored()),
            text_value(&view.alias),
            text_value(view.loading_mode.as_stored()),
            text_value(view.state.as_stored()),
            integer_value(
                view.attachment_revision,
                "workspace_mcp_attachments.attachment_revision",
            )?,
            integer_value(
                view.workspace_policy_revision,
                "workspace_mcp_attachments.workspace_policy_revision",
            )?,
            text_value(&row.attached_by),
            time_value(row.created_at),
            time_value(row.created_at),
        ],
    ))
}

/// Write `next` over `read` exactly when both revisions are still the ones
/// read: the CAS every attachment, grant and rule change rides on.
pub(crate) fn plan_attachment_change(
    read: &AttachmentRow,
    next: &AttachmentView,
    now: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    let (kind, account, owner, owner_default) = binding_columns(&next.binding);
    Ok(exact(
        "UPDATE workspace_mcp_attachments SET account_id=?,binding_kind=?,owner_person_id=?,workspace_manager_ceiling=?,owner_personal_default=?,subject_policy=?,loading_mode=?,state=?,attachment_revision=?,workspace_policy_revision=?,updated_at=? WHERE attachment_id=? AND attachment_revision=? AND workspace_policy_revision=?",
        vec![
            optional_text_value(account),
            text_value(kind.as_stored()),
            optional_text_value(owner),
            text_value(next.workspace_manager_ceiling.as_stored()),
            optional_text_value(owner_default.map(ToolRuleMode::as_stored)),
            text_value(next.subject_policy.as_stored()),
            text_value(next.loading_mode.as_stored()),
            text_value(next.state.as_stored()),
            integer_value(
                next.attachment_revision,
                "workspace_mcp_attachments.attachment_revision",
            )?,
            integer_value(
                next.workspace_policy_revision,
                "workspace_mcp_attachments.workspace_policy_revision",
            )?,
            time_value(now),
            text_value(&read.view.attachment_id),
            integer_value(
                read.view.attachment_revision,
                "workspace_mcp_attachments.attachment_revision",
            )?,
            integer_value(
                read.view.workspace_policy_revision,
                "workspace_mcp_attachments.workspace_policy_revision",
            )?,
        ],
    ))
}

/// Whether `subject_id` is a well-formed id of a `kind` subject. The one
/// check for a grant request and for every stored grant read.
pub(crate) fn is_subject_id(kind: GrantSubjectKind, subject_id: &str) -> bool {
    match kind {
        GrantSubjectKind::Machine => subject_id.parse::<workspace_ids::MachineId>().is_ok(),
        GrantSubjectKind::WorkspaceBot => {
            subject_id.parse::<workspace_ids::WorkspaceBotId>().is_ok()
        }
        GrantSubjectKind::Person => subject_id.parse::<PersonId>().is_ok(),
    }
}

/// A standing rule Central may store and apply: an explicit mode is a v1
/// mode (never the reserved `auto_decide`), and its review names a real
/// schema revision (revisions start at 1). Checked on every stored rule read,
/// every stored proposal change read, and again before a confirm writes.
pub(crate) fn is_valid_rule(rule: &ToolRuleView) -> bool {
    let mode_ok = match &rule.setting {
        ToolRuleSetting::Inherit {} => true,
        ToolRuleSetting::Explicit { mode } => mode.is_v1(),
    };
    mode_ok && rule.reviewed_tool_schema_revision >= 1
}

fn decode_grant(row: &StoredRow<'_>) -> Result<SubjectGrantView, StoreFailure> {
    let subject_kind = row.code("subject_kind", GrantSubjectKind::from_stored)?;
    let subject_id = row.text("subject_id")?;
    if !is_subject_id(subject_kind, subject_id) {
        return Err(corrupt("workspace_mcp_subject_grants.subject_id"));
    }
    Ok(SubjectGrantView {
        grant_id: row.parsed("grant_id")?,
        attachment_id: row.parsed("attachment_id")?,
        subject_kind,
        subject_id: subject_id.to_owned(),
        ceiling: row.code("ceiling_mode", GrantCeilingMode::from_stored)?,
        state: row.code("state", GrantState::from_stored)?,
    })
}

pub(crate) async fn read_grants(
    host: &impl CentralStore,
    attachment: &McpAttachmentId,
) -> Result<Vec<SubjectGrantView>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: "SELECT grant_id,attachment_id,subject_kind,subject_id,ceiling_mode,state FROM workspace_mcp_subject_grants WHERE attachment_id=? ORDER BY subject_kind,subject_id",
            args: vec![text_value(attachment)],
        })
        .await?;
    decode_all(&rows, "workspace_mcp_subject_grants", decode_grant)
}

/// Insert or replace the one grant for this attachment and subject.
pub(crate) fn plan_put_grant(
    id: &McpSubjectGrantId,
    workspace: &WorkspaceId,
    grant: &SubjectGrantView,
    granted_by: &PersonId,
    now: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    Ok(exact(
        "INSERT INTO workspace_mcp_subject_grants(grant_id,workspace_id,attachment_id,subject_kind,subject_id,ceiling_mode,granted_by_person_id,state,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?) ON CONFLICT(attachment_id,subject_kind,subject_id) DO UPDATE SET ceiling_mode=excluded.ceiling_mode,granted_by_person_id=excluded.granted_by_person_id,state=excluded.state,updated_at=excluded.updated_at",
        vec![
            text_value(id),
            text_value(workspace),
            text_value(&grant.attachment_id),
            text_value(grant.subject_kind.as_stored()),
            text_value(&grant.subject_id),
            text_value(grant.ceiling.as_stored()),
            text_value(granted_by),
            text_value(grant.state.as_stored()),
            time_value(now),
            time_value(now),
        ],
    ))
}

fn decode_rule(row: &StoredRow<'_>) -> Result<ToolRuleView, StoreFailure> {
    let setting = match (
        row.code("override_source", RuleOverrideSource::from_stored)?,
        row.optional_code("explicit_mode", ToolRuleMode::from_stored)?,
    ) {
        (RuleOverrideSource::Inherit, None) => ToolRuleSetting::Inherit {},
        (RuleOverrideSource::Explicit, Some(mode)) if mode.is_v1() => {
            ToolRuleSetting::Explicit { mode }
        }
        _ => return Err(corrupt("workspace_tool_rules.override_source")),
    };
    let rule = ToolRuleView {
        tool_name: row.validated("tool_name")?,
        setting,
        reviewed_tool_schema_revision: row.counter("reviewed_tool_schema_revision")?,
    };
    if !is_valid_rule(&rule) {
        return Err(corrupt(
            "workspace_tool_rules.reviewed_tool_schema_revision",
        ));
    }
    Ok(rule)
}

pub(crate) async fn read_rules(
    host: &impl CentralStore,
    attachment: &McpAttachmentId,
) -> Result<Vec<ToolRuleView>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: "SELECT tool_name,override_source,explicit_mode,reviewed_tool_schema_revision FROM workspace_tool_rules WHERE attachment_id=? ORDER BY tool_name",
            args: vec![text_value(attachment)],
        })
        .await?;
    decode_all(&rows, "workspace_tool_rules", decode_rule)
}

/// The rule for exactly one tool on one attachment.
pub(crate) async fn read_rule(
    host: &impl CentralStore,
    attachment: &McpAttachmentId,
    tool: &McpToolName,
) -> Result<Option<ToolRuleView>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: "SELECT tool_name,override_source,explicit_mode,reviewed_tool_schema_revision FROM workspace_tool_rules WHERE attachment_id=? AND tool_name=?",
            args: vec![text_value(attachment), text_value(tool)],
        })
        .await?;
    decode_one(&rows, "workspace_tool_rules", decode_rule)
}

pub(crate) fn plan_put_rule(
    id: &McpToolRuleId,
    workspace: &WorkspaceId,
    attachment: &McpAttachmentId,
    rule: &ToolRuleView,
    updated_by: &PersonId,
    now: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    let (source, mode) = match &rule.setting {
        ToolRuleSetting::Inherit {} => (RuleOverrideSource::Inherit, None),
        ToolRuleSetting::Explicit { mode } => (RuleOverrideSource::Explicit, Some(*mode)),
    };
    Ok(exact(
        "INSERT INTO workspace_tool_rules(rule_id,workspace_id,attachment_id,tool_name,override_source,explicit_mode,reviewed_tool_schema_revision,updated_by_person_id,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?) ON CONFLICT(attachment_id,tool_name) DO UPDATE SET override_source=excluded.override_source,explicit_mode=excluded.explicit_mode,reviewed_tool_schema_revision=excluded.reviewed_tool_schema_revision,updated_by_person_id=excluded.updated_by_person_id,updated_at=excluded.updated_at",
        vec![
            text_value(id),
            text_value(workspace),
            text_value(attachment),
            text_value(&rule.tool_name),
            text_value(source.as_stored()),
            optional_text_value(mode.map(ToolRuleMode::as_stored)),
            integer_value(
                rule.reviewed_tool_schema_revision,
                "workspace_tool_rules.reviewed_tool_schema_revision",
            )?,
            text_value(updated_by),
            time_value(now),
            time_value(now),
        ],
    ))
}

/// One appended permission change, written in the change's own batch.
pub(crate) struct PermissionChange<'change> {
    pub id: &'change McpPermissionEventId,
    pub attachment: &'change AttachmentRow,
    /// The person who made the change, or `None` for Central itself.
    pub actor: Option<&'change PersonId>,
    pub kind: PermissionChangeKind,
    pub new_policy_revision: i64,
    pub diff: serde_json::Value,
}

pub(crate) fn plan_permission_event(
    change: &PermissionChange<'_>,
    now: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    let actor_kind = if change.actor.is_some() {
        PermissionActorKind::Person
    } else {
        PermissionActorKind::System
    };
    Ok(exact(
        "INSERT INTO permission_change_events(event_id,workspace_id,attachment_id,actor_kind,actor_person_id,event_kind,prior_policy_revision,new_policy_revision,diff_json,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)",
        vec![
            text_value(change.id),
            text_value(&change.attachment.view.workspace_id),
            text_value(&change.attachment.view.attachment_id),
            text_value(actor_kind.as_stored()),
            optional_text_value(change.actor),
            text_value(change.kind.as_stored()),
            integer_value(
                change.attachment.view.workspace_policy_revision,
                "permission_change_events.prior_policy_revision",
            )?,
            integer_value(
                change.new_policy_revision,
                "permission_change_events.new_policy_revision",
            )?,
            json_value(&change.diff, "permission_change_events.diff_json")?,
            time_value(now),
            time_value(now),
        ],
    ))
}

/// The permission history of one attachment, oldest first: `(kind, actor)`.
#[cfg(test)]
pub(crate) async fn read_permission_history(
    host: &impl CentralStore,
    attachment: &McpAttachmentId,
) -> Result<Vec<(PermissionChangeKind, Option<PersonId>)>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: "SELECT event_kind,actor_person_id FROM permission_change_events WHERE attachment_id=? ORDER BY event_id",
            args: vec![text_value(attachment)],
        })
        .await?;
    decode_all(&rows, "permission_change_events", |row| {
        Ok((
            row.code("event_kind", PermissionChangeKind::from_stored)?,
            row.optional_parsed("actor_person_id")?,
        ))
    })
}
