//! No stored column can end the task that reads it (T-0077). SQLite keeps a value of any type in
//! any column, so this walks every column of every table of a filled log, puts bytes, text and a
//! number where they do not belong, and drives every read and the next save over the result.

use sqlx::{Connection, Row, SqliteConnection, sqlite::SqliteConnectOptions};
use std::path::Path;
use switchboard_session_log::attachment_records::{StoredUpload, Upload};
use switchboard_session_log::{
    AdmittedPart, AdmittedPrompt, BodyBlobInput, CommandEvent, CommandReceipt, DraftLayout,
    DraftPart, DraftRowInput, ItemCut, PlaceWindow, PromptVerb, QueuedAuthority, ReceiptAction,
    SESSION_LOG_FILE_NAME, SearchReadScope, SessionLogEventContext, SessionLogEventPayload,
    SessionLogFault, SessionLogGroupMember, SessionLogHistoryId, SessionLogKey,
    SessionLogMemberOutcome, SessionLogReader, SessionLogStore, SessionLogStoreError, WaitingState,
};
use switchboard_session_payloads::CommandRefusalCode;

use crate::session_log_fixtures::{
    AT_MS, add_session, assistant_message, event_with_request, open_store, save_events,
};

const DAMAGED: &str = "damaged";
const NEIGHBOUR: &str = "neighbour";
const SENDER: &str = "019f0000-0000-7000-8000-0000000000aa";
const PLACED: &str = "019f0000-0000-7000-8000-000000000101";
const WAITING: &str = "019f0000-0000-7000-8000-000000000102";
const UPLOAD: &str = "019f0000-0000-7000-8000-000000000103";
const CLAIMED: &str = "019f0000-0000-7000-8000-000000000104";
const BLOB: &str = "019f0000-0000-7000-8000-0000000000dd";

fn queued(order: u32) -> CommandEvent {
    CommandEvent::Queued {
        receipt: CommandReceipt {
            sender: SENDER.parse().expect("sender"),
            content_sha256: "a".repeat(64).parse().expect("digest"),
            action: ReceiptAction::Prompt {
                prompt: AdmittedPrompt {
                    verb: PromptVerb::Queue,
                    parts: vec![AdmittedPart::Text {
                        text: "waiting words".to_owned(),
                    }],
                    model: None,
                    mode: None,
                    display_alias: None,
                    sender_sequence: Some(u64::from(order)),
                    expires_at_ms: u64::MAX,
                },
            },
        },
        queue_order: order,
        state: WaitingState::Queued,
        waiting_reason: None,
        authority: QueuedAuthority {
            person_id: SENDER.parse().expect("sender"),
            ticket: None,
            workspaces: Vec::new(),
        },
    }
}

fn upload(request: &str) -> Upload {
    Upload {
        request_id: request.to_owned(),
        sender: SENDER.parse().expect("sender"),
        media_type: "image/png".to_owned(),
        name: "example.png".to_owned(),
        raw_hash: vec![1; 64],
        body: vec![2; 12],
        encoded_len: 16,
        encoded_hash: "a".repeat(64).parse().expect("digest"),
    }
}

