//! Apply the session machine's row changes on a single lent transaction.
//! Every write is guarded on the state and attachment generation it was decided
//! from, so a write that finds the row changed affects nothing and fails the
//! transaction.
use central_engine_model::{EngineTime, IdSource};
use central_storage::{GuardedStatement, SqlValue, StoreFailure};
use fleet_identity_protocol::{AttachmentGeneration, EnrollmentId, SessionKind};
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query::query, query_as::query_as, types::Type,
};
use std::collections::BTreeMap;
use workspace_ids::{CentralSessionId, MachineId, SessionId};

use crate::session_row::{StoredSessionRow, end_name, program_name};
use crate::{RecordedSessionCreator, RegisteredSession, SecretBindingState, SessionState};

/// Guarded statement emitted for EVERY admitted session-link operation (both
/// `Unconfirmed` and `Confirmed` secrets) so a write prepared against an older
/// attachment or generation cannot commit after a move (D111).
pub(crate) fn plan_attachment_guard(
    session: &RegisteredSession,
    now: EngineTime,
) -> Result<GuardedStatement, StoreFailure> {
    use fleet_runtime_ports::guarded_statements::{exact, text};

    let generation = SqlValue::Integer(
        session
            .attachment
            .generation
            .as_i64()
            .try_into()
            .map_err(|_| corrupt("actor_machine_sessions.attachment_generation"))?,
    );
    match session.binding {
        SecretBindingState::Unconfirmed => Ok(exact(
            concat!(
                include_str!("../src/queries/confirm_session_secret.sql"),
                " AND current_machine_id=? AND current_enrollment_id=? AND current_agent_session_id=? AND workspace_id=?",
            ),
            vec![
                text(format_utc_millis(now)),
                text(session.launch.session_id.as_str()),
                text(session.secret_hash.stored()),
                generation,
                text(session.attachment.machine_id.as_str()),
                text(session.attachment.enrollment_id.as_str()),
                text(session.attachment.agent_session_id.as_str()),
                text(session.launch.workspace_id.as_str()),
            ],
        )),
        SecretBindingState::Confirmed => Ok(exact(
            include_str!("../src/queries/guard_confirmed_session_attachment.sql"),
            vec![
                text(session.launch.session_id.as_str()),
                text(session.secret_hash.stored()),
                text(session.attachment.machine_id.as_str()),
                text(session.attachment.enrollment_id.as_str()),
                text(session.attachment.agent_session_id.as_str()),
                generation,
                text(session.launch.workspace_id.as_str()),
            ],
        )),
    }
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

pub(crate) fn require_one<Transaction: CentralTransaction>(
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

    pub(crate) async fn by_claimed_address(
        &mut self,
        machine: &MachineId,
        agent_session: &SessionId,
    ) -> Result<SessionState, StoreFailure> {
        decode_optional(
            read_one!(
                StoredSessionRow,
                "src/queries/session_by_claimed_address.sql",
                machine.as_str().to_owned(),
                agent_session.as_str().to_owned()
            )
            .fetch_optional(self.tx.executor())
            .await,
        )
    }

    pub(crate) async fn by_central_ids(
        &mut self,
        ids: &[CentralSessionId],
    ) -> Result<
        BTreeMap<CentralSessionId, fleet_identity_protocol::DisplayStanding<SessionState>>,
        StoreFailure,
    > {
        let mut states = BTreeMap::new();
        if ids.is_empty() {
            return Ok(states);
        }
        let requested = serde_json::to_string(ids).map_err(|_| corrupt("central session ids"))?;
        use sqlx_core::{from_row::FromRow, row::Row};
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file_as!(
            StoredSessionRow,
            "src/queries/sessions_by_ids.sql",
            requested
        );
        let rows = query::<Transaction::Database>(include_str!("queries/sessions_by_ids.sql"))
            .bind(requested)
            .fetch_all(self.tx.executor())
            .await
            .map_err(store_error)?;
        let mut remaining = ids.iter().collect::<std::collections::BTreeSet<_>>();
        for row in rows {
            let id: CentralSessionId = row
                .try_get::<String, _>("central_session_id")
                .map_err(store_error)?
                .parse()
                .map_err(|_| corrupt("actor_machine_sessions.central_session_id"))?;
            if !remaining.remove(&id) {
                return Err(corrupt("actor_machine_sessions.central_session_id"));
            }
            let state = StoredSessionRow::from_row(&row)
                .map_err(store_error)
                .and_then(StoredSessionRow::decode)
                .map_err(|_| fleet_identity_protocol::UnreadableStanding);
            states.insert(id, state);
        }
        Ok(states)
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

    pub(crate) async fn direct_parent(
        &mut self,
        child: &CentralSessionId,
        parent: &CentralSessionId,
    ) -> Result<Option<(MachineId, EnrollmentId)>, StoreFailure> {
        let state = decode_optional(
            read_one!(
                StoredSessionRow,
                "src/queries/parent_scope.sql",
                child.as_str().to_owned(),
                parent.as_str().to_owned()
            )
            .fetch_optional(self.tx.executor())
            .await,
        )?;
        match state {
            SessionState::Active(session)
            | SessionState::Closed { session, .. }
            | SessionState::Detached { session, .. }
            | SessionState::Ended { session, .. }
                if child != parent
                    && !matches!(&session.launch.kind,
                    SessionKind::Delegate { parent: grandparent } if grandparent == child || grandparent == parent) =>
            {
                Ok(Some((
                    session.attachment.machine_id,
                    session.attachment.enrollment_id,
                )))
            }
            SessionState::Missing => Ok(None),
            SessionState::Active(_)
            | SessionState::Closed { .. }
            | SessionState::Detached { .. }
            | SessionState::Ended { .. } => Err(corrupt("actor_delegates.parent_session_id")),
        }
    }

    pub(crate) async fn detach_enrollment_sessions(
        &mut self,
        machine: &MachineId,
        enrollment: &EnrollmentId,
        ended_at: EngineTime,
    ) -> Result<(), StoreFailure> {
        let updated_at = format_utc_millis(ended_at);
        let machine_id = machine.as_str().to_owned();
        let enrollment_id = enrollment.as_str().to_owned();
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file!(
            "src/queries/detach_enrollment_sessions.sql",
            updated_at,
            machine_id,
            enrollment_id
        );
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file!(
            "src/queries/detach_closed_enrollment_sessions.sql",
            updated_at,
            machine_id,
            enrollment_id
        );
        query(include_str!(
            "queries/detach_closed_enrollment_sessions.sql"
        ))
        .bind(updated_at.clone())
        .bind(machine_id.clone())
        .bind(enrollment_id.clone())
        .execute(self.tx.executor())
        .await
        .map_err(store_error)?;
        query(include_str!("queries/detach_enrollment_sessions.sql"))
            .bind(updated_at)
            .bind(machine_id)
            .bind(enrollment_id)
            .execute(self.tx.executor())
            .await
            .map_err(store_error)?;
        Ok(())
    }

    pub(crate) async fn persist(
        &mut self,
        prior: &SessionState,
        next: &SessionState,
        now: EngineTime,
        ids: &mut dyn IdSource,
    ) -> Result<(), StoreFailure> {
        use SessionState::{Active, Closed, Detached, Ended, Missing};
        if prior == next {
            return Ok(());
        }
        let updated_at = format_utc_millis(now);
        match (prior, next) {
            (Missing, Active(session)) => self.insert_session(session, updated_at, ids).await,
            (Active(before), Closed { session, closed_at }) if before == session => change_one!(
                self.tx,
                "src/queries/close_machine_session.sql",
                format_utc_millis(*closed_at),
                updated_at,
                session.launch.session_id.as_str().to_owned(),
                before.attachment.generation.as_i64()
            ),
            (
                Closed {
                    session: before, ..
                },
                Active(after),
            ) if before == after => change_one!(
                self.tx,
                "src/queries/reopen_machine_session.sql",
                updated_at,
                before.launch.session_id.as_str().to_owned(),
                before.attachment.generation.as_i64()
            ),
            (Active(before), Active(after)) if before.attachment == after.attachment => {
                self.rewrite_secret(before, after, updated_at).await
            }
            (
                Active(before)
                | Closed {
                    session: before, ..
                }
                | Detached {
                    session: before, ..
                },
                Active(after) | Closed { session: after, .. },
            ) if prior.closed_at() == next.closed_at() => {
                self.reattach_session(before, after, updated_at).await
            }
            (
                Active(before)
                | Closed {
                    session: before, ..
                }
                | Detached {
                    session: before, ..
                },
                Ended { session, cause, at },
            ) => {
                change_one!(
                    self.tx,
                    "src/queries/record_session_settlement.sql",
                    end_name(cause).to_owned(),
                    format_utc_millis(*at),
                    updated_at,
                    session.launch.session_id.as_str().to_owned(),
                    before.attachment.generation.as_i64()
                )
            }
            (
                Missing | Active(_) | Closed { .. } | Detached { .. } | Ended { .. },
                Missing | Active(_) | Closed { .. } | Detached { .. } | Ended { .. },
            ) => Err(corrupt("actor_machine_sessions.transition")),
        }
    }

    /// Replace the contiguous current attachment, advance generation by 1,
    /// store the replacement secret hash, and reset binding to `unconfirmed`.
    async fn reattach_session(
        &mut self,
        before: &RegisteredSession,
        after: &RegisteredSession,
        updated_at: String,
    ) -> Result<(), StoreFailure> {
        if before.launch != after.launch
            || before.registered_at != after.registered_at
            || after.binding != SecretBindingState::Unconfirmed
            || before.attachment.generation.next() != Some(after.attachment.generation)
        {
            return Err(corrupt("actor_machine_sessions.reattach"));
        }
        change_one!(
            self.tx,
            "src/queries/reattach_machine_session.sql",
            after.attachment.machine_id.as_str().to_owned(),
            after.attachment.enrollment_id.as_str().to_owned(),
            after.attachment.agent_session_id.as_str().to_owned(),
            after.attachment.generation.as_i64(),
            after.secret_hash.stored(),
            updated_at,
            before.launch.session_id.as_str().to_owned(),
            before.attachment.generation.as_i64()
        )
    }

    /// A crash-recovery rotation or a first confirmation, each a compare and
    /// set on the secret, binding, and generation it was decided from (D95, F9).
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
                if before.secret_hash != after.secret_hash
                    && before.attachment.generation == AttachmentGeneration::INITIAL =>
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
                    observed_hash,
                    before.attachment.generation.as_i64()
                )
            }
            _ => Err(corrupt("actor_machine_sessions.secret_binding_state")),
        }
    }

    async fn insert_session(
        &mut self,
        session: &RegisteredSession,
        now: String,
        ids: &mut dyn IdSource,
    ) -> Result<(), StoreFailure> {
        if session.binding != SecretBindingState::Unconfirmed
            || session.attachment.generation != AttachmentGeneration::INITIAL
        {
            return Err(corrupt("actor_machine_sessions.secret_binding_state"));
        }
        let launch = &session.launch;
        let attachment = &session.attachment;
        let session_id = launch.session_id.as_str().to_owned();
        let (kind, parent) = match &launch.kind {
            SessionKind::Ordinary {} => ("ordinary".to_owned(), None),
            SessionKind::Delegate { parent } => {
                ("delegate".to_owned(), Some(parent.as_str().to_owned()))
            }
        };
        let (creator_kind, creator, creator_person) = match &launch.creator {
            RecordedSessionCreator::Operator => ("operator".to_owned(), None, None),
            RecordedSessionCreator::Session(creator) => (
                "session".to_owned(),
                Some(creator.as_str().to_owned()),
                None,
            ),
            RecordedSessionCreator::Person(person) => {
                ("person".to_owned(), None, Some(person.as_str().to_owned()))
            }
        };
        change_one!(
            self.tx,
            "src/queries/insert_session_actor.sql",
            session_id.clone(),
            now.clone(),
            now.clone()
        )?;
        // A new session's binding is the query's literal 'unconfirmed' at generation 1.
        change_one!(
            self.tx,
            "src/queries/insert_machine_session.sql",
            session_id.clone(),
            launch.machine_id.as_str().to_owned(),
            launch.enrollment_id.as_str().to_owned(),
            launch.agent_session_id.as_str().to_owned(),
            attachment.machine_id.as_str().to_owned(),
            attachment.enrollment_id.as_str().to_owned(),
            attachment.agent_session_id.as_str().to_owned(),
            launch.workspace_id.as_str().to_owned(),
            program_name(&launch.agent_program).to_owned(),
            kind,
            creator_kind,
            creator,
            creator_person,
            session.secret_hash.stored(),
            format_utc_millis(session.registered_at),
            now.clone(),
            now.clone()
        )?;
        let claim_id = ids.next_id().to_string();
        change_one!(
            self.tx,
            "src/queries/insert_address_claim.sql",
            claim_id,
            session_id.clone(),
            attachment.machine_id.as_str().to_owned(),
            attachment.agent_session_id.as_str().to_owned(),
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

pub(crate) fn decode_optional(
    result: Result<Option<StoredSessionRow>, sqlx_core::error::Error>,
) -> Result<SessionState, StoreFailure> {
    result
        .map_err(store_error)?
        .map_or(Ok(SessionState::Missing), StoredSessionRow::decode)
}

pub(crate) fn store_error(error: sqlx_core::error::Error) -> StoreFailure {
    match error {
        sqlx_core::error::Error::ColumnNotFound(column)
        | sqlx_core::error::Error::ColumnDecode { index: column, .. } => corrupt(&column),
        _ => StoreFailure::Unavailable,
    }
}

#[path = "session_admission_repository.rs"]
pub(crate) mod session_admission_repository;
#[path = "session_list_repository.rs"]
mod session_list_repository;
#[path = "session_reattach_repository.rs"]
pub(crate) mod session_reattach_repository;
#[path = "session_title_repository.rs"]
pub(crate) mod session_title_repository;

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
#[path = "session_repository_test.rs"]
mod tests;
