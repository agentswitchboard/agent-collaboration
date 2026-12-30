//! A start closes what it can read and leaves the rest exactly as it is stored, whichever stored
//! row is damaged and whoever it belongs to (T-0076).
use super::{add_session, with_open_work};
use crate::{
    ItemCut, PlaceWindow, SessionLogFault, SessionLogKey, SessionLogRepairReport, SessionLogStore,
    SessionLogTrouble,
    session_log_test_support::{
        AT_MS, assistant_message, command_event, opened_store, queued_command, save_commands,
    },
};
use sqlx::Row;
use switchboard_session_payloads::{ItemBody, SessionBody};

const GOOD_BEFORE: &str = "a-good";
const BAD: &str = "bad";
const GOOD_AFTER: &str = "z-good";

/// Changes one stored row of `session` as another build or a damaged file would, past the
/// foreign keys. `$H` is the session's history and `$S` its log id.
async fn damage(store: &mut SessionLogStore, session: &str, statement: &str) {
    let connection = store.connection.get().await.expect("writer connection");
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&mut *connection)
        .await
        .expect("foreign keys off");
    let (log_id, history_id): (String, String) = sqlx::query_as(
        "SELECT session_log_id, current_history_id FROM session_headers WHERE session_key = ?",
    )
    .bind(session)
    .fetch_one(&mut *connection)
    .await
    .expect("header");
    let statement = statement
        .replace("$H", &format!("'{history_id}'"))
        .replace("$S", &format!("'{log_id}'"));
    let changed = sqlx::query(sqlx::AssertSqlSafe(statement.clone()))
        .execute(connection)
        .await
        .expect("damage")
        .rows_affected();
    assert_eq!(changed, 1, "{statement}");
}

/// Every stored value of every row, by type and bytes.
async fn stored_rows(store: &mut SessionLogStore) -> Vec<String> {
    let mut rows = Vec::new();
    for table in [
        "session_headers",
        "session_histories",
        "session_events",
        "session_items",
        "session_turns",
        "session_drafts",
        "approval_waits",
        "session_command_receipts",
        "session_waiting_prompts",
        "session_search_entries",
    ] {
        let connection = store.connection.get().await.expect("writer connection");
        let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?)")
            .bind(table)
            .fetch_all(&mut *connection)
            .await
            .expect("columns");
        let quoted = columns
            .iter()
            .map(|column| format!("quote({column})"))
            .collect::<Vec<_>>()
            .join("||','||");
        rows.extend(
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "SELECT '{table}:'||{quoted} FROM {table} ORDER BY rowid"
            )))
            .fetch_all(connection)
            .await
            .expect("rows")
            .iter()
            .map(|row| row.get::<String, _>(0)),
        );
    }
    rows
}

/// The events a repair appended to `session`, after the 3 its open work took.
async fn closed(store: &mut SessionLogStore, session: &str) -> Vec<(u64, String)> {
    let head = store
        .head(&SessionLogKey::new(session))
        .await
        .expect("head")
        .expect("session");
    store
        .events_after(&head.history_id, 3, 50)
        .await
        .expect("repair events")
        .into_iter()
        .map(|event| (event.event_number, event.record.payload.kind().to_owned()))
        .collect()
}

fn all_closed() -> Vec<(u64, String)> {
    vec![
        (4, "approvalWaitClosed".to_owned()),
        (5, "itemInterrupted".to_owned()),
        (6, "turnInterrupted".to_owned()),
    ]
}

fn named(report: &SessionLogRepairReport) -> Vec<(Option<&str>, &'static str, &'static str)> {
    report
        .unreadable
        .iter()
        .map(|left| {
            assert!(!left.row_id.is_empty(), "{left:?}");
            (
                left.session.as_ref().map(SessionLogKey::as_str),
                left.table,
                left.reason,
            )
        })
        .collect()
}

struct BrokenLink {
    damage: &'static str,
    /// What the damaged session still closes: waits, items, turns.
    closes: (u64, u64, u64),
    table: &'static str,
    reason: &'static str,
}

