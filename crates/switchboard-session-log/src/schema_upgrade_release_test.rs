//! v0.1.256 row shapes. Only the test writes this file before the real opener migrates it.
use super::{
    AT_MS, FilledLog, ItemCut, SessionLogHistoryId, SessionLogKey, assistant_message, user_message,
};
use serde_json::{Value, json};
use sqlx::SqliteConnection;

pub(super) fn id(n: u32) -> String {
    format!("019f0000-0000-7000-8000-{n:012x}")
}
const SENDER: &str = "019f0000-0000-7000-8000-0000000000aa";

fn queued(order: u32) -> Value {
    json!({"kind":"queued","queueOrder":order,"state":"queued",
      "receipt":{"sender":SENDER,"contentSha256":"0".repeat(64),"action":{"kind":"prompt",
        "prompt":{"verb":{"kind":"queue"},"parts":[{"kind":"text","text":format!("prompt {order}")}],"expiresAtMs":u64::MAX}}},
      "authority":{"personId":SENDER,"workspaces":[]}})
}

pub(super) async fn history(
    db: &mut SqliteConnection,
    base: u32,
    name: &str,
    place: i64,
    rows: Vec<(u32, Value)>,
) {
    let session = if base == 400 { 200 } else { base };
    if base != 400 {
        sqlx::query("INSERT INTO session_headers(session_log_id,session_key,agent_kind,agent_session_id,current_history_id,created_at,updated_at) VALUES (?,?,'claude',?,?,?,?)")
            .bind(id(session)).bind(name).bind(format!("agent-{name}")).bind(id(base+1)).bind(AT_MS).bind(AT_MS).execute(&mut *db).await.expect("header");
    }
    sqlx::query("INSERT INTO session_histories VALUES (?,?,?,?,0,?,?,?)")
        .bind(id(base + 1))
        .bind(id(session))
        .bind(i64::try_from(rows.len()).expect("length"))
        .bind(place + 1)
        .bind(base == 400)
        .bind(AT_MS)
        .bind(AT_MS)
        .execute(&mut *db)
        .await
        .expect("history");
    for (index, (request, body)) in rows.into_iter().enumerate() {
        let number = u32::try_from(index).expect("index") + 1;
        let item = &body["item"];
        let request = if request == 0 {
            String::new()
        } else {
            id(request)
        };
        sqlx::query("INSERT INTO session_events VALUES (?,?,?,1,'plainJson',?,?,?,?,?,?,?)")
            .bind(id(base + 10 + number))
            .bind(id(base + 1))
            .bind(i64::from(number))
            .bind(request)
            .bind(body["kind"].as_str())
            .bind(item["id"].as_str())
            .bind(
                item["turn"]
                    .as_str()
                    .or_else(|| body.pointer("/command/turnId").and_then(Value::as_str)),
            )
            .bind(body.to_string())
            .bind(AT_MS)
            .bind(AT_MS)
            .execute(&mut *db)
            .await
            .expect("event");
    }
}

