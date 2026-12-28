//! Upgrade a populated release log through the production opener, without startup repair.
//! Repair intentionally changes open work, which would obscure what the migrations changed.
use sqlx::{Connection, SqliteConnection, migrate::Migrator, sqlite::SqliteConnectOptions};
#[path = "schema_upgrade_release_test.rs"]
mod release_rows;
use switchboard_session_payloads::CommandReceiptState;

use crate::{
    DraftText, HistoryStanding, ItemAsOf, ItemCut, ItemState, PlaceWindow, SESSION_LOG_FILE_NAME,
    SessionLogEventPayload as Payload, SessionLogHead, SessionLogHistoryId, SessionLogKey,
    SessionLogStore, SessionLogViewRow, StoredApprovalWait, StoredReceipt, StoredSessionLogEvent,
    StoredTitle, WaitLocalState, WaitingEntry, WaitingState,
    session_log_test_support::{
        AT_MS, assistant_message, command_event, event, queued_command, save_commands, user_message,
    },
};

// v0.1.256 and v0.1.257, in the order already applied on an upgraded Mac.
const RELEASE_VERSIONS: [i64; 5] = [
    20261207000000,
    20261208000000,
    20261210000000,
    20261224000000,
    20261224010000,
];

#[path = "schema_upgrade_moved_item_test.rs"]
mod moved_item;
#[path = "schema_upgrade_stuck_item_test.rs"]
mod stuck_item;

/// An empty store under the migrations that v0.1.256 to v0.1.258 shipped.
async fn open_release_store(path: &std::path::Path) -> SqliteConnection {
    let release = Migrator::with_migrations(
        super::MIGRATOR
            .iter()
            .filter(|migration| RELEASE_VERSIONS.contains(&migration.version))
            .cloned()
            .collect(),
    );
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true),
    )
    .await
    .expect("fixture database");
    release.run(&mut db).await.expect("release migrations");
    db
}

#[test]
fn new_session_log_migrations_follow_the_entire_shipped_chain() {
    let versions: Vec<_> = super::MIGRATOR.iter().map(|m| m.version).collect();
    assert!(
        versions.starts_with(&RELEASE_VERSIONS),
        "v0.1.256 must remain the prefix of {versions:?}"
    );
    assert!(
        versions.windows(2).all(|pair| pair[0] < pair[1]),
        "{versions:?}"
    );
}

const CURRENT_SCHEMA: &[&str] = &[
    "completed_archive",
    "idx_session_titles_unpublished",
    "session_attachment_budget",
    "session_attachment_claim",
    "session_attachment_expiry",
    "session_attachments",
    "session_events_by_item",
    "session_events_by_turn_boundary",
    "session_headers_by_workspace",
    "session_receipts_by_state",
];

async fn check_schema(db: &mut SqliteConnection, expected: &Migrator, objects: &[&str]) {
    let versions: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success ORDER BY version")
            .fetch_all(&mut *db)
            .await
            .expect("applied migrations");
    assert_eq!(
        versions,
        expected.iter().map(|m| m.version).collect::<Vec<_>>()
    );
    let present: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE (type = 'index' AND name IN \
         ('completed_archive', 'idx_session_titles_unpublished', 'session_events_by_item', \
          'session_receipts_by_state', 'session_headers_by_workspace', 'session_events_by_turn_boundary', \
          'session_attachment_budget', 'session_attachment_claim', 'session_attachment_expiry')) \
         OR (type = 'table' AND name = 'session_attachments') ORDER BY name",
    )
    .fetch_all(&mut *db)
    .await
    .expect("tables and indexes");
    assert_eq!(present, objects);
}

#[derive(Debug, PartialEq)]
struct SessionReads {
    head: SessionLogHead,
    events: Vec<StoredSessionLogEvent>,
    items: Vec<SessionLogViewRow>,
    cut: ItemCut,
    waiting: Vec<WaitingEntry>,
}

async fn read_session(store: &mut SessionLogStore, key: &SessionLogKey) -> SessionReads {
    let head = store.head(key).await.expect("head").expect("log");
    let position = store
        .capture_position(key)
        .await
        .expect("capture")
        .expect("log");
    assert_eq!(position.history_id, head.history_id);
    assert_eq!(position.cut.event_number, head.newest_event_number);
    assert_eq!(
        position.waiting,
        store
            .rebuild_waiting_prompts_from_log(key)
            .await
            .expect("fold")
    );
    let events = store
        .events_after(&head.history_id, 0, u32::MAX)
        .await
        .expect("events");
    assert_eq!(
        u64::try_from(events.len()).expect("count"),
        head.newest_event_number
    );
    let items = store.view(&head.history_id).await.expect("items");
    assert_eq!(
        items,
        store
            .rebuild_view_from_log(&head.history_id)
            .await
            .expect("event view")
    );
    SessionReads {
        head,
        events,
        items,
        cut: position.cut,
        waiting: position.waiting,
    }
}

