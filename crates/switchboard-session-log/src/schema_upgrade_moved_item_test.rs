//! A 0.1.256 log can still hold an item moved by an older writer. Seed that
//! historical correction directly because the writer now refuses such a move.
use sqlx::Connection;

use super::{SessionReads, add_session};
use crate::{
    ItemAsOf, ItemCut, PlaceWindow, SessionLogCodec, SessionLogEventPayload, SessionLogKey,
    SessionLogStore,
    search_index::replace_search_entry,
    searchable_words,
    session_log_test_support::{AT_MS, assistant_message, event, save_commands},
};

pub(super) async fn seed_release_history(store: &mut SessionLogStore) -> SessionLogKey {
    let key = add_session(store, "moved").await;
    let mut first = event(
        store,
        SessionLogEventPayload::ItemFinished {
            item: assistant_message("named", 5, "first"),
        },
    );
    first.context.agent_message_id = Some("provider-name".into());
    save_commands(store, &key, vec![first]).await;
    let head = store.head(&key).await.expect("head").expect("log");
    assert_eq!(head.newest_event_number, 1);
    assert_eq!(head.last_item_place, 5);

    // Reproduce the older writer's append, projection and head movement in one transaction.
    let history = head.history_id.as_str();
    let event_id = store.ids().mint_text(AT_MS);
    let item = assistant_message("named", 12, "second");
    let encoded =
        SessionLogCodec::encode(&SessionLogEventPayload::ItemCorrected { item: item.clone() })
            .expect("release encoding");
    let mut tx = store
        .connection
        .get()
        .await
        .expect("writer connection")
        .begin_with("BEGIN IMMEDIATE")
        .await
        .expect("transaction");
    sqlx::query(
        "INSERT INTO session_events (event_id, history_id, event_number, format_version, encoding, \
         request_id, event_kind, item_id, turn_id, body, created_at, updated_at) \
         VALUES (?, ?, 2, ?, ?, '', ?, ?, ?, ?, ?, ?)",
    )
    .bind(&event_id)
    .bind(history)
    .bind(i64::from(encoded.format_version))
    .bind(encoded.encoding)
    .bind(encoded.event_kind)
    .bind(item.id.as_str())
    .bind(item.turn.as_ref().map(|turn| turn.as_str()))
    .bind(&encoded.body)
    .bind(AT_MS)
    .bind(AT_MS)
    .execute(&mut *tx)
    .await
    .expect("append");
    let updated = sqlx::query(
        "UPDATE session_items SET place = 12, latest_event_id = ?, updated_at = ? \
         WHERE history_id = ? AND item_id = ? AND place = 5",
    )
    .bind(&event_id)
    .bind(AT_MS)
    .bind(history)
    .bind(item.id.as_str())
    .execute(&mut *tx)
    .await
    .expect("move");
    assert_eq!(updated.rows_affected(), 1);
    let (speaker, words) = searchable_words(&item).expect("searchable message");
    replace_search_entry(
        &mut tx,
        &store.ids,
        AT_MS,
        history,
        item.id.as_str(),
        Some((speaker, &words, &event_id)),
    )
    .await
    .expect("search projection");
    let advanced = sqlx::query(
        "UPDATE session_histories SET next_item_place = MAX(next_item_place, 13), \
         newest_event_number = 2, updated_at = ? WHERE history_id = ? AND newest_event_number = 1",
    )
    .bind(AT_MS)
    .bind(history)
    .execute(&mut *tx)
    .await
    .expect("advance history");
    assert_eq!(advanced.rows_affected(), 1);
    tx.commit().await.expect("commit moved item");
    key
}

pub(super) async fn read_both_versions(
    store: &mut SessionLogStore,
    session: &SessionReads,
) -> [Vec<ItemAsOf>; 2] {
    let mut pages = [Vec::new(), Vec::new()];
    for (page, event_number) in pages.iter_mut().zip([1, 2]) {
        *page = store
            .items_as_of(
                &session.head.history_id,
                ItemCut {
                    event_number,
                    ..session.cut
                },
                PlaceWindow::Newer {
                    after: 0,
                    limit: 10,
                },
            )
            .await
            .expect("page of moved item");
    }
    pages
}
