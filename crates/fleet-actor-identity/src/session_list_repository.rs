//! Checked read statements for address lookup and bounded session listing.
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query_as::query_as, types::Type,
};
use workspace_ids::{CentralSessionId, MachineId, SessionId};

use super::{SessionRepository, decode_optional, store_error};
use crate::SessionState;
use crate::session_row::StoredSessionRow;

macro_rules! read_many {
    ($row:ident, $file:literal $(, $input:expr)* $(,)?) => {{
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file_as!($row, $file $(, $input)*);
        query_as::<_, $row>(include_str!(concat!("../", $file)))$(.bind($input))*
    }};
}

impl<Transaction: CentralTransaction> SessionRepository<'_, Transaction>
where
    <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
    String: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<String>: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    i64: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
{
    pub(crate) async fn by_address(
        &mut self,
        machine: &MachineId,
        harness: &SessionId,
    ) -> Result<SessionState, StoreFailure> {
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file_as!(
            StoredSessionRow,
            "src/queries/session_by_address.sql",
            machine.as_str(),
            harness.as_str()
        );
        decode_optional(
            query_as::<_, StoredSessionRow>(include_str!("queries/session_by_address.sql"))
                .bind(machine.as_str().to_owned())
                .bind(harness.as_str().to_owned())
                .fetch_optional(self.tx.executor())
                .await,
        )
    }

    pub(crate) async fn list_org_first(
        &mut self,
        bound_since: &str,
        limit: i64,
    ) -> Result<Vec<SessionState>, StoreFailure> {
        decode_rows(
            read_many!(
                StoredSessionRow,
                "src/queries/list_org_sessions_first.sql",
                bound_since.to_owned(),
                limit
            )
            .fetch_all(self.tx.executor())
            .await,
        )
    }

    pub(crate) async fn list_org_after(
        &mut self,
        bound_since: &str,
        cursor_bound_at: &str,
        cursor_session_id: &CentralSessionId,
        limit: i64,
    ) -> Result<Vec<SessionState>, StoreFailure> {
        decode_rows(
            read_many!(
                StoredSessionRow,
                "src/queries/list_org_sessions_after.sql",
                bound_since.to_owned(),
                cursor_bound_at.to_owned(),
                cursor_session_id.as_str().to_owned(),
                limit
            )
            .fetch_all(self.tx.executor())
            .await,
        )
    }

    pub(crate) async fn list_machine_first(
        &mut self,
        machine: &MachineId,
        bound_since: &str,
        limit: i64,
    ) -> Result<Vec<SessionState>, StoreFailure> {
        decode_rows(
            read_many!(
                StoredSessionRow,
                "src/queries/list_machine_sessions_first.sql",
                machine.as_str().to_owned(),
                bound_since.to_owned(),
                limit
            )
            .fetch_all(self.tx.executor())
            .await,
        )
    }

    pub(crate) async fn list_machine_after(
        &mut self,
        machine: &MachineId,
        bound_since: &str,
        cursor_bound_at: &str,
        cursor_session_id: &CentralSessionId,
        limit: i64,
    ) -> Result<Vec<SessionState>, StoreFailure> {
        decode_rows(
            read_many!(
                StoredSessionRow,
                "src/queries/list_machine_sessions_after.sql",
                machine.as_str().to_owned(),
                bound_since.to_owned(),
                cursor_bound_at.to_owned(),
                cursor_session_id.as_str().to_owned(),
                limit
            )
            .fetch_all(self.tx.executor())
            .await,
        )
    }
}

fn decode_rows(
    result: Result<Vec<StoredSessionRow>, sqlx_core::error::Error>,
) -> Result<Vec<SessionState>, StoreFailure> {
    result
        .map_err(store_error)?
        .into_iter()
        .map(StoredSessionRow::decode)
        .collect()
}
