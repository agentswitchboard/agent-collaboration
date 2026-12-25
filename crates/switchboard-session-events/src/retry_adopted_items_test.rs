use super::*;
use std::sync::{Arc, Mutex};
use switchboard_session_log::{
    AdmittedPart, AdmittedPrompt, CommandReceipt, PromptVerb, ReceiptAction, SessionLogSessionInput,
};
use switchboard_session_payloads::{FirstSeenAtMs, ItemOrder};
use tracing::{
    Event, Metadata, Subscriber,
    span::{Attributes, Id, Record},
};

const REQUEST: &str = "019f0000-0000-7000-8000-000000000101";
const SENDER: &str = "019f0000-0000-7000-8000-0000000000aa";

fn message(id: &str, place: u64, text: &str, sender: &str) -> Item {
    Item {
        id: id.parse().unwrap(),
        turn: Some("turn-1".parse().unwrap()),
        order: ItemOrder::from(place),
        first_seen_at_ms: FirstSeenAtMs::try_from(0_u64).unwrap(),
        body: ItemBody::User {
            body: UserBody::Message {
                text: BoundedText::whole(text),
                sender: sender.to_owned(),
                display_alias: None,
                body_ref: None,
            },
        },
    }
}

async fn place_message(writer: &SessionLogWriter, key: &SessionLogKey, item: Item) {
    let turn_id = item.turn.clone().unwrap();
    let received = CommandEvent::Received {
        receipt: CommandReceipt {
            sender: SENDER.parse().unwrap(),
            content_sha256: "0".repeat(64).parse().unwrap(),
            action: ReceiptAction::Prompt {
                prompt: AdmittedPrompt {
                    verb: PromptVerb::Start { auto: false },
                    model: None,
                    mode: None,
                    parts: vec![AdmittedPart::Text {
                        text: "original".to_owned(),
                    }],
                    display_alias: None,
                    sender_sequence: None,
                    expires_at_ms: 10_000,
                },
            },
        },
    };
    let claimed = CommandEvent::Claimed {
        turn_id: Some(turn_id.clone()),
        admission_id: REQUEST.to_owned(),
    };
    let command = |command| writer.new_command_event(REQUEST, Payload::Command { command });
    let input = SessionLogSessionInput {
        session_key: key.clone(),
        agent_kind: None,
        agent_session_id: None,
    };
    writer
        .commit_events(
            key.clone(),
            Some(input),
            vec![command(received), command(claimed)],
        )
        .await
        .unwrap();
    let placed = command(CommandEvent::Placed {
        turn_id,
        item_id: item.id.clone(),
    });
    let finish = writer.new_command_event(REQUEST, Payload::ItemFinished { item });
    writer
        .commit_events(key.clone(), None, vec![placed, finish])
        .await
        .unwrap();
}

struct WarningIds(Arc<Mutex<Vec<String>>>);

impl Subscriber for WarningIds {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        *metadata.level() == tracing::Level::WARN
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
    fn event(&self, event: &Event<'_>) {
        event.record(
            &mut |field: &tracing::field::Field, value: &dyn std::fmt::Debug| {
                if field.name() == "item_id" {
                    self.0
                        .lock()
                        .unwrap()
                        .push(format!("{value:?}").trim_matches('"').to_owned());
                }
            },
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn retry_adopted_items_skips_the_command_pair_by_id_and_keeps_the_rest() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let writer = SessionLogWriter::open_running_for_test(
        &root.path().join(crate::SESSION_LOG_FILE_NAME),
        clock,
    )
    .await
    .unwrap();
    let key = SessionLogKey::new("adoption");
    let saved = message("adopted", 1, "original", SENDER);
    let echo = message("adopted", 1, "changed", "");
    let other = message("different", 2, "original", "");
    let retry = vec![
        writer.new_event(Payload::ItemOpened { item: echo.clone() }),
        writer.new_event(Payload::ItemFinished {
            item: other.clone(),
        }),
        writer.new_event(Payload::ItemFinished { item: echo }),
    ];
    place_message(&writer, &key, saved.clone()).await;
    assert_eq!(writer.lookup_commit(&key, &retry).await.unwrap(), None);
    assert!(
        adopted_events(&writer, &SessionLogKey::new("another-session"), &retry)
            .await
            .unwrap()
            .is_empty()
    );
    let ids = Arc::new(Mutex::new(Vec::new()));
    let _observer = tracing::subscriber::set_default(WarningIds(ids.clone()));
    let skipped = adopted_events(&writer, &key, &retry).await.unwrap();
    assert_eq!(skipped, [0, 2]);
    assert_eq!(*ids.lock().unwrap(), ["adopted"]);
    let remaining = retry
        .into_iter()
        .enumerate()
        .filter_map(|(index, event)| (!skipped.contains(&index)).then_some(event))
        .collect();
    writer
        .commit_events(key.clone(), None, remaining)
        .await
        .unwrap();
    let cut = writer.durable_cut(&key, 0).await.unwrap().unwrap();
    let items: Vec<_> = cut
        .events
        .iter()
        .filter_map(|event| event.record.payload.item())
        .collect();
    assert_eq!(items, [&saved, &other]);

    // No command placed the other message. Its id cannot justify skipping a retry.
    let ordinary = writer.new_event(Payload::ItemFinished { item: other });
    let same_body = writer.new_event(Payload::ItemOpened {
        item: message("adopted", 1, "original", ""),
    });
    assert_eq!(
        adopted_events(&writer, &key, &[ordinary, same_body])
            .await
            .unwrap(),
        [1]
    );
    assert_eq!(*ids.lock().unwrap(), ["adopted"]);
}

#[tokio::test]
async fn retry_adopted_items_reports_a_failed_lookup_instead_of_deciding_nothing_is_saved() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (writer, _task) = SessionLogWriter::open(
        &root.path().join(crate::SESSION_LOG_FILE_NAME),
        clock,
        crate::RecordingBudget::default(),
    )
    .await
    .unwrap();
    let event = writer.new_event(Payload::ItemOpened {
        item: message("echo", 1, "text", ""),
    });
    assert_eq!(
        adopted_events(&writer, &SessionLogKey::new("recovering"), &[event]).await,
        Err(SessionLogReadError::Recovering)
    );
}
