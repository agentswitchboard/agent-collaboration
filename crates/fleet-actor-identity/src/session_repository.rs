//! Apply the session machine's row changes on a single lent transaction.
//! Every write is guarded on the state it was decided from, so a write that
//! finds the row changed affects nothing and fails the transaction.
use central_engine_model::EngineTime;
use central_storage::{GuardedStatement, StoreFailure};
use fleet_identity_protocol::{EnrollmentId, SessionKind};
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query::query, query_as::query_as, types::Type,
};
use workspace_ids::{CentralSessionId, MachineId};

use crate::session_row::{StoredSessionRow, end_name, program_name};
use crate::{RecordedSessionCreator, RegisteredSession, SecretBindingState, SessionState};

pub(crate) fn plan_secret_confirmation(
    session: &RegisteredSession,
    now: EngineTime,
) -> GuardedStatement {
    use fleet_runtime_ports::guarded_statements::{exact, text};

    exact(
        concat!(
            include_str!("../src/queries/confirm_session_secret.sql"),
            " AND machine_id=? AND enrollment_id=? AND agent_session_id=? AND workspace_id=?",
        ),
        vec![
            text(format_utc_millis(now)),
            text(session.launch.session_id.as_str()),
            text(session.secret_hash.stored()),
            text(session.launch.machine_id.as_str()),
            text(session.launch.enrollment_id.as_str()),
            text(session.launch.agent_session_id.as_str()),
            text(session.launch.workspace_id.as_str()),
        ],
    )
}

pub(crate) struct SessionRepository<'a, Transaction> {
    pub(crate) tx: &'a mut Transaction,
}

macro_rules! read_one {
    ($row:ident, $file:literal $(, $input:expr)* $(,)?) => {{
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file_as!($row, $file $(, $input)*);
        query_as::<_, $row>(include_str!(concat!("../", $file)))$(.bind($input))*
    }};
}

macro_rules! change_one {
    ($tx:expr, $file:literal $(, $input:expr)* $(,)?) => {{
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file!($file $(, $input)*);
        let result = query(include_str!(concat!("../", $file)))$(.bind($input))*
            .execute($tx.executor()).await.map_err(store_error)?;
        require_one::<Transaction>(result)
    }};
}