/// One session with a row in every table the session log keeps, and one beside it.
async fn filled_log(folder: &Path) {
    let mut store = open_store(folder).await;
    let key = add_session(&mut store, DAMAGED).await;
    add_session(&mut store, NEIGHBOUR).await;
    save_events(
        &mut store,
        &key,
        vec![
            SessionLogEventPayload::TurnStarted {
                turn_id: "turn-1".parse().expect("turn"),
            },
            SessionLogEventPayload::ItemFinished {
                item: assistant_message("finished", 1, "searchable words"),
            },
            SessionLogEventPayload::ItemOpened {
                item: assistant_message("open", 2, ""),
            },
            SessionLogEventPayload::TitleChanged {
                title: "a title".to_owned(),
            },
        ],
    )
    .await;
    let blob = BodyBlobInput {
        blob_id: BLOB.parse().expect("blob"),
        session_key: key.clone(),
        request_id: PLACED.to_owned(),
        sha256_hex: "b".repeat(64).parse().expect("digest"),
        media_type: "text/plain".to_owned(),
        name: "paste.txt".to_owned(),
        is_text: true,
        body: b"pasted".to_vec(),
    };
    assert!(store.write_body_blob(&blob, AT_MS).await.expect("body"));
    let log_id = store
        .head(&key)
        .await
        .expect("head")
        .expect("session")
        .session_log_id;
    let uploaded = store.store_upload(&log_id, upload(UPLOAD), AT_MS).await;
    assert!(uploaded.expect("upload").is_some());
    let command = |request: &str, command| {
        event_with_request(&store, request, SessionLogEventPayload::Command { command })
    };
    let mut wait = event_with_request(
        &store,
        "",
        SessionLogEventPayload::ApprovalWaitOpened {
            private_ref: "wait".to_owned(),
            turn_id: Some("turn-1".parse().expect("turn")),
            item_id: Some("open".parse().expect("item")),
        },
    );
    wait.context = SessionLogEventContext {
        router_run_id: Some("run-1".to_owned()),
        ..SessionLogEventContext::default()
    };
    let events = vec![
        command(PLACED, queued(1)),
        command(
            PLACED,
            CommandEvent::Claimed {
                turn_id: Some("turn-1".parse().expect("turn")),
                admission_id: "admission".to_owned(),
            },
        ),
        command(
            PLACED,
            CommandEvent::Placed {
                turn_id: "turn-1".parse().expect("turn"),
                item_id: "finished".parse().expect("item"),
            },
        ),
        command(WAITING, queued(2)),
        command(CLAIMED, queued(3)),
        command(
            CLAIMED,
            CommandEvent::Claimed {
                turn_id: None,
                admission_id: "lost with the Router".to_owned(),
            },
        ),
        wait,
        event_with_request(
            &store,
            PLACED,
            SessionLogEventPayload::Forked {
                actor: SENDER.parse().expect("sender"),
                child_session_key: "child".to_owned(),
                child_history_id: "child-history".to_owned(),
                child_session_id: "child-session".to_owned(),
                central_session_id: "child-central".to_owned(),
                cut_item_id: None,
            },
        ),
    ];
    let history_id = store
        .head(&key)
        .await
        .expect("head")
        .expect("session")
        .history_id;
    let outcomes = store
        .commit_group(
            &[
                SessionLogGroupMember::Events {
                    session_key: key.clone(),
                    events,
                },
                SessionLogGroupMember::Draft(DraftRowInput {
                    session_key: key,
                    history_id,
                    item_id: "open".parse().expect("item"),
                    part: DraftPart::Text,
                    attempt: 1,
                    revision: 1,
                    extends_revision: 0,
                    layout: DraftLayout::Replace,
                    text: "so far".to_owned(),
                    captured_at_ms: AT_MS,
                }),
            ],
            AT_MS,
        )
        .await
        .expect("fill");
    assert!(
        matches!(
            outcomes.as_slice(),
            [
                SessionLogMemberOutcome::EventsSaved { .. },
                SessionLogMemberOutcome::DraftSaved(_)
            ]
        ),
        "{outcomes:?}"
    );
    store.close().await.expect("close");
}

async fn raw(folder: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(folder.join(SESSION_LOG_FILE_NAME))
            .foreign_keys(false),
    )
    .await
    .expect("raw connection")
}

/// Each stored column of the log's own tables, with the rows it has.
async fn stored_columns(folder: &Path) -> Vec<(String, String)> {
    let mut connection = raw(folder).await;
    let rows = sqlx::query(
        "SELECT tables.name, columns.name FROM sqlite_master AS tables \
         JOIN pragma_table_info(tables.name) AS columns \
         WHERE tables.type = 'table' \
           AND (tables.name LIKE 'session!_%' ESCAPE '!' OR tables.name = 'approval_waits') \
           AND tables.name NOT LIKE 'session!_search!_index%' ESCAPE '!' \
         ORDER BY 1, columns.cid",
    )
    .fetch_all(&mut connection)
    .await
    .expect("columns");
    connection.close().await.expect("close");
    rows.iter().map(|row| (row.get(0), row.get(1))).collect()
}