#[derive(Debug, PartialEq)]
struct LogReads {
    writing: SessionReads,
    commands: SessionReads,
    moved: SessionReads,
    prior_standing: HistoryStanding,
    moved_pages: [Vec<ItemAsOf>; 2],
    prior_events: Vec<StoredSessionLogEvent>,
    prior_items: Vec<SessionLogViewRow>,
    older_page: Vec<ItemAsOf>,
    drafts: Vec<DraftText>,
    titles: Vec<StoredTitle>,
    waits: Vec<StoredApprovalWait>,
    receipts: Vec<StoredReceipt>,
}

struct FilledLog {
    writing: SessionLogKey,
    commands: SessionLogKey,
    moved: SessionLogKey,
    prior: SessionLogHistoryId,
    older: ItemCut,
    requests: [String; 5],
}

impl FilledLog {
    async fn read(&self, store: &mut SessionLogStore) -> LogReads {
        let writing = read_session(store, &self.writing).await;
        let commands = read_session(store, &self.commands).await;
        let moved = read_session(store, &self.moved).await;
        let moved_pages = moved_item::read_both_versions(store, &moved).await;
        let older_page = store
            .items_as_of(
                &writing.head.history_id,
                self.older,
                PlaceWindow::Older {
                    before: None,
                    limit: 64,
                },
            )
            .await
            .expect("older page");
        let mut receipts = Vec::new();
        for id in &self.requests {
            receipts.push(
                store
                    .receipt(&self.commands, id)
                    .await
                    .expect("receipt")
                    .expect("request"),
            );
        }
        let owed = store.unpublished_titles().await.expect("owed titles");
        assert_eq!(owed.skipped, Default::default(), "every title reads");
        let titles = owed.titles;
        assert_eq!(
            store
                .latest_title(&self.writing)
                .await
                .expect("title")
                .as_ref(),
            titles.first()
        );
        assert_eq!(store.draft_row_count().await.expect("draft count"), 1);
        LogReads {
            writing,
            commands,
            moved,
            moved_pages,
            older_page,
            receipts,
            titles,
            prior_standing: store
                .history_standing(&self.commands, &self.prior)
                .await
                .expect("standing")
                .expect("prior"),
            prior_events: store
                .events_after(&self.prior, 0, u32::MAX)
                .await
                .expect("prior events"),
            prior_items: store.view(&self.prior).await.expect("prior items"),
            drafts: store
                .draft_texts(&self.writing, "writing")
                .await
                .expect("drafts"),
            waits: store.approval_waits().await.expect("waits"),
        }
    }
}

