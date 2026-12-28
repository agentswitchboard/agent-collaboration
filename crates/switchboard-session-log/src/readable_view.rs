//! The readable view of a history: as its index keeps it, and as its events alone rebuild it.
use sqlx::Row;

use super::{SessionLogStore, SessionLogViewRow};
use crate::{
    SessionLogEventPayload, SessionLogHistoryId, SessionLogStoreError,
    schema::{ItemState, decode_kind},
    session_rows::{stored_count, stored_event},
};

impl SessionLogStore {
    /// The kept view of a history, in place order (R35).
    pub async fn view(
        &mut self,
        history_id: &SessionLogHistoryId,
    ) -> Result<Vec<SessionLogViewRow>, SessionLogStoreError> {
        let rows = sqlx::query(
            "SELECT items.place, items.item_state, events.event_number, events.format_version, \
                    events.encoding, events.event_kind, events.request_id, events.body \
             FROM session_items AS items \
             JOIN session_events AS events ON events.event_id = items.latest_event_id \
             WHERE items.history_id = ? ORDER BY items.place, items.item_id",
        )
        .bind(history_id.as_str())
        .fetch_all(self.connection.get().await?)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        rows.into_iter()
            .map(|row| {
                let item = stored_event(&self.codec, &row, 3)?
                    .payload
                    .item()
                    .cloned()
                    .ok_or(SessionLogStoreError::InvalidRow(
                        "view row event has no item",
                    ))?;
                Ok(SessionLogViewRow {
                    place: stored_count(row.try_get(0)?, "place")?,
                    state: decode_kind(row.try_get(1)?)?,
                    latest_event_number: stored_count(row.try_get(2)?, "event_number")?,
                    item,
                })
            })
            .collect()
    }

    /// The view as rebuilt from the history's events alone, from the first event (R35).
    pub async fn rebuild_view_from_log(
        &mut self,
        history_id: &SessionLogHistoryId,
    ) -> Result<Vec<SessionLogViewRow>, SessionLogStoreError> {
        let mut rows: std::collections::BTreeMap<String, SessionLogViewRow> =
            std::collections::BTreeMap::new();
        let mut after = 0;
        loop {
            let page = self.events_after(history_id, after, 512).await?;
            let Some(last) = page.last() else { break };
            after = last.event_number;
            for event in page {
                let state = match &event.record.payload {
                    SessionLogEventPayload::ItemOpened { .. } => ItemState::Open,
                    SessionLogEventPayload::ItemFinished { .. }
                    | SessionLogEventPayload::ItemCorrected { .. } => ItemState::Finished,
                    SessionLogEventPayload::ItemInterrupted { .. } => ItemState::Interrupted,
                    _ => continue,
                };
                if let Some(item) = event.record.payload.item() {
                    rows.insert(
                        item.id.as_str().to_owned(),
                        SessionLogViewRow {
                            place: item.order.get(),
                            state,
                            latest_event_number: event.event_number,
                            item: item.clone(),
                        },
                    );
                }
            }
        }
        let mut rebuilt: Vec<SessionLogViewRow> = rows.into_values().collect();
        rebuilt.sort_by(|left, right| {
            (left.place, left.item.id.as_str()).cmp(&(right.place, right.item.id.as_str()))
        });
        Ok(rebuilt)
    }
}
