//! `mcp_operations` (E6) and `mcp_operation_audit_log` rows. The operation
//! machine's status is rebuilt from the state, approval, lease, deadline,
//! reason and result columns; any disagreement is corrupt. Every change is a
//! CAS on the row's `revision`.
use super::sql_columns::{
    StoredRow, decode_one, integer_value, optional_integer_value, optional_text_value, text_value,
    time_value,
};
use central_storage::{GuardedStatement, SqlValue, Statement, StoreFailure};
use fleet_runtime_ports::CentralStore;
use fleet_runtime_ports::guarded_statements::exact;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_ids::WorkspaceId;
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::{
    McpAccountId, McpAmbiguousReason, McpAttachmentId, McpAuditActorKind, McpAuditEventId,
    McpAuditOutcome, McpBackendKind, McpNotDispatchedReason, McpOperationId, McpOperationStateKind,
    McpToolApprovalId, McpToolName, OperationKeySource,
};
use workspace_rules::mcp_operation_machine::{MCP_OPERATION_MAX_RESULT_BYTES, McpOperationStatus};

/// One stored operation.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OperationRow {
    pub id: McpOperationId,
    pub workspace: WorkspaceId,
    pub authority: String,
    pub principal: String,
    pub item: String,
    pub key_source: OperationKeySource,
    pub attachment: McpAttachmentId,
    pub account: Option<McpAccountId>,
    pub account_generation: i64,
    pub tool_name: McpToolName,
    pub intent_digest: String,
    /// The exact canonical arguments approved; purged at `result_expired`.
    pub canonical_arguments: Option<serde_json::Value>,
    pub result: Option<serde_json::Value>,
    pub backend: McpBackendKind,
    pub status: McpOperationStatus,
    /// The approval this operation waited on, kept after it armed.
    pub approval: Option<McpToolApprovalId>,
    pub revision: i64,
    pub poll_token_hash: Option<String>,
    pub expires_at: Timestamp,
    pub created_at: Timestamp,
}

fn decode_poll_token_hash(value: &str) -> Result<String, StoreFailure> {
    if value.len() != 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(corrupt("mcp_operations.poll_token_hash"));
    }
    Ok(value.to_owned())
}

