//! A page shows a notice in the place of an item it cannot read, and keeps every other item. A
//! read that decides something still fails on such an item.
use super::{commit, texts};
use crate::{
    ItemAsOf, ItemCut, PlaceWindow, SessionLogEventPayload, SessionLogHistoryId, SessionLogKey,
    SessionLogStore,
    session_log_test_support::{AT_MS, assistant_message, store_with_session},
};
use switchboard_session_payloads::{ItemBody, SessionBody};

const NEWEST: u64 = 6;

/// Places 1 to 3: "first" finished at event 2, "second" at event 4, "third" at event 6.
async fn three_finished_items() -> (
    tempfile::TempDir,
    SessionLogStore,
    SessionLogKey,
    SessionLogHistoryId,
) {
    let (folder, mut store, key) = store_with_session("page").await;
    for (place, name) in [(1, "first"), (2, "second"), (3, "third")] {
        for payload in [
            SessionLogEventPayload::ItemOpened {
                item: assistant_message(name, place, "begun"),
            },
            SessionLogEventPayload::ItemFinished {
                item: assistant_message(name, place, "done"),
            },
        ] {
            commit(&mut store, &key, payload).await;
        }
    }
    let history = store
        .head(&key)
        .await
        .expect("head")
        .expect("session")
        .history_id;
    (folder, store, key, history)
}

/// Changes stored rows as another build or a damaged file would, past the foreign keys.
async fn damage(store: &mut SessionLogStore, statement: &'static str) {
    let connection = store.connection.get().await.expect("writer connection");
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&mut *connection)
        .await
        .expect("foreign keys off");
    let changed = sqlx::query(statement)
        .execute(connection)
        .await
        .expect("damage")
        .rows_affected();
    assert_eq!(changed, 1, "{statement}");
}

async fn page(
    store: &mut SessionLogStore,
    history: &SessionLogHistoryId,
    at: u64,
    window: PlaceWindow,
) -> Vec<ItemAsOf> {
    let cut = ItemCut {
        event_number: at,
        last_item_place: 3,
    };
    store
        .items_as_of(history, cut, window)
        .await
        .expect("the page is still readable")
}

fn is_notice(read: &ItemAsOf) -> bool {
    matches!(&read.item.body, ItemBody::Session { body: SessionBody::Notice { text } }
        if text == "This part could not be read.")
}

const WHOLE: PlaceWindow = PlaceWindow::Newer { after: 0, limit: 9 };

#[tokio::test]
async fn a_page_keeps_its_other_items_when_one_finished_item_cannot_be_read() {
    for (statement, event_number) in [
        (
            "UPDATE session_events SET encoding = 'later' WHERE event_number = 4",
            4,
        ),
        (
            "UPDATE session_events SET format_version = 2 WHERE event_number = 4",
            4,
        ),
        (
            "UPDATE session_events SET format_version = 'two' WHERE event_number = 4",
            4,
        ),
        (
            "UPDATE session_events SET body = '{' WHERE event_number = 4",
            4,
        ),
        (
            "UPDATE session_events SET body = X'ff' WHERE event_number = 4",
            4,
        ),
        (
            "UPDATE session_events SET body = CAST(X'ff' AS TEXT) WHERE event_number = 4",
            4,
        ),
        (
            "UPDATE session_events SET event_kind = 'itemSplit', body = '{\"kind\":\"itemSplit\"}' \
             WHERE event_number = 4",
            4,
        ),
        ("DELETE FROM session_events WHERE event_number = 4", 0),
    ] {
        let (_folder, mut store, _key, history) = three_finished_items().await;
        damage(&mut store, statement).await;

        for window in [
            WHOLE,
            PlaceWindow::Older {
                before: None,
                limit: 9,
            },
        ] {
            let mut read = page(&mut store, &history, NEWEST, window).await;
            read.sort_by_key(|item| item.place);
            let [first, second, third] = read.as_slice() else {
                panic!("{statement}: a place is missing from {read:?}");
            };
            assert_eq!(
                texts(&[first.clone(), third.clone()]),
                [(1, 2, "done".to_owned()), (3, 6, "done".to_owned())],
                "{statement}"
            );
            assert!(is_notice(second), "{statement}: {second:?}");
            assert_eq!(second.place, 2);
            assert_eq!(second.item.order.get(), 2);
            assert_eq!(second.item.id.as_str(), "second");
            assert_eq!(
                second.item.turn.as_ref().map(|turn| turn.as_str()),
                Some("turn-1")
            );
            assert_eq!(
                second.item.first_seen_at_ms.get(),
                u64::try_from(AT_MS).expect("time")
            );
            assert_eq!(second.event_number, event_number, "{statement}");
        }
        // One item at a time, the walk neither skips the place nor repeats it.
        for place in 1..=3 {
            let one = PlaceWindow::Newer {
                after: place - 1,
                limit: 1,
            };
            let read = page(&mut store, &history, NEWEST, one).await;
            assert_eq!(
                read.iter().map(|item| item.place).collect::<Vec<_>>(),
                [place],
                "{statement}"
            );
        }
    }
}