const BROKEN_LINKS: [BrokenLink; 14] = [
    BrokenLink {
        damage: "UPDATE session_drafts SET layout = 'folded' WHERE history_id = $H",
        closes: (1, 0, 1),
        table: "session_drafts",
        reason: "session_drafts.layout",
    },
    BrokenLink {
        damage: "UPDATE session_drafts SET encoding = 'packed' WHERE history_id = $H",
        closes: (1, 0, 1),
        table: "session_drafts",
        reason: "session_drafts.encoding",
    },
    BrokenLink {
        damage: "UPDATE session_drafts SET text = X'ff' WHERE history_id = $H",
        closes: (1, 0, 1),
        table: "session_drafts",
        reason: "column type",
    },
    BrokenLink {
        damage: "UPDATE session_turns SET turn_id = '' WHERE history_id = $H",
        closes: (1, 1, 0),
        table: "session_turns",
        reason: "turn_id",
    },
    BrokenLink {
        damage: "UPDATE session_turns SET turn_id = X'ff' WHERE history_id = $H",
        closes: (1, 1, 0),
        table: "session_turns",
        reason: "column type",
    },
    BrokenLink {
        damage: "UPDATE approval_waits SET item_id = '' WHERE history_id = $H",
        closes: (0, 1, 1),
        table: "approval_waits",
        reason: "approval wait item_id",
    },
    BrokenLink {
        damage: "UPDATE approval_waits SET private_ref = X'ff' WHERE history_id = $H",
        closes: (0, 1, 1),
        table: "approval_waits",
        reason: "column type",
    },
    BrokenLink {
        damage: "UPDATE session_events SET encoding = 'later' \
                 WHERE history_id = $H AND event_number = 2",
        closes: (1, 0, 1),
        table: "session_items",
        reason: "decode",
    },
    BrokenLink {
        damage: "UPDATE session_events SET body = X'ff' WHERE history_id = $H AND event_number = 2",
        closes: (1, 0, 1),
        table: "session_items",
        reason: "column type",
    },
    BrokenLink {
        damage: "DELETE FROM session_events WHERE history_id = $H AND event_number = 2",
        closes: (1, 0, 1),
        table: "session_items",
        reason: "missing item event",
    },
    BrokenLink {
        damage: "UPDATE session_histories SET newest_event_number = 2 WHERE history_id = $H",
        closes: (0, 0, 0),
        table: "session_histories",
        reason: "newest_event_number",
    },
    BrokenLink {
        damage: "UPDATE session_histories SET newest_event_number = -1 WHERE history_id = $H",
        closes: (0, 0, 0),
        table: "session_histories",
        reason: "newest_event_number",
    },
    BrokenLink {
        damage: "UPDATE session_histories SET newest_event_number = X'ff' WHERE history_id = $H",
        closes: (0, 0, 0),
        table: "session_histories",
        reason: "column type",
    },
    BrokenLink {
        damage: "DELETE FROM session_histories WHERE history_id = $H",
        closes: (0, 0, 0),
        table: "session_histories",
        reason: "missing row",
    },
];

