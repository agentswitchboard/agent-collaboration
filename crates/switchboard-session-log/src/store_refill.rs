//! Plan a complete load against one durable cut. The writer checks the cut again
//! inside the savepoint before applying any correction.
use crate::{
    ItemState, SessionLogEventContext, SessionLogEventPayload as Payload, SessionLogKey,
    SessionLogStore, SessionLogStoreError,
};
use std::collections::{HashMap, HashSet};
use switchboard_session_payloads::{AssistantBody, Item, ItemBody, ItemOrder, TurnId, UserBody};

pub(crate) const INTERRUPTED_TURNS_SQL: &str = "SELECT t.turn_id FROM session_turns t
     JOIN session_events e ON e.event_id=t.started_event_id
     WHERE t.history_id=? AND t.turn_state='interrupted'
     ORDER BY e.event_number LIMIT ?";

type Planned = Vec<(Payload, SessionLogEventContext)>;

fn aligns(saved: &Item, replay: &Item, interrupted: bool) -> bool {
    match (&saved.body, &replay.body) {
        (ItemBody::Assistant { body: left, .. }, ItemBody::Assistant { body: right, .. }) => {
            if interrupted {
                match (left, right) {
                    (AssistantBody::Message { text: a }, AssistantBody::Message { text: b })
                    | (AssistantBody::Thinking { text: a }, AssistantBody::Thinking { text: b }) => {
                        b.text().starts_with(a.text())
                    }
                    _ => {
                        saved.id == replay.id
                            && std::mem::discriminant(left) == std::mem::discriminant(right)
                    }
                }
            } else {
                left == right
            }
        }
        (
            ItemBody::User {
                body:
                    UserBody::Message {
                        text: left,
                        body_ref: None,
                        ..
                    },
            },
            ItemBody::User {
                body:
                    UserBody::Message {
                        text: right,
                        body_ref: None,
                        ..
                    },
            },
        ) => left == right && !left.is_cut(),
        _ => saved.body == replay.body,
    }
}

impl SessionLogStore {
    /// Returns one guarded event batch for the normal forced writer. An empty plan
    /// leaves both the saved history and its interrupted turns alone.
    pub async fn refill_or_backfill(
        &mut self,
        key: &SessionLogKey,
        items: Vec<Item>,
    ) -> Result<Planned, SessionLogStoreError> {
        if items.is_empty() {
            return Ok(vec![]);
        }
        let limit = i64::try_from(items.len())
            .map_err(|_| SessionLogStoreError::InvalidRow("replay length"))?
            .saturating_add(1);
        let head = self.head(key).await?;
        let newest = head.as_ref().map_or(0, |head| head.newest_event_number);
        let mut plan = Vec::new();
        let mut interrupted = Vec::new();
        let mut saved = Vec::new();
        if let Some(head) = &head
            && newest > 0
        {
            if head.start_may_be_missing {
                return Ok(vec![]);
            }
            interrupted = sqlx::query_scalar::<_, String>(INTERRUPTED_TURNS_SQL)
                .bind(head.history_id.as_str())
                .bind(limit)
                .fetch_all(self.connection.get().await?)
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
            if interrupted.is_empty() || interrupted.len() > items.len() {
                return Ok(vec![]);
            }
            saved = self.bounded_view(&head.history_id, limit).await?;
            if saved.len() > items.len() {
                return Ok(vec![]);
            }
        }
        let interrupted_ids: HashSet<_> = interrupted.iter().map(String::as_str).collect();
        let mut turns = HashMap::new();
        let mut covered = HashSet::new();
        let mut ids = HashSet::new();
        let mut place = head.as_ref().map_or(0, |head| head.last_item_place);
        for (index, mut item) in items.into_iter().enumerate() {
            let payload = if let Some(row) = saved.get(index) {
                let correcting = row.state == ItemState::Interrupted;
                if row.state == ItemState::Open
                    || !aligns(&row.item, &item, correcting)
                    || !ids.insert(row.item.id.clone())
                {
                    return Ok(vec![]);
                }
                if let (Some(source), Some(target)) = (&item.turn, &row.item.turn)
                    && turns
                        .insert(source.clone(), target.clone())
                        .is_some_and(|prior| prior != *target)
                {
                    return Ok(vec![]);
                }
                if !correcting {
                    continue;
                }
                let Some(turn) = row.item.turn.as_ref() else {
                    return Ok(vec![]);
                };
                if !interrupted_ids.contains(turn.as_str()) {
                    return Ok(vec![]);
                }
                covered.insert(turn.as_str().to_owned());
                let mut corrected = row.item.clone();
                if let (ItemBody::Assistant { body, .. }, ItemBody::Assistant { body: new, .. }) =
                    (&mut corrected.body, item.body)
                {
                    *body = new;
                }
                Payload::ItemCorrected { item: corrected }
            } else {
                if !ids.insert(item.id.clone()) {
                    return Ok(vec![]);
                }
                place = place
                    .checked_add(1)
                    .ok_or(SessionLogStoreError::InvalidRow("replay place"))?;
                item.order = ItemOrder::from(place);
                if let Some(turn) = &item.turn
                    && let Some(saved_turn) = turns.get(turn)
                {
                    item.turn = Some(saved_turn.clone());
                }
                if let Some(turn) = &item.turn {
                    covered.insert(turn.as_str().to_owned());
                }
                Payload::ItemFinished { item }
            };
            plan.push((payload, SessionLogEventContext::default()));
        }
        if let Some(first) = interrupted.first() {
            if !interrupted.iter().all(|turn| covered.contains(turn)) {
                return Ok(vec![]);
            }
            let from_turn_id: TurnId = first
                .parse()
                .map_err(|_| SessionLogStoreError::InvalidRow("turn_id"))?;
            let refilled_items = u32::try_from(plan.len())
                .map_err(|_| SessionLogStoreError::InvalidRow("replay length"))?;
            plan.push((
                Payload::Refilled {
                    from_turn_id,
                    refilled_items,
                },
                SessionLogEventContext::default(),
            ));
        }
        if let Some((_, context)) = plan.first_mut() {
            context.refill_base = Some((head.map(|head| head.history_id), newest));
        }
        Ok(plan)
    }
}
#[cfg(test)]
#[path = "store_refill_test.rs"]
mod tests;