fn require_one<Transaction: CentralTransaction>(
    result: <Transaction::Database as Database>::QueryResult,
) -> Result<(), StoreFailure> {
    if Transaction::rows_affected(result) == 1 {
        Ok(())
    } else {
        Err(StoreFailure::Unavailable)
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
    pub(crate) async fn by_id(
        &mut self,
        machine: &MachineId,
        session: &CentralSessionId,
    ) -> Result<SessionState, StoreFailure> {
        decode_optional(
            read_one!(
                StoredSessionRow,
                "src/queries/session_by_id.sql",
                machine.as_str().to_owned(),
                session.as_str().to_owned()
            )
            .fetch_optional(self.tx.executor())
            .await,
        )
    }

    pub(crate) async fn for_approval_chain(
        &mut self,
        session: &CentralSessionId,
    ) -> Result<SessionState, StoreFailure> {
        decode_optional(
            read_one!(
                StoredSessionRow,
                "src/queries/session_for_approval_chain.sql",
                session.as_str().to_owned()
            )
            .fetch_optional(self.tx.executor())
            .await,
        )
    }

    pub(crate) async fn in_enrollment(
        &mut self,
        machine: &MachineId,
        enrollment: &EnrollmentId,
        session: &CentralSessionId,
    ) -> Result<SessionState, StoreFailure> {
        decode_optional(
            read_one!(
                StoredSessionRow,
                "src/queries/session_in_enrollment.sql",
                session.as_str().to_owned(),
                machine.as_str().to_owned(),
                enrollment.as_str().to_owned()
            )
            .fetch_optional(self.tx.executor())
            .await,
        )
    }

    pub(crate) async fn ordinary_parent(
        &mut self,
        child: &CentralSessionId,
        parent: &CentralSessionId,
        machine: &MachineId,
        enrollment: &EnrollmentId,
    ) -> Result<Option<(MachineId, EnrollmentId)>, StoreFailure> {
        let state = decode_optional(
            read_one!(
                StoredSessionRow,
                "src/queries/parent_scope.sql",
                child.as_str().to_owned(),
                parent.as_str().to_owned(),
                machine.as_str().to_owned(),
                enrollment.as_str().to_owned()
            )
            .fetch_optional(self.tx.executor())
            .await,
        )?;
        match state {
            SessionState::Active(session) | SessionState::Ended { session, .. }
                if matches!(session.launch.kind, SessionKind::Ordinary {}) =>
            {
                Ok(Some((
                    session.launch.machine_id,
                    session.launch.enrollment_id,
                )))
            }
            SessionState::Missing => Ok(None),
            SessionState::Active(_) | SessionState::Ended { .. } => {
                Err(corrupt("actor_delegates.parent_session_id"))
            }
        }
    }

    pub(crate) async fn persist(
        &mut self,
        prior: &SessionState,
        next: &SessionState,
        now: EngineTime,
    ) -> Result<(), StoreFailure> {
        use SessionState::{Active, Ended, Missing};
        if prior == next {
            return Ok(());
        }
        let updated_at = format_utc_millis(now);
        match (prior, next) {
            (Missing, Active(session)) => self.insert_session(session, updated_at).await,
            (Active(before), Active(after)) => self.rewrite_secret(before, after, updated_at).await,
            (Active(_), Ended { session, cause, at }) => {
                change_one!(
                    self.tx,
                    "src/queries/record_session_settlement.sql",
                    end_name(cause).to_owned(),
                    format_utc_millis(*at),
                    updated_at,
                    session.launch.session_id.as_str().to_owned()
                )
            }
            (Missing | Active(_) | Ended { .. }, Missing | Active(_) | Ended { .. }) => {
                Err(corrupt("actor_machine_sessions.transition"))
            }
        }
    }

    /// Store the ending of every still-active session of an enrollment that
    /// has ended, at `ended_at` and never before a session's registration
    /// (R15). Any number of rows, including none, may change.
    pub(crate) async fn settle_enrollment(
        &mut self,
        machine: &MachineId,
        enrollment: &EnrollmentId,
        ended_at: String,
    ) -> Result<(), StoreFailure> {
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file!(
            "src/queries/settle_ended_enrollment_sessions.sql",
            ended_at.clone(),
            ended_at.clone(),
            machine.as_str().to_owned(),
            enrollment.as_str().to_owned()
        );
        query(include_str!(
            "../src/queries/settle_ended_enrollment_sessions.sql"
        ))
        .bind(ended_at.clone())
        .bind(ended_at)
        .bind(machine.as_str().to_owned())
        .bind(enrollment.as_str().to_owned())
        .execute(self.tx.executor())
        .await
        .map_err(store_error)?;
        Ok(())
    }

    /// A crash-recovery rotation or a first confirmation, each a compare and
    /// set on the secret and binding it was decided from (D95, F9).
    async fn rewrite_secret(
        &mut self,
        before: &RegisteredSession,
        after: &RegisteredSession,
        updated_at: String,
    ) -> Result<(), StoreFailure> {
        if before.launch != after.launch || before.registered_at != after.registered_at {
            return Err(corrupt("actor_machine_sessions.launch"));
        }
        let session_id = before.launch.session_id.as_str().to_owned();
        let observed_hash = before.secret_hash.stored();
        match (before.binding, after.binding) {
            (SecretBindingState::Unconfirmed, SecretBindingState::Unconfirmed)
                if before.secret_hash != after.secret_hash =>
            {
                change_one!(
                    self.tx,
                    "src/queries/rotate_session_secret.sql",
                    after.secret_hash.stored(),
                    updated_at,
                    session_id,
                    observed_hash
                )
            }
            (SecretBindingState::Unconfirmed, SecretBindingState::Confirmed)
                if before.secret_hash == after.secret_hash =>
            {
                change_one!(
                    self.tx,
                    "src/queries/confirm_session_secret.sql",
                    updated_at,
                    session_id,
                    observed_hash
                )
            }
            _ => Err(corrupt("actor_machine_sessions.secret_binding_state")),
        }
    }

    async fn insert_session(
        &mut self,
        session: &RegisteredSession,
        now: String,
    ) -> Result<(), StoreFailure> {
        if session.binding != SecretBindingState::Unconfirmed {
            return Err(corrupt("actor_machine_sessions.secret_binding_state"));
        }
        let launch = &session.launch;
        let session_id = launch.session_id.as_str().to_owned();
        let (kind, parent) = match &launch.kind {
            SessionKind::Ordinary {} => ("ordinary".to_owned(), None),
            SessionKind::Delegate { parent } => {
                ("delegate".to_owned(), Some(parent.as_str().to_owned()))
            }
        };
        let (creator_kind, creator) = match &launch.creator {
            RecordedSessionCreator::Operator => ("operator".to_owned(), None),
            RecordedSessionCreator::Session(creator) => {
                ("session".to_owned(), Some(creator.as_str().to_owned()))
            }
        };
        change_one!(
            self.tx,
            "src/queries/insert_session_actor.sql",
            session_id.clone(),
            now.clone(),
            now.clone()
        )?;
        // A new session's binding is the query's literal 'unconfirmed'.
        change_one!(
            self.tx,
            "src/queries/insert_machine_session.sql",
            session_id.clone(),
            launch.machine_id.as_str().to_owned(),
            launch.enrollment_id.as_str().to_owned(),
            launch.agent_session_id.as_str().to_owned(),
            launch.workspace_id.as_str().to_owned(),
            program_name(&launch.agent_program).to_owned(),
            kind,
            creator_kind,
            creator,
            session.secret_hash.stored(),
            format_utc_millis(session.registered_at),
            now.clone(),
            now.clone()
        )?;
        if let Some(parent) = parent {
            change_one!(
                self.tx,
                "src/queries/insert_delegate.sql",
                session_id,
                parent,
                now.clone(),
                now
            )?;
        }
        Ok(())
    }
}

fn decode_optional(
    result: Result<Option<StoredSessionRow>, sqlx_core::error::Error>,
) -> Result<SessionState, StoreFailure> {
    result
        .map_err(store_error)?
        .map_or(Ok(SessionState::Missing), StoredSessionRow::decode)
}

fn store_error(error: sqlx_core::error::Error) -> StoreFailure {
    match error {
        sqlx_core::error::Error::ColumnNotFound(column)
        | sqlx_core::error::Error::ColumnDecode { index: column, .. } => corrupt(&column),
        _ => StoreFailure::Unavailable,
    }
}

#[path = "session_list_repository.rs"]
mod session_list_repository;
#[path = "workspace_collaboration_repository.rs"]
mod workspace_collaboration_repository;

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
#[path = "session_repository_test.rs"]
mod tests;
