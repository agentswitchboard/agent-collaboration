use super::{MergeError, Path, metadata, regular};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
pub(super) async fn check(root: &Path) -> Result<(), MergeError> {
    for name in [
        "agent-communication/provider-operations.sqlite",
        "provider-operations.sqlite",
    ] {
        let path = root.join(name);
        let unreadable = |reason: String| MergeError::SwitchStateUnreadable {
            path: path.clone(),
            reason,
        };
        let mut present = false;
        for suffix in ["", "-wal", "-shm"] {
            let file = path.with_extension(format!("sqlite{suffix}"));
            if let Some(m) = metadata(&file).map_err(|e| unreadable(e.to_string()))? {
                if !regular(&m) || (!present && !suffix.is_empty()) {
                    return Err(unreadable(format!(
                        "invalid database or orphan sidecar {file:?}"
                    )));
                }
                present = true;
            }
        }
        if !present {
            continue;
        }
        let mut db = SqliteConnection::connect_with(
            &SqliteConnectOptions::new().filename(&path).read_only(true),
        )
        .await
        .map_err(|e| unreadable(e.to_string()))?;
        let active: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM provider_session_records
             WHERE target_endpoint_id = 'antigravity-local'
             AND (switch_id IS NOT NULL OR switch_phase IS NOT NULL OR switch_payload_json IS NOT NULL))",
        )
        .fetch_one(&mut db)
        .await
        .map_err(|e| unreadable(e.to_string()))?;
        db.close().await.map_err(|e| unreadable(e.to_string()))?;
        if active {
            return Err(MergeError::OutstandingAccountSwitch { path });
        }
    }
    Ok(())
}
