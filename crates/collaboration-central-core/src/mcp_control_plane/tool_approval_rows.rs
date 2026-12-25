//! `durable_action_approvals` rows of kind `mcp_tool_call` joined with their
//! `mcp_tool_approval_details` (E7, D11). Every read filters on the kind; the
//! approval machine's status is rebuilt from both rows, and every change is a
//! CAS on the state and the details exactly as read, written in one batch
//! (the writes are planned in `tool_approval_writes`).
use super::policy_evaluator::AdmissionRevisions;
use super::sql_columns::{StoredRow, decode_all, decode_one, text_value};
use central_link_protocol::mcp_control_plane_rpc::{McpCallerProvenance, McpToolApprovalCard};
use central_storage::{SafeInteger, SqlValue, Statement, StoreFailure};
use fleet_runtime_ports::CentralStore;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use serde::{Deserialize, Serialize};
use workspace_ids::{PersonId, WorkspaceId};
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::{
    AccountOwnershipKind, AttachmentAlias, McpAccountId, McpAttachmentId, McpCallerKind,
    McpDispatchLeaseId, McpOperationId, McpToolApprovalId, McpToolName,
};
use workspace_model::workspace_membership::{
    DurableActionKind, JoinRequestResolution, JoinRequestState,
};
use workspace_rules::mcp_tool_approval_machine::{
    MCP_APPROVAL_CONSUME_WINDOW_MS, McpToolApprovalStatus,
};

/// The typed `detail_json` of an `mcp_tool_call` approval: the details row
/// holds the pins, so the envelope names only its operation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct McpToolCallDetail {
    pub operation_id: McpOperationId,
}

/// The person behind a call and their Sign-in pins at raise time.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Requester {
    pub person: PersonId,
    pub org_revision: i64,
    pub person_revision: i64,
}

/// One stored tool approval with its pins.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ToolApprovalRow {
    pub id: McpToolApprovalId,
    pub workspace: WorkspaceId,
    /// `None` for a Workspace Bot (D11: never a fake person).
    pub requester: Option<Requester>,
    pub caller: McpCallerProvenance,
    pub operation: McpOperationId,
    pub attachment: McpAttachmentId,
    pub alias: AttachmentAlias,
    pub account: Option<McpAccountId>,
    pub account_generation: i64,
    pub tool_name: McpToolName,
    pub intent_digest: String,
    pub revisions: AdmissionRevisions,
    /// The personal account's owner who alone decides it (F-35).
    pub required_approver: Option<PersonId>,
    pub status: McpToolApprovalStatus,
    pub decided_by: Option<PersonId>,
    pub decided_at: Option<Timestamp>,
    pub consumed_at: Option<Timestamp>,
    pub expires_at: Timestamp,
    pub created_at: Timestamp,
    /// The state, consumed time and update time as read, for the CAS.
    stored: Option<(JoinRequestState, Option<Timestamp>, Timestamp)>,
}

/// The stored state and resolution a status writes.
pub(super) fn outcome(
    status: &McpToolApprovalStatus,
) -> (JoinRequestState, Option<JoinRequestResolution>) {
    use JoinRequestResolution as Reason;
    use JoinRequestState as State;
    match status {
        McpToolApprovalStatus::Pending { .. } => (State::Pending, None),
        McpToolApprovalStatus::ApprovedUnconsumed { .. }
        | McpToolApprovalStatus::Consumed { .. } => {
            (State::Approved, Some(Reason::ManagerApproved))
        }
        McpToolApprovalStatus::Declined { .. } => (State::Declined, Some(Reason::ManagerDeclined)),
        McpToolApprovalStatus::Withdrawn => (State::Withdrawn, Some(Reason::RequesterWithdrew)),
        McpToolApprovalStatus::Expired => (State::Expired, Some(Reason::Expired)),
        McpToolApprovalStatus::Superseded => (State::Superseded, Some(Reason::WorkspaceArchived)),
    }
}

impl ToolApprovalRow {
    /// The state, consumed time and update time this row was read with, the
    /// CAS its change is guarded on; `None` for a row not yet stored.
    pub(super) fn stored_as_read(
        &self,
    ) -> Option<&(JoinRequestState, Option<Timestamp>, Timestamp)> {
        self.stored.as_ref()
    }

