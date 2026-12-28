//! One forced group: every member's events, view rows, search entries, draft removals and
//! head moves in one SQLite transaction, committed with a forced write (M18, R35, R47).
//!
//! A group's membership is sealed before it starts. Each member runs inside its own savepoint,
//! so a refused member leaves the others and the journal untouched. Nothing in the group is
//! confirmed unless the commit succeeds; an error from the commit itself is uncertain and is
//! reconciled by looking for the exact event ids (R48).

use sqlx::{Row, SqliteConnection};
use switchboard_session_payloads::{AssistantBody, Item, ItemBody};

use crate::{
    DraftBounds, DraftRefusal, DraftRowInput, DraftSaved, SessionLogCodec, SessionLogEventId,
    SessionLogEventPayload, SessionLogHistoryId, SessionLogIdMint, SessionLogKey,
    SessionLogStoreError,
    draft_journal::{delete_item_drafts, save_draft_row},
    event_codec::WaitCloseState,
    schema::{ItemState, TurnState, WaitLocalState, decode_kind},
    search_index::{remove_search_entry, replace_search_entry, searchable_words},
    session_log_probe::SessionLogFaultPoint,
    session_rows::{
        SessionLogSessionInput, SessionRegistrationBinding, bind_registration_in,
        ensure_session_in, stored_count,
    },
};

/// The agent's ids and the Router run beside an event's Router ids.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionLogEventContext {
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