#[tokio::test]
async fn a_search_hit_on_an_unreadable_item_shows_the_notice_but_a_decision_gets_an_error() {
    let (_folder, mut store, _key, history) = three_finished_items().await;
    damage(
        &mut store,
        "UPDATE session_events SET encoding = 'later' WHERE event_number = 4",
    )
    .await;
    let reader = crate::SessionLogReader::open(&store).await.expect("reader");

    let shown = reader
        .item_as_of(&history, "second", NEWEST)
        .await
        .expect("page read")
        .expect("saved item");
    let decided = store.item_as_of(&history, "second", NEWEST).await;

    assert!(is_notice(&shown), "{shown:?}");
    assert!(
        matches!(&decided, Err(error) if error.fault() == crate::SessionLogFault::Row),
        "{decided:?}"
    );
    assert_eq!(
        reader.item_as_of(&history, "absent", NEWEST).await.ok(),
        Some(None),
        "an item that was never saved is not an unreadable one"
    );
    reader.close().await;
}

/// The limit of a cut before the newest event: only what was saved by then decides.
#[tokio::test]
async fn an_earlier_cut_never_reads_what_happened_to_an_item_later() {
    let (_folder, mut store, _key, history) = three_finished_items().await;

    // "second" had only begun at event 3, and "third" did not exist. Both finished later.
    let healthy = page(&mut store, &history, 3, WHOLE).await;
    assert_eq!(
        texts(&healthy),
        [(1, 2, "done".to_owned()), (2, 3, "begun".to_owned())]
    );

    damage(
        &mut store,
        "DELETE FROM session_events WHERE event_number = 4",
    )
    .await;
    assert_eq!(page(&mut store, &history, 3, WHOLE).await, healthy);
    // Known limit: at event 5 the lost finish cannot be told from an item still open.
    assert_eq!(
        texts(&page(&mut store, &history, 5, WHOLE).await),
        [
            (1, 2, "done".to_owned()),
            (2, 3, "begun".to_owned()),
            (3, 5, "begun".to_owned())
        ]
    );
}

#[tokio::test]
async fn an_item_whose_own_columns_are_damaged_still_keeps_its_place() {
    for statement in [
        "UPDATE session_items SET item_id = X'ff' WHERE place = 2",
        "UPDATE session_items SET item_id = '' WHERE place = 2",
        "UPDATE session_items SET turn_id = X'ff', created_at = 'then', latest_event_id = 'gone' \
         WHERE place = 2",
        "UPDATE session_items SET created_at = -1, latest_event_id = 'gone' WHERE place = 2",
    ] {
        let (_folder, mut store, _key, history) = three_finished_items().await;
        damage(&mut store, statement).await;

        let read = page(&mut store, &history, NEWEST, WHOLE).await;

        assert_eq!(
            read.iter()
                .map(|item| (item.place, is_notice(item)))
                .collect::<Vec<_>>(),
            [(1, false), (2, true), (3, false)],
            "{statement}"
        );
    }
}

/// The page of a session with one saved item, and the turn it says is running.
async fn page_and_turn(
    reader: &crate::SessionLogReader,
    history: &SessionLogHistoryId,
    at: u64,
) -> (usize, Option<String>) {
    let cut = ItemCut {
        event_number: at,
        last_item_place: 1,
    };
    let (items, turn) = reader
        .items_and_turn_as_of(history, cut, PlaceWindow::Newer { after: 0, limit: 9 })
        .await
        .expect("the page is still readable");
    (items.len(), turn.map(|turn| turn.as_str().to_owned()))
}

/// A page also names the running turn. An unreadable turn event takes neither the items nor the
/// turn away while the turn index still names it.
#[tokio::test]
async fn a_page_keeps_its_items_and_its_turn_when_a_turn_event_cannot_be_read() {
    let (_folder, mut store, key) = store_with_session("turn").await;
    let turn_id: switchboard_session_payloads::TurnId = "turn-1".parse().expect("turn");
    for payload in [
        SessionLogEventPayload::TurnStarted {
            turn_id: turn_id.clone(),
        },
        SessionLogEventPayload::ItemFinished {
            item: assistant_message("only", 1, "done"),
        },
        SessionLogEventPayload::TurnEnded {
            turn_id,
            outcome: crate::TurnEndOutcome::Ended,
        },
    ] {
        commit(&mut store, &key, payload).await;
    }
    let history = store
        .head(&key)
        .await
        .expect("head")
        .expect("session")
        .history_id;
    let reader = crate::SessionLogReader::open(&store).await.expect("reader");
    let running = (1, Some("turn-1".to_owned()));
    assert_eq!(page_and_turn(&reader, &history, 2).await, running);

    damage(
        &mut store,
        "UPDATE session_events SET encoding = 'later' WHERE event_number = 1",
    )
    .await;
    assert_eq!(page_and_turn(&reader, &history, 2).await, running);
    damage(
        &mut store,
        "UPDATE session_events SET body = X'ff' WHERE event_number = 3",
    )
    .await;
    assert_eq!(
        page_and_turn(&reader, &history, 3).await,
        (1, None),
        "an unreadable end still ended the turn"
    );
    damage(&mut store, "DELETE FROM session_turns").await;
    assert_eq!(
        page_and_turn(&reader, &history, 2).await,
        (1, None),
        "with no index row left the page is served without a turn"
    );
    reader.close().await;
}