    /// A fresh pending approval, not yet stored.
    #[expect(clippy::too_many_arguments, reason = "one row binds every pin")]
    pub fn pending(
        id: McpToolApprovalId,
        workspace: WorkspaceId,
        requester: Option<Requester>,
        caller: McpCallerProvenance,
        operation: McpOperationId,
        attachment: (McpAttachmentId, AttachmentAlias),
        account: (Option<McpAccountId>, i64),
        tool: (McpToolName, String),
        revisions: AdmissionRevisions,
        required_approver: Option<PersonId>,
        now: Timestamp,
        expires_at: Timestamp,
    ) -> Self {
        Self {
            id,
            workspace,
            requester,
            caller,
            operation,
            attachment: attachment.0,
            alias: attachment.1,
            account: account.0,
            account_generation: account.1,
            tool_name: tool.0,
            intent_digest: tool.1,
            revisions,
            required_approver: required_approver.clone(),
            status: McpToolApprovalStatus::Pending {
                expires_at_ms: expires_at.timestamp_millis(),
                required_approver,
            },
            decided_by: None,
            decided_at: None,
            consumed_at: None,
            expires_at,
            created_at: now,
            stored: None,
        }
    }

    pub fn card(&self) -> McpToolApprovalCard {
        let (state, resolution) = outcome(&self.status);
        McpToolApprovalCard {
            approval_id: self.id.clone(),
            operation_id: self.operation.clone(),
            workspace_id: self.workspace.clone(),
            caller: self.caller.clone(),
            attachment_id: self.attachment.clone(),
            alias: self.alias.clone(),
            tool_name: self.tool_name.clone(),
            account_id: self.account.clone(),
            intent_digest: self.intent_digest.clone(),
            required_approver_person_id: self.required_approver.clone(),
            state,
            resolution_reason: resolution,
            decided_by_person_id: self.decided_by.clone(),
            decided_at: self.decided_at,
            consumed_at: self.consumed_at,
            expires_at: self.expires_at,
            created_at: self.created_at,
        }
    }

    /// Until this deadline a poll might still arm the call. While waiting for
    /// a decision, allow for approval just before the person's window closes.
    pub(super) fn poll_deadline(&self) -> Result<Timestamp, StoreFailure> {
        match &self.status {
            McpToolApprovalStatus::Pending { expires_at_ms, .. } => {
                let latest = expires_at_ms.saturating_add(MCP_APPROVAL_CONSUME_WINDOW_MS);
                chrono::DateTime::from_timestamp_millis(latest)
                    .ok_or_else(|| corrupt("durable_action_approvals.expires_at"))
            }
            McpToolApprovalStatus::ApprovedUnconsumed {
                consume_deadline_ms,
                ..
            } => chrono::DateTime::from_timestamp_millis(*consume_deadline_ms)
                .ok_or_else(|| corrupt("mcp_tool_approval_details.consume_deadline_ms")),
            McpToolApprovalStatus::Consumed { .. }
            | McpToolApprovalStatus::Declined { .. }
            | McpToolApprovalStatus::Withdrawn
            | McpToolApprovalStatus::Expired
            | McpToolApprovalStatus::Superseded => Err(corrupt("durable_action_approvals.state")),
        }
    }

    /// Pending or approved-unconsumed at or after its deadline.
    pub fn is_due(&self, now: Timestamp) -> bool {
        let now_ms = now.timestamp_millis();
        match &self.status {
            McpToolApprovalStatus::Pending { expires_at_ms, .. } => now_ms >= *expires_at_ms,
            McpToolApprovalStatus::ApprovedUnconsumed {
                consume_deadline_ms,
                ..
            } => now_ms >= *consume_deadline_ms,
            McpToolApprovalStatus::Consumed { .. }
            | McpToolApprovalStatus::Declined { .. }
            | McpToolApprovalStatus::Withdrawn
            | McpToolApprovalStatus::Expired
            | McpToolApprovalStatus::Superseded => false,
        }
    }

