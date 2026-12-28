//! Checked read statements for address lookup, bounded session listing and
//! ended-since pages.
use central_storage::StoreFailure;
use fleet_identity_protocol::{EndedSessionCause, SessionTime};
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{SkippedStoredRows, workspace_decode_error::corrupt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, from_row::FromRow, query::query, query_as::query_as, row::Row, types::Type,
};
use workspace_ids::{CentralSessionId, MachineId, SessionId};

use super::{SessionRepository, decode_optional, store_error};
use crate::SessionState;
use crate::session_row::{StoredSessionRow, decode_time, parse};

/// Preserve the exact storage position even when SQLx cannot decode another
/// column (for example, a text attachment generation). Query failures still
/// abort the whole read.
pub(crate) struct ListedRow<T> {
    pub(crate) time: String,
    pub(crate) id: String,
    pub(crate) decoded: Result<T, StoreFailure>,
}

macro_rules! read_many {
    (page $row:ident, $time:literal, $file:literal $(, $input:expr)* $(,)?) => {{
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file_as!($row, $file $(, $input)*);
        query::<Transaction::Database>(include_str!(concat!("../", $file)))$(.bind($input))*
            .try_map(|row| {
                let id = row.try_get("central_session_id")?;
                let time = row.try_get($time)?;
                let decoded = match $row::from_row(&row) {
                    Ok(stored) => stored.decode(),
                    Err(error @ sqlx_core::error::Error::ColumnDecode { .. }) => Err(store_error(error)),
                    Err(error) => return Err(error),
                };
                Ok(ListedRow { time, id, decoded })
            })
    }};
    ($row:ident, $file:literal $(, $input:expr)* $(,)?) => {{
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file_as!($row, $file $(, $input)*);
        query_as::<_, $row>(include_str!(concat!("../", $file)))$(.bind($input))*
    }};
}

/// One stored ending of a machine's session, as an ended-since page lists it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct StoredEnding {
    pub(crate) session_id: CentralSessionId,
    pub(crate) agent_session_id: SessionId,
    pub(crate) cause: EndedSessionCause,
    pub(crate) at: central_engine_model::EngineTime,
}

#[derive(sqlx::FromRow)]
pub(crate) struct StoredEndingRow {
    central_session_id: String,
    agent_session_id: String,
    settled_cause: Option<String>,
    settled_at: Option<String>,
}

