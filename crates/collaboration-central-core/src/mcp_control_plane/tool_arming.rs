//! `PollDecision` and the approval's end (R4, D14): an approved call is
//! consumed and its operation armed in ONE SQLite transaction, conditioned in
//! SQL on the admission revision tuple and the caller's live standing (the
//! session-liveness fence), so a replay, a lost race, a revoked session or a
//! moved revision arms nothing. Settling lives in `tool_settlement`.
use super::caller_standing::{
    McpCallerIdentity, VerifiedMcpCaller, live_router_run, read_caller_standing,
};
use super::catalog_rows::ConnectorRow;
use super::control_plane::{Committed, McpControlPlane, plan_due_entry};
use super::intent_digest::CanonicalIntent;
use super::operation_rows::{OperationRow, plan_operation_change, read_operation};
use super::policy_evaluator::{AdmissionRevisions, PolicyVerdict};
use super::sql_columns::{integer_value, text_value};
use super::tool_approval_rows::{ToolApprovalRow, read_tool_approval};
use super::tool_approval_writes::plan_tool_approval_change;
use super::workspace_policy_rows::{AttachmentRow, read_attachment};
use central_link_protocol::mcp_control_plane_rpc::{
    ArmedDispatch, McpCallerProvenance, McpPortalRefusal, McpPortalReply,
};
use central_storage::{GuardedStatement, StoreFailure};
use fleet_engine::DueKind;
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::CentralStore;
use fleet_runtime_ports::guarded_statements::exact;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sha2::{Digest, Sha256};
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::{
    McpAuditActorKind, McpAuditOutcome, McpDispatchLeaseId, McpNotDispatchedReason, McpOperationId,
    PinnedHost,
};
use workspace_rules::mcp_operation_machine::{
    McpOperationEvent, McpOperationMachine, McpOperationStatus,
};
use workspace_rules::mcp_tool_approval_machine::{
    McpToolApprovalEvent, McpToolApprovalMachine, McpToolApprovalOutcomeError,
    McpToolApprovalRefusal, McpToolApprovalStatus,
};

