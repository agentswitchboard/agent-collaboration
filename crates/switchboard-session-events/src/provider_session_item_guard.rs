//! The typed view's item limit and the ids the hub makes for items and groups.

use switchboard_session_payloads::{
    AssistantBody, DecimalCount, GroupId, Item, ItemBody, ItemId, SessionBody, UserBody,
};

use super::TypedItemRejected;

/// The most an item may encode to: one watch frame carries it whole (D22).
pub const ITEM_LIMIT_BYTES: usize = 384 * 1024;

/// The last guard (D47): an item that would still encode over the item limit after every
/// part was cut is replaced at its id and place by a notice of its kind and full size.
pub(super) fn guarded_body(item: &Item, body: ItemBody) -> ItemBody {
    let candidate = Item {
        body,
        ..item.clone()
    };
    let encoded_bytes = serde_json::to_vec(&candidate).map_or(usize::MAX, |encoded| encoded.len());
    if encoded_bytes <= ITEM_LIMIT_BYTES {
        return candidate.body;
    }
    ItemBody::Session {
        body: SessionBody::OversizedNotice {
            original_kind: body_kind(&candidate.body).to_owned(),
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
