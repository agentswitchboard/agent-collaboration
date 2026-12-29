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

pub(crate) fn queued_command(order: u32) -> crate::CommandEvent {
    use crate::{
        AdmittedPart, AdmittedPrompt, CommandEvent, CommandReceipt, PromptVerb, QueuedAuthority,
        ReceiptAction, WaitingState,
    };
    let authority = QueuedAuthority {
        person_id: "019f0000-0000-7000-8000-0000000000aa"
            .parse()
            .expect("sender"),
        ticket: None,
        workspaces: Vec::new(),
    };
    let prompt = |order: u32| AdmittedPrompt {
        verb: PromptVerb::Queue,
        parts: vec![AdmittedPart::Text {
            text: format!("prompt {order}"),
        }],
        model: None,
        mode: None,
        display_alias: None,
        sender_sequence: None,
        expires_at_ms: u64::MAX,
    };
    CommandEvent::Queued {
        waiting_reason: None,
        receipt: CommandReceipt {
            sender: authority.person_id.clone(),
            content_sha256: "0".repeat(64).parse().expect("digest"),
            action: ReceiptAction::Prompt {
                prompt: prompt(order),
            },
        },
        queue_order: order,
        state: WaitingState::Queued,
        authority,
    }
}

pub(crate) fn command_event(
    store: &SessionLogStore,
    request_id: &str,
    command: crate::CommandEvent,
) -> NewSessionLogEvent {
    let mut entry = event(store, SessionLogEventPayload::Command { command });
    entry.request_id = request_id.to_owned();
    entry
}

pub(crate) async fn save_commands(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
    events: Vec<NewSessionLogEvent>,
) {
    use crate::{SessionLogGroupMember, SessionLogMemberOutcome};
    let count = events.len();
    let outcomes = store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events,
            }],
            AT_MS,
        )
        .await
        .expect("receipts");
    assert!(
        matches!(outcomes.as_slice(),[SessionLogMemberOutcome::EventsSaved{events,..}] if events.len()==count),
        "{outcomes:?}"
    );
}

/// Queue two prompts and place the first. The remaining entry is known independently
/// of the waiting-list fold and of its current projection.
pub(crate) async fn seed_waiting_prompt(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
    prior_head: u64,
) -> crate::WaitingEntry {
    use crate::{CommandEvent, ReceiptAction, WaitingEntry, WaitingState};
    const FIRST: &str = "019f0000-0000-7000-8000-000000000101";
    const SECOND: &str = "019f0000-0000-7000-8000-000000000102";
    let turn_id = "turn-1"
        .parse::<switchboard_session_payloads::TurnId>()
        .expect("turn");
    let events = [
        (FIRST, queued_command(1)),
        (SECOND, queued_command(2)),
        (
            FIRST,
            CommandEvent::Claimed {
                turn_id: Some(turn_id.clone()),
                admission_id: "claimed".into(),
            },
        ),
        (
            FIRST,
            CommandEvent::Placed {
                turn_id,
                item_id: "placed".parse().expect("item"),
            },
        ),
    ]
    .into_iter()
    .map(|(request_id, command)| command_event(store, request_id, command))
    .collect();
    save_commands(store, key, events).await;
    let CommandEvent::Queued {
        receipt, authority, ..
    } = queued_command(2)
    else {
        panic!("queued")
    };
    let ReceiptAction::Prompt { prompt } = receipt.action else {
        panic!("prompt")
    };
    WaitingEntry {
        hold_reason: None,
        request_id: SECOND.parse().expect("request"),
        order: 2,
        version: 1,
        state: WaitingState::Queued,
        prompt,
        authority,
        queued_event_number: prior_head + 2,
    }
}
