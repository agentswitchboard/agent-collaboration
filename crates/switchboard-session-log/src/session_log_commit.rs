//! One forced group: every member's events, view rows, search entries, draft removals and
//! head moves in one SQLite transaction, committed with a forced write (M18, R35, R47).
//!
//! A group's membership is sealed before it starts. Each member runs inside its own savepoint,
//! so a refused member leaves the others and the journal untouched. Nothing in the group is
//! confirmed unless the commit succeeds; an error from the commit itself is uncertain and is
//! reconciled by looking for the exact event ids (R48).

use sqlx::{Row, SqliteConnection};

use crate::{
    DraftBounds, DraftRefusal, DraftRowInput, DraftSaved, SessionLogCodec, SessionLogEventId,
    SessionLogEventPayload, SessionLogHistoryId, SessionLogIdMint, SessionLogKey,
    SessionLogStoreError,
    draft_journal::save_draft_row,
    session_log_probe::SessionLogFaultPoint,
    session_rows::{
        SessionLogSessionInput, SessionRegistrationBinding, bind_registration_in,
        ensure_session_in, stored_count,
    },
};

#[path = "event_preconditions.rs"]
mod event_preconditions;
#[path = "event_projections.rs"]
mod event_projections;

/// The agent's ids and the Router run beside an event's Router ids.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionLogEventContext {
    /// Reject a replay plan if another save or history replacement won the race.
    pub refill_base: Option<(Option<SessionLogHistoryId>, u64)>,
    pub agent_message_id: Option<String>,
    pub agent_tool_call_id: Option<String>,
    /// A description checkpoint may update an open tool but never create one.
    /// This precondition is local to the save and is not stored in the event.
    pub refresh_open_tool: bool,
    pub agent_turn_id: Option<String>,
    /// The Router run that saw an approval wait open.
    pub router_run_id: Option<String>,
}

/// One event to save, with its id minted before the save.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewSessionLogEvent {
    pub event_id: SessionLogEventId,
    /// R50: the causing command's request id; empty in M3.
    pub request_id: String,
    pub payload: SessionLogEventPayload,
    pub context: SessionLogEventContext,
}

/// One member of a forced group.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionLogGroupMember {
    /// Gives a session its log and first history if it has none, inside the group's save.
    EnsureSession(SessionLogSessionInput),
    /// Records Central's registration on the session's header inside the group's save, so the
    /// header carries its workspace in the same commit as the events after it (D43).
    BindRegistration {
        session_key: SessionLogKey,
        binding: SessionRegistrationBinding,
    },
    Events {
        session_key: SessionLogKey,
        events: Vec<NewSessionLogEvent>,
    },
    Draft(DraftRowInput),
}

/// An event as saved: its id and its number in the history.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SavedSessionLogEvent {
    pub event_id: SessionLogEventId,
    pub event_number: u64,
}

/// What one member of a committed group came to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionLogMemberOutcome {
    SessionEnsured,
    /// `bound` is `false` when the session had no log to bind.
    RegistrationBound {
        bound: bool,
    },
    EventsSaved {
        history_id: SessionLogHistoryId,
        events: Vec<SavedSessionLogEvent>,
    },
    EventsRefused(SessionLogEventRefusal),
    DraftSaved(DraftSaved),
    DraftRefused(DraftRefusal),
}

/// Why a member's events were refused inside the save; nothing of that member was saved.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SessionLogEventRefusal {
    #[error("the session has no log")]
    UnknownSession,
    #[error("the turn was already started")]
    TurnAlreadyStarted,
    #[error("the turn is not open")]
    TurnNotOpen,
    #[error("the item was already opened")]
    ItemAlreadyOpen,
    #[error("the item is not open")]
    ItemNotOpen,
    #[error("the item has not finished, so it cannot be corrected")]
    ItemNotFinished,
    #[error("the item's saved place cannot change")]
    ItemPlaceChanged,
    #[error("the approval wait was already opened")]
    WaitAlreadyOpened,
    #[error("the approval wait is not open")]
    WaitNotOpen,
    #[error("the approval wait's close names a different turn or item than its open")]
    WaitLinkMismatch,
    #[error("an approval wait needs the Router run that saw it")]
    WaitWithoutRun,
    #[error("an event with this id was already saved")]
    DuplicateEventId,
    #[error("the request id is already on record in this session")]
    RequestOnRecord,
    #[error("the request id is not on record in this session")]
    RequestNotOnRecord,
    #[error("the request was already claimed or ended; a claim is made once")]
    NotClaimable,
    #[error("the named entry is not waiting")]
    EntryNotWaiting,
}

/// A group that was not confirmed. `NotSaved`: the transaction rolled back before its commit.
/// `Uncertain`: the commit itself failed; whether it landed is found by the exact event ids.
#[derive(Debug, thiserror::Error)]
pub enum SessionLogGroupError {
    #[error("the group was not saved: {0}")]
    NotSaved(SessionLogStoreError),
    #[error("the group's forced commit is uncertain: {0}")]
    Uncertain(SessionLogStoreError),
}

