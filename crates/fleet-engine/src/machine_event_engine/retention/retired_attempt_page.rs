use super::{
    AdminMachineKindRegistry, AttemptState, EngineHost, FleetEngine, FullAttemptProjection,
    RETIRED_ATTEMPT_SCAN_ROWS_PER_ITEM, RetiredAttemptSummary, StoreFailure,
    attempt_column_corruption, corrupt, decode_attempt_failure_class, decode_registered_admin_kind,
    encode_attempt_failure_detail, plan_retired_attempt_page,
};
use fleet_runtime_ports::CentralStore as _;

impl<'host, Host: EngineHost> FleetEngine<'host, Host> {
    /// A bounded ascending scan. Continue from the last examined ID until there
    /// is no continuation, even when a page contains no visible retired rows.
    pub async fn read_retired_attempt_page<AdminMachineKind: Copy + Eq + Send + Sync>(
        &self,
        registry: &AdminMachineKindRegistry<'_, AdminMachineKind>,
        skipped: &mut fleet_runtime_ports::SkippedStoredRows,
        after: Option<uuid::Uuid>,
        limit: u16,
    ) -> Result<
        (
            Vec<RetiredAttemptSummary<AdminMachineKind>>,
            Option<uuid::Uuid>,
        ),
        StoreFailure,
    > {
        let scan_limit = usize::from(limit) * usize::from(RETIRED_ATTEMPT_SCAN_ROWS_PER_ITEM);
        let read_limit = (i64::from(limit) * i64::from(RETIRED_ATTEMPT_SCAN_ROWS_PER_ITEM))
            .try_into()
            .map_err(|_| corrupt("limit"))?;
        let rows = self
            .central_store()
            .read(plan_retired_attempt_page(after, read_limit))
            .await?;
        let mut pending_rows = rows.rows.iter().peekable();
        let mut last_examined = None;
        let mut items = Vec::new();
        while items.len() < usize::from(limit) {
            let Some(row) = pending_rows.next() else {
                break;
            };
            let result = (|| {
                let projection = FullAttemptProjection::read_named(&rows, row)?;
                let raw_id = projection
                    .attempt_id
                    .text()
                    .map_err(attempt_column_corruption)?;
                let attempt_id = raw_id
                    .parse::<uuid::Uuid>()
                    .ok()
                    .filter(|id| id.get_version_num() == 7 && id.to_string() == raw_id)
                    .ok_or_else(|| corrupt("engine_work_attempts.attempt_id"))?;
                last_examined = Some(attempt_id);
                // The row cap precedes the state filter, so even a long run of
                // active attempts can only consume one bounded index range.
                match projection.state.text().map_err(attempt_column_corruption)? {
                    "failing" => return Ok(None),
                    "retired" => {}
                    _ => return Err(attempt_column_corruption(projection.state.corrupt())),
                }
                let admin_kind = projection
                    .machine_kind
                    .text()
                    .map_err(attempt_column_corruption)
                    .and_then(|kind| decode_registered_admin_kind(kind, registry));
                let subject_key = projection.subject_key.text().map(str::to_owned);
                let record = projection
                    .into_record_projection()
                    .decode_attempt_record()
                    .map_err(attempt_column_corruption)?;
                let AttemptState::Retired { retired_at } = record.state else {
                    return Err(corrupt("engine_work_attempts.state"));
                };
                let Some(admin_kind) = admin_kind? else {
                    return Ok(None);
                };
                Ok(Some(RetiredAttemptSummary {
                    attempt_id,
                    machine_kind: admin_kind,
                    subject_key: subject_key.map_err(attempt_column_corruption)?,
                    failure_class: decode_attempt_failure_class(record.last_failure.storage_tag())?,
                    failure_count: record.failure_count.get(),
                    retired_at,
                    last_failure_detail: encode_attempt_failure_detail(&record.last_failure),
                }))
            })();
            if let Some(Some(item)) = skipped.readable(
                fleet_runtime_ports::stored_values::string(&rows, row, "attempt_id").unwrap_or("-"),
                result,
            )? {
                items.push(item);
            }
        }
        let may_have_more = pending_rows.peek().is_some() || rows.rows.len() == scan_limit;
        Ok((items, last_examined.filter(|_| may_have_more)))
    }
}
