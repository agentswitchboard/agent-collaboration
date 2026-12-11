//! Workspace attachments, grants and standing policy (E3, E5, E8; C1, D12,
//! D15). A workspace sees nothing until a Workspace Manager attaches a
//! connector; a personal integration is enabled by the Manager for one member,
//! and only that member binds their own account or loosens its default. Every
//! change is a CAS on the attachment's revisions with its history row.
//! Standing-rule proposals live in `governance_proposals`.
use super::caller_standing::active_member_generation;
use super::catalog_rows::{read_account, read_connector};
use super::control_plane::{Committed, McpControlPlane};
use super::workspace_policy_rows::{
    AttachmentRow, PermissionChange, plan_attachment_change, plan_insert_attachment,
    plan_permission_event, plan_put_grant, read_attachment, read_enabled_personal_attachments,
    read_grants, read_rules, read_workspace_attachments,
};
use crate::workspace_governance_store::workspace_access::holds_workspace_permission;
use central_link_protocol::mcp_control_plane_rpc::{
    AccountOwnership, AttachmentBinding, AttachmentBindingRequest, AttachmentView, ConnectorScope,
    McpPersonRefusal, McpPersonReply, SubjectGrantView, WorkspaceAttachmentPolicy,
};
use central_storage::{GuardedStatement, StoreFailure};
use fleet_runtime_ports::CentralStore;
use workspace_ids::{PersonId, WorkspaceId};
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::{
    AccountAccessState, AttachmentAlias, AttachmentLoadingMode, AttachmentState,
    AttachmentSubjectPolicy, ConnectorAuthMode, GrantCeilingMode, GrantState, GrantSubjectKind,
    McpAccountId, McpAttachmentId, McpConnectorId, PermissionChangeKind, ToolRuleMode,
};
use workspace_model::workspace_membership::WorkspacePermission;

fn refused(reason: McpPersonRefusal) -> McpPersonReply {
    McpPersonReply::Refused { reason }
}

/// One new attachment.
pub struct AttachRequest {
    pub workspace: WorkspaceId,
    pub connector: McpConnectorId,
    pub binding: AttachmentBindingRequest,
    pub alias: AttachmentAlias,
    pub ceiling: ToolRuleMode,
    pub subject_policy: AttachmentSubjectPolicy,
    pub loading_mode: AttachmentLoadingMode,
}

