//! Upgrade a populated release log through the production opener, without startup repair.
//! Repair intentionally changes open work, which would obscure what the migrations changed.
use sqlx::migrate::Migrator;
use switchboard_session_payloads::CommandReceiptState;

use crate::{
    CommandEndOutcome, CommandEvent, DraftLayout, DraftPart, DraftRowInput, DraftText,
    HistoryStanding, ItemAsOf, ItemCut, ItemState, PlaceWindow, QueuePauseReason,
    SESSION_LOG_FILE_NAME, SessionLogEventPayload as Payload, SessionLogGroupMember,
    SessionLogHead, SessionLogHistoryId, SessionLogKey, SessionLogMemberOutcome,
    SessionLogSessionInput, SessionLogStore, SessionLogViewRow, StoredApprovalWait, StoredReceipt,
    StoredSessionLogEvent, StoredTitle, WaitCloseState, WaitLocalState, WaitingEntry,
    WaitingEntryChange, WaitingState,
    session_log_test_support::{
        AT_MS, assistant_message, command_event, event, queued_command, save_commands, user_message,
    },
};

// v0.1.256, in the order already applied on an upgraded Mac.
const RELEASE_VERSIONS: [i64; 5] = [
    20261207000000,
    20261208000000,
    20261210000000,
    20261224000000,
    20261224010000,
];

#[path = "schema_upgrade_moved_item_test.rs"]
mod moved_item;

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

async fn check_schema(store: &mut SessionLogStore, expected: &Migrator, indexes: &[&str]) {
    let versions: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success ORDER BY version")
            .fetch_all(store.connection.get().await.expect("writer connection"))
            .await
            .expect("applied migrations");
    assert_eq!(
        versions,
        expected.iter().map(|m| m.version).collect::<Vec<_>>()
    );
    let present: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'index' AND name IN \
         ('completed_archive', 'idx_session_titles_unpublished', 'session_events_by_item', \
          'session_receipts_by_state') ORDER BY name",
    )
    .fetch_all(store.connection.get().await.expect("writer connection"))
    .await
    .expect("indexes");
    assert_eq!(present, indexes);
}

async fn add_session(store: &mut SessionLogStore, name: &str) -> SessionLogKey {
    let key = SessionLogKey::new(name);
    store
        .ensure_session(
            &SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: Some("claude".into()),
                agent_session_id: Some(format!("agent-{name}")),
            },
            AT_MS,
        )
        .await
        .expect("session");
    key
}

async fn save_items_and_waits(store: &mut SessionLogStore, key: &SessionLogKey) -> ItemCut {
    let events = [
        Payload::ItemOpened {
            item: assistant_message("answer", 1, ""),
        },
        Payload::ItemFinished {
            item: assistant_message("answer", 1, "original"),
        },
    ]
    .into_iter()
    .map(|payload| event(store, payload))
    .collect();
    save_commands(store, key, events).await;
    let position = store
        .capture_position(key)
        .await
        .expect("capture")
        .expect("session");
    let run = store.ids().mint_text(AT_MS);
    let events = [
        Payload::ItemCorrected {
            item: assistant_message("answer", 1, "revised"),
        },
        Payload::ItemOpened {
            item: assistant_message("partial", 7, ""),
        },
        Payload::ItemInterrupted {
            item: assistant_message("partial", 7, "interrupted"),
        },
        Payload::ItemOpened {
            item: assistant_message("writing", 42, ""),
        },
        Payload::TitleChanged {
            title: "Unpublished title".into(),
        },
        Payload::ApprovalWaitOpened {
            private_ref: "closed".into(),
            turn_id: None,
            item_id: None,
        },
        Payload::ApprovalWaitClosed {
            private_ref: "closed".into(),
            turn_id: None,
            item_id: None,
            local_state: WaitCloseState::Closed,
        },
        Payload::ApprovalWaitOpened {
            private_ref: "pending".into(),
            turn_id: None,
            item_id: Some("writing".parse().expect("item")),
        },
    ]
    .into_iter()
    .map(|payload| {
        let mut saved = event(store, payload);
        if matches!(saved.payload, Payload::ApprovalWaitOpened { .. }) {
            saved.context.router_run_id = Some(run.clone());
        }
        saved
    })
    .collect();
    save_commands(store, key, events).await;
    let draft = DraftRowInput {
        session_key: key.clone(),
        history_id: position.history_id,
        item_id: "writing".parse().expect("item"),
        part: DraftPart::Text,
        attempt: 1,
        revision: 1,
        extends_revision: 0,
        layout: DraftLayout::Replace,
        text: "still writing".into(),
        captured_at_ms: AT_MS,
    };
    let outcome = store
        .commit_group(&[SessionLogGroupMember::Draft(draft)], AT_MS)
        .await
        .expect("draft");
    assert!(matches!(
        outcome.as_slice(),
        [SessionLogMemberOutcome::DraftSaved(_)]
    ));
    position.cut
}

