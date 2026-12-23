use central_storage::{
    GuardedStatement, ReadOutcome, RowExpectation, SqlValue, Statement, StoreFailure,
};
use fleet_runtime_ports::stored_values::{json, string};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_model::{ActorIdentityId, RequestId, WorkspaceResult};

pub struct RetainedRequest {
    pub caller: ActorIdentityId,
    pub content_digest: String,
    pub answer: String,
}

pub struct RetainRequest<'a> {
    pub request_id: &'a RequestId,
    pub caller: &'a ActorIdentityId,
    pub digest: &'a str,
    pub answer: String,
    pub at: workspace_model::Timestamp,
}

pub fn strict_cutoff(now: workspace_model::Timestamp) -> workspace_model::Timestamp {
    now - chrono::Duration::hours(24)
}

/// The request log's content digest; the one definition lives in workspace-model
/// so the Router's outbox keeps the same digest for answered writes.
pub fn digest(operation: &impl serde::Serialize) -> Result<String, StoreFailure> {
    workspace_model::operation_content_digest(operation).map_err(|_| corrupt("operation"))
}
pub fn lookup_workspace_request(request: &RequestId, cutoff: &str) -> Statement {
    Statement {
        sql: "SELECT caller,content_digest,answer FROM workspace_request_log WHERE request_id=? AND created_at>?",
        args: vec![
            SqlValue::Text(request.to_string()),
            SqlValue::Text(cutoff.to_owned()),
        ],
    }
}
pub fn replay(
    rows: &ReadOutcome,
    caller: &ActorIdentityId,
    digest: &str,
) -> Result<Option<WorkspaceResult>, StoreFailure> {
    let Some(row) = rows.rows.first() else {
        return Ok(None);
    };
    if string(rows, row, "caller")? != caller.as_str()
        || string(rows, row, "content_digest")? != digest
    {
        return Ok(Some(WorkspaceResult::Refused(
            workspace_model::RefusalReason::RequestIdReused,
        )));
    }
    let answer: WorkspaceResult =
        json(string(rows, row, "answer")?, "workspace_request_log.answer")?;
    if matches!(
        answer,
        WorkspaceResult::Conflict
            | WorkspaceResult::OutcomeUnknown
            | WorkspaceResult::CentralUnavailable
    ) {
        return Err(corrupt("workspace_request_log.answer"));
    }
    Ok(Some(answer))
}
pub fn retain_workspace_request(
    request: &RequestId,
    caller: &ActorIdentityId,
    digest: &str,
    answer: &impl serde::Serialize,
    now: &str,
    cutoff: &str,
) -> Result<Vec<GuardedStatement>, StoreFailure> {
    let encoded = serde_json::to_string(answer).map_err(|_| corrupt("answer"))?;
    let text = |value: &str| SqlValue::Text(value.to_owned());
    Ok(vec![
        GuardedStatement {
            statement: Statement {
                sql: "INSERT INTO workspace_request_log (request_id,caller,content_digest,answer,created_at,updated_at) VALUES (?,?,?,?,?,?) ON CONFLICT(request_id) DO UPDATE SET caller=excluded.caller,content_digest=excluded.content_digest,answer=excluded.answer,created_at=excluded.created_at,updated_at=excluded.updated_at",
                args: vec![
                    text(request.as_str()),
                    text(caller.as_str()),
                    text(digest),
                    text(&encoded),
                    text(now),
                    text(now),
                ],
            },
            expect: RowExpectation::Exactly(1),
        },
        GuardedStatement {
            statement: Statement {
                sql: "DELETE FROM workspace_request_log WHERE rowid IN (
                    SELECT rowid FROM workspace_request_log WHERE created_at <= ?
                    ORDER BY created_at ASC LIMIT 64
                )",
                args: vec![text(cutoff)],
            },
            expect: RowExpectation::Any,
        },
    ])
}