async fn prompts(db: &mut SqliteConnection) {
    let command = |request, body: Value| (request, json!({"kind":"command","command":body}));
    history(
        db,
        200,
        "commands",
        1,
        vec![
            command(1, queued(1)),
            command(1, json!({"kind":"claimed","admissionId":"admitted"})),
            command(
                1,
                json!({"kind":"placed","turnId":"turn-1","itemId":"sent"}),
            ),
            (
                0,
                json!({"kind":"itemFinished","item":user_message("sent",1,"prompt 1")}),
            ),
            command(1, json!({"kind":"seenAtAgent"})),
            command(1, json!({"kind":"ended","outcome":{"kind":"done"}})),
            command(2, queued(2)),
            command(3, queued(3)),
            command(4, queued(4)),
            command(0, json!({"kind":"queuePaused","reason":"userInterrupt"})),
            command(
                2,
                json!({"kind":"entryChanged","targetRequestId":id(2),"change":"released"}),
            ),
            command(
                3,
                json!({"kind":"entryChanged","targetRequestId":id(3),"change":"pulledBack"}),
            ),
            command(5, queued(5)),
        ],
    )
    .await;
    history(
        db,
        400,
        "commands",
        1,
        vec![(
            0,
            json!({"kind":"itemFinished","item":user_message("old",1,"prior history")}),
        )],
    )
    .await;
    for (request, state, first, last) in [
        (1, "ended", 1, 6),
        (2, "queued", 7, 11),
        (3, "pulledBack", 8, 12),
        (4, "paused", 9, 10),
        (5, "queued", 13, 13),
    ] {
        sqlx::query("INSERT INTO session_command_receipts VALUES (?,?,?,?,?,?,?,?,?,?,NULL,?,?)")
            .bind(id(250 + request))
            .bind(id(200))
            .bind(id(201))
            .bind(id(request))
            .bind(SENDER)
            .bind("0".repeat(64))
            .bind(state)
            .bind(id(210 + first))
            .bind(id(210 + last))
            .bind((request == 1).then_some("turn-1"))
            .bind(AT_MS)
            .bind(AT_MS)
            .execute(&mut *db)
            .await
            .expect("receipt");
    }
    for (order, version, paused, first) in [(2, 3, false, 7), (4, 2, true, 9), (5, 1, false, 13)] {
        sqlx::query("INSERT INTO session_waiting_prompts VALUES (?,?,?,?,?,?,?,?,?)")
            .bind(id(270 + order))
            .bind(id(200))
            .bind(id(order))
            .bind(i64::from(order))
            .bind(version)
            .bind(paused)
            .bind(id(210 + first))
            .bind(AT_MS)
            .bind(AT_MS)
            .execute(&mut *db)
            .await
            .expect("waiting");
    }
}

