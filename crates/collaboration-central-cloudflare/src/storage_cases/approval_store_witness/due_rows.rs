//! The witness's due-row observation: the indexed approval expiry read and the
//! rows it billed, outside any applying transaction.
use std::sync::{Arc, Mutex};

use approval_request_protocol::CentralTime;
use central_engine_model::{DueListKind, due_list_query};
use serde_json::json;
use sqlx_durable_object::DoConnection;
use worker::{Response, State};

use super::witness_error;

const INDEXED_DUE_QUERY: &str =
    include_str!("../../../../fleet-engine/src/queries/read_projected_due_items.sql");

pub(super) async fn observe_due_rows(
    state: &State,
    cutoff_ms: i64,
    limit: usize,
) -> worker::Result<Response> {
    let cutoff = CentralTime::from_timestamp_millis(cutoff_ms)
        .ok_or_else(|| witness_error("deadline cutoff is out of range"))?;
    let bounds =
        due_list_query(DueListKind::ApprovalExpiries, cutoff, limit).map_err(witness_error)?;
    let billed_rows = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&billed_rows);
    let connection =
        DoConnection::new(state.storage()).with_fetch_observer(move |sql, rows_read| {
            if sql == INDEXED_DUE_QUERY
                && let Ok(mut observations) = observed.lock()
            {
                observations.push(rows_read);
            }
        });
    let entries = crate::statement_store::read_timed_due_entries(&connection, bounds)
        .await
        .map_err(witness_error)?;
    let rows = central_engine_model::readable_due_rows(entries)
        .map_err(|reason| witness_error(central_storage::StoreFailure::Corrupt { reason }))?;
    let reads = billed_rows.lock().map_err(witness_error)?;
    let rows: Vec<_> = rows
        .into_iter()
        .map(|row| {
            json!({
                "subject": row.key.0,
                "occurrenceMs": row.occurrence_ms,
                "effectiveDueMs": row.effective_due_ms,
            })
        })
        .collect();
    Response::from_json(&json!({ "rows": rows, "rowsRead": *reads }))
}
