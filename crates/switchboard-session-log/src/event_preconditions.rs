//! Whether an event may be saved now, from what its history already holds.
use sqlx::Row;
use switchboard_session_payloads::{AssistantBody, Item, ItemBody};

use super::{MemberWriter, NewSessionLogEvent, SessionLogEventRefusal};
use crate::{
    SessionLogEventPayload, SessionLogStoreError,
    schema::{ItemState, TurnState, WaitLocalState, decode_kind},
    session_rows::{stored_count, stored_event},
};

fn is_tool(item: &Item) -> bool {
    matches!(
        item.body,
        ItemBody::Assistant {
            body: AssistantBody::ToolCall { .. },
            ..
        }
    )
}

impl MemberWriter<'_> {
    pub(super) async fn check_preconditions(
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
            Payload::Refilled { from_turn_id, .. } => {
                if self.turn_state(history_id, from_turn_id.as_str()).await?
                    == Some(TurnState::Interrupted)
                {
                    Ok(())
                } else {
                    Err(SessionLogEventRefusal::TurnNotOpen)
                }
            }
            Payload::AccountStateChanged { .. } => Ok(()),
            Payload::TitleChanged { .. } | Payload::Forked { .. } => Ok(()),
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
        let prior = stored_event(self.codec, &row, 0)?;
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
                decode_kind(row.try_get("item_state")?)?,
                stored_count(row.try_get("place")?, "place")?,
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
        row.map(|row| Ok((row.try_get(0)?, row.try_get(1)?)))
            .transpose()
    }
}
