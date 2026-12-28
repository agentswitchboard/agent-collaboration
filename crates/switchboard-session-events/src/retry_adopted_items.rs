//! Reconcile a staged user echo with the command owner's placement before retrying its save.
use crate::{SessionLogKey, SessionLogReadError, SessionLogWriter};
use std::collections::BTreeSet;
use switchboard_session_log::{
    CommandEvent, NewSessionLogEvent, SessionLogEventPayload as Payload, SessionLogHead,
};
use switchboard_session_payloads::{BoundedText, Item, ItemBody, LargeBodyRef, UserBody};

// The command owner supplies the sender and display metadata on adoption.
fn message_content(item: &Item) -> Option<(&BoundedText, Option<&LargeBodyRef>)> {
    let ItemBody::User {
        body: UserBody::Message { text, body_ref, .. },
    } = &item.body
    else {
        return None;
    };
    Some((text, body_ref.as_ref()))
}

/// Indices in the original run already covered by a command placement, in event order.
pub(crate) async fn adopted_events(
    writer: &SessionLogWriter,
    key: &SessionLogKey,
    events: &[NewSessionLogEvent],
) -> Result<Vec<usize>, SessionLogReadError> {
    let mut candidates = Vec::new();
    for (index, event) in events.iter().enumerate() {
        if let Payload::ItemOpened { item } | Payload::ItemFinished { item } = &event.payload
            && let Some(content) = message_content(item)
        {
            candidates.push((index, item.id.as_str(), content));
        }
    }
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let Some(head) = writer.head(key).await? else {
        return Ok(Vec::new());
    };
    let mut skipped = Vec::new();
    let mut conflicts = BTreeSet::new();
    for (index, id, content) in candidates {
        let Some(saved) = command_message(writer, &head, id).await? else {
            continue;
        };
        skipped.push(index);
        if message_content(&saved) != Some(content) {
            conflicts.insert(id);
        }
    }
    // An unreadable history retries the whole lookup. Only report after every read succeeds.
    for item_id in conflicts {
        tracing::warn!(
            item_id,
            "kept the saved command message because its agent echo differs"
        );
    }
    Ok(skipped)
}

async fn command_message(
    writer: &SessionLogWriter,
    head: &SessionLogHead,
    id: &str,
) -> Result<Option<Item>, SessionLogReadError> {
    let Some(saved) = writer
        .retry_item_as_of(&head.history_id, id, head.newest_event_number)
        .await?
    else {
        return Ok(None);
    };
    // The command owner saves Placed and ItemFinished together, in that order.
    let Some(after) = saved.event_number.checked_sub(2) else {
        return Ok(None);
    };
    let pair = writer
        .retry_events_after(&head.history_id, after, 2)
        .await?;
    let [placement, finish] = pair.as_slice() else {
        return Ok(None);
    };
    if let Payload::Command {
        command: CommandEvent::Placed { turn_id, item_id },
    } = &placement.record.payload
        && item_id.as_str() == id
        && saved.item.turn.as_ref() == Some(turn_id)
        && !placement.record.request_id.is_empty()
        && placement.record.request_id == finish.record.request_id
        && finish.event_number == saved.event_number
        && matches!(&finish.record.payload, Payload::ItemFinished { item } if item == &saved.item)
        && message_content(&saved.item).is_some()
    {
        return Ok(Some(saved.item));
    }
    Ok(None)
}

#[cfg(test)]
#[path = "retry_adopted_items_test.rs"]
mod tests;