impl SessionLogGroupError {
    #[must_use]
    pub fn store_error(&self) -> &SessionLogStoreError {
        match self {
            Self::NotSaved(error) | Self::Uncertain(error) => error,
        }
    }
}

/// The store's pieces one save borrows: its writer connection and what decodes, mints and
/// bounds rows. The store lends it; every save reaches the file only through it.
pub(crate) struct SaveScope<'store> {
    pub(crate) connection: &'store mut SqliteConnection,
    pub(crate) codec: &'store SessionLogCodec,
    pub(crate) ids: &'store SessionLogIdMint,
    pub(crate) draft_bounds: DraftBounds,
    #[cfg(feature = "test-support")]
    pub(crate) probe: Option<&'store crate::session_log_probe::SessionLogProbe>,
}

impl SaveScope<'_> {
    pub(crate) fn hit(&self, point: SessionLogFaultPoint) {
        #[cfg(feature = "test-support")]
        crate::session_log_probe::hit(self.probe, point);
        #[cfg(not(feature = "test-support"))]
        let _ = point;
    }
}

/// Saves one sealed group in one forced transaction.
pub(crate) async fn commit_group(
    scope: SaveScope<'_>,
    members: &[SessionLogGroupMember],
    at_ms: i64,
) -> Result<Vec<SessionLogMemberOutcome>, SessionLogGroupError> {
    let mut transaction = sqlx::Connection::begin_with(&mut *scope.connection, "BEGIN IMMEDIATE")
        .await
        .map_err(|error| SessionLogGroupError::NotSaved(SessionLogStoreError::from_sqlx(error)))?;
    #[cfg(feature = "test-support")]
    let probe = scope.probe;
    #[cfg(feature = "test-support")]
    crate::session_log_probe::hit(probe, SessionLogFaultPoint::GroupBegun);
    let mut outcomes = Vec::with_capacity(members.len());
    for member in members {
        savepoint(&mut transaction, "SAVEPOINT group_member").await?;
        let outcome = match member {
            SessionLogGroupMember::EnsureSession(input) => {
                ensure_session_in(&mut transaction, scope.ids, input, at_ms)
                    .await
                    .map_err(SessionLogGroupError::NotSaved)?;
                SessionLogMemberOutcome::SessionEnsured
            }
            SessionLogGroupMember::BindRegistration {
                session_key,
                binding,
            } => SessionLogMemberOutcome::RegistrationBound {
                bound: bind_registration_in(&mut transaction, session_key, binding, at_ms)
                    .await
                    .map_err(SessionLogGroupError::NotSaved)?,
            },
            SessionLogGroupMember::Events {
                session_key,
                events,
            } => {
                let mut writer = MemberWriter {
                    codec: scope.codec,
                    connection: &mut transaction,
                    ids: scope.ids,
                    at_ms,
                    #[cfg(feature = "test-support")]
                    probe,
                };
                match writer.append_events(session_key, events).await {
                    Ok(Ok((history_id, events))) => {
                        SessionLogMemberOutcome::EventsSaved { history_id, events }
                    }
                    Ok(Err(refusal)) => SessionLogMemberOutcome::EventsRefused(refusal),
                    Err(error) => return Err(SessionLogGroupError::NotSaved(error)),
                }
            }
            SessionLogGroupMember::Draft(input) => {
                match save_draft_row(
                    &mut transaction,
                    scope.ids,
                    at_ms,
                    scope.draft_bounds,
                    input,
                )
                .await
                {
                    Ok(Ok(saved)) => {
                        #[cfg(feature = "test-support")]
                        crate::session_log_probe::hit(probe, SessionLogFaultPoint::DraftSaved);
                        SessionLogMemberOutcome::DraftSaved(saved)
                    }
                    Ok(Err(refusal)) => SessionLogMemberOutcome::DraftRefused(refusal),
                    Err(error) => return Err(SessionLogGroupError::NotSaved(error)),
                }
            }
        };
        if matches!(
            outcome,
            SessionLogMemberOutcome::EventsRefused(_) | SessionLogMemberOutcome::DraftRefused(_)
        ) {
            savepoint(&mut transaction, "ROLLBACK TO group_member").await?;
        }
        savepoint(&mut transaction, "RELEASE group_member").await?;
        outcomes.push(outcome);
    }
    #[cfg(feature = "test-support")]
    crate::session_log_probe::hit(probe, SessionLogFaultPoint::BeforeCommit);
    transaction
        .commit()
        .await
        .map_err(|error| SessionLogGroupError::Uncertain(SessionLogStoreError::from_sqlx(error)))?;
    scope.hit(SessionLogFaultPoint::AfterCommit);
    Ok(outcomes)
}