fn decode_operation(row: &StoredRow<'_>) -> Result<OperationRow, StoreFailure> {
    let state = row.code("state_kind", McpOperationStateKind::from_stored)?;
    let approval: Option<McpToolApprovalId> = row.optional_parsed("approval_id")?;
    let lease = row.optional_parsed("dispatch_lease_id")?;
    let deadline = row.optional_integer("armed_deadline_ms")?;
    let ambiguous = row.optional_code("ambiguous_reason", McpAmbiguousReason::from_stored)?;
    let not_dispatched =
        row.optional_code("not_dispatched_reason", McpNotDispatchedReason::from_stored)?;
    let result_text = row.optional_text("result_json")?;
    let result = result_text
        .map(serde_json::from_str::<serde_json::Value>)
        .transpose()
        .map_err(|_| corrupt("mcp_operations.result_json"))?;
    let reasons_clear = ambiguous.is_none() && not_dispatched.is_none();
    let status = match (state, approval.as_ref(), lease, deadline, result_text) {
        (McpOperationStateKind::Ready, None, None, None, None) if reasons_clear => {
            McpOperationStatus::Ready
        }
        (McpOperationStateKind::Pending, Some(approval), None, None, None) if reasons_clear => {
            McpOperationStatus::Pending {
                approval: approval.clone(),
            }
        }
        (McpOperationStateKind::Armed, _, Some(lease), Some(armed_deadline_ms), None)
            if reasons_clear =>
        {
            McpOperationStatus::Armed {
                lease,
                armed_deadline_ms,
            }
        }
        (McpOperationStateKind::Completed, _, Some(lease), Some(_), Some(text))
            if reasons_clear =>
        {
            let result_size_bytes = u32::try_from(text.len())
                .ok()
                .filter(|size| *size <= MCP_OPERATION_MAX_RESULT_BYTES)
                .ok_or_else(|| corrupt("mcp_operations.result_json"))?;
            McpOperationStatus::Completed {
                lease,
                result_size_bytes,
            }
        }
        (McpOperationStateKind::Ambiguous, _, Some(_), Some(_), None)
            if not_dispatched.is_none() =>
        {
            McpOperationStatus::Ambiguous {
                reason: ambiguous.ok_or_else(|| corrupt("mcp_operations.ambiguous_reason"))?,
            }
        }
        (McpOperationStateKind::NotDispatched, Some(_), None, None, None)
            if ambiguous.is_none() =>
        {
            McpOperationStatus::NotDispatched {
                reason: not_dispatched
                    .ok_or_else(|| corrupt("mcp_operations.not_dispatched_reason"))?,
            }
        }
        (McpOperationStateKind::ResultExpired, _, Some(_), Some(_), None) if reasons_clear => {
            McpOperationStatus::ResultExpired
        }
        _ => return Err(corrupt("mcp_operations.state_kind")),
    };
    let canonical_arguments = row
        .optional_text("canonical_invocation_json")?
        .map(serde_json::from_str)
        .transpose()
        .map_err(|_| corrupt("mcp_operations.canonical_invocation_json"))?;
    Ok(OperationRow {
        id: row.parsed("operation_id")?,
        workspace: row.parsed("workspace_id")?,
        authority: row.text("op_authority")?.to_owned(),
        principal: row.text("op_principal")?.to_owned(),
        item: row.text("op_item")?.to_owned(),
        key_source: row.code("op_key_source", OperationKeySource::from_stored)?,
        attachment: row.parsed("attachment_id")?,
        account: row.optional_parsed("account_id")?,
        account_generation: row.counter("account_generation")?,
        tool_name: row.validated("tool_name")?,
        intent_digest: row.text("intent_digest")?.to_owned(),
        canonical_arguments,
        result,
        backend: row.code("backend_kind", McpBackendKind::from_stored)?,
        status,
        approval,
        revision: row.counter("revision")?,
        poll_token_hash: row
            .optional_text("poll_token_hash")?
            .map(decode_poll_token_hash)
            .transpose()?,
        expires_at: row.time("expires_at")?,
        created_at: row.time("created_at")?,
    })
}

macro_rules! select_operations {
    ($filter:literal) => {
        concat!(
            "SELECT operation_id,workspace_id,op_authority,op_principal,op_item,op_key_source,attachment_id,account_id,account_generation,tool_name,intent_digest,canonical_invocation_json,result_json,backend_kind,state_kind,revision,approval_id,dispatch_lease_id,armed_deadline_ms,poll_token_hash,ambiguous_reason,not_dispatched_reason,expires_at,created_at,updated_at FROM mcp_operations",
            $filter
        )
    };
}

pub(crate) async fn read_operation(
    host: &impl CentralStore,
    operation: &McpOperationId,
) -> Result<Option<OperationRow>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: select_operations!(" WHERE operation_id=?"),
            args: vec![text_value(operation)],
        })
        .await?;
    decode_one(&rows, "mcp_operations", decode_operation)
}

/// Read only `canonical_invocation_json` for one operation, without loading
/// other columns or parsing JSON.
/// - `Ok(None)`: no `mcp_operations` row exists for `operation`.
/// - `Ok(Some(None))`: the row exists and `canonical_invocation_json` is NULL.
/// - `Ok(Some(Some(text)))`: the stored text, character for character.
pub(crate) async fn read_operation_canonical_invocation_json(
    host: &impl CentralStore,
    operation: &McpOperationId,
) -> Result<Option<Option<String>>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: "SELECT canonical_invocation_json FROM mcp_operations WHERE operation_id=?",
            args: vec![text_value(operation)],
        })
        .await?;
    decode_one(&rows, "mcp_operations", |row| {
        Ok(row
            .optional_text("canonical_invocation_json")?
            .map(str::to_owned))
    })
}

/// The operation one envelope key names for one verified principal.
pub(crate) async fn read_operation_by_key(
    host: &impl CentralStore,
    authority: &str,
    principal: &str,
    item: &str,
) -> Result<Option<OperationRow>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: select_operations!(" WHERE op_authority=? AND op_principal=? AND op_item=?"),
            args: vec![
                text_value(authority),
                text_value(principal),
                text_value(item),
            ],
        })
        .await?;
    decode_one(&rows, "mcp_operations", decode_operation)
}

