//! SQL statements and strict row decoders for `ticket_signing_keys` and
//! `central_revocation_log` (Track 1 v5 §4.1, §5).

use crate::kek_ledger::{
    StatementStore, decode_blob_col, decode_i64_col, decode_opt_i64_col, decode_opt_text_col,
    decode_text_col, sql_i64,
};
use crate::ticket_key_custody_types::{
    CentralRevocationEvent, CentralRevocationLogEntry, TicketKeyLifecycle,
};
use central_storage::{
    CorruptReason, GuardedStatement, RowExpectation, SqlValue, Statement, StoreFailure,
};
use fleet_identity_protocol::OrganizationId;

pub(crate) const INSERT_REVOCATION_LOG_SQL: &str = "INSERT INTO central_revocation_log (id, seq, event_kind, payload_json, created_at, updated_at) VALUES (?, COALESCE((SELECT MAX(seq) FROM central_revocation_log), 0) + 1, ?, ?, ?, ?)";

pub(crate) const READ_LATEST_REVOCATION_SEQ_SQL: &str =
    "SELECT COALESCE(MAX(seq), 0) FROM central_revocation_log";

pub(crate) const LIST_REVOCATION_LOG_SQL: &str =
    "SELECT id, seq, event_kind, payload_json, created_at FROM central_revocation_log ORDER BY seq";

pub(crate) const SELECT_KEY_META_SQL: &str = "SELECT id, organization_id, key_purpose, algorithm, lifecycle, lifecycle_generation, last_issued_expires_at_ms, staged_at_ms FROM ticket_signing_keys WHERE id = ? AND organization_id = ?";

pub(crate) const SELECT_ACTIVE_KEY_ID_SQL: &str = "SELECT id FROM ticket_signing_keys WHERE organization_id = ? AND key_purpose = ? AND lifecycle = 'active'";

pub(crate) const SELECT_ACTIVE_KEY_FULL_SQL: &str = "SELECT id, organization_id, key_purpose, algorithm, lifecycle, lifecycle_generation, public_key, wrapped_seed, kek_id, last_issued_expires_at_ms FROM ticket_signing_keys WHERE organization_id = ? AND key_purpose = ? AND lifecycle = 'active'";

pub(crate) const UPDATE_GRACE_ACTIVE_SQL: &str = "UPDATE ticket_signing_keys SET lifecycle = 'grace', lifecycle_generation = lifecycle_generation + 1, graced_at_ms = ?, updated_at = ? WHERE id = ? AND organization_id = ? AND key_purpose = ? AND lifecycle = 'active'";

pub(crate) const UPDATE_ACTIVATE_STAGED_SQL: &str = "UPDATE ticket_signing_keys SET lifecycle = 'active', lifecycle_generation = lifecycle_generation + 1, activated_at_ms = ?, updated_at = ? WHERE id = ? AND organization_id = ? AND key_purpose = ? AND lifecycle = 'staged' AND ? >= staged_at_ms + ? AND NOT EXISTS (SELECT 1 FROM ticket_signing_keys WHERE organization_id = ? AND key_purpose = ? AND lifecycle = 'active')";

pub(crate) const UPDATE_RETIRE_KEY_SQL: &str = "UPDATE ticket_signing_keys SET lifecycle = 'retired', lifecycle_generation = lifecycle_generation + 1, wrapped_seed = NULL, kek_id = NULL, retired_at_ms = ?, updated_at = ? WHERE id = ? AND organization_id = ? AND lifecycle IN ('staged', 'active', 'grace') AND (last_issued_expires_at_ms IS NULL OR ? > last_issued_expires_at_ms + ?)";

pub(crate) const UPDATE_REVOKE_KEY_SQL: &str = "UPDATE ticket_signing_keys SET lifecycle = 'revoked', lifecycle_generation = lifecycle_generation + 1, wrapped_seed = NULL, kek_id = NULL, revoked_at_ms = ?, updated_at = ? WHERE id = ? AND organization_id = ? AND lifecycle != 'revoked'";

pub(crate) const RESERVE_ISSUANCE_WATERMARK_SQL: &str = "UPDATE ticket_signing_keys SET last_issued_expires_at_ms = CASE WHEN last_issued_expires_at_ms IS NULL THEN ? ELSE MAX(last_issued_expires_at_ms, ?) END, updated_at = ? WHERE id = ? AND organization_id = ? AND lifecycle = 'active' AND lifecycle_generation = ?";

pub(crate) const GUARDED_RELEASE_CHECK_SQL: &str = "UPDATE ticket_signing_keys SET updated_at = ? WHERE id = ? AND organization_id = ? AND ((lifecycle = 'active' AND lifecycle_generation = ?) OR (lifecycle = 'grace' AND lifecycle_generation = ?))";