    /// The deadline the due projection carries for this row, if any.
    pub fn due_at_ms(&self) -> Option<i64> {
        match &self.status {
            McpToolApprovalStatus::Pending { expires_at_ms, .. } => Some(*expires_at_ms),
            McpToolApprovalStatus::ApprovedUnconsumed {
                consume_deadline_ms,
                ..
            } => Some(*consume_deadline_ms),
            McpToolApprovalStatus::Consumed { .. }
            | McpToolApprovalStatus::Declined { .. }
            | McpToolApprovalStatus::Withdrawn
            | McpToolApprovalStatus::Expired
            | McpToolApprovalStatus::Superseded => None,
        }
    }

    /// This stored row moved to `status` at `now`, still replacing only what
    /// was read.
    pub fn moved_to(&self, status: McpToolApprovalStatus, now: Timestamp) -> Self {
        let (decided_by, decided_at) = match &status {
            McpToolApprovalStatus::ApprovedUnconsumed { decided_by, .. }
            | McpToolApprovalStatus::Declined { decided_by } => {
                (Some(decided_by.clone()), Some(now))
            }
            McpToolApprovalStatus::Consumed { .. } => (self.decided_by.clone(), self.decided_at),
            McpToolApprovalStatus::Withdrawn | McpToolApprovalStatus::Superseded => {
                (self.decided_by.clone(), Some(now))
            }
            // An expiry is recorded at its deadline, whichever turn writes it.
            McpToolApprovalStatus::Expired => (
                self.decided_by.clone(),
                Some(
                    self.due_at_ms()
                        .and_then(chrono::DateTime::from_timestamp_millis)
                        .unwrap_or(now),
                ),
            ),
            McpToolApprovalStatus::Pending { .. } => (None, None),
        };
        let consumed_at = match &status {
            McpToolApprovalStatus::Consumed { .. } => Some(now),
            McpToolApprovalStatus::Pending { .. }
            | McpToolApprovalStatus::ApprovedUnconsumed { .. }
            | McpToolApprovalStatus::Declined { .. }
            | McpToolApprovalStatus::Withdrawn
            | McpToolApprovalStatus::Expired
            | McpToolApprovalStatus::Superseded => None,
        };
        Self {
            status,
            decided_by,
            decided_at,
            consumed_at,
            ..self.clone()
        }
    }
}

fn decode_caller(row: &StoredRow<'_>) -> Result<McpCallerProvenance, StoreFailure> {
    let person = row.optional_parsed("caller_person_id")?;
    let session = row.optional_parsed("source_session_id")?;
    let machine = row.optional_parsed("source_machine_id")?;
    let run = row.optional_parsed("source_router_run_id")?;
    let bot = row.optional_parsed("source_bot_id")?;
    Ok(
        match (
            row.code("caller_kind", McpCallerKind::from_stored)?,
            person,
            session,
            machine,
            bot,
        ) {
            (McpCallerKind::PersonOauth, Some(person_id), None, None, None) if run.is_none() => {
                McpCallerProvenance::PersonOauth { person_id }
            }
            (
                McpCallerKind::MachineSession,
                None,
                Some(central_session_id),
                Some(machine_id),
                None,
            ) => McpCallerProvenance::MachineSession {
                central_session_id,
                machine_id,
                router_run_id: run,
            },
            (McpCallerKind::WorkspaceBot, None, None, None, Some(bot_id)) if run.is_none() => {
                McpCallerProvenance::WorkspaceBot { bot_id }
            }
            _ => return Err(corrupt("mcp_tool_approval_details.caller_kind")),
        },
    )
}

