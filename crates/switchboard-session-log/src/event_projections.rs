//! The view, search and draft changes one saved event brings, in the same save.
use switchboard_session_payloads::Item;

use super::{MemberWriter, NewSessionLogEvent};
use crate::{
    SessionLogEventPayload, SessionLogStoreError,
    draft_journal::delete_item_drafts,
    event_codec::WaitCloseState,
    schema::{ItemState, TurnState, WaitLocalState},
    search_index::{remove_search_entry, replace_search_entry, searchable_words},
    session_log_probe::SessionLogFaultPoint,
};

impl MemberWriter<'_> {
    pub(super) async fn apply_projections(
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
                     router_run_id, local_state, opened_event_id, opened_event_number, created_at, updated_at) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(self.ids.mint_text(self.at_ms))
                .bind(private_ref)
                .bind(history_id)
                .bind(turn_id.as_ref().map(|id| id.as_str()))
                .bind(item_id.as_ref().map(|id| id.as_str()))
                .bind(&event.context.router_run_id)
                .bind(WaitLocalState::Open.as_stored())
                .bind(event_id)
                .bind(i64::try_from(number).map_err(|_| SessionLogStoreError::InvalidRow("event_number"))?)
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
                    "UPDATE approval_waits SET local_state = ?, closed_event_id = ?, closed_event_number = ?, updated_at = ? \
                     WHERE private_ref = ?",
                )
                .bind(state.as_stored())
                .bind(event_id)
                .bind(i64::try_from(number).map_err(|_| SessionLogStoreError::InvalidRow("event_number"))?)
                .bind(self.at_ms)
                .bind(private_ref)
                .execute(&mut *self.connection)
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
                self.hit(SessionLogFaultPoint::ViewUpdated);
            }
            Payload::Refilled { from_turn_id, .. } => {
                sqlx::query(include_str!("refilled_turns.sql"))
                    .bind(event_id)
                    .bind(self.at_ms)
                    .bind(history_id)
                    .bind(history_id)
                    .bind(from_turn_id.as_str())
                    .execute(&mut *self.connection)
                    .await
                    .map_err(SessionLogStoreError::from_sqlx)?;
                self.hit(SessionLogFaultPoint::ViewUpdated);
            }
            Payload::AccountStateChanged { .. } => {}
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
}