/// A stock client's still-pending identical call (D13): same workspace,
/// verified principal, attachment and server digest, and nothing else.
pub(crate) async fn read_pending_stock_operation(
    host: &impl CentralStore,
    workspace: &WorkspaceId,
    principal: &str,
    attachment: &McpAttachmentId,
    digest: &str,
) -> Result<Option<OperationRow>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: select_operations!(
                " WHERE workspace_id=? AND op_principal=? AND attachment_id=? AND intent_digest=? AND state_kind='pending' AND op_key_source='stock' ORDER BY operation_id LIMIT 2"
            ),
            args: vec![
                text_value(workspace),
                text_value(principal),
                text_value(attachment),
                text_value(digest),
            ],
        })
        .await?;
    decode_one(&rows, "mcp_operations", decode_operation)
}

struct StatusColumns<'status> {
    state: McpOperationStateKind,
    lease: Option<&'status workspace_model::mcp_control_plane::McpDispatchLeaseId>,
    deadline: Option<i64>,
    ambiguous: Option<McpAmbiguousReason>,
    not_dispatched: Option<McpNotDispatchedReason>,
}

fn status_columns<'status>(
    status: &'status McpOperationStatus,
    read_lease: Option<&'status workspace_model::mcp_control_plane::McpDispatchLeaseId>,
    read_deadline: Option<i64>,
) -> StatusColumns<'status> {
    let empty = |state| StatusColumns {
        state,
        lease: None,
        deadline: None,
        ambiguous: None,
        not_dispatched: None,
    };
    match status {
        McpOperationStatus::Ready => empty(McpOperationStateKind::Ready),
        McpOperationStatus::Pending { .. } => empty(McpOperationStateKind::Pending),
        McpOperationStatus::Armed {
            lease,
            armed_deadline_ms,
        } => StatusColumns {
            lease: Some(lease),
            deadline: Some(*armed_deadline_ms),
            ..empty(McpOperationStateKind::Armed)
        },
        McpOperationStatus::Completed { lease, .. } => StatusColumns {
            lease: Some(lease),
            deadline: read_deadline,
            ..empty(McpOperationStateKind::Completed)
        },
        McpOperationStatus::Ambiguous { reason } => StatusColumns {
            lease: read_lease,
            deadline: read_deadline,
            ambiguous: Some(*reason),
            ..empty(McpOperationStateKind::Ambiguous)
        },
        McpOperationStatus::NotDispatched { reason } => StatusColumns {
            not_dispatched: Some(*reason),
            ..empty(McpOperationStateKind::NotDispatched)
        },
        McpOperationStatus::ResultExpired => StatusColumns {
            lease: read_lease,
            deadline: read_deadline,
            ..empty(McpOperationStateKind::ResultExpired)
        },
    }
}

pub(crate) fn plan_insert_operation(
    row: &OperationRow,
    now: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    let columns = status_columns(&row.status, None, None);
    Ok(exact(
        "INSERT INTO mcp_operations(operation_id,workspace_id,op_authority,op_principal,op_item,op_key_source,attachment_id,account_id,account_generation,tool_name,intent_digest,canonical_invocation_json,result_json,backend_kind,state_kind,revision,approval_id,dispatch_lease_id,armed_deadline_ms,poll_token_hash,ambiguous_reason,not_dispatched_reason,expires_at,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,NULL,?,?,?,?,?,?,?,NULL,NULL,?,?,?)",
        vec![
            text_value(&row.id),
            text_value(&row.workspace),
            text_value(&row.authority),
            text_value(&row.principal),
            text_value(&row.item),
            text_value(row.key_source.as_stored()),
            text_value(&row.attachment),
            optional_text_value(row.account.as_ref()),
            integer_value(row.account_generation, "mcp_operations.account_generation")?,
            text_value(&row.tool_name),
            text_value(&row.intent_digest),
            optional_text_value(row.canonical_arguments.as_ref()),
            text_value(row.backend.as_stored()),
            text_value(columns.state.as_stored()),
            integer_value(row.revision, "mcp_operations.revision")?,
            optional_text_value(row.approval.as_ref()),
            optional_text_value(columns.lease),
            optional_integer_value(columns.deadline, "mcp_operations.armed_deadline_ms")?,
            optional_text_value(row.poll_token_hash.as_ref()),
            time_value(row.expires_at),
            time_value(now),
            time_value(now),
        ],
    ))
}