fn decode_status(
    row: &StoredRow<'_>,
    state: JoinRequestState,
    required_approver: Option<PersonId>,
    expires_at: Timestamp,
) -> Result<(McpToolApprovalStatus, Option<PersonId>), StoreFailure> {
    let decided_by: Option<PersonId> = row.optional_parsed("decided_by_person_id")?;
    let deadline = row.optional_integer("consume_deadline_ms")?;
    let consumed = row.optional_time("consumed_at")?;
    let lease: Option<McpDispatchLeaseId> = row.optional_parsed("armed_lease_id")?;
    let resolution = row.optional_code("resolution_reason", JoinRequestResolution::from_stored)?;
    let status = match (state, decided_by.clone(), deadline, consumed, lease) {
        (JoinRequestState::Pending, None, None, None, None) => McpToolApprovalStatus::Pending {
            expires_at_ms: expires_at.timestamp_millis(),
            required_approver,
        },
        (JoinRequestState::Approved, Some(decided_by), Some(consume_deadline_ms), None, None) => {
            McpToolApprovalStatus::ApprovedUnconsumed {
                decided_by,
                consume_deadline_ms,
            }
        }
        (JoinRequestState::Approved, Some(decided_by), Some(_), Some(_), Some(armed_lease)) => {
            McpToolApprovalStatus::Consumed {
                decided_by,
                armed_lease,
            }
        }
        (JoinRequestState::Declined, Some(decided_by), None, None, None) => {
            McpToolApprovalStatus::Declined { decided_by }
        }
        (JoinRequestState::Withdrawn, None, None, None, None) => McpToolApprovalStatus::Withdrawn,
        // Expired while pending, or approved and never consumed in time.
        (JoinRequestState::Expired, None, None, None, None)
        | (JoinRequestState::Expired, Some(_), Some(_), None, None) => {
            McpToolApprovalStatus::Expired
        }
        (JoinRequestState::Superseded, None, None, None, None) => McpToolApprovalStatus::Superseded,
        _ => return Err(corrupt("durable_action_approvals.state")),
    };
    if outcome(&status).1 != resolution {
        return Err(corrupt("durable_action_approvals.resolution_reason"));
    }
    if state.is_terminal() != row.optional_text("decided_at")?.is_some() {
        return Err(corrupt("durable_action_approvals.decided_at"));
    }
    Ok((status, decided_by))
}

/// The F-35 pin, checked against the account it was raised on: a personal
/// account's approval names exactly that account's owner, and any other
/// approval names no one. A damaged pin is corrupt, so a personal approval
/// can never fall through to the ordinary `ApproveToolCalls` gate.
fn decode_required_approver(row: &StoredRow<'_>) -> Result<Option<PersonId>, StoreFailure> {
    let pinned: Option<PersonId> = row.optional_parsed("required_approver_person_id")?;
    let account: Option<McpAccountId> = row.optional_parsed("account_id")?;
    let ownership =
        row.optional_code("account_ownership_kind", AccountOwnershipKind::from_stored)?;
    let owner: Option<PersonId> = row.optional_parsed("account_owner_person_id")?;
    let consistent = match (account, ownership, &owner) {
        (None, None, None) => pinned.is_none(),
        (Some(_), Some(AccountOwnershipKind::OrgShared), None) => pinned.is_none(),
        (Some(_), Some(AccountOwnershipKind::PersonalOwnerOnly), Some(owner)) => {
            pinned.as_ref() == Some(owner)
        }
        _ => false,
    };
    if !consistent {
        return Err(corrupt(
            "mcp_tool_approval_details.required_approver_person_id",
        ));
    }
    Ok(pinned)
}

fn decode_approval(row: &StoredRow<'_>) -> Result<ToolApprovalRow, StoreFailure> {
    if row.code("kind", DurableActionKind::from_stored)? != DurableActionKind::McpToolCall {
        return Err(corrupt("durable_action_approvals.kind"));
    }
    let caller = decode_caller(row)?;
    let revisions: AdmissionRevisions = row.json("admission_revisions_json")?;
    let valid_attachment = match &caller {
        McpCallerProvenance::MachineSession { .. } => revisions
            .attachment_generation
            .is_some_and(|generation| generation >= 1),
        McpCallerProvenance::PersonOauth { .. } | McpCallerProvenance::WorkspaceBot { .. } => {
            revisions.attachment_generation.is_none()
        }
    };
    if !valid_attachment {
        return Err(corrupt(
            "mcp_tool_approval_details.admission_revisions_json",
        ));
    }
    let requester = match (
        row.optional_parsed("requester_person_id")?,
        row.optional_integer("requester_org_revision")?,
        row.optional_integer("requester_person_revision")?,
    ) {
        (Some(person), Some(org_revision), Some(person_revision))
            if org_revision > 0 && person_revision > 0 =>
        {
            Some(Requester {
                person,
                org_revision,
                person_revision,
            })
        }
        (None, None, None) => None,
        _ => return Err(corrupt("durable_action_approvals.requester_person_id")),
    };
    // Only a Workspace Bot's call carries no person; a person's call names them.
    match (&caller, &requester) {
        (McpCallerProvenance::WorkspaceBot { .. }, None)
        | (McpCallerProvenance::MachineSession { .. }, Some(_)) => {}
        (McpCallerProvenance::PersonOauth { person_id }, Some(requester))
            if &requester.person == person_id => {}
        _ => return Err(corrupt("durable_action_approvals.requester_person_id")),
    }
    let detail: McpToolCallDetail = row.json("detail_json")?;
    let operation: McpOperationId = row.parsed("operation_id")?;
    if detail.operation_id != operation {
        return Err(corrupt("durable_action_approvals.detail_json"));
    }
    let state = row.code("state", JoinRequestState::from_stored)?;
    let expires_at = row.time("expires_at")?;
    let required_approver = decode_required_approver(row)?;
    let (status, decided_by) = decode_status(row, state, required_approver.clone(), expires_at)?;
    let updated_at = row.time("updated_at")?;
    let consumed_at = row.optional_time("consumed_at")?;
    Ok(ToolApprovalRow {
        id: row.parsed("approval_id")?,
        workspace: row.parsed("workspace_id")?,
        requester,
        caller,
        operation,
        attachment: row.parsed("attachment_id")?,
        alias: row.validated("attachment_alias")?,
        account: row.optional_parsed("account_id")?,
        account_generation: row.counter("account_generation")?,
        tool_name: row.validated("tool_name")?,
        intent_digest: row.text("intent_digest")?.to_owned(),
        revisions,
        required_approver,
        status,
        decided_by,
        decided_at: row.optional_time("decided_at")?,
        consumed_at,
        expires_at,
        created_at: row.time("created_at")?,
        stored: Some((state, consumed_at, updated_at)),
    })
}