impl<Host: CentralStore> McpControlPlane<'_, Host> {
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

    pub(super) async fn is_member(
        &self,
        person: &PersonId,
        workspace: &WorkspaceId,
    ) -> Result<bool, StoreFailure> {
        Ok(
            active_member_generation(self.host, self.organization, workspace, person)
                .await?
                .is_some(),
        )
    }

    /// Commit an attachment change with its history row and answer `answer`;
    /// `Raced` is stale. `None` answers with the changed attachment.
    #[expect(
        clippy::too_many_arguments,
        reason = "one change names its row, its move, its history and its answer"
    )]
    pub(super) async fn change_attachment(
        &self,
        read: &AttachmentRow,
        next: AttachmentView,
        actor: Option<&PersonId>,
        kind: PermissionChangeKind,
        extra: Vec<GuardedStatement>,
        answer: Option<McpPersonReply>,
        now: Timestamp,
    ) -> Result<McpPersonReply, StoreFailure> {
        let mut statements = vec![plan_attachment_change(read, &next, now)?];
        statements.extend(extra);
        statements.push(plan_permission_event(
            &PermissionChange {
                id: &self.mint()?,
                attachment: read,
                actor,
                kind,
                new_policy_revision: next.workspace_policy_revision,
                diff: serde_json::json!({ "before": read.view, "after": next }),
            },
            now,
        )?);
        let answer = answer.unwrap_or(McpPersonReply::Attachment { attachment: next });
        self.stage_person_answer(&answer)?;
        if self.commit(statements, false).await? == Committed::Raced {
            return Ok(refused(McpPersonRefusal::StaleRevision));
        }
        Ok(answer)
    }

    pub async fn attach_connector(
        &self,
        person: &PersonId,
        request: AttachRequest,
        now: Timestamp,
    ) -> Result<McpPersonReply, StoreFailure> {
        let Some(connector) = read_connector(self.host, &request.connector).await? else {
            return Ok(refused(McpPersonRefusal::NotFound));
        };
        if !request.ceiling.is_v1() {
            return Ok(refused(McpPersonRefusal::ModeNotAvailable));
        }
        // C1 / R2: a private connector attaches only to its own workspace and
        // a personal one only by its owner; everything else needs a Manager.
        let permitted = match connector.scope() {
            ConnectorScope::Org {} => self.manages(person, &request.workspace).await?,
            ConnectorScope::WorkspacePrivate { workspace_id } => {
                workspace_id == &request.workspace
                    && self.manages(person, &request.workspace).await?
            }
            ConnectorScope::Personal { owner_person_id } => {
                owner_person_id == person && self.is_member(person, &request.workspace).await?
            }
        };
        if !permitted {
            return Ok(refused(McpPersonRefusal::NotPermitted));
        }
        let (binding, state) = match request.binding {
            AttachmentBindingRequest::NoAuth {} => {
                if connector.view.auth_mode != ConnectorAuthMode::NoAuth {
                    return Ok(refused(McpPersonRefusal::InvalidBinding));
                }
                (AttachmentBinding::NoAuth {}, AttachmentState::Enabled)
            }
            AttachmentBindingRequest::OrgShared { account_id } => {
                let fits = read_account(self.host, &account_id)
                    .await?
                    .is_some_and(|account| {
                        account.view.connector_id == request.connector
                            && account.view.ownership == AccountOwnership::OrgShared {}
                            && account.view.access_state == AccountAccessState::Connected
                    });
                if !fits
                    || !matches!(
                        connector.scope(),
                        ConnectorScope::Org {} | ConnectorScope::WorkspacePrivate { .. }
                    )
                {
                    return Ok(refused(McpPersonRefusal::InvalidBinding));
                }
                (
                    AttachmentBinding::OrgShared { account_id },
                    AttachmentState::Enabled,
                )
            }
            AttachmentBindingRequest::PersonalOwnerOnly { owner_person_id } => {
                if connector.view.auth_mode == ConnectorAuthMode::NoAuth
                    || !self.is_member(&owner_person_id, &request.workspace).await?
                {
                    return Ok(refused(McpPersonRefusal::InvalidBinding));
                }
                // Enabled for the owner, paused until the owner binds an account.
                (
                    AttachmentBinding::PersonalOwnerOnly {
                        owner_person_id,
                        account_id: None,
                        owner_personal_default: ToolRuleMode::Ask,
                    },
                    AttachmentState::Paused,
                )
            }
        };
        let row = AttachmentRow {
            view: AttachmentView {
                attachment_id: self.mint()?,
                workspace_id: request.workspace,
                connector_id: request.connector,
                binding,
                workspace_manager_ceiling: request.ceiling,
                subject_policy: request.subject_policy,
                alias: request.alias,
                loading_mode: request.loading_mode,
                state,
                attachment_revision: 1,
                workspace_policy_revision: 1,
            },
            attached_by: person.clone(),
            created_at: now,
        };
        let event = plan_permission_event(
            &PermissionChange {
                id: &self.mint()?,
                attachment: &row,
                actor: Some(person),
                kind: PermissionChangeKind::Attach,
                new_policy_revision: 1,
                diff: serde_json::json!({ "after": row.view }),
            },
            now,
        )?;
        let answer = McpPersonReply::Attachment {
            attachment: row.view.clone(),
        };
        self.stage_person_answer(&answer)?;
        if self
            .commit(vec![plan_insert_attachment(&row)?, event], false)
            .await?
            == Committed::Raced
        {
            return Ok(refused(McpPersonRefusal::Conflict));
        }
        Ok(answer)
    }

    /// D12: only the personal owner binds their own connected account.
    pub async fn bind_personal_account(
        &self,
        person: &PersonId,
        attachment: &McpAttachmentId,
        account: &McpAccountId,
        now: Timestamp,
    ) -> Result<McpPersonReply, StoreFailure> {
        let Some(read) = read_attachment(self.host, attachment).await? else {
            return Ok(refused(McpPersonRefusal::NotFound));
        };
        let AttachmentBinding::PersonalOwnerOnly {
            owner_person_id,
            owner_personal_default,
            ..
        } = &read.view.binding
        else {
            return Ok(refused(McpPersonRefusal::InvalidBinding));
        };
        if owner_person_id != person {
            return Ok(refused(McpPersonRefusal::NotPermitted));
        }
        let fits = read_account(self.host, account).await?.is_some_and(|row| {
            row.owner() == Some(person)
                && row.view.connector_id == read.view.connector_id
                && row.view.access_state == AccountAccessState::Connected
        });
        if !fits || read.view.state == AttachmentState::Detached {
            return Ok(refused(McpPersonRefusal::InvalidBinding));
        }
        let next = AttachmentView {
            binding: AttachmentBinding::PersonalOwnerOnly {
                owner_person_id: owner_person_id.clone(),
                account_id: Some(account.clone()),
                owner_personal_default: *owner_personal_default,
            },
            state: AttachmentState::Enabled,
            attachment_revision: read.view.attachment_revision + 1,
            workspace_policy_revision: read.view.workspace_policy_revision + 1,
            ..read.view.clone()
        };
        self.change_attachment(
            &read,
            next,
            Some(person),
            PermissionChangeKind::BindAccount,
            Vec::new(),
            None,
            now,
        )
        .await
    }

    /// D12: the Manager's hard ceiling for the attachment.
    pub async fn set_attachment_ceiling(
        &self,
        person: &PersonId,
        attachment: &McpAttachmentId,
        ceiling: ToolRuleMode,
        now: Timestamp,
    ) -> Result<McpPersonReply, StoreFailure> {
        let Some(read) = read_attachment(self.host, attachment).await? else {
            return Ok(refused(McpPersonRefusal::NotFound));
        };
        if !self.manages(person, &read.view.workspace_id).await? {
            return Ok(refused(McpPersonRefusal::NotPermitted));
        }
        if !ceiling.is_v1() {
            return Ok(refused(McpPersonRefusal::ModeNotAvailable));
        }
        let next = AttachmentView {
            workspace_manager_ceiling: ceiling,
            workspace_policy_revision: read.view.workspace_policy_revision + 1,
            ..read.view.clone()
        };
        self.change_attachment(
            &read,
            next,
            Some(person),
            PermissionChangeKind::CeilingUpdated,
            Vec::new(),
            None,
            now,
        )
        .await
    }

    /// D12: only the personal owner sets (and so loosens) their default; it
    /// still answers to the Manager's ceiling at every call.
    pub async fn set_owner_personal_default(
        &self,
        person: &PersonId,
        attachment: &McpAttachmentId,
        mode: ToolRuleMode,
        now: Timestamp,
    ) -> Result<McpPersonReply, StoreFailure> {
        let Some(read) = read_attachment(self.host, attachment).await? else {
            return Ok(refused(McpPersonRefusal::NotFound));
        };
        let AttachmentBinding::PersonalOwnerOnly {
            owner_person_id,
            account_id,
            ..
        } = &read.view.binding
        else {
            return Ok(refused(McpPersonRefusal::InvalidBinding));
        };
        if owner_person_id != person {
            return Ok(refused(McpPersonRefusal::NotPermitted));
        }
        if !mode.is_v1() {
            return Ok(refused(McpPersonRefusal::ModeNotAvailable));
        }
        let next = AttachmentView {
            binding: AttachmentBinding::PersonalOwnerOnly {
                owner_person_id: owner_person_id.clone(),
                account_id: account_id.clone(),
                owner_personal_default: mode,
            },
            workspace_policy_revision: read.view.workspace_policy_revision + 1,
            ..read.view.clone()
        };
        self.change_attachment(
            &read,
            next,
            Some(person),
            PermissionChangeKind::OwnerDefaultUpdated,
            Vec::new(),
            None,
            now,
        )
        .await
    }

    /// Pause, resume, detach or re-attach. A Manager may for any attachment;
    /// a personal owner for their own.
    pub async fn set_attachment_state(
        &self,
        person: &PersonId,
        attachment: &McpAttachmentId,
        state: AttachmentState,
        now: Timestamp,
    ) -> Result<McpPersonReply, StoreFailure> {
        let Some(read) = read_attachment(self.host, attachment).await? else {
            return Ok(refused(McpPersonRefusal::NotFound));
        };
        let permitted = read.personal_owner() == Some(person)
            || self.manages(person, &read.view.workspace_id).await?;
        if !permitted {
            return Ok(refused(McpPersonRefusal::NotPermitted));
        }
        let unbound = matches!(
            &read.view.binding,
            AttachmentBinding::PersonalOwnerOnly {
                account_id: None,
                ..
            }
        );
        if read.view.state == state || (state == AttachmentState::Enabled && unbound) {
            return Ok(refused(McpPersonRefusal::InvalidRequest));
        }
        let kind = match state {
            AttachmentState::Enabled => PermissionChangeKind::Resume,
            AttachmentState::Paused => PermissionChangeKind::Pause,
            AttachmentState::Detached => PermissionChangeKind::Detach,
        };
        let next = AttachmentView {
            state,
            attachment_revision: read.view.attachment_revision + 1,
            ..read.view.clone()
        };
        self.change_attachment(&read, next, Some(person), kind, Vec::new(), None, now)
            .await
    }

    /// D15: set one subject's narrowing grant. Grants only narrow: their
    /// ceilings are `inherit`, `ask` or `deny`, and a bot needs one to be
    /// admitted at all.
    #[expect(clippy::too_many_arguments, reason = "one grant names every field")]
    pub async fn set_subject_grant(
        &self,
        person: &PersonId,
        attachment: &McpAttachmentId,
        subject_kind: GrantSubjectKind,
        subject_id: &str,
        ceiling: GrantCeilingMode,
        state: GrantState,
        now: Timestamp,
    ) -> Result<McpPersonReply, StoreFailure> {
        let Some(read) = read_attachment(self.host, attachment).await? else {
            return Ok(refused(McpPersonRefusal::NotFound));
        };
        if !self.manages(person, &read.view.workspace_id).await? {
            return Ok(refused(McpPersonRefusal::NotPermitted));
        }
        let well_formed = match subject_kind {
            GrantSubjectKind::Machine => subject_id.parse::<workspace_ids::MachineId>().is_ok(),
            GrantSubjectKind::WorkspaceBot => {
                subject_id.parse::<workspace_ids::WorkspaceBotId>().is_ok()
            }
            GrantSubjectKind::Person => subject_id.parse::<PersonId>().is_ok(),
        };
        if !well_formed {
            return Ok(refused(McpPersonRefusal::InvalidRequest));
        }
        let grant = SubjectGrantView {
            grant_id: self.mint()?,
            attachment_id: attachment.clone(),
            subject_kind,
            subject_id: subject_id.to_owned(),
            ceiling,
            state,
        };
        let next = AttachmentView {
            workspace_policy_revision: read.view.workspace_policy_revision + 1,
            ..read.view.clone()
        };
        let put = plan_put_grant(
            &grant.grant_id,
            &read.view.workspace_id,
            &grant,
            person,
            now,
        )?;
        self.change_attachment(
            &read,
            next,
            Some(person),
            PermissionChangeKind::GrantUpdated,
            vec![put],
            Some(McpPersonReply::SubjectGrant { grant }),
            now,
        )
        .await
    }

    pub async fn read_workspace_mcp(
        &self,
        person: &PersonId,
        workspace: &WorkspaceId,
    ) -> Result<McpPersonReply, StoreFailure> {
        if !self.is_member(person, workspace).await? {
            return Ok(refused(McpPersonRefusal::NotPermitted));
        }
        let mut attachments = Vec::new();
        for attachment in read_workspace_attachments(self.host, workspace).await? {
            let grants = read_grants(self.host, &attachment.view.attachment_id).await?;
            let rules = read_rules(self.host, &attachment.view.attachment_id).await?;
            attachments.push(WorkspaceAttachmentPolicy {
                attachment: attachment.view,
                grants,
                rules,
            });
        }
        Ok(McpPersonReply::WorkspaceMcp { attachments })
    }
}