/// A read either answers or says one row is at fault; it never blames the file.
fn check<T>(read: Result<T, SessionLogStoreError>, call: &str) -> Option<T> {
    match read {
        Ok(value) => Some(value),
        Err(error) => {
            assert_eq!(error.fault(), SessionLogFault::Row, "{call}: {error:?}");
            None
        }
    }
}

async fn drive_every_read(store: &mut SessionLogStore) {
    let key = SessionLogKey::new(DAMAGED);
    let reader = SessionLogReader::open(store).await.expect("reader");
    let head = check(store.head(&key).await, "head").flatten();
    check(store.current_idle_head(&key).await, "idle head");
    check(store.next_item_place(&key).await, "next place");
    check(store.next_queue_order(&key).await, "queue order");
    check(store.sender_last_sequence(&key, SENDER).await, "sender");
    check(store.receipt(&key, PLACED).await, "receipt");
    check(store.request_events(&key, PLACED).await, "request events");
    check(store.placed_unseen_prompts(&key).await, "placed prompts");
    check(
        store.sessions_with_placed_prompts().await,
        "placed sessions",
    );
    check(store.waiting_prompts(&key).await, "waiting prompts");
    check(store.total_waiting_bytes().await, "waiting bytes");
    check(store.rebuild_waiting_prompts_from_log(&key).await, "fold");
    check(store.capture_position(&key).await, "capture");
    check(store.draft_texts(&key, "open").await, "drafts");
    check(store.approval_waits().await, "waits");
    check(store.wait_session("wait").await, "wait session");
    check(store.latest_title(&key).await, "title");
    check(store.unpublished_titles().await, "titles");
    let blob = BLOB.parse().expect("blob");
    check(store.read_body_blob(&key, &blob, 0, None).await, "body");
    let scope = SearchReadScope::ThisMachine;
    check(reader.search("searchable", &scope, 5).await, "search");
    if let Some(head) = head {
        let log_id = &head.session_log_id;
        check(store.completed_archive(log_id).await, "archive");
        let uploaded: Option<StoredUpload> =
            check(store.prior_upload(log_id, UPLOAD, AT_MS).await, "upload").flatten();
        if let Some(uploaded) = uploaded {
            let sender = SENDER.parse().expect("sender");
            check(
                store
                    .prompt_attachment(&key, &sender, &uploaded.id, None, AT_MS)
                    .await,
                "attachment",
            );
        }
        let history: &SessionLogHistoryId = &head.history_id;
        let events = check(store.events_after(history, 0, 50).await, "events");
        for event in events.iter().flatten() {
            check(store.find_event(&event.event_id).await, "find event");
        }
        check(store.view(history).await, "view");
        check(store.rebuild_view_from_log(history).await, "rebuilt view");
        check(store.history_standing(&key, history).await, "standing");
        let newest = head.newest_event_number;
        check(store.item_as_of(history, "finished", newest).await, "item");
        check(
            reader.item_as_of(history, "finished", newest).await,
            "shown item",
        );
        check(
            reader.item_open_at(history, "open", newest).await,
            "item open",
        );
        let cut = ItemCut {
            event_number: newest,
            last_item_place: head.last_item_place,
        };
        let page = PlaceWindow::Newer { after: 0, limit: 9 };
        check(reader.items_as_of(history, cut, page).await, "page");
        check(
            reader.items_and_turn_as_of(history, cut, page).await,
            "page and turn",
        );
    }
    reader.close().await;
}