macro_rules! select_tool_approvals {
    ($filter:literal) => {
        concat!(
            "SELECT a.approval_id,a.kind,a.workspace_id,a.requester_person_id,a.requester_org_revision,a.requester_person_revision,a.state,a.resolution_reason,a.decided_by_person_id,a.decided_at,a.expires_at,a.detail_json,a.created_at,a.updated_at,d.operation_id,d.caller_kind,d.caller_person_id,d.source_session_id,d.source_machine_id,d.source_router_run_id,d.source_bot_id,d.attachment_id,w.attachment_alias,d.account_id,d.account_generation,d.tool_name,d.intent_digest,d.required_approver_person_id,d.admission_revisions_json,d.consume_deadline_ms,d.consumed_at,d.armed_lease_id,c.ownership_kind AS account_ownership_kind,c.owner_person_id AS account_owner_person_id FROM durable_action_approvals a JOIN mcp_tool_approval_details d ON d.approval_id=a.approval_id JOIN workspace_mcp_attachments w ON w.attachment_id=d.attachment_id LEFT JOIN mcp_connected_accounts c ON c.account_id=d.account_id WHERE a.kind='mcp_tool_call'",
            $filter
        )
    };
}

pub(crate) async fn read_tool_approval(
    host: &impl CentralStore,
    approval: &McpToolApprovalId,
) -> Result<Option<ToolApprovalRow>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: select_tool_approvals!(" AND a.approval_id=?"),
            args: vec![text_value(approval)],
        })
        .await?;
    decode_one(&rows, "durable_action_approvals", decode_approval)
}

/// One page of a workspace's tool approvals after `after`, reading one ahead.
/// Callers filter by who may see each (F-35) before answering.
pub(crate) async fn read_tool_approval_page(
    host: &impl CentralStore,
    workspace: Option<&WorkspaceId>,
    after: Option<&McpToolApprovalId>,
    limit: u16,
) -> Result<Vec<ToolApprovalRow>, StoreFailure> {
    let workspace = text_value(workspace.map_or("", WorkspaceId::as_str));
    let read_limit = SqlValue::Integer(
        SafeInteger::new(i64::from(limit) + 1)
            .map_err(|_| corrupt("durable_action_approvals.page_limit"))?,
    );
    let rows = host
        .read(Statement {
            sql: select_tool_approvals!(
                " AND (?='' OR a.workspace_id=?) AND a.approval_id>? ORDER BY a.approval_id LIMIT ?"
            ),
            args: vec![
                workspace.clone(),
                workspace,
                text_value(after.map_or("", McpToolApprovalId::as_str)),
                read_limit,
            ],
        })
        .await?;
    decode_all(&rows, "durable_action_approvals", decode_approval)
}
