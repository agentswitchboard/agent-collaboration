//! Each session's own keep-warm toggle in `keep_warm_session_toggles`. A
//! session with no row is on. `enabled` is 0 or 1; anything else is corrupt.
use super::{KeepWarmRepository, decode_times, require_one};
use crate::keep_warm::KeepWarmSessionToggle;
use central_engine_model::EngineTime;
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query::query, query_as::query_as, types::Type,
};
use workspace_ids::CentralSessionId;

#[derive(Clone, Debug, sqlx::FromRow)]
pub(crate) struct StoredKeepWarmToggleRow {
    pub(crate) session_id: String,
    pub(crate) enabled: i64,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
}

impl StoredKeepWarmToggleRow {
    pub(crate) fn decode(self) -> Result<KeepWarmSessionToggle, StoreFailure> {
        let enabled = match self.enabled {
            0 => false,
            1 => true,
            _ => return Err(corrupt("keep_warm_session_toggles.enabled")),
        };
        let (created_at, updated_at) = decode_times(
            &self.created_at,
            &self.updated_at,
            "keep_warm_session_toggles",
        )?;
        Ok(KeepWarmSessionToggle {
            session: self
                .session_id
                .try_into()
                .map_err(|_| corrupt("keep_warm_session_toggles.session_id"))?,
            enabled,
            created_at,
            updated_at,
        })
    }
}

impl<Transaction: CentralTransaction> KeepWarmRepository<'_, Transaction>
where
    <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
    String: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    i64: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
{
    pub(crate) async fn find_toggle(
        &mut self,
        session: &CentralSessionId,
    ) -> Result<Option<KeepWarmSessionToggle>, StoreFailure> {
        read_rows!(
            StoredKeepWarmToggleRow,
            "src/queries/read_keep_warm_session_toggle.sql",
            session.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(|_| StoreFailure::Unavailable)?
        .map(StoredKeepWarmToggleRow::decode)
        .transpose()
    }

    pub(crate) async fn insert_toggle(
        &mut self,
        row: &KeepWarmSessionToggle,
    ) -> Result<(), StoreFailure> {
        let inserted = change_rows!(
            self.tx,
            "src/queries/insert_keep_warm_session_toggle.sql",
            row.session.as_str().to_owned(),
            i64::from(row.enabled),
            format_utc_millis(row.created_at),
            format_utc_millis(row.updated_at)
        );
        require_one(inserted)
    }

    /// Replaces the toggle exactly as it was read: its value and its update
    /// time. A row changed since then affects nothing and fails the transaction.
    pub(crate) async fn replace_toggle(
        &mut self,
        prior: &KeepWarmSessionToggle,
        enabled: bool,
        updated_at: EngineTime,
    ) -> Result<(), StoreFailure> {
        let updated = change_rows!(
            self.tx,
            "src/queries/update_keep_warm_session_toggle.sql",
            i64::from(enabled),
            format_utc_millis(updated_at),
            prior.session.as_str().to_owned(),
            i64::from(prior.enabled),
            format_utc_millis(prior.updated_at)
        );
        require_one(updated)
    }
}
