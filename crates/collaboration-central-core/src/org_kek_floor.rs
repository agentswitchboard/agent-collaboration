//! Per-organization monotonic floor installation and restore detection.
use crate::kek_ledger::{
    KekLedgerPort, StatementStore, decode_bool_col, decode_u32_col, format_rfc3339_millis, sql_u32,
};
use crate::organization_roster::OrganizationRosterPort;
use crate::ticket_key_custody_types::OrgKekFenceError;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{Clock, IdSource};
use serde::{Deserialize, Serialize};

const ENSURE_ORG_FLOOR_SQL: &str = "INSERT OR IGNORE INTO org_kek_commit_floor (id, singleton_slot, kek_commit_floor_generation, needs_resweep, created_at, updated_at) VALUES (?, 'org', ?, 0, ?, ?)";
const SYNC_ORG_FLOOR_SQL: &str = "UPDATE org_kek_commit_floor SET needs_resweep = CASE WHEN kek_commit_floor_generation < ? THEN 1 ELSE needs_resweep END, kek_commit_floor_generation = MAX(kek_commit_floor_generation, ?), updated_at = ? WHERE singleton_slot = 'org'";
const INSTALL_ORG_FLOOR_SQL: &str = "UPDATE org_kek_commit_floor SET kek_commit_floor_generation = MAX(kek_commit_floor_generation, ?), updated_at = ? WHERE singleton_slot = 'org'";
const READ_ORG_FLOOR_SQL: &str = "SELECT kek_commit_floor_generation, needs_resweep FROM org_kek_commit_floor WHERE singleton_slot = 'org'";

/// Persisted org-store commit floor state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrgFloorState {
    pub kek_commit_floor_generation: u32,
    pub needs_resweep: bool,
}

/// Reads the org store's persisted KEK commit floor row, if initialized.
pub async fn read_org_floor_state<S: StatementStore>(
    org_store: &S,
) -> Result<Option<OrgFloorState>, OrgKekFenceError> {
    let outcome = org_store
        .read(Statement {
            sql: READ_ORG_FLOOR_SQL,
            args: Vec::new(),
        })
        .await?;
    let Some(row) = outcome.rows.first() else {
        return Ok(None);
    };
    Ok(Some(OrgFloorState {
        kek_commit_floor_generation: decode_u32_col(row.first(), "kek_commit_floor_generation")?,
        needs_resweep: decode_bool_col(row.get(1), "needs_resweep")?,
    }))
}

pub async fn verify_stamped_organization_in_roster<S: StatementStore, R: OrganizationRosterPort>(
    org_store: &S,
    roster: &R,
    expected_organization: &OrganizationId,
) -> Result<(), OrgKekFenceError> {
    let identity = org_store
        .read(Statement {
            sql: "SELECT id FROM signin_organization_identity LIMIT 2",
            args: Vec::new(),
        })
        .await?;
    // The existing identity decoder owns damaged and mismatched stamps.
    let [row] = identity.rows.as_slice() else {
        return Ok(());
    };
    let Some(SqlValue::Text(id)) = row.first() else {
        return Ok(());
    };
    if id != expected_organization.as_str() {
        return Ok(());
    }
    match roster.organization_exists(expected_organization).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(OrgKekFenceError::OrgNotInRoster {
            organization_id: expected_organization.clone(),
        }),
        Err(_) => Err(StoreFailure::Unavailable.into()),
    }
}

/// On each open, a matching organization stamp requires membership in `organization_roster`.
/// Missing membership returns [`OrgKekFenceError::OrgNotInRoster`] and an unreadable roster
/// returns [`StoreFailure::Unavailable`] before the ledger floor is read or installed.
///
/// New stores start at `ledger.write_floor()` with `needs_resweep = false`. Subsequent
/// opens only raise the floor and mark the store for resweep whenever it advances.
pub async fn sync_org_floor_from_ledger<S, L, C, I>(
    org_store: &S,
    ledger: &L,
    expected_organization: &OrganizationId,
    clock: &C,
    ids: &I,
) -> Result<OrgFloorState, OrgKekFenceError>
where
    S: StatementStore,
    L: KekLedgerPort + OrganizationRosterPort,
    C: Clock,
    I: IdSource,
{
    verify_stamped_organization_in_roster(org_store, ledger, expected_organization).await?;
    let ledger_floor = ledger.write_floor().await?;
    let now = format_rfc3339_millis(clock.now().unix_millis())?;
    let row_id = ids.new_id().hyphenated().to_string();
    let floor_sql = sql_u32(ledger_floor)?;
    let batch = StatementBatch {
        statements: vec![
            GuardedStatement {
                statement: Statement {
                    sql: ENSURE_ORG_FLOOR_SQL,
                    args: vec![
                        SqlValue::Text(row_id),
                        floor_sql.clone(),
                        SqlValue::Text(now.clone()),
                        SqlValue::Text(now.clone()),
                    ],
                },
                expect: RowExpectation::Any,
            },
            GuardedStatement {
                statement: Statement {
                    sql: SYNC_ORG_FLOOR_SQL,
                    args: vec![floor_sql.clone(), floor_sql, SqlValue::Text(now)],
                },
                expect: RowExpectation::Exactly(1),
            },
        ],
        alarm: AlarmUpdate::Unchanged,
    };
    match org_store.run_batch(batch).await? {
        BatchOutcome::Applied { .. } => {
            read_org_floor_state(org_store)
                .await?
                .ok_or(OrgKekFenceError::Store {
                    failure: StoreFailure::Unavailable,
                })
        }
        BatchOutcome::GuardFailed { .. }
        | BatchOutcome::ConstraintViolated { .. }
        | BatchOutcome::StatementRejected { .. } => Err(OrgKekFenceError::CommitConflict),
    }
}

/// Phase 3 barrier step (Track 1 §4.6): installs `kek_commit_floor_generation >= target`
/// in its own committed org-store transaction before any re-wrap sweep.
pub async fn install_org_commit_floor<S, C, I>(
    org_store: &S,
    target_generation: u32,
    clock: &C,
    ids: &I,
) -> Result<OrgFloorState, OrgKekFenceError>
where
    S: StatementStore,
    C: Clock,
    I: IdSource,
{
    let now = format_rfc3339_millis(clock.now().unix_millis())?;
    let row_id = ids.new_id().hyphenated().to_string();
    let target_sql = sql_u32(target_generation)?;
    let batch = StatementBatch {
        statements: vec![
            GuardedStatement {
                statement: Statement {
                    sql: ENSURE_ORG_FLOOR_SQL,
                    args: vec![
                        SqlValue::Text(row_id),
                        target_sql.clone(),
                        SqlValue::Text(now.clone()),
                        SqlValue::Text(now.clone()),
                    ],
                },
                expect: RowExpectation::Any,
            },
            GuardedStatement {
                statement: Statement {
                    sql: INSTALL_ORG_FLOOR_SQL,
                    args: vec![target_sql, SqlValue::Text(now)],
                },
                expect: RowExpectation::Exactly(1),
            },
        ],
        alarm: AlarmUpdate::Unchanged,
    };
    match org_store.run_batch(batch).await? {
        BatchOutcome::Applied { .. } => {
            read_org_floor_state(org_store)
                .await?
                .ok_or(OrgKekFenceError::Store {
                    failure: StoreFailure::Unavailable,
                })
        }
        BatchOutcome::GuardFailed { .. }
        | BatchOutcome::ConstraintViolated { .. }
        | BatchOutcome::StatementRejected { .. } => Err(OrgKekFenceError::CommitConflict),
    }
}

#[cfg(test)]
#[path = "org_kek_floor_test.rs"]
mod tests;
