//! Unit-test builders for items, events and an opened store.

use switchboard_session_payloads::{
    AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemOrder, ToolAction,
    ToolCall, ToolKind, ToolState, UserBody,
};

use crate::{
    NewSessionLogEvent, SessionLogEventContext, SessionLogEventId, SessionLogEventPayload,
    SessionLogKey, SessionLogSessionInput, SessionLogStore,
};

pub(crate) const AT_MS: i64 = 1_765_000_000_000;

pub(crate) async fn opened_store() -> (tempfile::TempDir, SessionLogStore) {
    let folder = tempfile::tempdir().expect("temp folder");
    let store = SessionLogStore::open(&folder.path().join(crate::SESSION_LOG_FILE_NAME))
        .await
        .expect("open log");
    (folder, store)
}

pub(crate) async fn store_with_session(
    name: &str,
) -> (tempfile::TempDir, SessionLogStore, SessionLogKey) {
    let (folder, mut store) = opened_store().await;
    let key = SessionLogKey::new(name);
    store
        .ensure_session(
            &SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: Some("claude".to_owned()),
                agent_session_id: Some(format!("agent-{name}")),
            },
            AT_MS,
        )
        .await
        .expect("session");
    (folder, store, key)
}

pub(crate) fn assistant_message(id: &str, place: u64, text: &str) -> Item {
    Item {
        id: id.parse().expect("item id"),
        turn: Some("turn-1".parse().expect("turn id")),
        order: ItemOrder::from(place),
        first_seen_at_ms: FirstSeenAtMs::try_from(1_000).expect("first seen"),
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group-1".parse().expect("group id"),
                order: ItemOrder::from(place),
            },
            body: AssistantBody::Message {
                text: BoundedText::whole(text),
            },
        },
    }
}

pub(crate) fn user_message(id: &str, place: u64, text: &str) -> Item {
    Item {
        id: id.parse().expect("item id"),
        turn: Some("turn-1".parse().expect("turn id")),
        order: ItemOrder::from(place),
        first_seen_at_ms: FirstSeenAtMs::try_from(1_000).expect("first seen"),
        body: ItemBody::User {
            body: UserBody::Message {
                text: BoundedText::whole(text),
                sender: String::new(),
                display_alias: None,
                body_ref: None,
            },
        },
    }
}

pub(crate) fn shell_call(id: &str, place: u64, command: &str, state: ToolState) -> Item {
    Item {
        id: id.parse().expect("item id"),
        turn: Some("turn-1".parse().expect("turn id")),
        order: ItemOrder::from(place),
        first_seen_at_ms: FirstSeenAtMs::try_from(1_000).expect("first seen"),
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group-1".parse().expect("group id"),
                order: ItemOrder::from(place),
            },
            body: AssistantBody::ToolCall {
                call: Box::new(ToolCall {
                    source_name: None,
                    kind: ToolKind::Execute,
                    title: None,
                    action: ToolAction::Shell {
                        command: BoundedText::whole(command),
                        folder: None,
                    },
                    state,
                    locations: Vec::new(),
                    omitted_locations: None,
                }),
            },
        },
    }
}

pub(crate) fn event(
    store: &SessionLogStore,
    payload: SessionLogEventPayload,
) -> NewSessionLogEvent {
    NewSessionLogEvent {
        event_id: SessionLogEventId::mint(store.ids(), AT_MS),
        request_id: String::new(),
        payload,
        context: SessionLogEventContext::default(),
    }
}
