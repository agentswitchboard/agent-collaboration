use std::sync::Mutex;

use serde_json::{Value, json};
use session_event_model::{
    DraftItemBody, ItemCorrelation, ItemFamily, SkillView, SourceItemKey, TypedItemFact,
};
use switchboard_session_payloads::{SessionBody, UserBody};

use super::*;
use crate::{EventSinkClosed, HistoryReplayFuture};

#[test]
fn replay_output_limit_remains_a_post_dispatch_failure() {
    let failure = replay_projection_error(ItemProjectionError::OutputLimit);
    assert!(matches!(
        failure,
        ExternalProviderRuntimeError::HistoryReplayUnavailable
    ));
}

#[derive(Default)]
struct RecordingSink {
    flat: Mutex<Vec<SessionEvent>>,
    typed: Mutex<Vec<TypedItemFact>>,
}

impl SessionEventSink for RecordingSink {
    fn publish_skill_view(&self, _: &str, _: SkillView) -> Result<(), EventSinkClosed> {
        Ok(())
    }

    fn begin_history_replay(&self, _: &str) -> HistoryReplayFuture<'_> {
        Box::pin(async { Ok(()) })
    }

    fn publish(&self, _: &str, event: SessionEvent) -> Result<(), EventSinkClosed> {
        self.flat.lock().map_err(|_| EventSinkClosed)?.push(event);
        Ok(())
    }

    fn publish_typed_item(&self, _: &str, fact: TypedItemFact) -> Result<(), EventSinkClosed> {
        self.typed.lock().map_err(|_| EventSinkClosed)?.push(fact);
        Ok(())
    }
}

/// What a load of `history` reported: the flat events in order (generated item ids left
/// out), the typed drafts of the named user message `u1`, and how many user messages
/// completed.
struct LoadedHistory {
    flat: Vec<String>,
    turns: usize,
    user_drafts: Vec<String>,
    user_completions: usize,
    setting_notes: usize,
}

fn user_chunk(text: &str) -> Value {
    json!({"sessionUpdate": "user_message_chunk", "messageId": "u1",
           "content": {"type": "text", "text": text}})
}

fn load(history: &[Value]) -> LoadedHistory {
    let (sender, mut updates) = tokio::sync::mpsc::unbounded_channel();
    for update in history {
        sender
            .send(Dispatch::Notification(
                agent_client_protocol::UntypedMessage::new(
                    "session/update",
                    json!({"sessionId": "session", "update": update}),
                )
                .expect("ACP notification"),
            ))
            .expect("queued");
    }
    drop(sender);
    let sink = Arc::new(RecordingSink::default());
    let replayed = replay_queued_session_updates(
        "session".to_owned(),
        &mut updates,
        Arc::clone(&sink) as Arc<dyn SessionEventSink>,
        Arc::new(crate::test_behavior::TestProviderBehavior),
        &mut provider_session_machines::ProviderSettingsCatalog::default(),
    );
    assert!(replayed.is_ok(), "the history loads");

    let flat = sink.flat.lock().expect("flat").clone();
    let named = |id: &str| {
        if id == "u1" || id == "a1" {
            id.to_owned()
        } else {
            "note".to_owned()
        }
    };
    let flat_summary = flat
        .iter()
        .map(|event| match event {
            SessionEvent::TurnStarted { .. } => "turn started".to_owned(),
            SessionEvent::TurnEnded { .. } => "turn ended".to_owned(),
            SessionEvent::ItemStarted { item } => format!(
                "started {} {:?} {:?}",
                named(&item.item_id),
                item.kind,
                item.text
            ),
            SessionEvent::ItemCompleted { item_id } => format!("completed {}", named(item_id)),
            other => format!("{other:?}"),
        })
        .collect::<Vec<_>>();
    let user = ItemCorrelation {
        family: ItemFamily::UserMessage,
        source_key: SourceItemKey::AgentNamed("u1".to_owned()),
    };
    let typed = sink.typed.lock().expect("typed").clone();
    LoadedHistory {
        turns: flat
            .iter()
            .filter(|event| matches!(event, SessionEvent::TurnStarted { .. }))
            .count(),
        flat: flat_summary,
        user_drafts: typed
            .iter()
            .filter_map(|fact| match fact {
                TypedItemFact::Drafted {
                    correlation,
                    body: DraftItemBody::User(UserBody::Message { text, .. }),
                } if *correlation == user => Some(text.text().to_owned()),
                _ => None,
            })
            .collect(),
        user_completions: typed
            .iter()
            .filter(|fact| {
                matches!(fact, TypedItemFact::Completed { .. })
                    && fact.correlation().family == ItemFamily::UserMessage
            })
            .count(),
        setting_notes: typed
            .iter()
            .filter(|fact| {
                matches!(
                    fact,
                    TypedItemFact::Drafted {
                        body: DraftItemBody::Session(SessionBody::SettingChange { .. }),
                        ..
                    }
                )
            })
            .count(),
    }
}

/// The two chunks of one named user message, side by side, are one turn and one item.
#[test]
fn adjacent_chunks_of_a_named_user_message_are_one_turn() {
    // Act
    let loaded = load(&[user_chunk("First "), user_chunk("second")]);

    // Assert
    assert_eq!(loaded.turns, 1);
    assert_eq!(loaded.user_drafts, ["First ", "First second"]);
    assert_eq!(loaded.user_completions, 1);
}

/// A mode change between two chunks of one named user message ends no one's input: the
/// load keeps one turn, the typed message whole and completed once, and the setting note.
/// The flat events are the legacy projection's: each segment, then the mode change, in
/// order, inside the one turn. A replay that treats the mode change as the agent's output
/// splits the turn, and the second draft replaces the first with only "second".
#[test]
fn a_mode_change_between_chunks_of_a_named_user_message_keeps_one_turn() {
    // Act
    let loaded = load(&[
        user_chunk("First "),
        json!({"sessionUpdate": "current_mode_update", "currentModeId": "default"}),
        user_chunk("second"),
    ]);

    // Assert: the typed message.
    assert_eq!(loaded.turns, 1);
    assert_eq!(loaded.user_drafts, ["First ", "First second"]);
    assert_eq!(loaded.user_completions, 1);
    assert_eq!(loaded.setting_notes, 1);
    // Assert: the flat events, in one turn.
    assert_eq!(
        loaded.flat,
        [
            "turn started",
            r#"started u1 UserMessage Some("First ")"#,
            "completed u1",
            r#"started note ModeChange Some("default")"#,
            "completed note",
            r#"started u1 UserMessage Some("second")"#,
            "completed u1",
            "turn ended",
        ]
    );
}

/// The agent's answer between two user messages still ends the first turn: the next user
/// message starts a new one, and each message completes in its own turn.
#[test]
fn the_agents_output_between_user_messages_still_starts_a_new_turn() {
    // Act
    let loaded = load(&[
        user_chunk("First "),
        json!({"sessionUpdate": "agent_message_chunk", "messageId": "a1",
               "content": {"type": "text", "text": "answer"}}),
        json!({"sessionUpdate": "user_message_chunk", "messageId": "u2",
               "content": {"type": "text", "text": "next"}}),
    ]);

    // Assert
    assert_eq!(loaded.turns, 2);
    assert_eq!(loaded.user_drafts, ["First "]);
    assert_eq!(loaded.user_completions, 2);
    assert_eq!(
        loaded
            .flat
            .iter()
            .filter(|event| event.as_str() == "turn ended")
            .count(),
        2
    );
}
