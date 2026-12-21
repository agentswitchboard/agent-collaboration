use crate::{statement_store, store_wire::OwnedStatement, workspace_central_object::CentralObject};
use central_storage::SqlValue;
use serde::Serialize;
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
    let conn = central.connection_ref();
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
            continue;
        };
        if !table_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            continue;
        }
        let rows_outcome = statement_store::read(
            conn,
            OwnedStatement {
                sql: format!("SELECT * FROM \"{table_name}\""),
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
