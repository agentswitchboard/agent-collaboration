//! T-0244: Claude answered by itself after its turn, and a Router up to 0.1.258 opened that item
//! and never finished it. Its words lay only in the draft. The first start after the upgrade
//! finishes it, with its words, at its own place.
use super::{open_release_store, release_rows};
use crate::{
    ItemState, SESSION_LOG_FILE_NAME, SessionLogKey, SessionLogStore,
    session_log_test_support::{AT_MS, assistant_message},
};
use serde_json::json;
use sqlx::{Connection, SqliteConnection};
use switchboard_session_payloads::Item;

const SESSION: u32 = 600;

fn own_answer(words: &str) -> Item {
    Item {
        turn: None,
        ..assistant_message("stuck", 2, words)
    }
}

async fn fill(db: &mut SqliteConnection) {
    let id = release_rows::id;
    release_rows::history(
        db,
        SESSION,
        "stuck",
        3,
        vec![
            (
                0,
                json!({"kind":"itemFinished","item":assistant_message("answer",1,"I am waiting")}),
            ),
            (0, json!({"kind":"itemOpened","item":own_answer("")})),
            (
                0,
                json!({"kind":"itemFinished","item":assistant_message("next",3,"the next answer")}),
            ),
        ],
    )
    .await;
    for (number, item, turn, state) in [
        (1, "answer", Some("turn-1"), "finished"),
        (2, "stuck", None, "open"),
        (3, "next", Some("turn-1"), "finished"),
    ] {
        sqlx::query("INSERT INTO session_items(item_row_id,history_id,item_id,turn_id,group_id,place,item_state,latest_event_id,agent_message_id,created_at,updated_at) VALUES (?,?,?,?,'group-1',?,?,?,NULL,?,?)")
            .bind(id(SESSION + 40 + number))
            .bind(id(SESSION + 1))
            .bind(item)
            .bind(turn)
            .bind(i64::from(number))
            .bind(state)
            .bind(id(SESSION + 10 + number))
            .bind(AT_MS)
            .bind(AT_MS)
            .execute(&mut *db)
            .await
            .expect("item");
    }
    sqlx::query("INSERT INTO session_drafts (draft_row_id,history_id,item_id,part_key,attempt,ordinal,extends_revision,layout,encoding,byte_len,text,captured_at,created_at,updated_at) VALUES (?,?,'stuck','text',1,1,0,'replace','utf8',6,'FERTIG',?,?,?)")
        .bind(id(SESSION + 60))
        .bind(id(SESSION + 1))
        .bind(AT_MS)
        .bind(AT_MS)
        .bind(AT_MS)
        .execute(&mut *db)
        .await
        .expect("draft");
}

#[tokio::test]
async fn the_first_start_after_the_upgrade_finishes_an_answer_that_stood_outside_a_turn() {
    // Arrange: the store as a Router up to 0.1.258 leaves it.
    let folder = tempfile::tempdir().expect("log directory");
    let path = folder.path().join(SESSION_LOG_FILE_NAME);
    let mut db = open_release_store(&path).await;
    fill(&mut db).await;
    db.close().await.expect("close release");

    // Act
    let mut store = SessionLogStore::open(&path).await.expect("upgrade");
    let first = store.repair_open_work(AT_MS + 1).await.expect("repair");
    let second = store.repair_open_work(AT_MS + 2).await.expect("again");

    // Assert: one item, and no turn, so no Lead is told of it.
    assert_eq!((first.items, first.turns), (1, 0));
    assert!(first.closed_turns.is_empty());
    assert!(!second.closed_anything());
    // Assert: it reads as every other answer does, between its two neighbours.
    let head = store
        .head(&SessionLogKey::new("stuck"))
        .await
        .expect("head")
        .expect("session");
    let rows: Vec<_> = store
        .view(&head.history_id)
        .await
        .expect("view")
        .into_iter()
        .map(|row| (row.place, row.state, row.item))
        .collect();
    assert_eq!(
        rows,
        [
            (
                1,
                ItemState::Finished,
                assistant_message("answer", 1, "I am waiting")
            ),
            (2, ItemState::Interrupted, own_answer("FERTIG")),
            (
                3,
                ItemState::Finished,
                assistant_message("next", 3, "the next answer")
            ),
        ]
    );
    assert_eq!(store.draft_row_count().await.expect("drafts"), 0);
}
