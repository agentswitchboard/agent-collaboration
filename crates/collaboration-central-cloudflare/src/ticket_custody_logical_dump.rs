use crate::{statement_store, store_wire::OwnedStatement, workspace_central_object::CentralObject};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use serde::{Deserialize, Serialize};
use sqlx_durable_object::DoConnection;
use worker::Result;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LogicalCellDump {
    column: String,
    kind: String,
    bytes: Vec<u8>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LogicalTableDump {
    table: String,
    row_count: usize,
    cells: Vec<LogicalCellDump>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LogicalDumpResponse {
    scope: String,
    unobserved: Vec<String>,
    tables: Vec<LogicalTableDump>,
}

pub(super) async fn run_logical_dump(central: &CentralObject) -> Result<LogicalDumpResponse> {
    run_logical_dump_on_connection(central.connection_ref()).await
}

pub(super) async fn run_logical_dump_on_connection(
    conn: &DoConnection,
) -> Result<LogicalDumpResponse> {
    let tables_outcome = statement_store::read(
        conn,
        OwnedStatement {
            sql: "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name".to_owned(),
            args: Vec::new(),
        },
    )
    .await
    .map_err(|err| worker::Error::RustError(err.to_string()))?;

    let mut tables = Vec::with_capacity(tables_outcome.rows.len());
    for table_row in tables_outcome.rows {
        let Some(SqlValue::Text(table_name)) = table_row.first() else {
            return Err(worker::Error::RustError(
                "invalid logical-dump table".into(),
            ));
        };
        let quoted_name = table_name.replace('"', "\"\"");
        let rows_outcome = statement_store::read(
            conn,
            OwnedStatement {
                sql: format!("SELECT * FROM \"{quoted_name}\""),
                args: Vec::new(),
            },
        )
        .await
        .map_err(|err| worker::Error::RustError(err.to_string()))?;
        let mut cells = Vec::new();
        for row in &rows_outcome.rows {
            for (idx, val) in row.iter().enumerate() {
                let col_name = rows_outcome
                    .columns
                    .get(idx)
                    .cloned()
                    .unwrap_or_else(|| format!("col_{idx}"));
                match val {
                    SqlValue::Blob(bytes) => cells.push(LogicalCellDump {
                        column: col_name,
                        kind: "blob".to_owned(),
                        bytes: bytes.clone(),
                    }),
                    SqlValue::Text(text) => cells.push(LogicalCellDump {
                        column: col_name,
                        kind: "text".to_owned(),
                        bytes: text.as_bytes().to_vec(),
                    }),
                    SqlValue::Null | SqlValue::Integer(_) => {}
                }
            }
        }
        tables.push(LogicalTableDump {
            table: table_name.clone(),
            row_count: rows_outcome.rows.len(),
            cells,
        });
    }

    Ok(LogicalDumpResponse {
        scope: "logical-do-sqlite-only".to_owned(),
        unobserved: vec![
            "do-physical-storage".to_owned(),
            "do-pitr".to_owned(),
            "do-backups".to_owned(),
        ],
        tables,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct WorkspaceControl {
    row_id: workspace_ids::RequestId,
    blob_payload: Vec<u8>,
    text_payload: String,
}

pub(super) async fn seed_workspace_control(
    conn: &DoConnection,
    control: WorkspaceControl,
) -> Result<bool> {
    let batch = StatementBatch {
        statements: vec![
            GuardedStatement {
                statement: Statement {
                    sql: "CREATE TABLE IF NOT EXISTS harness_scan_controls (id TEXT PRIMARY KEY NOT NULL, raw_sample BLOB NOT NULL, encoded_sample TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)",
                    args: vec![],
                },
                expect: RowExpectation::Any,
            },
            GuardedStatement {
                statement: Statement {
                    sql: "INSERT INTO harness_scan_controls VALUES (?, ?, ?, '2026-12-24T00:00:00Z', '2026-12-24T00:00:00Z')",
                    args: vec![
                        SqlValue::Text(control.row_id.to_string()),
                        SqlValue::Blob(control.blob_payload),
                        SqlValue::Text(control.text_payload),
                    ],
                },
                expect: RowExpectation::Exactly(1),
            },
        ],
        alarm: AlarmUpdate::Unchanged,
    };
    let outcome =
        statement_store::run_batch(conn, batch.into(), statement_store::AlarmPolicy::Ignore)
            .await
            .map_err(|err| worker::Error::RustError(err.to_string()))?;
    Ok(matches!(outcome, BatchOutcome::Applied { .. }))
}
