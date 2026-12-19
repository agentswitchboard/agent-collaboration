//! Read-only signing metadata. No envelope or KEK material crosses this boundary.
use super::{KeyId, Lifecycle, Reply, STAGE_INTERVAL_MS, Summary, TICKET_SKEW_MS};
use crate::kek_ledger::{
    SerializedStoreTx, StatementStore, decode_i64_col, decode_opt_i64_col, decode_text_col,
};
use crate::ticket_key_custody_types::TicketKeyLifecycle;
use crate::ticket_key_envelope::{TICKET_KEY_ALGORITHM, TICKET_KEY_PURPOSE};
use central_storage::{SqlValue, Statement, StoreFailure};
use fleet_identity_protocol::{OrganizationId, UnixMillis};
use fleet_runtime_ports::{Clock, workspace_decode_error::corrupt};

macro_rules! metadata_query {
    ($suffix:literal) => {
        concat!("SELECT id, algorithm, lifecycle, lifecycle_generation, staged_at_ms,
           activated_at_ms, graced_at_ms, last_issued_expires_at_ms, retired_at_ms, revoked_at_ms
           FROM ticket_signing_keys WHERE organization_id = ? AND key_purpose = ?", $suffix)
    };
}
const LIST: &str = metadata_query!(" ORDER BY staged_at_ms DESC, id DESC");
const ONE: &str = metadata_query!(" AND id = ?");
const STAGED: &str = "SELECT id FROM ticket_signing_keys WHERE organization_id = ? AND key_purpose = ? AND lifecycle = 'staged' LIMIT 1";

fn args(org: &OrganizationId) -> Vec<SqlValue> {
    vec![
        SqlValue::Text(org.as_str().into()),
        SqlValue::Text(TICKET_KEY_PURPOSE.into()),
    ]
}

pub(super) fn millis(value: i64) -> Result<UnixMillis, StoreFailure> {
    value
        .try_into()
        .map_err(|_| corrupt("ticket_signing_keys.timestamp"))
}
fn id(row: &[SqlValue]) -> Result<KeyId, StoreFailure> {
    decode_text_col(row.first(), "id")?
        .try_into()
        .map_err(|_| corrupt("ticket_signing_keys.id"))
}

fn decode(row: &[SqlValue]) -> Result<Summary, StoreFailure> {
    let algorithm = decode_text_col(row.get(1), "algorithm")?;
    let lifecycle_generation = decode_i64_col(row.get(3), "lifecycle_generation")?;
    if algorithm != TICKET_KEY_ALGORITHM || lifecycle_generation < 1 {
        return Err(corrupt("ticket_signing_keys.algorithm or generation"));
    }
    let lifecycle =
        match TicketKeyLifecycle::parse_stored(&decode_text_col(row.get(2), "lifecycle")?)? {
            TicketKeyLifecycle::Staged => Lifecycle::Staged,
            TicketKeyLifecycle::Active => Lifecycle::Active,
            TicketKeyLifecycle::Grace => Lifecycle::Grace,
            TicketKeyLifecycle::Retired => Lifecycle::Retired,
            TicketKeyLifecycle::Revoked => Lifecycle::Revoked,
        };
    let optional = |index: usize, column: &str| {
        decode_opt_i64_col(row.get(index), column)?
            .map(millis)
            .transpose()
    };
    let staged_at_ms = millis(decode_i64_col(row.get(4), "staged_at_ms")?)?;
    let last_issued_expires_at_ms = optional(7, "last_issued_expires_at_ms")?;
    let earliest_activate_at_ms = (lifecycle == Lifecycle::Staged)
        .then(|| millis(staged_at_ms.0.saturating_add(STAGE_INTERVAL_MS)))
        .transpose()?;
    let earliest_retire_at_ms = match lifecycle {
        Lifecycle::Retired | Lifecycle::Revoked => None,
        _ => last_issued_expires_at_ms
            .map(|expiry| millis(expiry.0.saturating_add(TICKET_SKEW_MS).saturating_add(1)))
            .transpose()?,
    };
    Ok(Summary {
        kid: id(row)?,
        algorithm,
        lifecycle,
        lifecycle_generation,
        staged_at_ms,
        earliest_activate_at_ms,
        activated_at_ms: optional(5, "activated_at_ms")?,
        graced_at_ms: optional(6, "graced_at_ms")?,
        last_issued_expires_at_ms,
        earliest_retire_at_ms,
        retired_at_ms: optional(8, "retired_at_ms")?,
        revoked_at_ms: optional(9, "revoked_at_ms")?,
    })
}

pub async fn list_ticket_signing_keys(
    store: &impl StatementStore,
    org: &OrganizationId,
    clock: &impl Clock,
) -> Result<Reply, StoreFailure> {
    let rows = store
        .read(Statement {
            sql: LIST,
            args: args(org),
        })
        .await?;
    Ok(Reply::Listed {
        now_ms: millis(clock.now().unix_millis())?,
        stage_interval_ms: u32::try_from(STAGE_INTERVAL_MS)
            .map_err(|_| StoreFailure::Unavailable)?,
        retire_skew_ms: u32::try_from(TICKET_SKEW_MS).map_err(|_| StoreFailure::Unavailable)?,
        keys: rows
            .rows
            .iter()
            .map(|row| decode(row))
            .collect::<Result<_, _>>()?,
    })
}

pub(super) async fn key(
    tx: &mut impl SerializedStoreTx,
    org: &OrganizationId,
    kid: &KeyId,
) -> Result<Option<Summary>, StoreFailure> {
    let mut args = args(org);
    args.push(SqlValue::Text(kid.to_string()));
    tx.read(Statement { sql: ONE, args })
        .await?
        .rows
        .first()
        .map(|row| decode(row))
        .transpose()
}

pub(super) async fn existing(
    tx: &mut impl SerializedStoreTx,
    org: &OrganizationId,
    staged: bool,
) -> Result<Option<KeyId>, StoreFailure> {
    let sql = if staged {
        STAGED
    } else {
        crate::ticket_key_custody_sql::SELECT_ACTIVE_KEY_ID_SQL
    };
    let rows = tx
        .read(Statement {
            sql,
            args: args(org),
        })
        .await?;
    match rows.rows.as_slice() {
        [] => Ok(None),
        [row] => id(row).map(Some),
        _ => Err(corrupt("ticket_signing_keys.active")),
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "metadata_test.rs"]
mod tests;
