//! The guarded writes for `mcp_tool_call` approvals: raising one (the
//! System 2 envelope and its MCP details, in the operation's own batch) and
//! moving a stored one to the machine's successor status, a CAS on the
//! envelope's state and update time and the details' consumption as read.
use super::sql_columns::{
    integer_value, json_value, optional_integer_value, optional_text_value, text_value, time_value,
};
use super::tool_approval_rows::{McpToolCallDetail, ToolApprovalRow, outcome};
use central_link_protocol::mcp_control_plane_rpc::McpCallerProvenance;
use central_storage::{GuardedStatement, SqlValue, StoreFailure};
use fleet_runtime_ports::guarded_statements::exact;
use fleet_runtime_ports::stored_values::format_utc_millis;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::McpCallerKind;
use workspace_model::workspace_membership::JoinRequestResolution;
use workspace_rules::mcp_tool_approval_machine::McpToolApprovalStatus;

fn caller_columns(caller: &McpCallerProvenance) -> (McpCallerKind, [SqlValue; 5]) {
    match caller {
        McpCallerProvenance::PersonOauth { person_id } => (
            McpCallerKind::PersonOauth,
            [
                text_value(person_id),
                SqlValue::Null,
                SqlValue::Null,
                SqlValue::Null,
                SqlValue::Null,
            ],
        ),
        McpCallerProvenance::MachineSession {
            central_session_id,
            machine_id,
            router_run_id,
        } => (
            McpCallerKind::MachineSession,
            [
                SqlValue::Null,
                text_value(central_session_id),
                text_value(machine_id),
                optional_text_value(router_run_id.as_ref()),
                SqlValue::Null,
            ],
        ),
        McpCallerProvenance::WorkspaceBot { bot_id } => (
            McpCallerKind::WorkspaceBot,
            [
                SqlValue::Null,
                SqlValue::Null,
                SqlValue::Null,
                SqlValue::Null,
                text_value(bot_id),
            ],
        ),
    }
}

/// The two inserts that raise one approval: the System 2 envelope and its
/// MCP details, written in the operation's own batch.
pub(crate) fn plan_insert_tool_approval(
    row: &ToolApprovalRow,
) -> Result<[GuardedStatement; 2], StoreFailure> {
    let (person, org, person_revision) = match &row.requester {
        Some(requester) => (
            text_value(&requester.person),
            integer_value(
                requester.org_revision,
                "durable_action_approvals.requester_org_revision",
            )?,
            integer_value(
                requester.person_revision,
                "durable_action_approvals.requester_person_revision",
            )?,
        ),
        None => (SqlValue::Null, SqlValue::Null, SqlValue::Null),
    };
    let detail = json_value(
        &McpToolCallDetail {
            operation_id: row.operation.clone(),
        },
        "durable_action_approvals.detail_json",
    )?;
    let envelope = exact(
        "INSERT INTO durable_action_approvals(approval_id,kind,workspace_id,requester_person_id,requester_org_revision,requester_person_revision,state,resolution_reason,decided_by_person_id,decided_at,expires_at,detail_json,created_at,updated_at) VALUES (?,'mcp_tool_call',?,?,?,?,'pending',NULL,NULL,NULL,?,?,?,?)",
        vec![
            text_value(&row.id),
            text_value(&row.workspace),
            person,
            org,
            person_revision,
            time_value(row.expires_at),
            detail,
            time_value(row.created_at),
            time_value(row.created_at),
        ],
    );
    let (kind, [caller_person, session, machine, run, bot]) = caller_columns(&row.caller);
    let details = exact(
        "INSERT INTO mcp_tool_approval_details(approval_id,operation_id,workspace_id,caller_kind,caller_person_id,source_session_id,source_machine_id,source_router_run_id,source_bot_id,attachment_id,account_id,account_generation,tool_name,intent_digest,required_approver_person_id,admission_revisions_json,consume_deadline_ms,consumed_at,armed_lease_id,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,NULL,NULL,NULL,?,?)",
        vec![
            text_value(&row.id),
            text_value(&row.operation),
            text_value(&row.workspace),
            text_value(kind.as_stored()),
            caller_person,
            session,
            machine,
            run,
            bot,
            text_value(&row.attachment),
            optional_text_value(row.account.as_ref()),
            integer_value(
                row.account_generation,
                "mcp_tool_approval_details.account_generation",
            )?,
            text_value(&row.tool_name),
            text_value(&row.intent_digest),
            optional_text_value(row.required_approver.as_ref()),
            json_value(
                &row.revisions,
                "mcp_tool_approval_details.admission_revisions_json",
            )?,
            time_value(row.created_at),
            time_value(row.created_at),
        ],
    );
    Ok([envelope, details])
}

/// Write `next`, the machine's successor of a stored row: the envelope and
/// the details change only if both are still exactly as read.
pub(crate) fn plan_tool_approval_change(
    next: &ToolApprovalRow,
    now: Timestamp,
) -> Result<[GuardedStatement; 2], StoreFailure> {
    let (read_state, read_consumed, read_updated) = next
        .stored_as_read()
        .ok_or_else(|| corrupt("durable_action_approvals.stored"))?;
    let (state, resolution) = outcome(&next.status);
    let (deadline, lease) = match &next.status {
        McpToolApprovalStatus::ApprovedUnconsumed {
            consume_deadline_ms,
            ..
        } => (Some(*consume_deadline_ms), None),
        McpToolApprovalStatus::Consumed { armed_lease, .. } => (None, Some(armed_lease)),
        McpToolApprovalStatus::Pending { .. }
        | McpToolApprovalStatus::Declined { .. }
        | McpToolApprovalStatus::Withdrawn
        | McpToolApprovalStatus::Expired
        | McpToolApprovalStatus::Superseded => (None, None),
    };
    let envelope = exact(
        "UPDATE durable_action_approvals SET state=?,resolution_reason=?,decided_by_person_id=?,decided_at=?,updated_at=? WHERE approval_id=? AND kind='mcp_tool_call' AND state=? AND updated_at=?",
        vec![
            text_value(state.as_stored()),
            optional_text_value(resolution.map(JoinRequestResolution::as_stored)),
            optional_text_value(next.decided_by.as_ref()),
            optional_text_value(next.decided_at.map(format_utc_millis)),
            time_value(now),
            text_value(&next.id),
            text_value(read_state.as_stored()),
            time_value(*read_updated),
        ],
    );
    let details = exact(
        "UPDATE mcp_tool_approval_details SET consume_deadline_ms=COALESCE(?,consume_deadline_ms),consumed_at=?,armed_lease_id=COALESCE(?,armed_lease_id),updated_at=? WHERE approval_id=? AND consumed_at IS ?",
        vec![
            optional_integer_value(deadline, "mcp_tool_approval_details.consume_deadline_ms")?,
            optional_text_value(next.consumed_at.map(format_utc_millis)),
            optional_text_value(lease),
            time_value(now),
            text_value(&next.id),
            optional_text_value(read_consumed.map(format_utc_millis)),
        ],
    );
    Ok([envelope, details])
}