pub(crate) const ATOMIC_KEY_SET_SNAPSHOT_SQL: &str = "SELECT cut.cut_seq, k.id, k.organization_id, k.key_purpose, k.algorithm, k.lifecycle, k.public_key, k.wrapped_seed, k.kek_id FROM (SELECT COALESCE(MAX(seq), 0) AS cut_seq FROM central_revocation_log) AS cut LEFT JOIN ticket_signing_keys AS k ON k.organization_id = ? AND k.key_purpose = ? AND k.lifecycle IN ('staged', 'active', 'grace') ORDER BY k.id";

pub(crate) struct KeyMetaRow {
    pub lifecycle: TicketKeyLifecycle,
    pub lifecycle_generation: i64,
    pub last_issued_expires_at_ms: Option<i64>,
    pub staged_at_ms: i64,
}

pub(crate) struct ActiveKeyRow {
    pub kid: String,
    pub organization_id: String,
    pub key_purpose: String,
    pub algorithm: String,
    pub lifecycle_generation: i64,
    pub public_key: Vec<u8>,
    pub wrapped_seed: Vec<u8>,
    pub kek_id: String,
}

pub(crate) struct SnapshotKeyRow {
    pub kid: String,
    pub organization_id: String,
    pub key_purpose: String,
    pub algorithm: String,
    pub lifecycle: TicketKeyLifecycle,
    pub public_key: Vec<u8>,
    pub wrapped_seed: Vec<u8>,
    pub kek_id: String,
}

pub(crate) fn append_revocation_log_statement(
    event_id: &str,
    event: &CentralRevocationEvent,
    now_rfc3339: &str,
    inject_fault: bool,
) -> Result<GuardedStatement, StoreFailure> {
    let payload_json = serde_json::to_string(event).map_err(|_| StoreFailure::Corrupt {
        reason: CorruptReason::BadValue {
            column: "payload_json".to_owned(),
        },
    })?;
    let event_kind_sql = if inject_fault {
        SqlValue::Null
    } else {
        SqlValue::Text(event.event_kind().to_owned())
    };
    Ok(GuardedStatement {
        statement: Statement {
            sql: INSERT_REVOCATION_LOG_SQL,
            args: vec![
                SqlValue::Text(event_id.to_owned()),
                event_kind_sql,
                SqlValue::Text(payload_json),
                SqlValue::Text(now_rfc3339.to_owned()),
                SqlValue::Text(now_rfc3339.to_owned()),
            ],
        },
        expect: RowExpectation::Exactly(1),
    })
}

pub(crate) async fn read_key_meta<S: StatementStore>(
    store: &S,
    organization_id: &OrganizationId,
    kid: &str,
) -> Result<Option<KeyMetaRow>, StoreFailure> {
    let outcome = store
        .read(Statement {
            sql: SELECT_KEY_META_SQL,
            args: vec![
                SqlValue::Text(kid.to_owned()),
                SqlValue::Text(organization_id.as_str().to_owned()),
            ],
        })
        .await?;
    let Some(row) = outcome.rows.first() else {
        return Ok(None);
    };
    let lifecycle_raw = decode_text_col(row.get(4), "lifecycle")?;
    let lifecycle = TicketKeyLifecycle::parse_stored(&lifecycle_raw)?;
    Ok(Some(KeyMetaRow {
        lifecycle,
        lifecycle_generation: decode_i64_col(row.get(5), "lifecycle_generation")?,
        last_issued_expires_at_ms: decode_opt_i64_col(row.get(6), "last_issued_expires_at_ms")?,
        staged_at_ms: decode_i64_col(row.get(7), "staged_at_ms")?,
    }))
}

pub(crate) async fn read_active_key_id<S: StatementStore>(
    store: &S,
    organization_id: &OrganizationId,
    purpose: &str,
) -> Result<Option<String>, StoreFailure> {
    let outcome = store
        .read(Statement {
            sql: SELECT_ACTIVE_KEY_ID_SQL,
            args: vec![
                SqlValue::Text(organization_id.as_str().to_owned()),
                SqlValue::Text(purpose.to_owned()),
            ],
        })
        .await?;
    let Some(row) = outcome.rows.first() else {
        return Ok(None);
    };
    Ok(Some(decode_text_col(row.first(), "id")?))
}