async fn save_prompt_history(store: &mut SessionLogStore, key: &SessionLogKey) -> [String; 5] {
    let ids = std::array::from_fn(|_| store.ids().mint_text(AT_MS));
    let [finished, released, pulled, paused, queued] = &ids;
    let mut events = vec![
        command_event(store, finished, queued_command(1)),
        command_event(
            store,
            finished,
            CommandEvent::Claimed {
                turn_id: None,
                admission_id: "admitted".into(),
            },
        ),
        command_event(
            store,
            finished,
            CommandEvent::Placed {
                turn_id: "turn-1".parse().expect("turn"),
                item_id: "sent".parse().expect("item"),
            },
        ),
        event(
            store,
            Payload::ItemFinished {
                item: user_message("sent", 1, "prompt 1"),
            },
        ),
        command_event(store, finished, CommandEvent::SeenAtAgent),
        command_event(
            store,
            finished,
            CommandEvent::Ended {
                outcome: CommandEndOutcome::Done,
            },
        ),
        command_event(store, released, queued_command(2)),
        command_event(store, pulled, queued_command(3)),
        command_event(store, paused, queued_command(4)),
        command_event(
            store,
            "",
            CommandEvent::QueuePaused {
                waiting_reason: None,
                reason: QueuePauseReason::UserInterrupt,
            },
        ),
    ];
    for (target, change) in [
        (released, WaitingEntryChange::Released),
        (pulled, WaitingEntryChange::PulledBack),
    ] {
        events.push(command_event(
            store,
            target,
            CommandEvent::EntryChanged {
                target_request_id: target.parse().expect("request"),
                change,
            },
        ));
    }
    events.push(command_event(store, queued, queued_command(5)));
    save_commands(store, key, events).await;
    ids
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
    async fn fill(store: &mut SessionLogStore) -> Self {
        let writing = add_session(store, "writing").await;
        let commands = add_session(store, "commands").await;
        let old = event(
            store,
            Payload::ItemFinished {
                item: user_message("old", 1, "prior history"),
            },
        );
        save_commands(store, &commands, vec![old]).await;
        let prior = store
            .head(&commands)
            .await
            .expect("head")
            .expect("log")
            .history_id;
        store
            .replace_history(&commands, false, AT_MS)
            .await
            .expect("replace");
        let older = save_items_and_waits(store, &writing).await;
        let requests = save_prompt_history(store, &commands).await;
        let moved = moved_item::seed_release_history(store).await;
        Self {
            writing,
            commands,
            moved,
            prior,
            older,
            requests,
        }
    }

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
async fn a_store_filled_under_0_1_256_migrations_keeps_every_row_after_the_upgrade() {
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
    let mut store = SessionLogStore::open_with_migrator(&path, &release)
        .await
        .expect("release schema");
    let fixture = FilledLog::fill(&mut store).await;
    check_schema(
        &mut store,
        &release,
        &["idx_session_titles_unpublished", "session_events_by_item"],
    )
    .await;
    let before = fixture.read(&mut store).await;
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
    store.close().await.expect("close release log");

    let indexes = [
        "completed_archive",
        "idx_session_titles_unpublished",
        "session_events_by_item",
        "session_receipts_by_state",
    ];
    let mut upgraded = SessionLogStore::open(&path).await.expect("upgrade");
    check_schema(&mut upgraded, &super::MIGRATOR, &indexes).await;
    assert_eq!(fixture.read(&mut upgraded).await, before);
    upgraded.close().await.expect("close upgraded log");

    let mut reopened = SessionLogStore::open(&path).await.expect("reopen");
    check_schema(&mut reopened, &super::MIGRATOR, &indexes).await;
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

// Only the release fixture opens a writer before applying the new migration.
pub(crate) async fn before_hold_reasons(db: &mut sqlx::SqliteConnection) -> bool {
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM pragma_table_info('session_waiting_prompts') WHERE name='hold_reason'")
        .fetch_one(db).await.expect("fixture schema") == 0
}

pub(crate) async fn project_release_change(
    db: &mut sqlx::SqliteConnection,
    session: &str,
    event: &str,
    at: i64,
    command: &CommandEvent,
) -> bool {
    let target = match command {
        CommandEvent::QueuePaused {
            waiting_reason: None,
            ..
        } => None,
        CommandEvent::EntryChanged {
            target_request_id,
            change: WaitingEntryChange::Released,
        } => Some(target_request_id.as_str()),
        _ => return false,
    };
    if !before_hold_reasons(db).await {
        return false;
    }
    let paused = target.is_none();
    sqlx::query("UPDATE session_command_receipts SET receipt_state = ?, latest_event_id = ?, updated_at = ? WHERE session_log_id = ? AND request_id IN (SELECT request_id FROM session_waiting_prompts WHERE session_log_id = ? AND ((? IS NULL AND paused = 0) OR request_id = ?))")
        .bind(if paused { "paused" } else { "queued" }).bind(event).bind(at).bind(session).bind(session).bind(target).bind(target)
        .execute(&mut *db).await.expect("released receipt projection");
    sqlx::query("UPDATE session_waiting_prompts SET paused = ?, entry_version = entry_version + 1, updated_at = ? WHERE session_log_id = ? AND ((? IS NULL AND paused = 0) OR request_id = ?)")
        .bind(paused).bind(at).bind(session).bind(target).bind(target).execute(db).await.expect("released queue projection");
    true
}

pub(crate) const RELEASE_CAPTURE: &str = "SELECT waiting.request_id, waiting.queue_order, waiting.entry_version, waiting.paused, NULL AS hold_reason, \
            events.event_number, events.format_version, events.encoding, events.event_kind, \
            events.request_id AS event_request_id, events.body \
     FROM session_waiting_prompts AS waiting \
     LEFT JOIN session_events AS events ON events.event_id = waiting.queued_event_id \
     WHERE waiting.session_log_id = ? AND (events.history_id = ? OR events.event_id IS NULL) \
     ORDER BY waiting.queue_order LIMIT ?";
