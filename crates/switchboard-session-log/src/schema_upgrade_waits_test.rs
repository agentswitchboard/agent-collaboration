//! Upgrade the 0.1.272 log with closed and open approval waits and paused prompts.
use super::{CURRENT_SCHEMA, RELEASE_VERSIONS, check_schema, read_session};
use crate::{
    PlaceWindow, SESSION_LOG_FILE_NAME, SessionLogCodec, SessionLogEventPayload as Payload,
    SessionLogKey, SessionLogStore, WaitLocalState, WaitingState,
    session_log_test_support::{
        AT_MS, assistant_message, command_event, event, queued_command, save_commands,
    },
};
use sqlx::migrate::Migrator;

pub(super) async fn check_filled_log() {
    use crate::{AdmittedPart, ItemCut, SessionLogReader, SessionLogSessionInput};
    use switchboard_session_payloads::WaitingReason;

    let folder = tempfile::tempdir().expect("log directory");
    let path = folder.path().join(SESSION_LOG_FILE_NAME);
    let release = Migrator::with_migrations(
        crate::schema::MIGRATOR
            .iter()
            .filter(|m| m.version <= 20261226000002)
            .cloned()
            .collect(),
    );
    assert_eq!(
        release.iter().map(|m| m.version).collect::<Vec<_>>(),
        [
            RELEASE_VERSIONS.as_slice(),
            &[20261226000001, 20261226000002]
        ]
        .concat()
    );
    let mut store = SessionLogStore::open_with_migrator(&path, &release)
        .await
        .expect("0.1.272");
    let key = SessionLogKey::new("release-272");
    store
        .ensure_session(
            &SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: None,
                agent_session_id: None,
            },
            AT_MS,
        )
        .await
        .expect("session");
    fill_0_1_272(&mut store, &key).await;
    let before = read_session(&mut store, &key).await;
    let waits = store.approval_waits().await.expect("release waits");
    assert!(matches!(waits.as_slice(), [closed, open]
        if closed.local_state == WaitLocalState::Closed && open.local_state == WaitLocalState::Open));
    assert_eq!(before.events.len(), 13);
    assert_eq!(before.items.len(), 2);
    assert_eq!(before.waiting.len(), 2);
    store.close().await.expect("close release");

    let mut store = SessionLogStore::open(&path).await.expect("upgrade");
    let db = store.connection.get().await.expect("upgraded database");
    check_schema(db, &crate::schema::MIGRATOR, CURRENT_SCHEMA).await;
    assert_eq!(read_session(&mut store, &key).await, before);
    assert_eq!(store.approval_waits().await.expect("waits"), waits);

    let reader = SessionLogReader::open(&store)
        .await
        .expect("production reader");
    let pin = reader
        .capture_position(&key)
        .await
        .expect("read")
        .expect("session");
    assert_eq!(pin.cut, before.cut);
    assert!(pin.unreadable_request_ids.is_empty());
    assert_eq!(pin.waiting, before.waiting);
    let listed = store.waiting_prompts(&key).await.expect("waiting list");
    assert!(listed.unreadable_request_ids.is_empty());
    assert_eq!(listed.entries, pin.waiting);
    assert_eq!(
        listed
            .entries
            .iter()
            .map(|entry| (entry.order, entry.state, entry.hold_reason))
            .collect::<Vec<_>>(),
        [
            (
                1,
                WaitingState::Paused,
                Some(WaitingReason::SenderMayNotDrive)
            ),
            (2, WaitingState::Paused, Some(WaitingReason::BehindHeld)),
        ]
    );
    for entry in listed.entries {
        assert!(
            matches!(entry.prompt.parts.as_slice(), [AdmittedPart::Text { text }] if text == &format!("prompt {}",entry.order))
        );
    }
    let events = reader
        .events_after(&pin.history_id, 0, 20)
        .await
        .expect("history");
    assert_eq!(events, before.events);
    for (at, expected) in [
        (1, Some("turn-1")),
        (5, None),
        (6, Some("turn-2")),
        (7, None),
        (13, Some("turn-3")),
    ] {
        let (items, turn) = reader
            .items_and_turn_as_of(
                &pin.history_id,
                ItemCut {
                    event_number: at,
                    ..pin.cut
                },
                PlaceWindow::Older {
                    before: None,
                    limit: 10,
                },
            )
            .await
            .expect("pinned read");
        assert_eq!(turn.as_ref().map(|id| id.as_str()), expected);
        if at == pin.cut.event_number {
            assert_eq!(
                items.iter().rev().map(|row| &row.item).collect::<Vec<_>>(),
                before.items.iter().map(|row| &row.item).collect::<Vec<_>>()
            );
        }
    }
    reader.close().await;
    store.close().await.expect("close upgraded");
}

