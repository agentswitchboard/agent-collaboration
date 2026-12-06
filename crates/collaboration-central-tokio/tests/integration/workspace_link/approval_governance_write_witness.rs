//! An independent write witness on Central's `approval_requests` for the V12
//! governance oracle.
//!
//! The oracle's provenance projection compares five columns, so a governance
//! step that rewrites an approval row to the same values, or changes a column
//! the projection does not select, leaves it equal. These fixture triggers
//! count every insert, update and delete on `approval_requests` in the oracle's
//! own Central store, so a collaboration step can require that it wrote no
//! approval row at all.
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_conformance::ConformanceResult as Result;
use collaboration_central_tokio::TokioWorkspaceHost;
use fleet_identity_protocol::OrganizationId;

/// The witness's DDL, installed only in the fixture's Central store.
///
/// `oracle_approval_request_writes` is a test-only counter, not a product table:
/// it lives only in this fixture's store, is written only by the triggers
/// below, and SQLite triggers cannot mint the UUIDv7 keys and timestamps that
/// product tables carry, so it keeps SQLite's own row id.
const INSTALL: [&str; 4] = [
    "CREATE TABLE oracle_approval_request_writes (write_id INTEGER PRIMARY KEY, kind TEXT NOT NULL)",
    "CREATE TRIGGER oracle_approval_request_inserted AFTER INSERT ON approval_requests
     BEGIN INSERT INTO oracle_approval_request_writes (kind) VALUES ('insert'); END",
    "CREATE TRIGGER oracle_approval_request_updated AFTER UPDATE ON approval_requests
     BEGIN INSERT INTO oracle_approval_request_writes (kind) VALUES ('update'); END",
    "CREATE TRIGGER oracle_approval_request_deleted AFTER DELETE ON approval_requests
     BEGIN INSERT INTO oracle_approval_request_writes (kind) VALUES ('delete'); END",
];

/// Installs the witness in the organization's Central store.
pub(super) async fn install(
    host: &TokioWorkspaceHost,
    organization: &OrganizationId,
) -> Result<()> {
    let installed = host
        .central(organization)
        .await?
        .runtime()
        .statement_host()
        .run_batch(StatementBatch {
            statements: INSTALL
                .into_iter()
                .map(|sql| GuardedStatement {
                    statement: Statement { sql, args: vec![] },
                    expect: RowExpectation::Any,
                })
                .collect(),
            alarm: AlarmUpdate::Unchanged,
        })
        .await?;
    if matches!(installed, BatchOutcome::Applied { .. }) {
        Ok(())
    } else {
        Err(format!("installing the approval write witness: {installed:?}").into())
    }
}

/// Every write the witness has counted on `approval_requests`.
pub(super) async fn writes(
    host: &TokioWorkspaceHost,
    organization: &OrganizationId,
) -> Result<i64> {
    let read = host
        .central(organization)
        .await?
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT count(*) FROM oracle_approval_request_writes",
            args: vec![],
        })
        .await?;
    match read.rows.as_slice() {
        [row] => match row.as_slice() {
            [SqlValue::Integer(count)] => Ok(i64::from(*count)),
            other => Err(format!("approval write count row {other:?}").into()),
        },
        other => Err(format!("approval write count rows {other:?}").into()),
    }
}