/// Move `read` to `status` exactly when its revision is still the one read.
/// A completion stores its bounded result; `result_expired` purges it.
pub(crate) fn plan_operation_change(
    read: &OperationRow,
    status: &McpOperationStatus,
    result: Option<&serde_json::Value>,
    now: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    let (read_lease, read_deadline) = match &read.status {
        McpOperationStatus::Armed {
            lease,
            armed_deadline_ms,
        } => (Some(lease), Some(*armed_deadline_ms)),
        McpOperationStatus::Completed { lease, .. } => (Some(lease), None),
        McpOperationStatus::Ready
        | McpOperationStatus::Pending { .. }
        | McpOperationStatus::Ambiguous { .. }
        | McpOperationStatus::NotDispatched { .. }
        | McpOperationStatus::ResultExpired => (None, None),
    };
    let columns = status_columns(status, read_lease, read_deadline);
    let purge = matches!(status, McpOperationStatus::ResultExpired);
    let result_value = match (result, purge) {
        (Some(result), false) => SqlValue::Text(result.to_string()),
        _ => SqlValue::Null,
    };
    Ok(exact(
        "UPDATE mcp_operations SET state_kind=?,dispatch_lease_id=COALESCE(?,dispatch_lease_id),armed_deadline_ms=COALESCE(?,armed_deadline_ms),ambiguous_reason=?,not_dispatched_reason=?,result_json=?,canonical_invocation_json=CASE WHEN ? THEN NULL ELSE canonical_invocation_json END,revision=revision+1,updated_at=? WHERE operation_id=? AND revision=?",
        vec![
            text_value(columns.state.as_stored()),
            optional_text_value(columns.lease),
            optional_integer_value(columns.deadline, "mcp_operations.armed_deadline_ms")?,
            optional_text_value(columns.ambiguous.map(McpAmbiguousReason::as_stored)),
            optional_text_value(
                columns
                    .not_dispatched
                    .map(McpNotDispatchedReason::as_stored),
            ),
            result_value,
            integer_value(i64::from(purge), "mcp_operations.purge")?,
            time_value(now),
            text_value(&read.id),
            integer_value(read.revision, "mcp_operations.revision")?,
        ],
    ))
}

/// One audit row, written in the batch of the outcome it records.
pub(crate) struct AuditEntry<'entry> {
    pub id: &'entry McpAuditEventId,
    pub operation: &'entry OperationRow,
    pub actor_kind: McpAuditActorKind,
    pub actor_id: Option<String>,
    pub capability_ref: &'entry str,
    pub outcome: McpAuditOutcome,
}

pub(crate) fn plan_audit(
    entry: &AuditEntry<'_>,
    now: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    Ok(exact(
        "INSERT INTO mcp_operation_audit_log(event_id,operation_id,workspace_id,actor_kind,actor_id,capability_ref,outcome,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?)",
        vec![
            text_value(entry.id),
            text_value(&entry.operation.id),
            text_value(&entry.operation.workspace),
            text_value(entry.actor_kind.as_stored()),
            optional_text_value(entry.actor_id.as_ref()),
            text_value(entry.capability_ref),
            text_value(entry.outcome.as_stored()),
            time_value(now),
            time_value(now),
        ],
    ))
}

/// The audit outcomes of one operation, oldest first.
#[cfg(test)]
pub(crate) async fn read_audit_outcomes(
    host: &impl CentralStore,
    operation: &McpOperationId,
) -> Result<Vec<McpAuditOutcome>, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: "SELECT outcome FROM mcp_operation_audit_log WHERE operation_id=? ORDER BY event_id",
            args: vec![text_value(operation)],
        })
        .await?;
    super::sql_columns::decode_all(&rows, "mcp_operation_audit_log", |row| {
        row.code("outcome", McpAuditOutcome::from_stored)
    })
}