pub(crate) async fn read_active_key_full<S: StatementStore>(
    store: &S,
    organization_id: &OrganizationId,
    purpose: &str,
) -> Result<Option<ActiveKeyRow>, StoreFailure> {
    let outcome = store
        .read(Statement {
            sql: SELECT_ACTIVE_KEY_FULL_SQL,
            args: vec![
                SqlValue::Text(organization_id.as_str().to_owned()),
                SqlValue::Text(purpose.to_owned()),
            ],
        })
        .await?;
    let Some(row) = outcome.rows.first() else {
        return Ok(None);
    };
    let lifecycle_raw = decode_text_col(row.get(4), "lifecycle")?;
    let lifecycle = TicketKeyLifecycle::parse_stored(&lifecycle_raw)?;
    if lifecycle != TicketKeyLifecycle::Active {
        return Err(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue {
                column: "lifecycle".to_owned(),
            },
        });
    }
    let wrapped_seed = decode_blob_col(row.get(7), "wrapped_seed")?;
    let kek_id = decode_text_col(row.get(8), "kek_id")?;
    Ok(Some(ActiveKeyRow {
        kid: decode_text_col(row.first(), "id")?,
        organization_id: decode_text_col(row.get(1), "organization_id")?,
        key_purpose: decode_text_col(row.get(2), "key_purpose")?,
        algorithm: decode_text_col(row.get(3), "algorithm")?,
        lifecycle_generation: decode_i64_col(row.get(5), "lifecycle_generation")?,
        public_key: decode_blob_col(row.get(6), "public_key")?,
        wrapped_seed,
        kek_id,
    }))
}

pub(crate) async fn read_latest_revocation_seq<S: StatementStore>(
    store: &S,
) -> Result<i64, StoreFailure> {
    let outcome = store
        .read(Statement {
            sql: READ_LATEST_REVOCATION_SEQ_SQL,
            args: Vec::new(),
        })
        .await?;
    let Some(row) = outcome.rows.first() else {
        return Ok(0);
    };
    decode_i64_col(row.first(), "seq")
}

/// Reads and strictly validates every row in `central_revocation_log`.
/// Unknown `event_kind` values or mismatched payloads fail explicitly with `StoreFailure::Corrupt`.
pub async fn list_revocation_log<S: StatementStore>(
    store: &S,
) -> Result<Vec<CentralRevocationLogEntry>, StoreFailure> {
    let outcome = store
        .read(Statement {
            sql: LIST_REVOCATION_LOG_SQL,
            args: Vec::new(),
        })
        .await?;
    let mut entries = Vec::with_capacity(outcome.rows.len());
    for row in &outcome.rows {
        let id = decode_text_col(row.first(), "id")?;
        let seq = decode_i64_col(row.get(1), "seq")?;
        let event_kind = decode_text_col(row.get(2), "event_kind")?;
        let payload_json = decode_text_col(row.get(3), "payload_json")?;
        let created_at = decode_text_col(row.get(4), "created_at")?;
        let event = CentralRevocationEvent::decode_stored(&event_kind, &payload_json)?;
        entries.push(CentralRevocationLogEntry {
            id,
            seq,
            event,
            created_at,
        });
    }
    Ok(entries)
}

pub(crate) async fn read_atomic_snapshot_rows<S: StatementStore>(
    store: &S,
    organization_id: &OrganizationId,
    purpose: &str,
) -> Result<(i64, Vec<SnapshotKeyRow>), StoreFailure> {
    let outcome = store
        .read(Statement {
            sql: ATOMIC_KEY_SET_SNAPSHOT_SQL,
            args: vec![
                SqlValue::Text(organization_id.as_str().to_owned()),
                SqlValue::Text(purpose.to_owned()),
            ],
        })
        .await?;
    let Some(first) = outcome.rows.first() else {
        return Err(StoreFailure::Corrupt {
            reason: CorruptReason::MissingColumn {
                column: "cut_seq".to_owned(),
            },
        });
    };
    let cut_seq = decode_i64_col(first.first(), "cut_seq")?;
    let mut keys = Vec::new();
    for row in &outcome.rows {
        let Some(kid) = decode_opt_text_col(row.get(1), "id")? else {
            continue;
        };
        let lifecycle_raw = decode_text_col(row.get(5), "lifecycle")?;
        let lifecycle = TicketKeyLifecycle::parse_stored(&lifecycle_raw)?;
        keys.push(SnapshotKeyRow {
            kid,
            organization_id: decode_text_col(row.get(2), "organization_id")?,
            key_purpose: decode_text_col(row.get(3), "key_purpose")?,
            algorithm: decode_text_col(row.get(4), "algorithm")?,
            lifecycle,
            public_key: decode_blob_col(row.get(6), "public_key")?,
            wrapped_seed: decode_blob_col(row.get(7), "wrapped_seed")?,
            kek_id: decode_text_col(row.get(8), "kek_id")?,
        });
    }
    Ok((cut_seq, keys))
}

pub(crate) fn sql_i64_checked(value: i64, column: &str) -> Result<SqlValue, StoreFailure> {
    sql_i64(value, column)
}
