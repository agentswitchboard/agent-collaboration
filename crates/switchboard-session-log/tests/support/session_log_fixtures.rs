//! Builders shared by this package's integration and e2e aggregates.

use std::path::Path;

use switchboard_session_log::{
    NewSessionLogEvent, SessionLogEventContext, SessionLogEventId, SessionLogEventPayload,
    SessionLogGroupMember, SessionLogKey, SessionLogMemberOutcome, SessionLogSessionInput,
    SessionLogStore,
};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemOrder, ToolAction,
    ToolCall, ToolKind, ToolState, UserBody,
};

pub const AT_MS: i64 = 1_765_000_000_000;

pub async fn open_store(folder: &Path) -> SessionLogStore {
    SessionLogStore::open(&folder.join(switchboard_session_log::SESSION_LOG_FILE_NAME))
        .await
        .expect("open log")
}

pub async fn add_session(store: &mut SessionLogStore, name: &str) -> SessionLogKey {
    let key = SessionLogKey::new(name);
    store
        .ensure_session(
            &SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: Some("claude".to_owned()),
                agent_session_id: None,
            },
            AT_MS,
        )
        .await
        .expect("session");
    key
}

pub fn event_with_request(
    store: &SessionLogStore,
    request_id: &str,
    payload: SessionLogEventPayload,
) -> NewSessionLogEvent {
    NewSessionLogEvent {
        event_id: SessionLogEventId::mint(store.ids(), AT_MS),
        request_id: request_id.to_owned(),
        payload,
        context: SessionLogEventContext::default(),
    }
}

pub async fn save_events(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
    payloads: Vec<SessionLogEventPayload>,
) {
    let events = payloads
        .into_iter()
        .map(|payload| event_with_request(store, "", payload))
        .collect();
    let outcomes = store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events,
            }],
            AT_MS,
        )
        .await
        .expect("commit");
    assert!(
        outcomes
            .iter()
            .all(|outcome| matches!(outcome, SessionLogMemberOutcome::EventsSaved { .. })),
        "{outcomes:?}"
    );
}

fn place(order: u64) -> ItemOrder {
    ItemOrder::from(order)
}

fn first_seen() -> FirstSeenAtMs {
    FirstSeenAtMs::try_from(1_000).expect("first seen")
}

pub fn user_message(id: &str, order: u64, text: &str) -> Item {
    Item {
        id: id.parse().expect("item id"),
        turn: Some("turn-1".parse().expect("turn id")),
        order: place(order),
        first_seen_at_ms: first_seen(),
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

pub fn assistant_body(id: &str, order: u64, body: AssistantBody) -> Item {
    Item {
        id: id.parse().expect("item id"),
        turn: Some("turn-1".parse().expect("turn id")),
        order: place(order),
        first_seen_at_ms: first_seen(),
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group-1".parse().expect("group id"),
                order: place(order),
            },
            body,
        },
    }
}

pub fn assistant_message(id: &str, order: u64, text: &str) -> Item {
    assistant_body(
        id,
        order,
        AssistantBody::Message {
            text: BoundedText::whole(text),
        },
    )
}

pub fn shell_call(id: &str, order: u64, command: &str, state: ToolState) -> Item {
    assistant_body(
        id,
        order,
        AssistantBody::ToolCall {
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
    )
}
