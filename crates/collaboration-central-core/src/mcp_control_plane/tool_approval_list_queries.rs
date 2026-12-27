//! Split SQL statements for `listMcpToolApprovals` (T-0140 section D2,
//! `DESIGN-REVIEW-3.md` §1, and Change 2).
//!
//! One statement per combination of `(filter, workspace, cursor)` with no `OR`
//! on `state`, `workspace_id`, or `cursor`:
//! - `waiting` uses explicit `CROSS JOIN` driving order so SQLite uses
//!   `durable_action_approvals_by_workspace (workspace_id, kind, state,
//!   approval_id)` both before and after `ANALYZE`, reading zero decided rows.
//! - `all` disqualifies the secondary indexes (`+a.kind`, `+a.workspace_id`)
//!   so SQLite walks the primary key (`sqlite_autoindex_durable_action_approvals_1`)
//!   downwards with no temp B-tree sort in all four cases (with and without a
//!   cursor, with and without a workspace), both before and after `ANALYZE`.
use super::sql_columns::{text_value, time_value};
use central_link_protocol::mcp_control_plane_rpc::ApprovalListFilter;
use central_storage::{SafeInteger, SqlValue, Statement, StoreFailure};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_ids::WorkspaceId;
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::McpToolApprovalId;

macro_rules! approval_select {
    ($from_and_where:literal) => {
        concat!(
            "SELECT a.approval_id,a.kind,a.workspace_id,a.requester_person_id,a.requester_org_revision,a.requester_person_revision,a.state,a.resolution_reason,a.decided_by_person_id,a.decided_at,a.expires_at,a.detail_json,a.created_at,a.updated_at,d.operation_id,d.caller_kind,d.caller_person_id,d.source_session_id,d.source_machine_id,d.source_router_run_id,d.source_bot_id,d.attachment_id,w.attachment_alias,d.account_id,d.account_generation,d.tool_name,d.intent_digest,d.required_approver_person_id,d.admission_revisions_json,d.consume_deadline_ms,d.consumed_at,d.armed_lease_id,c.ownership_kind AS account_ownership_kind,c.owner_person_id AS account_owner_person_id ",
            $from_and_where,
            " ORDER BY a.approval_id DESC LIMIT ?"
        )
    };
}

