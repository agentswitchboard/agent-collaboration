//! `ListTools` and `EvaluateAndStart` (R2–R5, D13): resolve `<alias>__<tool>`,
//! run the E21 gates on live rows, and either refuse, arm directly (allow), or
//! raise one System 2 approval with its pending operation in one batch (ask).
//! A Router's envelope `operation_key` and a stock client's pending identical
//! call both coalesce onto the one existing operation; the same key with any
//! other intent is `OperationConflict`.
use super::caller_standing::{CallerStanding, VerifiedMcpCaller, read_caller_standing};
use super::catalog_rows::{ConnectorRow, read_account, read_connector};
use super::control_plane::{Committed, McpControlPlane, plan_due_entry};
use super::intent_digest::CanonicalIntent;
use super::operation_rows::{
    AuditEntry, OperationRow, plan_audit, plan_insert_operation, read_operation,
    read_operation_by_key, read_pending_stock_operation,
};
use super::policy_evaluator::{
    AdmissionRevisions, PolicyInputs, PolicyVerdict, evaluate_tool_call,
};
use super::tool_approval_rows::{ToolApprovalRow, read_tool_approval};
use super::tool_approval_writes::plan_insert_tool_approval;
use super::tool_arming::{armed_dispatch, poll_token_hash, settled_reply};
use super::workspace_policy_rows::{
    AttachmentRow, read_grants, read_rule, read_workspace_attachments,
};
use crate::mcp_control_plane::caller_standing::active_member_generation;
use central_link_protocol::mcp_control_plane_rpc::{
    ExposedTool, McpPortalRefusal, McpPortalReply, McpToolApprovalCard,
};
use central_storage::{GuardedStatement, StoreFailure};
use fleet_engine::DueKind;
use fleet_runtime_ports::CentralStore;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_ids::RequestId;
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::{
    AttachmentState, EXPOSED_TOOL_SEPARATOR, McpAuditActorKind, McpAuditOutcome, McpToolApprovalId,
    McpToolName, OperationKeySource,
};
use workspace_rules::mcp_operation_machine::{
    McpOperationEvent, McpOperationMachine, McpOperationStatus,
};
use workspace_rules::mcp_tool_approval_machine::McpToolApprovalStatus;

/// A retry of a known operation either joins it, or finds it already over.
enum Rejoined {
    Joined(McpPortalReply),
    Ended(McpPortalReply),
}

/// initiative/D163 gives a person one hour to answer a connected tool's approval request.
pub const MCP_APPROVAL_PENDING_TTL_MS: i64 = 60 * 60 * 1000;
/// How long an operation's key and bounded result are kept.
pub const MCP_OPERATION_RETENTION_MS: i64 = 24 * 60 * 60 * 1000;

fn refused(reason: McpPortalRefusal) -> McpPortalReply {
    McpPortalReply::Refused { reason }
}

/// What one `EvaluateAndStart` answered, and the card it raised, if any, for
/// the host to push to exactly the people who may see it (F-35).
#[derive(Clone, Debug, PartialEq)]
pub struct StartedToolCall {
    pub reply: McpPortalReply,
    pub raised: Option<McpToolApprovalCard>,
}

/// Everything one assessment of one tool read.
pub(crate) struct Assessed {
    pub attachment: AttachmentRow,
    pub connector: ConnectorRow,
    pub tool: McpToolName,
    pub verdict: PolicyVerdict,
    pub pinned_hosts: Vec<workspace_model::mcp_control_plane::PinnedHost>,
}

fn verdict_refusal(verdict: &PolicyVerdict) -> Option<McpPortalRefusal> {
    match verdict {
        PolicyVerdict::NotPermitted => Some(McpPortalRefusal::NotPermitted),
        PolicyVerdict::UnknownTool => Some(McpPortalRefusal::UnknownTool),
        PolicyVerdict::Denied => Some(McpPortalRefusal::Denied),
        PolicyVerdict::AccountUnavailable => Some(McpPortalRefusal::AccountUnavailable),
        PolicyVerdict::RetryableUnavailable => Some(McpPortalRefusal::RetryableUnavailable),
        PolicyVerdict::Allow { .. } | PolicyVerdict::Ask { .. } => None,
    }
}