/// D12: the statements that pause every enabled personal attachment `owner`
/// holds in `workspace`, written in the batch that removes the owner or that
/// the owner leaves with. Guarded like any attachment change.
pub(crate) async fn plan_owner_left_autopause(
    host: &impl CentralStore,
    workspace: &WorkspaceId,
    owner: &PersonId,
    mint: &mut impl FnMut() -> Result<
        workspace_model::mcp_control_plane::McpPermissionEventId,
        StoreFailure,
    >,
    now: Timestamp,
) -> Result<Vec<GuardedStatement>, StoreFailure> {
    let mut statements = Vec::new();
    for read in read_enabled_personal_attachments(host, workspace, owner).await? {
        let next = AttachmentView {
            state: AttachmentState::Paused,
            attachment_revision: read.view.attachment_revision + 1,
            ..read.view.clone()
        };
        statements.push(plan_attachment_change(&read, &next, now)?);
        statements.push(plan_permission_event(
            &PermissionChange {
                id: &mint()?,
                attachment: &read,
                actor: None,
                kind: PermissionChangeKind::OwnerLeftAutopaused,
                new_policy_revision: next.workspace_policy_revision,
                diff: serde_json::json!({ "owner": owner, "state": "paused" }),
            },
            now,
        )?);
    }
    Ok(statements)
}