#[tokio::test]
async fn a_store_filled_under_0_1_256_and_0_1_257_migrations_keeps_every_row_after_the_upgrade() {
    let folder = tempfile::tempdir().expect("log directory");
    let path = folder.path().join(SESSION_LOG_FILE_NAME);
    let release = Migrator::with_migrations(
        super::MIGRATOR
            .iter()
            .filter(|migration| RELEASE_VERSIONS.contains(&migration.version))
            .cloned()
            .collect(),
    );
    assert_eq!(
        release.iter().map(|m| m.version).collect::<Vec<_>>(),
        RELEASE_VERSIONS
    );
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await
    .expect("fixture database");
    release.run(&mut db).await.expect("release migrations");
    let fixture = release_rows::fill(&mut db).await;
    check_schema(
        &mut db,
        &release,
        &["idx_session_titles_unpublished", "session_events_by_item"],
    )
    .await;
    let original = release_rows::snapshot(&mut db).await;
    db.close().await.expect("close release");
    let mut upgraded = SessionLogStore::open(&path).await.expect("upgrade");
    let db = upgraded.connection.get().await.expect("upgraded database");
    check_schema(db, &super::MIGRATOR, CURRENT_SCHEMA).await;
    assert_eq!(release_rows::snapshot(db).await, original);
    let before = fixture.read(&mut upgraded).await;
    assert!(before.prior_standing.replaced);
    assert_eq!(before.prior_events.len(), 1);
    assert_eq!(before.prior_items.len(), 1);
    assert_eq!(before.writing.events.len(), 10);
    assert_eq!(before.commands.events.len(), 13);
    assert_eq!(before.moved.events.len(), 2);
    assert_eq!(before.moved.cut.last_item_place, 12);
    assert_eq!(before.moved.items.len(), 1);
    assert_eq!(before.moved.items[0].place, 12);
    assert_eq!(
        before.moved.items[0].item,
        assistant_message("named", 12, "second")
    );
    // The carried-forward row determines the cursor place. Each body retains its event's order.
    assert_eq!(
        before.moved_pages,
        [
            vec![ItemAsOf {
                place: 12,
                event_number: 1,
                item: assistant_message("named", 5, "first")
            }],
            vec![ItemAsOf {
                place: 12,
                event_number: 2,
                item: assistant_message("named", 12, "second")
            }],
        ]
    );
    assert_eq!(before.commands.items.len(), 1);
    assert_eq!(
        before
            .writing
            .items
            .iter()
            .map(|row| (row.place, row.state))
            .collect::<Vec<_>>(),
        [
            (1, ItemState::Finished),
            (7, ItemState::Interrupted),
            (42, ItemState::Open)
        ]
    );
    assert_eq!(
        before.writing.items[0].item,
        assistant_message("answer", 1, "revised")
    );
    assert_eq!(
        before.older_page,
        [ItemAsOf {
            place: 1,
            event_number: 2,
            item: assistant_message("answer", 1, "original")
        }]
    );
    assert!(matches!(before.drafts.as_slice(), [draft] if draft.text == "still writing"));
    assert!(matches!(before.titles.as_slice(), [title] if title.title == "Unpublished title"));
    assert_eq!(
        before
            .waits
            .iter()
            .map(|wait| wait.local_state)
            .collect::<Vec<_>>(),
        [WaitLocalState::Closed, WaitLocalState::Open]
    );
    assert_eq!(
        before
            .commands
            .waiting
            .iter()
            .map(|entry| (entry.order, entry.version, entry.state))
            .collect::<Vec<_>>(),
        [
            (2, 3, WaitingState::Queued),
            (4, 2, WaitingState::Paused),
            (5, 1, WaitingState::Queued)
        ]
    );
    assert_eq!(
        before
            .receipts
            .iter()
            .map(|row| row.state)
            .collect::<Vec<_>>(),
        [
            CommandReceiptState::Ended,
            CommandReceiptState::Queued,
            CommandReceiptState::PulledBack,
            CommandReceiptState::Paused,
            CommandReceiptState::Queued,
        ]
    );
    upgraded.close().await.expect("close upgraded log");

    let mut reopened = SessionLogStore::open(&path).await.expect("reopen");
    check_schema(
        reopened.connection.get().await.expect("reopened database"),
        &super::MIGRATOR,
        CURRENT_SCHEMA,
    )
    .await;
    assert_eq!(fixture.read(&mut reopened).await, before);

    let corrected = assistant_message("named", 12, "third");
    let correction = event(
        &reopened,
        Payload::ItemCorrected {
            item: corrected.clone(),
        },
    );
    save_commands(&mut reopened, &fixture.moved, vec![correction]).await;
    let moved = read_session(&mut reopened, &fixture.moved).await;
    assert_eq!(moved.cut.event_number, 3);
    assert!(matches!(moved.items.as_slice(), [only] if only.place == 12 && only.item == corrected));

    let added = user_message("added", 2, "after upgrade");
    let request = reopened.ids().mint_text(AT_MS);
    let events = vec![
        event(
            &reopened,
            Payload::ItemFinished {
                item: added.clone(),
            },
        ),
        command_event(&reopened, &request, queued_command(6)),
    ];
    save_commands(&mut reopened, &fixture.commands, events).await;
    let after = read_session(&mut reopened, &fixture.commands).await;
    assert_eq!(after.cut.event_number, before.commands.cut.event_number + 2);
    assert_eq!(after.items.last().expect("added item").item, added);
    assert_eq!(after.waiting.len(), before.commands.waiting.len() + 1);
    assert_eq!(
        after
            .waiting
            .last()
            .expect("added prompt")
            .request_id
            .as_str(),
        request
    );
    assert_eq!(
        reopened
            .receipt(&fixture.commands, &request)
            .await
            .expect("receipt")
            .expect("new request")
            .state,
        CommandReceiptState::Queued
    );
    reopened.close().await.expect("close");
}

