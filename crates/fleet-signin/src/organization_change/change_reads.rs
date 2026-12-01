//! Reads of the organization's change records: the audit feed, one
//! supersession lookup, and the changes one operation recorded.
#[cfg(all(test, not(target_arch = "wasm32")))]
use super::StoredChangeRow;
use super::{
    AuditedOrganizationChange, OrganizationChangeRecord, StoredOrganizationChange, bad_value,
    corrupt, decode, integer, text,
};
use central_storage::{Statement, StoreFailure};
use fleet_runtime_ports::CentralStore;
use uuid::Uuid;

/// One page of the audit feed. The query leaves receipts out; one that
/// reaches the decoder anyway is reported as corrupt rather than shown.
pub async fn read_page(
    host: &impl CentralStore,
    after: Option<Uuid>,
    limit: u16,
) -> Result<Vec<AuditedOrganizationChange>, StoreFailure> {
    let cursor = after.map(|id| id.to_string()).unwrap_or_default();
    #[cfg(all(test, not(target_arch = "wasm32")))]
    let _ = sqlx::query_file_as!(
        StoredChangeRow,
        "src/queries/read_change_page.sql",
        &cursor,
        i64::from(limit)
    );
    let rows = host
        .read(Statement {
            sql: include_str!("../queries/read_change_page.sql"),
            args: vec![text(cursor), integer(i64::from(limit))?],
        })
        .await?;
    rows.rows
        .iter()
        .map(|row| match decode(&rows, row)? {
            StoredOrganizationChange::TargetedChange(change) => {
                Ok(AuditedOrganizationChange::TargetedChange(change))
            }
            StoredOrganizationChange::MachineAllowanceChanged(change) => {
                Ok(AuditedOrganizationChange::MachineAllowanceChanged(change))
            }
            StoredOrganizationChange::MachineAllowanceUnchanged(_) => {
                Err(corrupt("kind", "receipt in the audit feed"))
            }
        })
        .collect()
}

/// Find the predecessor ended by this approval's activation, without paging
/// through unrelated audit history. The operation key already stores this link.
pub async fn read_machine_supersession(
    host: &impl CentralStore,
    originating_request: &str,
) -> Result<Option<OrganizationChangeRecord>, StoreFailure> {
    #[cfg(all(test, not(target_arch = "wasm32")))]
    let _ = sqlx::query_file_as!(
        StoredChangeRow,
        "src/queries/read_machine_supersession.sql",
        originating_request,
    );
    let rows = host
        .read(Statement {
            sql: include_str!("../queries/read_machine_supersession.sql"),
            args: vec![text(originating_request)],
        })
        .await?;
    match rows.rows.as_slice() {
        [] => Ok(None),
        [row] => match decode(&rows, row)? {
            StoredOrganizationChange::TargetedChange(record) => Ok(Some(record)),
            StoredOrganizationChange::MachineAllowanceChanged(_)
            | StoredOrganizationChange::MachineAllowanceUnchanged(_) => {
                Err(bad_value("signin_change_records.machine_supersession"))
            }
        },
        _ => Err(bad_value("signin_change_records.machine_supersession")),
    }
}

/// Up to two changes whose request id begins with `originating:`, the
/// changes one operation recorded, whatever their kind or target, receipts
/// included. One indexed range read: an empty result means the operation id
/// is unused.
pub async fn read_operation_changes(
    host: &impl CentralStore,
    originating: &str,
) -> Result<Vec<StoredOrganizationChange>, StoreFailure> {
    // `;` follows `:`, so this range holds exactly the ids that begin with `originating:`.
    let first = format!("{originating}:");
    let past_last = format!("{originating};");
    #[cfg(all(test, not(target_arch = "wasm32")))]
    let _ = sqlx::query_file_as!(
        StoredChangeRow,
        "src/queries/read_operation_changes.sql",
        &first,
        &past_last,
    );
    let rows = host
        .read(Statement {
            sql: include_str!("../queries/read_operation_changes.sql"),
            args: vec![text(first), text(past_last)],
        })
        .await?;
    rows.rows.iter().map(|row| decode(&rows, row)).collect()
}