impl StoredEndingRow {
    fn decode(self) -> Result<StoredEnding, StoreFailure> {
        let (Some(cause), Some(at)) = (self.settled_cause, self.settled_at) else {
            return Err(corrupt("actor_machine_sessions.settled_at"));
        };
        let cause = match cause.as_str() {
            "ended_for_good" => EndedSessionCause::EndedForGood {},
            "given_up" => EndedSessionCause::GivenUp {},
            "revoked" => EndedSessionCause::Revoked {},
            "machine_revoked" => EndedSessionCause::MachineRevoked {},
            _ => return Err(corrupt("actor_machine_sessions.settled_cause")),
        };
        Ok(StoredEnding {
            session_id: parse(&self.central_session_id, "central_session_id")?,
            agent_session_id: parse(&self.agent_session_id, "agent_session_id")?,
            cause,
            at: decode_time(at)?,
        })
    }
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
        agent_session: &SessionId,
    ) -> Result<SessionState, StoreFailure> {
        decode_optional(
            read_many!(
                StoredSessionRow,
                "src/queries/session_by_address.sql",
                machine.as_str().to_owned(),
                agent_session.as_str().to_owned()
            )
            .fetch_optional(self.tx.executor())
            .await,
        )
    }

    pub(crate) async fn list_org_first(
        &mut self,
        registered_since: &str,
        limit: i64,
    ) -> Result<Vec<ListedRow<SessionState>>, StoreFailure> {
        read_many!(
            page StoredSessionRow, "registered_at",
            "src/queries/list_org_sessions_first.sql",
            registered_since.to_owned(),
            limit
        )
        .fetch_all(self.tx.executor())
        .await
        .map_err(store_error)
    }

    pub(crate) async fn list_org_after(
        &mut self,
        registered_since: &str,
        cursor_registered_at: &str,
        cursor_session_id: &str,
        limit: i64,
    ) -> Result<Vec<ListedRow<SessionState>>, StoreFailure> {
        read_many!(
            page StoredSessionRow, "registered_at",
            "src/queries/list_org_sessions_after.sql",
            registered_since.to_owned(),
            cursor_registered_at.to_owned(),
            cursor_session_id.to_owned(),
            limit
        )
        .fetch_all(self.tx.executor())
        .await
        .map_err(store_error)
    }

    pub(crate) async fn list_machine_first(
        &mut self,
        machine: &MachineId,
        registered_since: &str,
        limit: i64,
    ) -> Result<Vec<ListedRow<SessionState>>, StoreFailure> {
        read_many!(
            page StoredSessionRow, "registered_at",
            "src/queries/list_machine_sessions_first.sql",
            machine.as_str().to_owned(),
            registered_since.to_owned(),
            limit
        )
        .fetch_all(self.tx.executor())
        .await
        .map_err(store_error)
    }

    pub(crate) async fn list_machine_after(
        &mut self,
        machine: &MachineId,
        registered_since: &str,
        cursor_registered_at: &str,
        cursor_session_id: &str,
        limit: i64,
    ) -> Result<Vec<ListedRow<SessionState>>, StoreFailure> {
        read_many!(
            page StoredSessionRow, "registered_at",
            "src/queries/list_machine_sessions_after.sql",
            machine.as_str().to_owned(),
            registered_since.to_owned(),
            cursor_registered_at.to_owned(),
            cursor_session_id.to_owned(),
            limit
        )
        .fetch_all(self.tx.executor())
        .await
        .map_err(store_error)
    }

    pub(crate) async fn list_workspace_first(
        &mut self,
        workspace: &workspace_ids::WorkspaceId,
        registered_since: &str,
        limit: i64,
    ) -> Result<Vec<ListedRow<SessionState>>, StoreFailure> {
        read_many!(
            page StoredSessionRow, "registered_at",
            "src/queries/list_workspace_first.sql",
            workspace.as_str().to_owned(),
            registered_since.to_owned(),
            limit
        )
        .fetch_all(self.tx.executor())
        .await
        .map_err(store_error)
    }

    pub(crate) async fn list_workspace_after(
        &mut self,
        workspace: &workspace_ids::WorkspaceId,
        registered_since: &str,
        cursor_registered_at: &str,
        cursor_session_id: &str,
        limit: i64,
    ) -> Result<Vec<ListedRow<SessionState>>, StoreFailure> {
        read_many!(
            page StoredSessionRow, "registered_at",
            "src/queries/list_workspace_after.sql",
            workspace.as_str().to_owned(),
            registered_since.to_owned(),
            cursor_registered_at.to_owned(),
            cursor_session_id.to_owned(),
            limit
        )
        .fetch_all(self.tx.executor())
        .await
        .map_err(store_error)
    }

    pub(crate) async fn list_workspace_machine_first(
        &mut self,
        workspace: &workspace_ids::WorkspaceId,
        machine: &MachineId,
        registered_since: &str,
        limit: i64,
    ) -> Result<Vec<ListedRow<SessionState>>, StoreFailure> {
        read_many!(
            page StoredSessionRow, "registered_at",
            "src/queries/list_workspace_machine_first.sql",
            workspace.as_str().to_owned(),
            machine.as_str().to_owned(),
            registered_since.to_owned(),
            limit
        )
        .fetch_all(self.tx.executor())
        .await
        .map_err(store_error)
    }

    pub(crate) async fn list_workspace_machine_after(
        &mut self,
        workspace: &workspace_ids::WorkspaceId,
        machine: &MachineId,
        registered_since: &str,
        cursor_registered_at: &str,
        cursor_session_id: &str,
        limit: i64,
    ) -> Result<Vec<ListedRow<SessionState>>, StoreFailure> {
        read_many!(
            page StoredSessionRow, "registered_at",
            "src/queries/list_workspace_machine_after.sql",
            workspace.as_str().to_owned(),
            machine.as_str().to_owned(),
            registered_since.to_owned(),
            cursor_registered_at.to_owned(),
            cursor_session_id.to_owned(),
            limit
        )
        .fetch_all(self.tx.executor())
        .await
        .map_err(store_error)
    }

    /// Stored endings of the machine's sessions in `(settled time, central
    /// id)` order, from `since` or after `(since, after)`.
    pub(crate) async fn ended_since(
        &mut self,
        machine: &MachineId,
        since: &SessionTime,
        after: Option<&CentralSessionId>,
        limit: u16,
    ) -> Result<(Vec<StoredEnding>, SkippedStoredRows), StoreFailure> {
        let wanted = usize::from(limit);
        let mut endings = Vec::new();
        let mut skipped = SkippedStoredRows::default();
        let mut position = after.map(|id| (since.as_str().to_owned(), id.as_str().to_owned()));
        while endings.len() < wanted {
            let rows = match &position {
                None => {
                    read_many!(
                        page StoredEndingRow, "settled_at",
                        "src/queries/list_ended_since_first.sql",
                        machine.as_str().to_owned(),
                        since.as_str().to_owned(),
                        i64::from(limit)
                    )
                    .fetch_all(self.tx.executor())
                    .await
                }
                Some((time, id)) => {
                    read_many!(
                        page StoredEndingRow, "settled_at",
                        "src/queries/list_ended_since_after.sql",
                        machine.as_str().to_owned(),
                        time.clone(),
                        id.clone(),
                        i64::from(limit)
                    )
                    .fetch_all(self.tx.executor())
                    .await
                }
            }
            .map_err(store_error)?;
            // Both predicates exclude NULL settlement times.
            position = rows
                .last()
                .filter(|_| rows.len() == wanted)
                .map(|row| (row.time.clone(), row.id.clone()));
            for row in rows {
                if let Some(ending) = skipped.readable(&row.id, row.decoded)? {
                    endings.push(ending);
                    if endings.len() == wanted {
                        break;
                    }
                }
            }
            if position.is_none() {
                break;
            }
        }
        Ok((endings, skipped))
    }

    pub(crate) async fn closed_sessions(
        &mut self,
        machine: &MachineId,
        request: &fleet_identity_protocol::ClosedMachineSessions,
    ) -> Result<Vec<fleet_identity_protocol::ClosedMachineSession>, StoreFailure> {
        let limit = i64::from(request.limit.get()) + 1;
        let rows = match (&request.after_closed_at, &request.after_session_id) {
            (None, None) => {
                read_many!(
                    StoredSessionRow,
                    "src/queries/list_closed_machine_sessions_first.sql",
                    machine.as_str().to_owned(),
                    limit
                )
                .fetch_all(self.tx.executor())
                .await
            }
            (Some(at), Some(id)) => {
                read_many!(
                    StoredSessionRow,
                    "src/queries/list_closed_machine_sessions_after.sql",
                    machine.as_str().to_owned(),
                    at.as_str().to_owned(),
                    id.as_str().to_owned(),
                    limit
                )
                .fetch_all(self.tx.executor())
                .await
            }
            _ => return Err(corrupt("closed session cursor")),
        }
        .map_err(store_error)?;
        // A missing row in a partial answer could incorrectly reopen a closed session.
        rows.into_iter()
            .map(|row| {
                let SessionState::Closed { session, closed_at } = row.decode()? else {
                    return Err(corrupt("closed session"));
                };
                Ok(fleet_identity_protocol::ClosedMachineSession {
                    central_session_id: session.launch.session_id,
                    agent_session_id: session.attachment.agent_session_id,
                    closed_at: crate::session_machine::wire_time(closed_at)
                        .map_err(|_| corrupt("closed_at"))?,
                })
            })
            .collect()
    }
}