async fn fill_0_1_272(store: &mut SessionLogStore, key: &SessionLogKey) {
    use crate::{CommandEvent, TurnEndOutcome, WaitingEntryChange};
    use switchboard_session_payloads::{TurnId, WaitingReason};

    let turn = |name: &str| name.parse::<TurnId>().expect("turn");
    let mut current = assistant_message("current", 2, "in progress");
    current.turn = Some(turn("turn-3"));
    let first_items = [
        Payload::TurnStarted {
            turn_id: turn("turn-1"),
        },
        Payload::ItemFinished {
            item: assistant_message("answer", 1, "finished"),
        },
    ]
    .map(|payload| event(store, payload));
    save_commands(store, key, first_items.into()).await;
    append_release_wait(store, key, "answered", "turn-1", true).await;
    let remaining_turns = [
        Payload::TurnEnded {
            turn_id: turn("turn-1"),
            outcome: TurnEndOutcome::Ended,
        },
        Payload::TurnStarted {
            turn_id: turn("turn-2"),
        },
        Payload::TurnInterrupted {
            turn_id: turn("turn-2"),
        },
        Payload::TurnStarted {
            turn_id: turn("turn-3"),
        },
        Payload::ItemOpened { item: current },
    ]
    .map(|payload| event(store, payload));
    save_commands(store, key, remaining_turns.into()).await;
    append_release_wait(store, key, "waiting", "turn-3", false).await;
    let mut events = Vec::new();
    let first = store.ids().mint_text(AT_MS);
    events.push(command_event(store, &first, queued_command(1)));
    events.push(command_event(
        store,
        &first,
        CommandEvent::EntryChanged {
            target_request_id: first.parse().expect("request"),
            change: WaitingEntryChange::Held {
                reason: WaitingReason::SenderMayNotDrive,
            },
        },
    ));
    let mut second = queued_command(2);
    let CommandEvent::Queued {
        state,
        waiting_reason,
        ..
    } = &mut second
    else {
        panic!("queued prompt")
    };
    *state = WaitingState::Paused;
    *waiting_reason = Some(WaitingReason::BehindHeld);
    events.push(command_event(store, &store.ids().mint_text(AT_MS), second));
    save_commands(store, key, events).await;
}

// The release had no event-number columns. Write that shape without invoking today's projector.
async fn append_release_wait(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
    private_ref: &str,
    turn_id: &str,
    answered: bool,
) {
    let head = store.head(key).await.unwrap().unwrap();
    let mut number = i64::try_from(head.newest_event_number).unwrap();
    let history = head.history_id.as_str();
    let mut events = vec![event(
        store,
        Payload::ApprovalWaitOpened {
            private_ref: private_ref.into(),
            turn_id: Some(turn_id.parse().unwrap()),
            item_id: None,
        },
    )];
    if answered {
        events.push(event(
            store,
            Payload::ApprovalWaitClosed {
                private_ref: private_ref.into(),
                turn_id: Some(turn_id.parse().unwrap()),
                item_id: None,
                local_state: crate::WaitCloseState::Closed,
            },
        ));
    }
    let row_id = store.ids().mint_text(AT_MS);
    let db = store.connection.get().await.unwrap();
    for entry in &events {
        number += 1;
        let encoded = SessionLogCodec::encode(&entry.payload).unwrap();
        sqlx::query("INSERT INTO session_events VALUES (?,?,?,1,'plainJson','',?,NULL,?,?,?,?)")
            .bind(entry.event_id.as_str())
            .bind(history)
            .bind(number)
            .bind(encoded.event_kind)
            .bind(entry.payload.turn_id().map(|id| id.as_str()))
            .bind(encoded.body)
            .bind(AT_MS)
            .bind(AT_MS)
            .execute(&mut *db)
            .await
            .unwrap();
    }
    let closing = events.get(1).map(|entry| entry.event_id.as_str());
    sqlx::query("INSERT INTO approval_waits VALUES (?,?,?,?,NULL,?,?,?,?,?,?)")
        .bind(row_id)
        .bind(private_ref)
        .bind(history)
        .bind(turn_id)
        .bind("019f0000-0000-7000-8000-000000000272")
        .bind(if closing.is_some() { "closed" } else { "open" })
        .bind(events[0].event_id.as_str())
        .bind(closing)
        .bind(AT_MS)
        .bind(AT_MS)
        .execute(&mut *db)
        .await
        .unwrap();
    sqlx::query("UPDATE session_histories SET newest_event_number=? WHERE history_id=?")
        .bind(number)
        .bind(history)
        .execute(db)
        .await
        .unwrap();
}