pub(super) async fn fill(db: &mut SqliteConnection) -> FilledLog {
    let assistant = |kind: &str, name: &str, place, words: &str| {
        (
            0,
            json!({"kind":kind,"item":assistant_message(name,place,words)}),
        )
    };
    history(
        db,
        100,
        "writing",
        42,
        vec![
            assistant("itemOpened", "answer", 1, ""),
            assistant("itemFinished", "answer", 1, "original"),
            assistant("itemCorrected", "answer", 1, "revised"),
            assistant("itemOpened", "partial", 7, ""),
            assistant("itemInterrupted", "partial", 7, "interrupted"),
            assistant("itemOpened", "writing", 42, ""),
            (
                0,
                json!({"kind":"titleChanged","title":"Unpublished title"}),
            ),
            (
                0,
                json!({"kind":"approvalWaitOpened","privateRef":"closed"}),
            ),
            (
                0,
                json!({"kind":"approvalWaitClosed","privateRef":"closed","localState":"closed"}),
            ),
            (
                0,
                json!({"kind":"approvalWaitOpened","privateRef":"pending","itemId":"writing"}),
            ),
        ],
    )
    .await;
    history(
        db,
        300,
        "moved",
        12,
        vec![
            assistant("itemFinished", "named", 5, "first"),
            assistant("itemCorrected", "named", 12, "second"),
        ],
    )
    .await;
    prompts(db).await;
    for (base, item, place, state, latest) in [
        (100, "answer", 1, "finished", 3),
        (100, "partial", 7, "interrupted", 5),
        (100, "writing", 42, "open", 6),
        (200, "sent", 1, "finished", 4),
        (300, "named", 12, "finished", 2),
        (400, "old", 1, "finished", 1),
    ] {
        sqlx::query("INSERT INTO session_items(item_row_id,history_id,item_id,turn_id,group_id,place,item_state,latest_event_id,agent_message_id,created_at,updated_at) VALUES (?,?,?,'turn-1',?,?,?,?,?,?,?)")
          .bind(id(base+40+latest)).bind(id(base+1)).bind(item).bind(matches!(base,100|300).then_some("group-1")).bind(place).bind(state)
          .bind(id(base+10+latest)).bind((base==300).then_some("provider-name")).bind(AT_MS).bind(AT_MS).execute(&mut *db).await.expect("item");
    }
    for (n, base, item, event, speaker, words) in [
        (1, 100, "answer", 3, "agent", "revised"),
        (2, 200, "sent", 4, "person", "prompt 1"),
        (3, 300, "named", 2, "agent", "second"),
        (4, 400, "old", 1, "person", "prior history"),
    ] {
        sqlx::query("INSERT INTO session_search_entries VALUES (?,?,?,?,?,?,?,?)")
            .bind(id(500 + n))
            .bind(i64::from(n))
            .bind(id(base + 1))
            .bind(item)
            .bind(id(base + 10 + event))
            .bind(speaker)
            .bind(AT_MS)
            .bind(AT_MS)
            .execute(&mut *db)
            .await
            .expect("search row");
        sqlx::query("INSERT INTO session_search_index(rowid,words) VALUES (?,?)")
            .bind(i64::from(n))
            .bind(words)
            .execute(&mut *db)
            .await
            .expect("words");
    }
    sqlx::query("INSERT INTO session_drafts (draft_row_id,history_id,item_id,part_key,attempt,ordinal,extends_revision,layout,encoding,byte_len,text,captured_at,created_at,updated_at) VALUES (?,?,'writing','text',1,1,0,'replace','utf8',13,'still writing',?,?,?)")
        .bind(id(60)).bind(id(101)).bind(AT_MS).bind(AT_MS).bind(AT_MS).execute(&mut *db).await.expect("draft");
    sqlx::query("INSERT INTO session_titles VALUES (?,?,'Unpublished title',?,7,NULL,?,?)")
        .bind(id(61))
        .bind(id(100))
        .bind(id(117))
        .bind(AT_MS)
        .bind(AT_MS)
        .execute(&mut *db)
        .await
        .expect("title");
    for (index, name, opening, closing) in
        [(1, "closed", 118, Some(id(119))), (2, "pending", 120, None)]
    {
        sqlx::query("INSERT INTO approval_waits VALUES (?,?,?,NULL,?,?,?,?,?,?,?)")
            .bind(id(70 + index))
            .bind(name)
            .bind(id(101))
            .bind((index == 2).then_some("writing"))
            .bind(id(80))
            .bind(if index == 1 { "closed" } else { "open" })
            .bind(id(opening))
            .bind(closing)
            .bind(AT_MS)
            .bind(AT_MS)
            .execute(&mut *db)
            .await
            .expect("wait");
    }
    FilledLog {
        writing: SessionLogKey::new("writing"),
        commands: SessionLogKey::new("commands"),
        moved: SessionLogKey::new("moved"),
        prior: SessionLogHistoryId::from_wire(&id(401)).expect("prior"),
        older: ItemCut {
            event_number: 2,
            last_item_place: 1,
        },
        requests: [id(1), id(2), id(3), id(4), id(5)],
    }
}

/// Compare the actual release rows before and after migration, excluding newly added columns.
pub(super) async fn snapshot(db: &mut SqliteConnection) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    for table in [
        "session_headers",
        "session_histories",
        "session_events",
        "session_items",
        "session_command_receipts",
        "session_waiting_prompts",
        "session_titles",
        "session_drafts",
        "approval_waits",
        "session_search_entries",
        "session_search_index",
    ] {
        let columns: String = sqlx::query_scalar(
            "SELECT group_concat(name) FROM pragma_table_info(?) WHERE name NOT IN \
             ('hold_reason','archive_request','opened_event_number','closed_event_number')",
        )
        .bind(table)
        .fetch_one(&mut *db)
        .await
        .expect("release columns");
        let query = sqlx::AssertSqlSafe(format!(
            "SELECT json_array({columns}) FROM {table} ORDER BY rowid"
        ));
        let values: Vec<String> = sqlx::query_scalar(query)
            .fetch_all(&mut *db)
            .await
            .expect("read release rows");
        assert!(!values.is_empty(), "{table}");
        rows.push(values);
    }
    rows
}