/// Saves in the damaged session, each touching other rows. One may be refused or fail; the
/// neighbour's save beside it is what the writer's own retry relies on.
async fn drive_saves(store: &mut SessionLogStore) {
    let key = SessionLogKey::new(DAMAGED);
    let handed_back = CommandEvent::HandedBack {
        queue_order: 2,
        entry_version: 2,
        reason: CommandRefusalCode::RecordingBehind,
    };
    let claimed = CommandEvent::Claimed {
        turn_id: None,
        admission_id: "admission".to_owned(),
    };
    let payloads = [
        (
            WAITING,
            SessionLogEventPayload::Command { command: claimed },
        ),
        (
            WAITING,
            SessionLogEventPayload::Command {
                command: handed_back,
            },
        ),
        (
            "",
            SessionLogEventPayload::ItemFinished {
                item: assistant_message("open", 2, "finished now"),
            },
        ),
        (
            "",
            SessionLogEventPayload::ApprovalWaitClosed {
                private_ref: "wait".to_owned(),
                turn_id: Some("turn-1".parse().expect("turn")),
                item_id: Some("open".parse().expect("item")),
                local_state: switchboard_session_log::WaitCloseState::Closed,
            },
        ),
        (
            "",
            SessionLogEventPayload::TitleChanged {
                title: "another".to_owned(),
            },
        ),
    ];
    for (request, payload) in payloads {
        let kind = payload.kind();
        let member = SessionLogGroupMember::Events {
            session_key: key.clone(),
            events: vec![event_with_request(store, request, payload)],
        };
        if let Err(error) = store.commit_group(&[member], AT_MS).await {
            let error = error.store_error();
            assert_eq!(error.fault(), SessionLogFault::Row, "{kind}: {error:?}");
        }
    }
    if let Some(head) = check(store.head(&key).await, "head before an upload").flatten() {
        let next = "019f0000-0000-7000-8000-000000000105";
        check(
            store
                .store_upload(&head.session_log_id, upload(next), AT_MS)
                .await,
            "another upload",
        );
    }
    save_events(
        store,
        &SessionLogKey::new(NEIGHBOUR),
        vec![SessionLogEventPayload::TurnStarted {
            turn_id: "neighbour-turn".parse().expect("turn"),
        }],
    )
    .await;
}

#[tokio::test]
async fn every_stored_column_may_hold_another_type_without_ending_a_reader_or_the_writer() {
    let origin = tempfile::tempdir().expect("folder");
    filled_log(origin.path()).await;
    let columns = stored_columns(origin.path()).await;
    let (mut damaged, mut refused_by_schema) = (0, Vec::new());
    for (table, column) in &columns {
        for value in ["X'ff'", "'other'", "-7"] {
            let folder = tempfile::tempdir().expect("folder");
            std::fs::copy(
                origin.path().join(SESSION_LOG_FILE_NAME),
                folder.path().join(SESSION_LOG_FILE_NAME),
            )
            .expect("copy");
            let mut connection = raw(folder.path()).await;
            let session_rows = "(SELECT session_log_id FROM session_headers \
                                 WHERE session_key = 'damaged')";
            let scope = match table.as_str() {
                "session_headers" => "session_key = 'damaged'".to_owned(),
                "session_histories" => format!("session_log_id = {session_rows}"),
                _ => "1 = 1".to_owned(),
            };
            let changed = sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE {table} SET {column} = {value} \
                 WHERE rowid = (SELECT MIN(rowid) FROM {table} WHERE {scope})"
            )))
            .execute(&mut connection)
            .await;
            connection.close().await.expect("close");
            match changed {
                Ok(done) => {
                    assert_eq!(done.rows_affected(), 1, "{table}.{column} has no row");
                    damaged += 1;
                }
                // A boolean column takes nothing but 0 and 1.
                Err(_) => {
                    refused_by_schema.push(format!("{table}.{column}"));
                    continue;
                }
            }

            let mut store = open_store(folder.path()).await;
            // Hundreds of small logs: what a forced write proves is not asked here.
            store.stop_forcing_commits().await.expect("unforced");
            drive_every_read(&mut store).await;
            drive_saves(&mut store).await;
            store
                .repair_open_work(AT_MS + 1)
                .await
                .unwrap_or_else(|error| panic!("{table}.{column} = {value}: no start: {error}"));
            drive_every_read(&mut store).await;
            store.close().await.expect("close");
        }
    }
    refused_by_schema.dedup();
    assert_eq!(
        refused_by_schema,
        [
            "session_body_blobs.is_text",
            "session_body_blobs.released",
            "session_command_receipts.archive_request",
            "session_drafts.cut",
            "session_histories.start_may_be_missing",
            "session_histories.replaced",
            "session_waiting_prompts.paused",
        ]
    );
    assert_eq!(damaged, (columns.len() - refused_by_schema.len()) * 3);
}
