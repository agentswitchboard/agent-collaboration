//! Checked read statements for address lookup, bounded session listing,
//! ended-since pages and the workspace collaboration a delegate may need.
use central_storage::StoreFailure;
use fleet_identity_protocol::{EndedSessionCause, SessionTime};
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query_as::query_as, types::Type,
};
use workspace_ids::{CentralSessionId, MachineId, SessionId, WorkspaceId};

use super::{SessionRepository, decode_optional, store_error};
use crate::SessionState;
use crate::session_row::{StoredSessionRow, decode_time, parse};

macro_rules! read_many {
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

#[derive(sqlx::FromRow)]
struct StoredCollaborationRow {
    state: String,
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
    ) -> Result<Vec<SessionState>, StoreFailure> {
        decode_rows(
            read_many!(
                StoredSessionRow,
                "src/queries/list_org_sessions_first.sql",
                registered_since.to_owned(),
                limit
            )
            .fetch_all(self.tx.executor())
            .await,
        )
    }

    pub(crate) async fn list_org_after(
        &mut self,
        registered_since: &str,
        cursor_registered_at: &str,
        cursor_session_id: &CentralSessionId,
        limit: i64,
    ) -> Result<Vec<SessionState>, StoreFailure> {
        decode_rows(
            read_many!(
                StoredSessionRow,
                "src/queries/list_org_sessions_after.sql",
                registered_since.to_owned(),
                cursor_registered_at.to_owned(),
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
        registered_since: &str,
        limit: i64,
    ) -> Result<Vec<SessionState>, StoreFailure> {
        decode_rows(
            read_many!(
                StoredSessionRow,
                "src/queries/list_machine_sessions_first.sql",
                machine.as_str().to_owned(),
                registered_since.to_owned(),
                limit
            )
            .fetch_all(self.tx.executor())
            .await,
        )
    }

    pub(crate) async fn list_machine_after(
        &mut self,
        machine: &MachineId,
        registered_since: &str,
        cursor_registered_at: &str,
        cursor_session_id: &CentralSessionId,
        limit: i64,
    ) -> Result<Vec<SessionState>, StoreFailure> {
        decode_rows(
            read_many!(
                StoredSessionRow,
                "src/queries/list_machine_sessions_after.sql",
                machine.as_str().to_owned(),
                registered_since.to_owned(),
                cursor_registered_at.to_owned(),
                cursor_session_id.as_str().to_owned(),
                limit
            )
            .fetch_all(self.tx.executor())
            .await,
        )
    }

    /// Stored endings of the machine's sessions in `(settled time, central
    /// id)` order, from `since` or after `(since, after)`.
    pub(crate) async fn ended_since(
        &mut self,
        machine: &MachineId,
        since: &SessionTime,
        after: Option<&CentralSessionId>,
        limit: i64,
    ) -> Result<Vec<StoredEnding>, StoreFailure> {
        let rows = match after {
            None => {
                read_many!(
                    StoredEndingRow,
                    "src/queries/list_ended_since_first.sql",
                    machine.as_str().to_owned(),
                    since.as_str().to_owned(),
                    limit
                )
                .fetch_all(self.tx.executor())
                .await
            }
            Some(after) => {
                read_many!(
                    StoredEndingRow,
                    "src/queries/list_ended_since_after.sql",
                    machine.as_str().to_owned(),
                    since.as_str().to_owned(),
                    after.as_str().to_owned(),
                    limit
                )
                .fetch_all(self.tx.executor())
                .await
            }
        };
        rows.map_err(store_error)?
            .into_iter()
            .map(StoredEndingRow::decode)
            .collect()
    }

    /// Whether the two workspaces work together now (D97). The pair is
    /// stored once, lower id first.
    pub(crate) async fn workspaces_collaborate(
        &mut self,
        one: &WorkspaceId,
        other: &WorkspaceId,
    ) -> Result<bool, StoreFailure> {
        let (lower, higher) = if one.as_str() < other.as_str() {
            (one, other)
        } else {
            (other, one)
        };
        let row = read_many!(
            StoredCollaborationRow,
            "src/queries/workspace_collaboration_state.sql",
            lower.as_str().to_owned(),
            higher.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(store_error)?;
        match row.map(|row| row.state) {
            None => Ok(false),
            Some(state) => match state.as_str() {
                "active" => Ok(true),
                "ended" => Ok(false),
                _ => Err(corrupt("workspace_collaborations.state")),
            },
        }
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