macro_rules! session_guard {
    ($run:expr) => {
        concat!(
            "UPDATE login_machine_allowances SET updated_at=updated_at
             WHERE machine_id=? AND workspace_id=? AND state='active' AND allowance_generation=?
               AND EXISTS (
                 SELECT 1 FROM actor_machine_sessions s
                 INDEXED BY sqlite_autoindex_actor_machine_sessions_1
                 JOIN login_machine_approvals e
                 INDEXED BY sqlite_autoindex_login_machine_approvals_1
                   ON e.approval_id=s.current_enrollment_id
                  AND e.machine_id=s.current_machine_id AND e.state='enrolled'
                 WHERE s.central_session_id=? AND s.current_machine_id=? AND s.workspace_id=?
                   AND s.session_state='active' AND s.attachment_generation=?",
            $run,
            ")"
        )
    };
}
#[cfg(test)]
pub(super) use session_guard;

fn refused(reason: McpPortalRefusal) -> McpPortalReply {
    McpPortalReply::Refused { reason }
}

/// The stored hash of a poll token.
pub(crate) fn poll_token_hash(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}

/// The answer for an operation already past waiting.
pub(crate) fn settled_reply(operation: &OperationRow) -> McpPortalReply {
    match &operation.status {
        McpOperationStatus::Completed { .. } => McpPortalReply::Completed {
            operation_id: operation.id.clone(),
            result_json: operation.result.clone().unwrap_or(serde_json::Value::Null),
        },
        McpOperationStatus::Ambiguous { .. } => McpPortalReply::Ambiguous {
            operation_id: operation.id.clone(),
        },
        McpOperationStatus::NotDispatched { reason } => McpPortalReply::NotDispatched {
            operation_id: operation.id.clone(),
            reason: *reason,
        },
        // Armed: the one dispatch is in flight; a retry never arms again.
        McpOperationStatus::Ready
        | McpOperationStatus::Pending { .. }
        | McpOperationStatus::Armed { .. }
        | McpOperationStatus::ResultExpired => refused(McpPortalRefusal::AlreadyConsumed),
    }
}

/// The canonical payload Vault dispatches; it recomputes the digest from it.
pub(crate) fn armed_dispatch(
    organization: &OrganizationId,
    operation: &OperationRow,
    connector: &ConnectorRow,
    allowed_hosts: Vec<PinnedHost>,
) -> Result<ArmedDispatch, StoreFailure> {
    let McpOperationStatus::Armed {
        lease,
        armed_deadline_ms,
    } = &operation.status
    else {
        return Err(corrupt("mcp_operations.state_kind"));
    };
    Ok(ArmedDispatch {
        org_id: organization.clone(),
        workspace_id: operation.workspace.clone(),
        operation_id: operation.id.clone(),
        dispatch_lease_id: lease.clone(),
        armed_deadline: chrono::DateTime::from_timestamp_millis(*armed_deadline_ms)
            .ok_or_else(|| corrupt("mcp_operations.armed_deadline_ms"))?,
        attachment_id: operation.attachment.clone(),
        account_id: operation.account.clone(),
        account_generation: operation.account_generation,
        connector_url: connector.view.endpoint_url.clone(),
        tool_name: operation.tool_name.clone(),
        canonical_arguments: operation
            .canonical_arguments
            .clone()
            .ok_or_else(|| corrupt("mcp_operations.canonical_invocation_json"))?,
        backend_kind: operation.backend,
        intent_digest: operation.intent_digest.clone(),
        allowed_hosts,
    })
}

fn not_dispatched_reason(status: &McpToolApprovalStatus) -> Option<McpNotDispatchedReason> {
    match status {
        McpToolApprovalStatus::Declined { .. } => Some(McpNotDispatchedReason::Declined),
        McpToolApprovalStatus::Withdrawn => Some(McpNotDispatchedReason::Withdrawn),
        McpToolApprovalStatus::Expired => Some(McpNotDispatchedReason::Expired),
        McpToolApprovalStatus::Superseded => Some(McpNotDispatchedReason::Superseded),
        McpToolApprovalStatus::Pending { .. }
        | McpToolApprovalStatus::ApprovedUnconsumed { .. }
        | McpToolApprovalStatus::Consumed { .. } => None,
    }
}

/// The verified caller an approval was raised for, rebuilt from its pins.
fn approval_caller(approval: &ToolApprovalRow) -> VerifiedMcpCaller {
    let identity = match &approval.caller {
        McpCallerProvenance::MachineSession {
            central_session_id,
            machine_id,
            router_run_id,
        } => McpCallerIdentity::MachineSession {
            central_session_id: central_session_id.clone(),
            machine_id: machine_id.clone(),
            router_run_id: router_run_id.clone(),
        },
        McpCallerProvenance::PersonOauth { person_id } => McpCallerIdentity::Person {
            person_id: person_id.clone(),
        },
        McpCallerProvenance::WorkspaceBot { bot_id } => McpCallerIdentity::WorkspaceBot {
            bot_id: bot_id.clone(),
        },
    };
    VerifiedMcpCaller {
        workspace: approval.workspace.clone(),
        identity,
    }
}

impl<Host: CentralStore> McpControlPlane<'_, Host> {
    /// Answer one poll for a pending operation, arming it once approved.
    pub async fn poll_decision(
        &self,
        operation_id: &McpOperationId,
        central_poll_token: &str,
        now: Timestamp,
    ) -> Result<McpPortalReply, StoreFailure> {
        let Some(operation) = read_operation(self.host, operation_id).await? else {
            return Ok(refused(McpPortalRefusal::OperationNotFound));
        };
        if operation.poll_token_hash.as_deref()
            != Some(poll_token_hash(central_poll_token).as_str())
        {
            return Ok(refused(McpPortalRefusal::WrongToken));
        }
        let McpOperationStatus::Pending { approval } = &operation.status else {
            return Ok(settled_reply(&operation));
        };
        let Some(approval) = read_tool_approval(self.host, approval).await? else {
            return Err(corrupt("mcp_operations.approval_id"));
        };
        if approval.is_due(now) {
            self.expire_tool_approval(&approval, now).await?;
            return self.reread(operation_id).await;
        }
        match &approval.status {
            McpToolApprovalStatus::Pending { .. } => Ok(McpPortalReply::Pending {
                operation_id: operation.id.clone(),
                approval_id: approval.id.clone(),
                central_poll_token: central_poll_token.to_owned(),
                expires_at: approval.poll_deadline(),
            }),
            McpToolApprovalStatus::ApprovedUnconsumed { .. } => {
                self.consume_and_arm(operation, approval, now).await
            }
            McpToolApprovalStatus::Consumed { .. } => {
                Ok(refused(McpPortalRefusal::AlreadyConsumed))
            }
            McpToolApprovalStatus::Declined { .. }
            | McpToolApprovalStatus::Withdrawn
            | McpToolApprovalStatus::Expired
            | McpToolApprovalStatus::Superseded => {
                self.close_operation(&approval, now).await?;
                self.reread(operation_id).await
            }
        }
    }

    pub(super) async fn reread(
        &self,
        operation: &McpOperationId,
    ) -> Result<McpPortalReply, StoreFailure> {
        Ok(read_operation(self.host, operation)
            .await?
            .map_or(refused(McpPortalRefusal::OperationNotFound), |row| {
                settled_reply(&row)
            }))
    }

    /// ONE transaction: System 2 `approved -> consumed` and E6 `pending ->
    /// armed`, guarded on the admission tuple and the caller's live standing.
    async fn consume_and_arm(
        &self,
        operation: OperationRow,
        approval: ToolApprovalRow,
        now: Timestamp,
    ) -> Result<McpPortalReply, StoreFailure> {
        // The live fence: the caller still belongs (session active, machine
        // allowance standing, member active, bot active) right now.
        let caller = approval_caller(&approval);
        let Some(standing) = read_caller_standing(self.host, self.organization, &caller).await?
        else {
            return Ok(refused(McpPortalRefusal::StaleAdmission));
        };
        if standing
            .requester
            .as_ref()
            .map(|r| (&r.person, r.org_revision, r.person_revision))
            != approval
                .requester
                .as_ref()
                .map(|r| (&r.person, r.org_revision, r.person_revision))
        {
            return Ok(refused(McpPortalRefusal::StaleAdmission));
        }
        let Some(attachment) = read_attachment(self.host, &operation.attachment).await? else {
            return Ok(refused(McpPortalRefusal::StaleAdmission));
        };
        let Some(assessed) = self
            .assess(&standing, attachment, operation.tool_name.clone())
            .await?
        else {
            return Ok(refused(McpPortalRefusal::StaleAdmission));
        };
        let revisions = match &assessed.verdict {
            PolicyVerdict::Allow { revisions } | PolicyVerdict::Ask { revisions, .. } => *revisions,
            PolicyVerdict::NotPermitted
            | PolicyVerdict::UnknownTool
            | PolicyVerdict::Denied
            | PolicyVerdict::AccountUnavailable
            | PolicyVerdict::RetryableUnavailable => {
                return Ok(refused(McpPortalRefusal::StaleAdmission));
            }
        };
        if revisions != approval.revisions {
            return Ok(refused(McpPortalRefusal::StaleAdmission));
        }
        // The stored intent still hashes to what the human approved.
        let arguments = operation
            .canonical_arguments
            .as_ref()
            .ok_or_else(|| corrupt("mcp_operations.canonical_invocation_json"))?;
        let digest = CanonicalIntent {
            workspace_id: &operation.workspace,
            attachment_id: &operation.attachment,
            account_id: operation.account.as_ref(),
            account_generation: operation.account_generation,
            connector_url: &assessed.connector.view.endpoint_url,
            tool_name: &operation.tool_name,
            canonical_arguments: arguments,
            backend_kind: operation.backend,
        }
        .digest()?;
        if digest != approval.intent_digest || digest != operation.intent_digest {
            return Ok(refused(McpPortalRefusal::StaleAdmission));
        }
        let lease: McpDispatchLeaseId = self.mint()?;
        let now_ms = now.timestamp_millis();
        let consumed = match McpToolApprovalMachine::apply(
            &approval.status,
            McpToolApprovalEvent::Consume {
                lease: lease.clone(),
                now_ms,
            },
        ) {
            Ok((status, _)) => approval.moved_to(status, now),
            Err(McpToolApprovalOutcomeError::Refused(McpToolApprovalRefusal::AlreadyConsumed)) => {
                return Ok(refused(McpPortalRefusal::AlreadyConsumed));
            }
            Err(_) => return Ok(refused(McpPortalRefusal::StaleAdmission)),
        };
        let Ok((armed_status, _)) =
            McpOperationMachine::apply(&operation.status, McpOperationEvent::Arm { lease, now_ms })
        else {
            return Ok(refused(McpPortalRefusal::AlreadyConsumed));
        };
        let armed = OperationRow {
            status: armed_status,
            ..operation.clone()
        };
        let mut statements =
            fleet_engine::DueWritePlan::from(Vec::from(plan_tool_approval_change(&consumed, now)?));
        statements.push(plan_operation_change(&operation, &armed.status, None, now)?);
        statements.append(plan_due_entry(
            DueKind::McpToolApproval,
            approval.id.as_str(),
            None,
            now,
        )?);
        match self
            .commit_arming(
                &caller,
                &approval.revisions,
                (&assessed.connector, &assessed.attachment),
                &armed,
                statements,
                now,
            )
            .await?
        {
            Committed::Applied => Ok(McpPortalReply::Armed {
                dispatch: Box::new(armed_dispatch(
                    self.organization,
                    &armed,
                    &assessed.connector,
                    assessed.pinned_hosts,
                )?),
            }),
            // Another poller consumed it, or a revision or the session moved
            // between the read and the commit: nothing armed.
            Committed::Raced => Ok(match read_tool_approval(self.host, &approval.id).await? {
                Some(row) if matches!(row.status, McpToolApprovalStatus::Consumed { .. }) => {
                    refused(McpPortalRefusal::AlreadyConsumed)
                }
                _ => refused(McpPortalRefusal::StaleAdmission),
            }),
        }
    }

    /// Both direct and approved dispatches commit the same admission checks,
    /// operation writes, due projection and audit in one transaction.
    pub(super) async fn commit_arming(
        &self,
        caller: &VerifiedMcpCaller,
        revisions: &AdmissionRevisions,
        (connector, attachment): (&ConnectorRow, &AttachmentRow),
        armed: &OperationRow,
        writes: fleet_engine::DueWritePlan,
        now: Timestamp,
    ) -> Result<Committed, StoreFailure> {
        let mut statements = fleet_engine::DueWritePlan::from(
            self.admission_guards(caller, revisions, connector, armed)?,
        );
        statements.append(writes);
        statements.append(self.operation_due(armed, now)?);
        let actor = if armed.approval.is_some() {
            McpAuditActorKind::System
        } else {
            McpAuditActorKind::Caller
        };
        statements.push(self.audit(armed, actor, None, attachment, McpAuditOutcome::Armed, now)?);
        if armed.approval.is_some() {
            self.commit_tool_approval(statements).await
        } else {
            self.commit(statements).await
        }
    }

    /// No-op guards that fail the arming batch unless every admission
    /// revision and the caller's live standing are still exactly as checked.
    fn admission_guards(
        &self,
        caller: &VerifiedMcpCaller,
        revisions: &AdmissionRevisions,
        connector: &ConnectorRow,
        operation: &OperationRow,
    ) -> Result<Vec<GuardedStatement>, StoreFailure> {
        let mut guards = vec![
            exact(
                "UPDATE workspace_mcp_attachments SET updated_at=updated_at WHERE attachment_id=? AND state='enabled' AND attachment_revision=? AND workspace_policy_revision=?",
                vec![
                    text_value(&operation.attachment),
                    integer_value(revisions.attachment_revision, "attachment_revision")?,
                    integer_value(
                        revisions.workspace_policy_revision,
                        "workspace_policy_revision",
                    )?,
                ],
            ),
            exact(
                "UPDATE mcp_connector_catalog SET updated_at=updated_at WHERE connector_id=? AND state='registered' AND catalog_revision=?",
                vec![
                    text_value(&connector.view.connector_id),
                    integer_value(revisions.catalog_revision, "catalog_revision")?,
                ],
            ),
        ];
        if let Some(account) = &operation.account {
            guards.push(exact(
                "UPDATE mcp_connected_accounts SET updated_at=updated_at WHERE account_id=? AND access_state='connected' AND account_generation=?",
                vec![
                    text_value(account),
                    integer_value(revisions.account_generation, "account_generation")?,
                ],
            ));
        }
        guards.push(match &caller.identity {
            McpCallerIdentity::Person { person_id } => exact(
                "UPDATE workspace_members SET updated_at=updated_at
                 WHERE workspace_id=? AND person_id=? AND state='active'
                   AND membership_generation=?",
                vec![
                    text_value(&caller.workspace),
                    text_value(person_id),
                    integer_value(revisions.membership_generation, "membership_generation")?,
                ],
            ),
            McpCallerIdentity::MachineSession {
                central_session_id,
                machine_id,
                router_run_id,
            } => {
                let generation = revisions
                    .attachment_generation
                    .filter(|generation| *generation >= 1)
                    .ok_or_else(|| corrupt("admission_revisions.attachment_generation"))?;
                let mut args = vec![
                    text_value(machine_id),
                    text_value(&caller.workspace),
                    integer_value(revisions.membership_generation, "allowance_generation")?,
                    text_value(central_session_id),
                    text_value(machine_id),
                    text_value(&caller.workspace),
                    integer_value(generation, "attachment_generation")?,
                ];
                let sql = if let Some(run) = router_run_id {
                    args.extend([text_value(run), text_value(self.organization.as_str())]);
                    session_guard!(live_router_run!())
                } else {
                    session_guard!("")
                };
                exact(sql, args)
            }
            McpCallerIdentity::WorkspaceBot { bot_id } => exact(
                "UPDATE actor_workspace_bots SET updated_at=updated_at
                 WHERE bot_id=? AND workspace_id=? AND bot_state='active'",
                vec![text_value(bot_id), text_value(&caller.workspace)],
            ),
        });
        Ok(guards)
    }

    /// The pending or approved-unconsumed expiry: the approval ends expired
    /// and its operation closes not-dispatched in the same batch.
    pub(crate) async fn expire_tool_approval(
        &self,
        approval: &ToolApprovalRow,
        now: Timestamp,
    ) -> Result<bool, StoreFailure> {
        let Ok((status, _)) = McpToolApprovalMachine::apply(
            &approval.status,
            McpToolApprovalEvent::Expire {
                now_ms: now.timestamp_millis(),
            },
        ) else {
            return Ok(false);
        };
        let expired = approval.moved_to(status, now);
        self.end_approval(approval, expired, McpAuditActorKind::System, None, now)
            .await
    }

    /// Close the operation of an approval that already ended.
    pub(super) async fn close_operation(
        &self,
        approval: &ToolApprovalRow,
        now: Timestamp,
    ) -> Result<(), StoreFailure> {
        let Some(reason) = not_dispatched_reason(&approval.status) else {
            return Ok(());
        };
        let Some(operation) = read_operation(self.host, &approval.operation).await? else {
            return Err(corrupt("mcp_tool_approval_details.operation_id"));
        };
        let Ok((closed, _)) = McpOperationMachine::apply(
            &operation.status,
            McpOperationEvent::CloseNotDispatched { reason },
        ) else {
            return Ok(());
        };
        let statements = vec![plan_operation_change(&operation, &closed, None, now)?];
        self.commit(statements).await.map(|_| ())
    }

    /// Write an approval's end (decline, expiry) with its operation's close,
    /// the due entry's removal and the audit row, in one batch.
    pub(crate) async fn end_approval(
        &self,
        read: &ToolApprovalRow,
        ended: ToolApprovalRow,
        actor_kind: McpAuditActorKind,
        actor: Option<String>,
        now: Timestamp,
    ) -> Result<bool, StoreFailure> {
        let Some(operation) = read_operation(self.host, &read.operation).await? else {
            return Err(corrupt("mcp_tool_approval_details.operation_id"));
        };
        let Some(attachment) = read_attachment(self.host, &read.attachment).await? else {
            return Err(corrupt("mcp_tool_approval_details.attachment_id"));
        };
        let mut statements = fleet_engine::DueWritePlan::default();
        statements.extend(plan_tool_approval_change(&ended, now)?);
        statements.append(plan_due_entry(
            DueKind::McpToolApproval,
            read.id.as_str(),
            ended.due_at_ms(),
            now,
        )?);
        let outcome = match not_dispatched_reason(&ended.status) {
            Some(reason) => {
                if let Ok((closed, _)) = McpOperationMachine::apply(
                    &operation.status,
                    McpOperationEvent::CloseNotDispatched { reason },
                ) {
                    statements.push(plan_operation_change(&operation, &closed, None, now)?);
                }
                if reason == McpNotDispatchedReason::Declined {
                    McpAuditOutcome::Declined
                } else {
                    McpAuditOutcome::NotDispatched
                }
            }
            None => McpAuditOutcome::Approved,
        };
        statements.push(self.audit(&operation, actor_kind, actor, &attachment, outcome, now)?);
        Ok(self.commit_tool_approval(statements).await? == Committed::Applied)
    }
}
