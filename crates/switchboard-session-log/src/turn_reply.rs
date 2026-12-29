//! Recover only complete assistant messages from an exact, ended turn.
use super::{SessionLogHistoryId, SessionLogKey, SessionLogReader, SessionLogStoreError as Error};
use futures_util::TryStreamExt;
use sqlx::Row;
use switchboard_session_payloads::{AssistantBody, ItemBody, TurnId};

const TURN_FOR_INPUT: &str = "SELECT t.history_id,t.turn_id FROM session_turns t
 JOIN session_headers h ON h.current_history_id=t.history_id
 WHERE h.session_key=? AND t.agent_turn_id=? LIMIT 2";

const TURN_ASSISTANT_REPLY_TEXT: &str =
    "SELECT i.item_state,i.item_id,e.format_version,e.encoding,e.event_kind,e.request_id,e.body
 FROM session_items i
 JOIN session_events e ON e.history_id=i.history_id AND e.event_id=i.latest_event_id
 JOIN session_headers h ON h.current_history_id=i.history_id
 JOIN session_turns t ON t.history_id=i.history_id AND t.turn_id=i.turn_id
 WHERE h.session_key=? AND i.history_id=? AND i.turn_id=? AND t.turn_state='ended'
 ORDER BY i.place ASC";

impl SessionLogReader {
    pub async fn turn_for_input(
        &self,
        key: &SessionLogKey,
        input: &str,
    ) -> Result<Option<(SessionLogHistoryId, TurnId)>, Error> {
        let rows: Vec<(String, String)> = sqlx::query_as(TURN_FOR_INPUT)
            .bind(key.as_str())
            .bind(input)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::from_sqlx)?;
        let [(history, turn)] = rows.as_slice() else {
            return Ok(None);
        };
        Ok(Some((
            SessionLogHistoryId::from_stored(history.clone())?,
            turn.parse().map_err(|_| Error::InvalidRow("turn id"))?,
        )))
    }
    pub async fn turn_assistant_reply_text(
        &self,
        key: &SessionLogKey,
        history_id: &SessionLogHistoryId,
        turn_id: &TurnId,
    ) -> Result<Option<String>, Error> {
        let mut rows = sqlx::query(TURN_ASSISTANT_REPLY_TEXT)
            .bind(key.as_str())
            .bind(history_id.as_str())
            .bind(turn_id.as_str())
            .fetch(&self.pool);
        let mut reply = String::new();
        while let Some(row) = rows.try_next().await.map_err(Error::from_sqlx)? {
            let record = crate::session_rows::stored_event(&self.codec, &row, 2)?;
            let item = record
                .payload
                .item()
                .ok_or(Error::InvalidRow("reply item"))?;
            if item.turn.as_ref() != Some(turn_id)
                || item.id.as_str() != row.try_get::<&str, _>(1)?
            {
                return Err(Error::InvalidRow("reply identity"));
            }
            if let ItemBody::Assistant {
                body: AssistantBody::Message { text },
                ..
            } = &item.body
            {
                if text.is_cut()
                    || row.try_get::<&str, _>(0)? != "finished"
                    || reply.len().saturating_add(text.text().len())
                        > collaboration_protocol::MAX_CONTROL_FRAME_BYTES
                {
                    return Ok(None);
                }
                reply.push_str(text.text());
            }
        }
        Ok((!reply.is_empty()).then_some(reply))
    }
}

#[cfg(test)]
#[path = "turn_reply_test.rs"]
mod tests;
