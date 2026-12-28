//! The typed view's item limit and the ids the hub makes for items and groups.

use switchboard_session_payloads::{
    AssistantBody, BoundedText, DecimalCount, GroupId, Item, ItemBody, ItemId, SessionBody,
    UserBody, bounded_display_alias,
    text_size_bounds::{MESSAGE_TEXT_HEAD, MESSAGE_TEXT_TAIL, bounded_head_and_tail},
};

use super::TypedItemRejected;

/// The most an item may encode to: one watch frame carries it whole (D22).
pub const ITEM_LIMIT_BYTES: usize = 384 * 1024;

/// Keep a saved item readable at its original place, including messages from writers
/// that capped raw text bytes or kept the whole display alias.
#[must_use]
pub fn item_within_limit(mut item: Item) -> Item {
    let original_bytes = encoded_size(&item);
    if original_bytes <= ITEM_LIMIT_BYTES {
        return item;
    }
    if let ItemBody::User {
        body:
            UserBody::Message {
                text,
                display_alias,
                ..
            },
    } = &mut item.body
    {
        *display_alias = display_alias.as_deref().map(bounded_display_alias);
        let bounded = bounded_head_and_tail(text.text(), MESSAGE_TEXT_HEAD, MESSAGE_TEXT_TAIL);
        *text = match text.full_bytes() {
            Some(full) => BoundedText::cut(bounded.text(), full).unwrap_or(bounded),
            None => bounded,
        };
        if encoded_size(&item) <= ITEM_LIMIT_BYTES {
            return item;
        }
    }
    item.body = oversized_notice(&item.body, original_bytes);
    item
}

fn encoded_size(item: &Item) -> usize {
    serde_json::to_vec(item).map_or(usize::MAX, |encoded| encoded.len())
}

/// The last guard (D47): an item that would still encode over the item limit after every
/// part was cut is replaced at its id and place by a notice of its kind and full size.
pub(super) fn guarded_body(item: &Item, body: ItemBody) -> ItemBody {
    let candidate = Item {
        body,
        ..item.clone()
    };
    let encoded_bytes = encoded_size(&candidate);
    if encoded_bytes <= ITEM_LIMIT_BYTES {
        return candidate.body;
    }
    oversized_notice(&candidate.body, encoded_bytes)
}

fn oversized_notice(body: &ItemBody, encoded_bytes: usize) -> ItemBody {
    ItemBody::Session {
        body: SessionBody::OversizedNotice {
            original_kind: body_kind(body).to_owned(),
            full_bytes: DecimalCount::from(u64::try_from(encoded_bytes).unwrap_or(u64::MAX)),
        },
    }
}

/// The body's own kind, as written on the wire.
fn body_kind(body: &ItemBody) -> &'static str {
    match body {
        ItemBody::User {
            body: UserBody::Message { .. },
        } => "message",
        ItemBody::Assistant { body, .. } => match body {
            AssistantBody::Message { .. } => "message",
            AssistantBody::Thinking { .. } => "thinking",
            AssistantBody::ToolCall { .. } => "toolCall",
            AssistantBody::Plan { .. } => "plan",
            AssistantBody::Other { .. } => "other",
        },
        ItemBody::Session { body } => match body {
            SessionBody::Notice { .. } => "notice",
            SessionBody::SettingChange { .. } => "settingChange",
            SessionBody::Usage { .. } => "usage",
            SessionBody::OversizedNotice { .. } => "oversizedNotice",
            SessionBody::Other { .. } => "other",
        },
    }
}

pub(super) fn new_item_id() -> Result<ItemId, TypedItemRejected> {
    uuid::Uuid::now_v7()
        .to_string()
        .parse()
        .map_err(|_| TypedItemRejected)
}

pub(super) fn new_group_id() -> Result<GroupId, TypedItemRejected> {
    uuid::Uuid::now_v7()
        .to_string()
        .parse()
        .map_err(|_| TypedItemRejected)
}

#[cfg(test)]
#[path = "provider_session_item_guard_test.rs"]
mod tests;