impl<Host: CentralStore> McpControlPlane<'_, Host> {
    /// Run the E21 gates for one tool on one attachment, on rows read now.
    pub(crate) async fn assess(
        &self,
        standing: &CallerStanding,
        attachment: AttachmentRow,
        tool: McpToolName,
    ) -> Result<Option<Assessed>, StoreFailure> {
        let Some(connector) = read_connector(self.host, &attachment.view.connector_id).await?
        else {
            return Ok(None);
        };
        let account = match attachment.account() {
            Some(account) => read_account(self.host, account).await?,
            None => None,
        };
        let grants = read_grants(self.host, &attachment.view.attachment_id).await?;
        let rule = read_rule(self.host, &attachment.view.attachment_id, &tool).await?;
        let personal_owner_active = match attachment.personal_owner() {
            Some(owner) => active_member_generation(
                self.host,
                self.organization,
                &attachment.view.workspace_id,
                owner,
            )
            .await?
            .is_some(),
            None => true,
        };
        let verdict = evaluate_tool_call(
            &PolicyInputs {
                subject: &standing.subject,
                attachment: &attachment,
                grants: &grants,
                connector: &connector,
                account: account.as_ref(),
                rule: rule.as_ref(),
                tool: &tool,
                personal_owner_active,
            },
            standing.generation,
            standing.attachment_generation,
        );
        let pinned_hosts = account
            .map(|account| account.view.pinned_hosts)
            .unwrap_or_default();
        Ok(Some(Assessed {
            attachment,
            connector,
            tool,
            verdict,
            pinned_hosts,
        }))
    }

    /// The tools this caller may call now, each as `<alias>__<tool>`.
    pub async fn list_tools(
        &self,
        caller: &VerifiedMcpCaller,
    ) -> Result<McpPortalReply, StoreFailure> {
        let Some(standing) = read_caller_standing(self.host, self.organization, caller).await?
        else {
            return Ok(refused(McpPortalRefusal::NotPermitted));
        };
        let mut tools = Vec::new();
        for attachment in read_workspace_attachments(self.host, &caller.workspace).await? {
            if attachment.view.state != AttachmentState::Enabled {
                continue;
            }
            let Some(connector) = read_connector(self.host, &attachment.view.connector_id).await?
            else {
                continue;
            };
            for descriptor in connector.view.tools.tools() {
                let Some(assessed) = self
                    .assess(&standing, attachment.clone(), descriptor.tool_name.clone())
                    .await?
                else {
                    continue;
                };
                if matches!(
                    assessed.verdict,
                    PolicyVerdict::Allow { .. }
                        | PolicyVerdict::Ask { .. }
                        | PolicyVerdict::AccountUnavailable
                        | PolicyVerdict::RetryableUnavailable
                ) {
                    tools.push(ExposedTool {
                        exposed_name: attachment
                            .view
                            .alias
                            .exposed_tool_name(&descriptor.tool_name),
                        attachment_id: attachment.view.attachment_id.clone(),
                        tool_name: descriptor.tool_name.clone(),
                        input_schema: descriptor.input_schema.clone(),
                        loading_mode: attachment.view.loading_mode,
                    });
                }
            }
        }
        Ok(McpPortalReply::Tools { tools })
    }

    /// Evaluate one call and start, coalesce or refuse its operation.
    pub async fn evaluate_and_start(
        &self,
        caller: &VerifiedMcpCaller,
        exposed_tool_name: &str,
        arguments: serde_json::Value,
        operation_key: Option<RequestId>,
        now: Timestamp,
    ) -> Result<StartedToolCall, StoreFailure> {
        let unraised = |reply| {
            Ok(StartedToolCall {
                reply,
                raised: None,
            })
        };
        let Some(standing) = read_caller_standing(self.host, self.organization, caller).await?
        else {
            return unraised(refused(McpPortalRefusal::NotPermitted));
        };
        let Some((alias, tool)) = exposed_tool_name.split_once(EXPOSED_TOOL_SEPARATOR) else {
            return unraised(refused(McpPortalRefusal::UnknownTool));
        };
        let (Ok(tool), Some(attachment)) = (
            McpToolName::try_from(tool),
            read_workspace_attachments(self.host, &caller.workspace)
                .await?
                .into_iter()
                .find(|attachment| attachment.view.alias.as_str() == alias),
        ) else {
            return unraised(refused(McpPortalRefusal::UnknownTool));
        };
        let Some(assessed) = self.assess(&standing, attachment, tool).await? else {
            return unraised(refused(McpPortalRefusal::UnknownTool));
        };
        if let Some(reason) = verdict_refusal(&assessed.verdict) {
            return unraised(refused(reason));
        }
        let account_generation = match &assessed.verdict {
            PolicyVerdict::Allow { revisions } | PolicyVerdict::Ask { revisions, .. } => {
                revisions.account_generation
            }
            PolicyVerdict::NotPermitted
            | PolicyVerdict::UnknownTool
            | PolicyVerdict::Denied
            | PolicyVerdict::AccountUnavailable
            | PolicyVerdict::RetryableUnavailable => {
                return unraised(refused(McpPortalRefusal::Denied));
            }
        };
        let digest = CanonicalIntent {
            workspace_id: &caller.workspace,
            attachment_id: &assessed.attachment.view.attachment_id,
            account_id: assessed.attachment.account(),
            account_generation,
            connector_url: &assessed.connector.view.endpoint_url,
            tool_name: &assessed.tool,
            canonical_arguments: &arguments,
            backend_kind: assessed.connector.view.backend_kind,
        }
        .digest()?;
        let principal = caller.principal();
        let authority = caller.workspace.to_string();
        let existing = match &operation_key {
            Some(key) => {
                read_operation_by_key(self.host, &authority, &principal, key.as_str()).await?
            }
            None => {
                read_pending_stock_operation(
                    self.host,
                    &caller.workspace,
                    &principal,
                    &assessed.attachment.view.attachment_id,
                    &digest,
                )
                .await?
            }
        };
        if let Some(existing) = existing {
            if existing.intent_digest != digest {
                return unraised(refused(McpPortalRefusal::OperationConflict));
            }
            match self.rejoin(existing, now).await? {
                Rejoined::Joined(reply) => return unraised(reply),
                // A keyed call names one operation for good: it answers as
                // that operation ended.
                Rejoined::Ended(reply) if operation_key.is_some() => return unraised(reply),
                // D13: a stock call joins only a still-eligible approval; the
                // one that just ended can never be reused, so this call is fresh.
                Rejoined::Ended(_) => {}
            }
        }
        let (key_source, item) = match operation_key {
            Some(key) => (OperationKeySource::Envelope, key.to_string()),
            None => (OperationKeySource::Stock, self.mint::<String>()?),
        };
        let operation = OperationRow {
            id: self.mint()?,
            workspace: caller.workspace.clone(),
            authority,
            principal,
            item,
            key_source,
            attachment: assessed.attachment.view.attachment_id.clone(),
            account: assessed.attachment.account().cloned(),
            account_generation,
            tool_name: assessed.tool.clone(),
            intent_digest: digest,
            canonical_arguments: Some(arguments),
            result: None,
            backend: assessed.connector.view.backend_kind,
            status: McpOperationStatus::Ready,
            approval: None,
            revision: 1,
            poll_token_hash: None,
            expires_at: now + chrono::Duration::milliseconds(MCP_OPERATION_RETENTION_MS),
            created_at: now,
        };
        match assessed.verdict.clone() {
            PolicyVerdict::Allow { revisions } => {
                self.arm_allowed(caller, &revisions, operation, &assessed, now)
                    .await
            }
            PolicyVerdict::Ask {
                revisions,
                required_approver,
            } => {
                self.raise_approval(
                    operation,
                    &assessed,
                    &standing,
                    caller,
                    revisions,
                    required_approver,
                    now,
                )
                .await
            }
            PolicyVerdict::NotPermitted
            | PolicyVerdict::UnknownTool
            | PolicyVerdict::Denied
            | PolicyVerdict::AccountUnavailable
            | PolicyVerdict::RetryableUnavailable => unraised(refused(McpPortalRefusal::Denied)),
        }
    }

    /// An identical retry joins a pending approval before expiry or an unused
    /// approval before its consume deadline (D13). Close overdue approvals
    /// here even if the sweep has yet to run.
    async fn rejoin(
        &self,
        existing: OperationRow,
        now: Timestamp,
    ) -> Result<Rejoined, StoreFailure> {
        let McpOperationStatus::Pending { approval } = &existing.status else {
            return Ok(Rejoined::Ended(settled_reply(&existing)));
        };
        let approval = read_tool_approval(self.host, approval)
            .await?
            .ok_or_else(|| corrupt("mcp_operations.approval_id"))?;
        let eligible = matches!(
            approval.status,
            McpToolApprovalStatus::Pending { .. }
                | McpToolApprovalStatus::ApprovedUnconsumed { .. }
        ) && !approval.is_due(now);
        if !eligible {
            if approval.is_due(now) {
                self.expire_tool_approval(&approval, now).await?;
            } else {
                self.close_operation(&approval, now).await?;
            }
            let reply = self.reread(&existing.id).await?;
            // Another turn moved it first and it is still waiting: answer
            // retryable rather than open a second pending call beside it.
            if matches!(reply, McpPortalReply::Refused { .. })
                && read_operation(self.host, &existing.id)
                    .await?
                    .is_some_and(|row| matches!(row.status, McpOperationStatus::Pending { .. }))
            {
                return Ok(Rejoined::Joined(refused(
                    McpPortalRefusal::RetryableUnavailable,
                )));
            }
            return Ok(Rejoined::Ended(reply));
        }
        let poll_deadline = approval.poll_deadline();
        let token = self.mint_poll_token()?;
        let rotated = rotate_poll_token(&existing, &token, now)?;
        if self.commit(vec![rotated]).await? == Committed::Raced {
            return Ok(Rejoined::Joined(refused(
                McpPortalRefusal::OperationConflict,
            )));
        }
        Ok(Rejoined::Joined(McpPortalReply::Pending {
            operation_id: existing.id,
            approval_id: approval.id,
            central_poll_token: token,
            expires_at: poll_deadline,
        }))
    }

    /// A poll token Vault seals into its poll capability: two minted UUIDv7s'
    /// randomness, stored only as its SHA-256.
    pub(crate) fn mint_poll_token(&self) -> Result<String, StoreFailure> {
        Ok(format!(
            "{}.{}",
            self.mint::<String>()?,
            self.mint::<String>()?
        ))
    }

    async fn arm_allowed(
        &self,
        caller: &VerifiedMcpCaller,
        revisions: &AdmissionRevisions,
        operation: OperationRow,
        assessed: &Assessed,
        now: Timestamp,
    ) -> Result<StartedToolCall, StoreFailure> {
        let lease = self.mint()?;
        let Ok((status, _)) = McpOperationMachine::apply(
            &operation.status,
            McpOperationEvent::Arm {
                lease,
                now_ms: now.timestamp_millis(),
            },
        ) else {
            return Err(fleet_runtime_ports::workspace_decode_error::corrupt(
                "mcp_operations.state_kind",
            ));
        };
        let armed = OperationRow {
            status,
            ..operation
        };
        let writes = fleet_engine::DueWritePlan::from(vec![plan_insert_operation(&armed, now)?]);
        if self
            .commit_arming(
                caller,
                revisions,
                (&assessed.connector, &assessed.attachment),
                &armed,
                writes,
                now,
            )
            .await?
            == Committed::Raced
        {
            let existing =
                read_operation_by_key(self.host, &armed.authority, &armed.principal, &armed.item)
                    .await?;
            let reason = if existing.is_some() {
                McpPortalRefusal::OperationConflict
            } else {
                McpPortalRefusal::StaleAdmission
            };
            return Ok(StartedToolCall {
                reply: refused(reason),
                raised: None,
            });
        }
        Ok(StartedToolCall {
            reply: McpPortalReply::Armed {
                dispatch: Box::new(armed_dispatch(
                    self.organization,
                    &armed,
                    &assessed.connector,
                    assessed.pinned_hosts.clone(),
                )?),
            },
            raised: None,
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the raise binds every pin it read"
    )]
    async fn raise_approval(
        &self,
        operation: OperationRow,
        assessed: &Assessed,
        standing: &CallerStanding,
        caller: &VerifiedMcpCaller,
        revisions: AdmissionRevisions,
        required_approver: Option<workspace_ids::PersonId>,
        now: Timestamp,
    ) -> Result<StartedToolCall, StoreFailure> {
        let approval_id: McpToolApprovalId = self.mint()?;
        let token = self.mint_poll_token()?;
        let approval = ToolApprovalRow::pending(
            approval_id.clone(),
            caller.workspace.clone(),
            standing.requester.clone(),
            caller.provenance(),
            operation.id.clone(),
            (
                assessed.attachment.view.attachment_id.clone(),
                assessed.attachment.view.alias.clone(),
            ),
            (operation.account.clone(), operation.account_generation),
            (operation.tool_name.clone(), operation.intent_digest.clone()),
            revisions,
            required_approver,
            now,
            now + chrono::Duration::milliseconds(MCP_APPROVAL_PENDING_TTL_MS),
        );
        let poll_deadline = approval.poll_deadline();
        let pending = OperationRow {
            status: McpOperationStatus::Pending {
                approval: approval_id.clone(),
            },
            approval: Some(approval_id.clone()),
            poll_token_hash: Some(poll_token_hash(&token)),
            ..operation
        };
        let [envelope, details] = plan_insert_tool_approval(&approval)?;
        let mut statements = fleet_engine::DueWritePlan::from(vec![
            envelope,
            plan_insert_operation(&pending, now)?,
            details,
        ]);
        statements.append(plan_due_entry(
            DueKind::McpToolApproval,
            approval_id.as_str(),
            approval.due_at_ms(),
            now,
        )?);
        statements.push(self.audit(
            &pending,
            McpAuditActorKind::Caller,
            None,
            &assessed.attachment,
            McpAuditOutcome::Pending,
            now,
        )?);
        if self.commit_tool_approval(statements).await? == Committed::Raced {
            return Ok(StartedToolCall {
                reply: refused(McpPortalRefusal::OperationConflict),
                raised: None,
            });
        }
        Ok(StartedToolCall {
            reply: McpPortalReply::Pending {
                operation_id: pending.id.clone(),
                approval_id,
                central_poll_token: token,
                expires_at: poll_deadline,
            },
            raised: Some(approval.card()),
        })
    }

    /// The operation's due projection: its armed deadline, or none.
    pub(crate) fn operation_due(
        &self,
        operation: &OperationRow,
        now: Timestamp,
    ) -> Result<fleet_engine::DueWritePlan, StoreFailure> {
        let due = match &operation.status {
            McpOperationStatus::Armed {
                armed_deadline_ms, ..
            } => Some(*armed_deadline_ms),
            McpOperationStatus::Ready
            | McpOperationStatus::Pending { .. }
            | McpOperationStatus::Completed { .. }
            | McpOperationStatus::Ambiguous { .. }
            | McpOperationStatus::NotDispatched { .. }
            | McpOperationStatus::ResultExpired => None,
        };
        plan_due_entry(DueKind::McpOperation, operation.id.as_str(), due, now)
    }

    pub(crate) fn audit(
        &self,
        operation: &OperationRow,
        actor_kind: McpAuditActorKind,
        actor_id: Option<String>,
        attachment: &AttachmentRow,
        outcome: McpAuditOutcome,
        now: Timestamp,
    ) -> Result<GuardedStatement, StoreFailure> {
        let capability = attachment
            .view
            .alias
            .exposed_tool_name(&operation.tool_name);
        plan_audit(
            &AuditEntry {
                id: &self.mint()?,
                operation,
                actor_kind,
                actor_id,
                capability_ref: &capability,
                outcome,
            },
            now,
        )
    }
}

/// Replace a pending operation's poll token hash, CAS on its revision.
fn rotate_poll_token(
    operation: &OperationRow,
    token: &str,
    now: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    Ok(fleet_runtime_ports::guarded_statements::exact(
        "UPDATE mcp_operations SET poll_token_hash=?,revision=revision+1,updated_at=? WHERE operation_id=? AND revision=? AND state_kind='pending'",
        vec![
            super::sql_columns::text_value(poll_token_hash(token)),
            super::sql_columns::time_value(now),
            super::sql_columns::text_value(&operation.id),
            super::sql_columns::integer_value(operation.revision, "mcp_operations.revision")?,
        ],
    ))
}