async fn savepoint(
    connection: &mut SqliteConnection,
    statement: &'static str,
) -> Result<(), SessionLogGroupError> {
    sqlx::query(statement)
        .execute(&mut *connection)
        .await
        .map(|_| ())
        .map_err(|error| SessionLogGroupError::NotSaved(SessionLogStoreError::from_sqlx(error)))
}

/// Writes one member's events inside the open transaction.
pub(crate) struct MemberWriter<'connection> {
    pub(crate) codec: &'connection SessionLogCodec,
    pub(crate) connection: &'connection mut SqliteConnection,
    pub(crate) ids: &'connection SessionLogIdMint,
    pub(crate) at_ms: i64,
    #[cfg(feature = "test-support")]
    pub(crate) probe: Option<&'connection crate::session_log_probe::SessionLogProbe>,
}

type AppendResult = Result<
    Result<(SessionLogHistoryId, Vec<SavedSessionLogEvent>), SessionLogEventRefusal>,
    SessionLogStoreError,
>;

impl MemberWriter<'_> {
    fn hit(&self, point: SessionLogFaultPoint) {
        #[cfg(feature = "test-support")]
        crate::session_log_probe::hit(self.probe, point);
        #[cfg(not(feature = "test-support"))]
        let _ = point;
    }

    pub(crate) async fn append_events(
        &mut self,
        session_key: &SessionLogKey,
        events: &[NewSessionLogEvent],
    ) -> AppendResult {
        let row = sqlx::query(
            "SELECT headers.current_history_id, histories.newest_event_number \
             FROM session_headers AS headers \
             JOIN session_histories AS histories ON histories.history_id = headers.current_history_id \
             WHERE headers.session_key = ?",
        )
        .bind(session_key.as_str())
        .fetch_optional(&mut *self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        let Some(row) = row else {
            return Ok(Err(SessionLogEventRefusal::UnknownSession));
        };
        let history_id: String = row.try_get(0)?;
        let mut newest = stored_count(row.try_get(1)?, "newest_event_number")?;
        if let Some((base, number)) = events
            .first()
            .and_then(|event| event.context.refill_base.as_ref())
            && (*number != newest || base.as_ref().is_some_and(|id| id.as_str() != history_id))
        {
            return Ok(Err(SessionLogEventRefusal::ItemPlaceChanged));
        }
        let mut saved = Vec::with_capacity(events.len());
        for event in events {
            newest = newest.saturating_add(1);
            if let Err(refusal) = self.append_one(&history_id, newest, event).await? {
                return Ok(Err(refusal));
            }
            saved.push(SavedSessionLogEvent {
                event_id: event.event_id.clone(),
                event_number: newest,
            });
        }
        sqlx::query(
            "UPDATE session_histories SET newest_event_number = ?, updated_at = ? WHERE history_id = ?",
        )
        .bind(i64::try_from(newest).map_err(|_| SessionLogStoreError::InvalidRow("event_number"))?)
        .bind(self.at_ms)
        .bind(&history_id)
        .execute(&mut *self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        self.hit(SessionLogFaultPoint::HeadMoved);
        Ok(Ok((SessionLogHistoryId::from_stored(history_id)?, saved)))
    }

    /// Adds one event at `number` and the view, search and draft changes it brings.
    pub(crate) async fn append_one(
        &mut self,
        history_id: &str,
        number: u64,
        event: &NewSessionLogEvent,
    ) -> Result<Result<(), SessionLogEventRefusal>, SessionLogStoreError> {
        if let Err(refusal) = self.check_preconditions(history_id, event).await? {
            return Ok(Err(refusal));
        }
        let exists: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM session_events WHERE event_id = ?")
                .bind(event.event_id.as_str())
                .fetch_optional(&mut *self.connection)
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
        if exists.is_some() {
            return Ok(Err(SessionLogEventRefusal::DuplicateEventId));
        }
        let encoded =
            SessionLogCodec::encode(&event.payload).map_err(SessionLogStoreError::Decode)?;
        sqlx::query(
            "INSERT INTO session_events (event_id, history_id, event_number, format_version, encoding, \
             request_id, event_kind, item_id, turn_id, body, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(event.event_id.as_str())
        .bind(history_id)
        .bind(i64::try_from(number).map_err(|_| SessionLogStoreError::InvalidRow("event_number"))?)
        .bind(i64::from(encoded.format_version))
        .bind(encoded.encoding)
        .bind(&event.request_id)
        .bind(encoded.event_kind)
        .bind(event.payload.item_id().map(|id| id.as_str()))
        .bind(event.payload.turn_id().map(|id| id.as_str()))
        .bind(&encoded.body)
        .bind(self.at_ms)
        .bind(self.at_ms)
        .execute(&mut *self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        self.hit(SessionLogFaultPoint::EventInserted);
        self.apply_projections(history_id, number, event).await?;
        Ok(Ok(()))
    }
}

#[cfg(test)]
#[path = "session_log_commit_test.rs"]
mod tests;
