use approval_request_protocol::CentralTime;
use central_engine_model::{EngineTime, supported_time};
use central_storage::{SqlValue, Statement, StoreFailure};
#[cfg(test)]
use fleet_engine::owner_sql::CheckedStorage;
use fleet_engine::{checked_engine_statement, checked_subject_projection};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_ids::RouterRunId;

use crate::{
    approval_store_scope::{ApprovalEnrollmentScope, ApprovalHolderScope, decode_holder_scope},
    approval_store_transaction::ApprovalStoreTransaction,
    approval_stored_tags::parse_stored_time,
};

checked_subject_projection!(StoredRunRow {
    router_run_id: String,
    organization_id: String,
    machine_id: String,
    enrollment_id: String,
    registration_order: i64,
    registered_at: String,
    retired_at: Option<String>,
    enrollment_cleanup_ms: Option<i64>,
    enrollment_cleanup_due_ms: Option<i64>,
    marker_cleanup_due_ms: Option<i64>,
    created_at: String,
    updated_at: String,
});

#[cfg(test)]
type CheckedRunRow = StoredRunRow<CheckedStorage>;

pub(crate) struct ApprovalRunRecord {
    pub scope: ApprovalHolderScope,
    pub registration_order: i64,
    pub retired_at: Option<EngineTime>,
    pub enrollment_cleanup_at: Option<EngineTime>,
}

pub(crate) async fn read_approval_run(
    transaction: &mut impl ApprovalStoreTransaction,
    run: &RouterRunId,
) -> Result<Option<ApprovalRunRecord>, StoreFailure> {
    let statement = checked_engine_statement!(
        query_file_as,
        [CheckedRunRow],
        "src/queries/read_approval_run.sql",
        run_id = run.as_str().to_owned(),
    );
    read_run_record(transaction, statement).await
}

pub(crate) async fn read_last_approval_run(
    transaction: &mut impl ApprovalStoreTransaction,
    scope: &ApprovalEnrollmentScope,
) -> Result<Option<ApprovalRunRecord>, StoreFailure> {
    let statement = checked_engine_statement!(
        query_file_as,
        [CheckedRunRow],
        "src/queries/read_last_approval_run.sql",
        organization_id = scope.organization_id.as_str().to_owned(),
        machine_id = scope.enrollment.machine_id.as_str().to_owned(),
        enrollment_id = scope.enrollment.enrollment_id.as_str().to_owned(),
    );
    read_run_record(transaction, statement).await
}

async fn read_run_record(
    transaction: &mut impl ApprovalStoreTransaction,
    statement: Statement,
) -> Result<Option<ApprovalRunRecord>, StoreFailure> {
    let outcome = transaction.read_approval_statement(statement).await?;
    match outcome.rows.as_slice() {
        [] => Ok(None),
        [row] => decode_run_row(StoredRunRow::read_named(&outcome, row)?).map(Some),
        _ => Err(corrupt("approval_store.unique_lookup")),
    }
}

fn decode_run_row(stored: StoredRunRow) -> Result<ApprovalRunRecord, StoreFailure> {
    let scope = decode_holder_scope(
        stored.organization_id.stored_text()?,
        stored.machine_id.stored_text()?,
        stored.enrollment_id.stored_text()?,
        stored.router_run_id.stored_text()?,
    )?;
    let SqlValue::Integer(order) = stored.registration_order.raw() else {
        return Err(corrupt("approval_router_runs.registration_order"));
    };
    if order.get() < 1 {
        return Err(corrupt("approval_router_runs.registration_order"));
    }
    let registered_at = parse_stored_time(stored.registered_at.stored_text()?, "registered_at")?;
    let created_at = parse_stored_time(stored.created_at.stored_text()?, "created_at")?;
    let updated_at = parse_stored_time(stored.updated_at.stored_text()?, "updated_at")?;
    let retired_at = stored
        .retired_at
        .stored_optional_text()?
        .map(|value| parse_stored_time(value, "retired_at"))
        .transpose()?;
    if created_at != registered_at
        || updated_at != retired_at.unwrap_or(registered_at)
        || retired_at.is_some_and(|time| time < registered_at)
    {
        return Err(corrupt("approval_router_runs.chronology"));
    }
    let enrollment_cleanup_at = match stored.enrollment_cleanup_ms.raw() {
        SqlValue::Null => None,
        SqlValue::Integer(value) => {
            let at = CentralTime::from_timestamp_millis(value.get())
                .filter(|at| supported_time(*at))
                .filter(|at| retired_at.is_some_and(|retired| retired <= *at))
                .ok_or_else(|| corrupt("approval_router_runs.enrollment_cleanup_ms"))?;
            Some(at)
        }
        SqlValue::Text(_) | SqlValue::Blob(_) => {
            return Err(corrupt("approval_router_runs.enrollment_cleanup_ms"));
        }
    };
    validate_cleanup_mark(
        stored.enrollment_cleanup_due_ms.raw(),
        enrollment_cleanup_at,
    )?;
    validate_cleanup_mark(stored.marker_cleanup_due_ms.raw(), retired_at)?;
    Ok(ApprovalRunRecord {
        scope,
        registration_order: order.get(),
        retired_at,
        enrollment_cleanup_at,
    })
}

fn validate_cleanup_mark(
    raw: &SqlValue,
    occurrence: Option<CentralTime>,
) -> Result<(), StoreFailure> {
    match raw {
        SqlValue::Null => Ok(()),
        SqlValue::Integer(value)
            if CentralTime::from_timestamp_millis(value.get()).is_some_and(|mark| {
                supported_time(mark)
                    && central_engine_model::on_five_minute_grid(mark)
                    && occurrence.is_some_and(|at| at <= mark)
            }) =>
        {
            Ok(())
        }
        SqlValue::Integer(_) | SqlValue::Text(_) | SqlValue::Blob(_) => {
            Err(corrupt("approval_router_runs.cleanup_due_ms"))
        }
    }
}