fn is_tool(item: &Item) -> bool {
    matches!(
        item.body,
        ItemBody::Assistant {
            body: AssistantBody::ToolCall { .. },
            ..
        }
    )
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
        let history_id: String = row.get(0);
        let mut newest = stored_count(row.get(1), "newest_event_number")?;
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

    async fn check_preconditions(
        &mut self,
        history_id: &str,
        event: &NewSessionLogEvent,
    ) -> Result<Result<(), SessionLogEventRefusal>, SessionLogStoreError> {
        use SessionLogEventPayload as Payload;
        let same_place = |item: &Item, place| {
            if item.order.get() == place {
                Ok(())
            } else {
                Err(SessionLogEventRefusal::ItemPlaceChanged)
            }
        };
        Ok(match &event.payload {
            Payload::TurnStarted { turn_id } => {
                match self.turn_state(history_id, turn_id.as_str()).await? {
                    None => Ok(()),
                    Some(_) => Err(SessionLogEventRefusal::TurnAlreadyStarted),
                }
            }
            Payload::TurnEnded { turn_id, .. } | Payload::TurnInterrupted { turn_id } => {
                match self.turn_state(history_id, turn_id.as_str()).await? {
                    Some(TurnState::Open) => Ok(()),
                    Some(TurnState::Ended | TurnState::Interrupted) | None => {
                        Err(SessionLogEventRefusal::TurnNotOpen)
                    }
                }
            }
            Payload::ItemOpened { item } => {
                match self.item_state_and_place(history_id, item).await? {
                    None if event.context.refresh_open_tool => {
                        Err(SessionLogEventRefusal::ItemNotOpen)
                    }
                    None => Ok(()),
                    Some((ItemState::Open, place)) if is_tool(item) => {
                        if self.open_tool_matches(history_id, item).await? {
                            same_place(item, place)
                        } else {
                            Err(SessionLogEventRefusal::ItemAlreadyOpen)
                        }
                    }
                    Some(_) => Err(SessionLogEventRefusal::ItemAlreadyOpen),
                }
            }
            Payload::ItemFinished { item } => {
                match self.item_state_and_place(history_id, item).await? {
                    None => Ok(()),
                    Some((ItemState::Open, place)) => same_place(item, place),
                    Some((ItemState::Finished | ItemState::Interrupted, _)) => {
                        Err(SessionLogEventRefusal::ItemNotOpen)
                    }
                }
            }
            Payload::ItemInterrupted { item } => {
                match self.item_state_and_place(history_id, item).await? {
                    Some((ItemState::Open, place)) => same_place(item, place),
                    Some((ItemState::Finished | ItemState::Interrupted, _)) | None => {
                        Err(SessionLogEventRefusal::ItemNotOpen)
                    }
                }
            }
            Payload::ItemCorrected { item } => match self
                .item_state_and_place(history_id, item)
                .await?
            {
                Some((ItemState::Finished | ItemState::Interrupted, place)) => {
                    same_place(item, place)
                }
                Some((ItemState::Open, _)) | None => Err(SessionLogEventRefusal::ItemNotFinished),
            },
            Payload::ApprovalWaitOpened { private_ref, .. } => {
                if event.context.router_run_id.is_none() {
                    Err(SessionLogEventRefusal::WaitWithoutRun)
                } else if self.wait_state(private_ref).await?.is_some() {
                    Err(SessionLogEventRefusal::WaitAlreadyOpened)
                } else {
                    Ok(())
                }
            }
            Payload::ApprovalWaitClosed {
                private_ref,
                turn_id,
                item_id,
                ..
            } => match self.wait_state(private_ref).await? {
                Some(WaitLocalState::Open) => {
                    let named = (
                        turn_id.as_ref().map(|id| id.as_str().to_owned()),
                        item_id.as_ref().map(|id| id.as_str().to_owned()),
                    );
                    if self.wait_link(private_ref).await? == Some(named) {
                        Ok(())
                    } else {
                        Err(SessionLogEventRefusal::WaitLinkMismatch)
                    }
                }
                Some(WaitLocalState::Closed | WaitLocalState::Interrupted) | None => {
                    Err(SessionLogEventRefusal::WaitNotOpen)
                }
            },
            Payload::Refilled { .. } | Payload::TitleChanged { .. } | Payload::Forked { .. } => {
                Ok(())
            }
            Payload::Command { command } => {
                return crate::command_projection::check_command(
                    self.connection,
                    history_id,
                    event,
                    command,
                    self.at_ms,
                )
                .await;
            }
        })
    }

    async fn apply_projections(
        &mut self,
        history_id: &str,
        number: u64,
        event: &NewSessionLogEvent,
    ) -> Result<(), SessionLogStoreError> {
        use SessionLogEventPayload as Payload;
        let event_id = event.event_id.as_str();
        match &event.payload {
            Payload::TurnStarted { turn_id } => {
                sqlx::query(
                    "INSERT INTO session_turns (turn_row_id, history_id, turn_id, turn_state, \
                     started_event_id, agent_turn_id, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(self.ids.mint_text(self.at_ms))
                .bind(history_id)
                .bind(turn_id.as_str())
                .bind(TurnState::Open.as_stored())
                .bind(event_id)
                .bind(&event.context.agent_turn_id)
                .bind(self.at_ms)
                .bind(self.at_ms)
                .execute(&mut *self.connection)
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
                self.hit(SessionLogFaultPoint::ViewUpdated);
            }
            Payload::TurnEnded { turn_id, .. } | Payload::TurnInterrupted { turn_id } => {
                let state = if matches!(event.payload, Payload::TurnEnded { .. }) {
                    TurnState::Ended
                } else {
                    TurnState::Interrupted
                };
                sqlx::query(
                    "UPDATE session_turns SET turn_state = ?, closed_event_id = ?, updated_at = ? \
                     WHERE history_id = ? AND turn_id = ?",
                )
                .bind(state.as_stored())
                .bind(event_id)
                .bind(self.at_ms)
                .bind(history_id)
                .bind(turn_id.as_str())
                .execute(&mut *self.connection)
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
                self.hit(SessionLogFaultPoint::ViewUpdated);
            }
            Payload::ItemOpened { item } => {
                self.upsert_item(history_id, item, ItemState::Open, event)
                    .await?;
            }
            Payload::ItemFinished { item } | Payload::ItemCorrected { item } => {
                self.upsert_item(history_id, item, ItemState::Finished, event)
                    .await?;
                // Text kept by reference is searchable in full (R78); attachments only by name.
                let words = match crate::body_blobs::full_text_words(self.connection, item).await? {
                    Some(words) => Some((crate::SearchSpeaker::Person, words)),
                    None => searchable_words(item),
                };
                replace_search_entry(
                    self.connection,
                    self.ids,
                    self.at_ms,
                    history_id,
                    item.id.as_str(),
                    words
                        .as_ref()
                        .map(|(speaker, words)| (*speaker, words.as_str(), event_id)),
                )
                .await?;
                self.hit(SessionLogFaultPoint::SearchUpdated);
                delete_item_drafts(self.connection, history_id, item.id.as_str()).await?;
                self.hit(SessionLogFaultPoint::DraftsDeleted);
            }
            Payload::ItemInterrupted { item } => {
                self.upsert_item(history_id, item, ItemState::Interrupted, event)
                    .await?;
                // An interrupted item is not a finished revision; it is not searchable.
                remove_search_entry(self.connection, history_id, item.id.as_str()).await?;
                self.hit(SessionLogFaultPoint::SearchUpdated);
                delete_item_drafts(self.connection, history_id, item.id.as_str()).await?;
                self.hit(SessionLogFaultPoint::DraftsDeleted);
            }
            Payload::ApprovalWaitOpened {
                private_ref,
                turn_id,
                item_id,
            } => {
                sqlx::query(
                    "INSERT INTO approval_waits (wait_row_id, private_ref, history_id, turn_id, item_id, \
                     router_run_id, local_state, opened_event_id, created_at, updated_at) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(self.ids.mint_text(self.at_ms))
                .bind(private_ref)
                .bind(history_id)
                .bind(turn_id.as_ref().map(|id| id.as_str()))
                .bind(item_id.as_ref().map(|id| id.as_str()))
                .bind(&event.context.router_run_id)
                .bind(WaitLocalState::Open.as_stored())
                .bind(event_id)
                .bind(self.at_ms)
                .bind(self.at_ms)
                .execute(&mut *self.connection)
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
                self.hit(SessionLogFaultPoint::ViewUpdated);
            }
            Payload::ApprovalWaitClosed {
                private_ref,
                local_state,
                ..
            } => {
                let state = match local_state {
                    WaitCloseState::Closed => WaitLocalState::Closed,
                    WaitCloseState::Interrupted => WaitLocalState::Interrupted,
                };
                sqlx::query(
                    "UPDATE approval_waits SET local_state = ?, closed_event_id = ?, updated_at = ? \
                     WHERE private_ref = ?",
                )
                .bind(state.as_stored())
                .bind(event_id)
                .bind(self.at_ms)
                .bind(private_ref)
                .execute(&mut *self.connection)
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
                self.hit(SessionLogFaultPoint::ViewUpdated);
            }
            Payload::Refilled { .. } => {}
            Payload::Command { .. } | Payload::TitleChanged { .. } | Payload::Forked { .. } => {
                crate::command_projection::apply_command_indexes(
                    self.connection,
                    self.ids,
                    self.at_ms,
                    history_id,
                    event,
                    number,
                )
                .await?;
                self.hit(SessionLogFaultPoint::ViewUpdated);
            }
        }
        Ok(())
    }

    async fn upsert_item(
        &mut self,
        history_id: &str,
        item: &Item,
        state: ItemState,
        event: &NewSessionLogEvent,
    ) -> Result<(), SessionLogStoreError> {
        let place = i64::try_from(item.order.get())
            .map_err(|_| SessionLogStoreError::InvalidRow("item place"))?;
        let group_id = match &item.body {
            switchboard_session_payloads::ItemBody::Assistant { group, .. } => {
                Some(group.id.as_str().to_owned())
            }
            _ => None,
        };
        sqlx::query(
            "INSERT INTO session_items (item_row_id, history_id, item_id, turn_id, group_id, place, \
             item_state, latest_event_id, agent_message_id, agent_tool_call_id, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT (history_id, item_id) DO UPDATE SET \
               turn_id = excluded.turn_id, group_id = excluded.group_id, place = excluded.place, \
               item_state = excluded.item_state, latest_event_id = excluded.latest_event_id, \
               agent_message_id = COALESCE(excluded.agent_message_id, session_items.agent_message_id), \
               agent_tool_call_id = COALESCE(excluded.agent_tool_call_id, session_items.agent_tool_call_id), \
               updated_at = excluded.updated_at",
        )
        .bind(self.ids.mint_text(self.at_ms))
        .bind(history_id)
        .bind(item.id.as_str())
        .bind(item.turn.as_ref().map(|turn| turn.as_str()))
        .bind(group_id)
        .bind(place)
        .bind(state.as_stored())
        .bind(event.event_id.as_str())
        .bind(&event.context.agent_message_id)
        .bind(&event.context.agent_tool_call_id)
        .bind(self.at_ms)
        .bind(self.at_ms)
        .execute(&mut *self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        sqlx::query(
            "UPDATE session_histories SET next_item_place = MAX(next_item_place, ? + 1) WHERE history_id = ?",
        )
        .bind(place)
        .bind(history_id)
        .execute(&mut *self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        self.hit(SessionLogFaultPoint::ViewUpdated);
        Ok(())
    }

    async fn turn_state(
        &mut self,
        history_id: &str,
        turn_id: &str,
    ) -> Result<Option<TurnState>, SessionLogStoreError> {
        let state: Option<String> = sqlx::query_scalar(
            "SELECT turn_state FROM session_turns WHERE history_id = ? AND turn_id = ?",
        )
        .bind(history_id)
        .bind(turn_id)
        .fetch_optional(&mut *self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        state.as_deref().map(decode_kind).transpose()
    }

    async fn open_tool_matches(
        &mut self,
        history_id: &str,
        item: &Item,
    ) -> Result<bool, SessionLogStoreError> {
        let row = sqlx::query(
            "SELECT e.format_version, e.encoding, e.event_kind, e.request_id, e.body \
             FROM session_items i JOIN session_events e ON e.event_id = i.latest_event_id \
             WHERE i.history_id = ? AND i.item_id = ?",
        )
        .bind(history_id)
        .bind(item.id.as_str())
        .fetch_one(&mut *self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        let prior = self
            .codec
            .decode(row.get(0), row.get(1), row.get(2), row.get(3), row.get(4))
            .map_err(SessionLogStoreError::Decode)?;
        let SessionLogEventPayload::ItemOpened { item: previous } = prior.payload else {
            return Ok(false);
        };
        Ok(previous.id == item.id
            && previous.turn == item.turn
            && previous.first_seen_at_ms == item.first_seen_at_ms
            && matches!((&previous.body,&item.body),(
               ItemBody::Assistant {group: original,body: AssistantBody::ToolCall {..}},
               ItemBody::Assistant {group,..}) if group == original))
    }

    async fn item_state_and_place(
        &mut self,
        history_id: &str,
        item: &Item,
    ) -> Result<Option<(ItemState, u64)>, SessionLogStoreError> {
        let row = sqlx::query(
            "SELECT item_state, place FROM session_items WHERE history_id = ? AND item_id = ?",
        )
        .bind(history_id)
        .bind(item.id.as_str())
        .fetch_optional(&mut *self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        row.map(|row| {
            Ok((
                decode_kind(row.get("item_state"))?,
                stored_count(row.get("place"), "place")?,
            ))
        })
        .transpose()
    }

    async fn wait_state(
        &mut self,
        private_ref: &str,
    ) -> Result<Option<WaitLocalState>, SessionLogStoreError> {
        let state: Option<String> =
            sqlx::query_scalar("SELECT local_state FROM approval_waits WHERE private_ref = ?")
                .bind(private_ref)
                .fetch_optional(&mut *self.connection)
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
        state.as_deref().map(decode_kind).transpose()
    }

    /// The turn and item an open wait's record names.
    async fn wait_link(
        &mut self,
        private_ref: &str,
    ) -> Result<Option<(Option<String>, Option<String>)>, SessionLogStoreError> {
        let row = sqlx::query("SELECT turn_id, item_id FROM approval_waits WHERE private_ref = ?")
            .bind(private_ref)
            .fetch_optional(&mut *self.connection)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        Ok(row.map(|row| (row.get(0), row.get(1))))
    }
}

#[cfg(test)]
#[path = "session_log_commit_test.rs"]
mod tests;