#[tokio::test]
async fn open_turns_at_release_positions_survive_the_0_1_271_upgrade() {
    use crate::{SessionLogReader, SessionLogSessionInput, TurnEndOutcome};
    let folder = tempfile::tempdir().expect("log directory");
    let path = folder.path().join(SESSION_LOG_FILE_NAME);
    let release = Migrator::with_migrations(
        super::MIGRATOR
            .iter()
            .filter(|m| m.version <= 20261226000001)
            .cloned()
            .collect(),
    );
    assert_eq!(
        release.iter().map(|m| m.version).collect::<Vec<_>>(),
        [RELEASE_VERSIONS.as_slice(), &[20261226000001]].concat()
    );
    let mut store = SessionLogStore::open_with_migrator(&path, &release)
        .await
        .expect("release log");
    let key = SessionLogKey::new("filled");
    let head = store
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
    let first: switchboard_session_payloads::TurnId = "turn-1".parse().expect("first");
    let second: switchboard_session_payloads::TurnId = "turn-2".parse().expect("second");
    let item = assistant_message("answer", 1, "saved before upgrade");
    let events = [
        Payload::TurnStarted {
            turn_id: first.clone(),
        },
        Payload::ItemFinished { item: item.clone() },
        Payload::TurnEnded {
            turn_id: first.clone(),
            outcome: TurnEndOutcome::Ended,
        },
        Payload::TurnStarted {
            turn_id: second.clone(),
        },
    ]
    .into_iter()
    .map(|p| event(&store, p))
    .collect();
    save_commands(&mut store, &key, events).await;
    let before = store
        .events_after(&head.history_id, 0, 5)
        .await
        .expect("before");
    assert_eq!(before.len(), 4);
    store.close().await.expect("close release");
    let mut store = SessionLogStore::open(&path).await.expect("upgrade");
    check_schema(
        store.connection.get().await.expect("upgraded database"),
        &super::MIGRATOR,
        CURRENT_SCHEMA,
    )
    .await;
    assert_eq!(
        store
            .events_after(&head.history_id, 0, 5)
            .await
            .expect("after"),
        before
    );
    let reader = SessionLogReader::open(&store).await.expect("read pool");
    for (event_number, expected) in [
        (0, None),
        (1, Some(&first)),
        (2, Some(&first)),
        (3, None),
        (4, Some(&second)),
    ] {
        let (items, turn) = reader
            .items_and_turn_as_of(
                &head.history_id,
                ItemCut {
                    event_number,
                    last_item_place: 1,
                },
                PlaceWindow::Older {
                    before: None,
                    limit: 10,
                },
            )
            .await
            .expect("cut");
        assert_eq!(turn.as_ref(), expected);
        if event_number < 2 {
            assert!(items.is_empty());
        } else {
            assert!(matches!(items.as_slice(), [read] if read.item == item));
        }
    }
    reader.close().await;
    store.close().await.expect("close upgraded");
}

#[tokio::test]
async fn a_filled_0_1_272_log_keeps_turns_waits_items_and_queue_reasons() {
    use crate::{AdmittedPart, SessionLogReader, SessionLogSessionInput};
    use switchboard_session_payloads::WaitingReason;

    let folder = tempfile::tempdir().expect("log directory");
    let path = folder.path().join(SESSION_LOG_FILE_NAME);
    let release = Migrator::with_migrations(
        super::MIGRATOR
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
    check_schema(db, &super::MIGRATOR, CURRENT_SCHEMA).await;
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
    use crate::{CommandEvent, TurnEndOutcome, WaitCloseState, WaitingEntryChange};
    use switchboard_session_payloads::{TurnId, WaitingReason};

    let turn = |name: &str| name.parse::<TurnId>().expect("turn");
    let mut current = assistant_message("current", 2, "in progress");
    current.turn = Some(turn("turn-3"));
    let mut events: Vec<_> = [
        Payload::TurnStarted {
            turn_id: turn("turn-1"),
        },
        Payload::ItemFinished {
            item: assistant_message("answer", 1, "finished"),
        },
        Payload::ApprovalWaitOpened {
            private_ref: "answered".into(),
            turn_id: Some(turn("turn-1")),
            item_id: None,
        },
        Payload::ApprovalWaitClosed {
            private_ref: "answered".into(),
            turn_id: Some(turn("turn-1")),
            item_id: None,
            local_state: WaitCloseState::Closed,
        },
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
        Payload::ApprovalWaitOpened {
            private_ref: "waiting".into(),
            turn_id: Some(turn("turn-3")),
            item_id: None,
        },
    ]
    .into_iter()
    .map(|payload| {
        let mut saved = event(store, payload);
        saved.context.router_run_id = Some("019f0000-0000-7000-8000-000000000272".into());
        saved
    })
    .collect();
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