#[tokio::test]
async fn each_broken_link_leaves_only_its_own_piece_open() {
    let mut ran = 0;
    for case in &BROKEN_LINKS {
        let (_folder, mut store) = opened_store().await;
        for name in [GOOD_BEFORE, BAD, GOOD_AFTER] {
            with_open_work(&mut store, name).await;
        }
        damage(&mut store, BAD, case.damage).await;
        let before = stored_rows(&mut store).await;

        let first = store
            .repair_open_work(AT_MS + 1)
            .await
            .unwrap_or_else(|error| panic!("{}: does not start: {error}", case.damage));
        let after = stored_rows(&mut store).await;
        let second = store.repair_open_work(AT_MS + 2).await.expect("next start");

        let (waits, items, turns) = case.closes;
        assert_eq!(
            (first.waits, first.items, first.turns),
            (waits + 2, items + 2, turns + 2),
            "{}",
            case.damage
        );
        // Without its history a row no longer leads to its session.
        let session = (case.reason != "missing row").then_some(BAD);
        assert_eq!(
            named(&first),
            [(session, case.table, case.reason)],
            "{}",
            case.damage
        );
        assert!(first.unpaused_sessions.is_empty(), "{}", case.damage);
        for good in [GOOD_BEFORE, GOOD_AFTER] {
            assert_eq!(
                closed(&mut store, good).await,
                all_closed(),
                "{}",
                case.damage
            );
        }
        // A saved event is never changed, and neither is the row that could not be read.
        for row in before
            .iter()
            .filter(|row| row.starts_with("session_events:"))
        {
            assert!(after.contains(row), "{}: changed {row}", case.damage);
        }
        let left = first.unreadable.first().expect("one row").row_id.clone();
        let kept = |rows: &[String]| {
            rows.iter()
                .filter(|row| row.starts_with(&format!("{}:'{left}'", case.table)))
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(kept(&before), kept(&after), "{}", case.damage);
        // The next start finds the same row, says so again and writes nothing.
        assert_eq!(second.unreadable, first.unreadable, "{}", case.damage);
        assert!(!second.closed_anything(), "{}", case.damage);
        assert_eq!(stored_rows(&mut store).await, after, "{}", case.damage);
        ran += 1;
    }
    assert_eq!(ran, BROKEN_LINKS.len());
}

#[tokio::test]
async fn a_start_that_can_read_the_row_again_closes_it_with_its_draft_and_drops_the_notice() {
    let (_folder, mut store) = opened_store().await;
    let key = with_open_work(&mut store, BAD).await;
    damage(
        &mut store,
        BAD,
        "UPDATE session_events SET encoding = 'later' WHERE history_id = $H AND event_number = 2",
    )
    .await;
    let page = async |store: &mut SessionLogStore| {
        let head = store.head(&key).await.expect("head").expect("session");
        let cut = ItemCut {
            event_number: head.newest_event_number,
            last_item_place: head.last_item_place,
        };
        store
            .items_as_of(
                &head.history_id,
                cut,
                PlaceWindow::Newer { after: 0, limit: 9 },
            )
            .await
            .expect("page")
            .into_iter()
            .map(|read| read.item)
            .collect::<Vec<_>>()
    };

    let first = store.repair_open_work(AT_MS + 1).await.expect("start");
    let shown = page(&mut store).await;
    let drafts = store.draft_row_count().await.expect("drafts");
    let mut newer = store.with_codec(
        crate::SessionLogCodec::production().with_encoding("later", |body| Ok(body.to_owned())),
    );
    let second = newer.repair_open_work(AT_MS + 2).await.expect("next start");
    let closed = page(&mut newer).await;

    assert_eq!((first.items, first.unreadable.len()), (0, 1));
    assert!(
        matches!(shown.as_slice(), [item] if matches!(&item.body,
            ItemBody::Session { body: SessionBody::Notice { .. } })),
        "{shown:?}"
    );
    assert_eq!(drafts, 1, "the saved text is not given up");
    assert_eq!((second.items, second.unreadable.len()), (1, 0));
    assert_eq!(closed, [assistant_message("item-1", 1, "saved so far")]);
    assert_eq!(newer.draft_row_count().await.expect("drafts"), 0);
}

const FIRST: &str = "019f0000-0000-7000-8000-000000000101";
const SECOND: &str = "019f0000-0000-7000-8000-000000000102";
const NEIGHBOUR: &str = "019f0000-0000-7000-8000-000000000201";

/// Two prompts wait in `BAD` and one in `GOOD_AFTER`.
async fn with_waiting_prompts() -> (tempfile::TempDir, SessionLogStore) {
    let (folder, mut store) = opened_store().await;
    for (name, requests) in [(BAD, vec![FIRST, SECOND]), (GOOD_AFTER, vec![NEIGHBOUR])] {
        let key = add_session(&mut store, name).await;
        let events = (1..)
            .zip(requests)
            .map(|(order, request)| command_event(&store, request, queued_command(order)))
            .collect();
        save_commands(&mut store, &key, events).await;
    }
    (folder, store)
}

async fn paused_rows(store: &mut SessionLogStore) -> Vec<i64> {
    sqlx::query_scalar("SELECT paused FROM session_waiting_prompts ORDER BY waiting_row_id")
        .fetch_all(store.connection.get().await.expect("writer connection"))
        .await
        .expect("waiting rows")
}

#[tokio::test]
async fn a_restart_pauses_a_prompt_it_cannot_read_and_names_it() {
    for statement in [
        "UPDATE session_events SET encoding = 'later' WHERE history_id = $H AND event_number = 1",
        "UPDATE session_events SET body = X'ff' WHERE history_id = $H AND event_number = 1",
        "DELETE FROM session_events WHERE history_id = $H AND event_number = 1",
        "UPDATE session_waiting_prompts SET queue_order = -1 \
         WHERE session_log_id = $S AND queue_order = 1",
        // Held for a reason only a later Router knows.
        "UPDATE session_waiting_prompts SET paused = 1, hold_reason = 'later' \
         WHERE session_log_id = $S AND queue_order = 1",
        "UPDATE session_waiting_prompts SET paused = 1, hold_reason = X'ff' \
         WHERE session_log_id = $S AND queue_order = 1",
    ] {
        let (_folder, mut store) = with_waiting_prompts().await;
        damage(&mut store, BAD, statement).await;

        let first = store.repair_open_work(AT_MS + 1).await.expect("start");
        let second = store.repair_open_work(AT_MS + 2).await.expect("next start");

        assert_eq!(first.paused_sessions, 2, "{statement}");
        assert_eq!(paused_rows(&mut store).await, [1, 1, 1], "{statement}");
        assert_eq!(
            named(&first),
            [(Some(BAD), "session_waiting_prompts", "waiting prompt")],
            "{statement}"
        );
        assert!(first.unpaused_sessions.is_empty(), "{statement}");
        assert_eq!(second.unreadable, first.unreadable, "{statement}");
        assert_eq!(second.paused_sessions, 0, "{statement}");
    }
}

#[tokio::test]
async fn a_session_whose_pause_cannot_be_saved_is_reported_unpaused_and_its_neighbour_is_paused() {
    for (statement, reason) in [
        (
            "UPDATE session_headers SET current_history_id = 'absent' WHERE session_log_id = $S",
            "current_history_id",
        ),
        (
            "UPDATE session_headers SET current_history_id = X'ff' WHERE session_log_id = $S",
            "current_history_id",
        ),
        (
            "UPDATE session_histories SET newest_event_number = 1 WHERE history_id = $H",
            "newest_event_number",
        ),
    ] {
        let (_folder, mut store) = with_waiting_prompts().await;
        damage(&mut store, BAD, statement).await;

        let report = store.repair_open_work(AT_MS + 1).await.expect("start");

        assert_eq!(report.paused_sessions, 1, "{statement}");
        assert_eq!(paused_rows(&mut store).await, [0, 0, 1], "{statement}");
        assert_eq!(
            named(&report),
            [(Some(BAD), "session_headers", reason)],
            "{statement}"
        );
        assert_eq!(
            report.unpaused_sessions.iter().collect::<Vec<_>>(),
            [&SessionLogKey::new(BAD)],
            "{statement}"
        );
    }
}

#[tokio::test]
async fn trouble_with_the_file_still_ends_the_start_beside_a_bad_row() {
    for bad_row in [false, true] {
        let (folder, mut store) = opened_store().await;
        for name in [GOOD_BEFORE, BAD] {
            with_open_work(&mut store, name).await;
        }
        if bad_row {
            damage(
                &mut store,
                BAD,
                "UPDATE session_turns SET turn_id = '' WHERE history_id = $H",
            )
            .await;
        }
        let before = stored_rows(&mut store).await;
        let mut other = <sqlx::SqliteConnection as sqlx::Connection>::connect_with(
            &sqlx::sqlite::SqliteConnectOptions::new()
                .filename(folder.path().join(crate::SESSION_LOG_FILE_NAME)),
        )
        .await
        .expect("second connection");
        sqlx::query("BEGIN IMMEDIATE")
            .execute(&mut other)
            .await
            .expect("hold the write lock");

        let busy = store.repair_open_work(AT_MS + 1).await;

        assert!(
            matches!(&busy, Err(error) if error.fault() == SessionLogFault::File
                && error.trouble() == SessionLogTrouble::Busy),
            "{busy:?}"
        );
        sqlx::query("ROLLBACK")
            .execute(&mut other)
            .await
            .expect("release the write lock");
        assert_eq!(stored_rows(&mut store).await, before);
    }
}

#[path = "restart_mix_test.rs"]
mod mix;

#[path = "restart_claim_faults_test.rs"]
mod claim_faults;