/// Build the exact SQLite statement for one scan batch of `mcp_tool_call`
/// approvals, newest first, reading up to `batch_size` rows.
pub(super) fn list_tool_approvals_statement(
    workspace: Option<&WorkspaceId>,
    filter: ApprovalListFilter,
    cursor: Option<&McpToolApprovalId>,
    batch_size: u16,
    now: Timestamp,
) -> Result<Statement, StoreFailure> {
    let read_limit = SqlValue::Integer(
        SafeInteger::new(i64::from(batch_size))
            .map_err(|_| corrupt("durable_action_approvals.page_limit"))?,
    );
    Ok(match (filter, workspace, cursor) {
        (ApprovalListFilter::Waiting, Some(ws), None) => Statement {
            sql: approval_select!(
                "FROM durable_action_approvals a CROSS JOIN mcp_tool_approval_details d ON d.approval_id=a.approval_id CROSS JOIN workspace_mcp_attachments w ON w.attachment_id=d.attachment_id LEFT JOIN mcp_connected_accounts c ON c.account_id=d.account_id WHERE a.workspace_id=? AND a.kind='mcp_tool_call' AND a.state='pending' AND a.expires_at>?"
            ),
            args: vec![text_value(ws), time_value(now), read_limit],
        },
        (ApprovalListFilter::Waiting, Some(ws), Some(cursor)) => Statement {
            sql: approval_select!(
                "FROM durable_action_approvals a CROSS JOIN mcp_tool_approval_details d ON d.approval_id=a.approval_id CROSS JOIN workspace_mcp_attachments w ON w.attachment_id=d.attachment_id LEFT JOIN mcp_connected_accounts c ON c.account_id=d.account_id WHERE a.workspace_id=? AND a.kind='mcp_tool_call' AND a.state='pending' AND a.expires_at>? AND a.approval_id<?"
            ),
            args: vec![
                text_value(ws),
                time_value(now),
                text_value(cursor),
                read_limit,
            ],
        },
        (ApprovalListFilter::Waiting, None, None) => Statement {
            sql: approval_select!(
                "FROM directory_workspaces ws CROSS JOIN durable_action_approvals a ON a.workspace_id=ws.workspace_id CROSS JOIN mcp_tool_approval_details d ON d.approval_id=a.approval_id CROSS JOIN workspace_mcp_attachments w ON w.attachment_id=d.attachment_id LEFT JOIN mcp_connected_accounts c ON c.account_id=d.account_id WHERE a.kind='mcp_tool_call' AND a.state='pending' AND a.expires_at>?"
            ),
            args: vec![time_value(now), read_limit],
        },
        (ApprovalListFilter::Waiting, None, Some(cursor)) => Statement {
            sql: approval_select!(
                "FROM directory_workspaces ws CROSS JOIN durable_action_approvals a ON a.workspace_id=ws.workspace_id CROSS JOIN mcp_tool_approval_details d ON d.approval_id=a.approval_id CROSS JOIN workspace_mcp_attachments w ON w.attachment_id=d.attachment_id LEFT JOIN mcp_connected_accounts c ON c.account_id=d.account_id WHERE a.kind='mcp_tool_call' AND a.state='pending' AND a.expires_at>? AND a.approval_id<?"
            ),
            args: vec![time_value(now), text_value(cursor), read_limit],
        },
        (ApprovalListFilter::All, Some(ws), None) => Statement {
            sql: approval_select!(
                "FROM durable_action_approvals a CROSS JOIN mcp_tool_approval_details d ON d.approval_id=a.approval_id CROSS JOIN workspace_mcp_attachments w ON w.attachment_id=d.attachment_id LEFT JOIN mcp_connected_accounts c ON c.account_id=d.account_id WHERE +a.workspace_id=? AND +a.kind='mcp_tool_call'"
            ),
            args: vec![text_value(ws), read_limit],
        },
        (ApprovalListFilter::All, Some(ws), Some(cursor)) => Statement {
            sql: approval_select!(
                "FROM durable_action_approvals a CROSS JOIN mcp_tool_approval_details d ON d.approval_id=a.approval_id CROSS JOIN workspace_mcp_attachments w ON w.attachment_id=d.attachment_id LEFT JOIN mcp_connected_accounts c ON c.account_id=d.account_id WHERE +a.workspace_id=? AND +a.kind='mcp_tool_call' AND a.approval_id<?"
            ),
            args: vec![text_value(ws), text_value(cursor), read_limit],
        },
        (ApprovalListFilter::All, None, None) => Statement {
            sql: approval_select!(
                "FROM durable_action_approvals a CROSS JOIN mcp_tool_approval_details d ON d.approval_id=a.approval_id CROSS JOIN workspace_mcp_attachments w ON w.attachment_id=d.attachment_id LEFT JOIN mcp_connected_accounts c ON c.account_id=d.account_id WHERE +a.kind='mcp_tool_call'"
            ),
            args: vec![read_limit],
        },
        (ApprovalListFilter::All, None, Some(cursor)) => Statement {
            sql: approval_select!(
                "FROM durable_action_approvals a CROSS JOIN mcp_tool_approval_details d ON d.approval_id=a.approval_id CROSS JOIN workspace_mcp_attachments w ON w.attachment_id=d.attachment_id LEFT JOIN mcp_connected_accounts c ON c.account_id=d.account_id WHERE +a.kind='mcp_tool_call' AND a.approval_id<?"
            ),
            args: vec![text_value(cursor), read_limit],
        },
    })
}
