//! Checked statements for a session's projected title (R57): the title a
//! registration names, the stored title and its sequence, and an ordered
//! update fenced on the session's current attachment.
use central_engine_model::EngineTime;
use central_storage::StoreFailure;
use fleet_identity_protocol::{
    SessionSummaryText, SessionTitle, SessionWorkingFolder, TitleSequence, UpdateSessionTitle,
};
use fleet_lent_transaction::CentralTransaction;
use fleet_machine_login::link_authority::ValidatedMachineConnection;
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query::query, query_as::query_as, types::Type,
};
use workspace_ids::CentralSessionId;

use super::{SessionRepository, require_one, store_error};

/// A session's stored title and the sequence it was stored at.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct StoredSessionTitle {
    pub(crate) title: Option<SessionTitle>,
    pub(crate) title_seq: TitleSequence,
}

#[derive(sqlx::FromRow)]
struct StoredTitleRow {
    title: Option<String>,
    title_seq: i64,
}

impl StoredTitleRow {
    fn decode(self) -> Result<StoredSessionTitle, StoreFailure> {
        Ok(StoredSessionTitle {
            title: self
                .title
                .map(SessionTitle::try_from)
                .transpose()
                .map_err(|_| corrupt("actor_machine_sessions.title"))?,
            title_seq: TitleSequence::try_from(self.title_seq)
                .map_err(|_| corrupt("actor_machine_sessions.title_seq"))?,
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
    /// The stored title of a session, by its central id alone.
    pub(crate) async fn session_title(
        &mut self,
        session: &CentralSessionId,
    ) -> Result<Option<StoredSessionTitle>, StoreFailure> {
        let session_id = session.as_str().to_owned();
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file_as!(
            StoredTitleRow,
            "src/queries/read_session_title.sql",
            session_id
        );
        query_as::<_, StoredTitleRow>(include_str!("queries/read_session_title.sql"))
            .bind(session_id)
            .fetch_optional(self.tx.executor())
            .await
            .map_err(store_error)?
            .map(StoredTitleRow::decode)
            .transpose()
    }

    pub(crate) async fn hide_side_session(
        &mut self,
        id: &CentralSessionId,
    ) -> Result<(), StoreFailure> {
        change_one!(
            self.tx,
            "src/queries/side_sessions/hide_side_session.sql",
            id.as_str().to_owned()
        )
    }

    pub(crate) async fn promote_side_session(
        &mut self,
        connection: &ValidatedMachineConnection,
        request: &fleet_identity_protocol::PromoteEphemeralSession,
        now: EngineTime,
    ) -> Result<bool, StoreFailure> {
        let at = format_utc_millis(now);
        let id = request.session_id.as_str().to_owned();
        let machine = connection.machine_id().as_str().to_owned();
        let enrollment = connection.enrollment_id().as_str().to_owned();
        let agent = request.agent_session_id.as_str().to_owned();
        let generation = request.attachment_generation.as_i64();
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file!(
            "src/queries/side_sessions/promote_side_session.sql",
            at,
            id,
            machine,
            enrollment,
            agent,
            generation
        );
        let result = query(include_str!(
            "queries/side_sessions/promote_side_session.sql"
        ))
        .bind(at)
        .bind(id)
        .bind(machine)
        .bind(enrollment)
        .bind(agent)
        .bind(generation)
        .execute(self.tx.executor())
        .await
        .map_err(store_error)?;
        Ok(Transaction::rows_affected(result) == 1)
    }

    /// Seed the first attachment's metadata at sequence zero.
    pub(crate) async fn record_registration_metadata(
        &mut self,
        session: &CentralSessionId,
        title: Option<SessionTitle>,
        working_folder: Option<SessionWorkingFolder>,
        summary: Option<SessionSummaryText>,
        now: EngineTime,
    ) -> Result<(), StoreFailure> {
        if title.is_none() && working_folder.is_none() && summary.is_none() {
            return Ok(());
        }
        let title = title.map(String::from);
        let working_folder = working_folder.map(String::from);
        let summary = summary.map(String::from);
        change_one!(
            self.tx,
            "src/queries/record_registered_session_title.sql",
            title,
            working_folder,
            summary,
            format_utc_millis(now),
            session.as_str().to_owned()
        )
    }

    /// Store an ordered title update. The statement changes the row only on
    /// the caller's current attachment, while the session is active, and when
    /// the update is numbered after the stored title; anything else changes no
    /// row and fails the transaction.
    pub(crate) async fn update_title(
        &mut self,
        connection: &ValidatedMachineConnection,
        update: &UpdateSessionTitle,
        now: EngineTime,
    ) -> Result<(), StoreFailure> {
        change_one!(
            self.tx,
            "src/queries/update_session_title.sql",
            update.title.as_str().to_owned(),
            update.title_seq.as_i64(),
            update
                .working_folder
                .as_ref()
                .map(|field| field.as_str().to_owned()),
            update
                .summary
                .as_ref()
                .map(|field| field.as_str().to_owned()),
            format_utc_millis(now),
            update.session_id.as_str().to_owned(),
            connection.machine_id().as_str().to_owned(),
            connection.enrollment_id().as_str().to_owned(),
            update.attachment_generation.as_i64(),
            update.title_seq.as_i64()
        )
    }
}
