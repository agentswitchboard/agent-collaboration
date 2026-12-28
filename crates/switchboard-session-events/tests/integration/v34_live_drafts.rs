//! R46: a live prefix only becomes recoverable on an interval save.
use std::sync::Arc;

use router_clock::{ManualClock, RuntimeClock};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_session_events::{
    DRAFT_SAVE_TICK, DraftLayoutRollout, LivePartKind, LiveTextAddition, RecordingBudget,
    SessionLogWriter,
};
use switchboard_session_log::{
    DraftPart, SearchReadScope, SessionLogEventPayload, SessionLogFaultPoint, SessionLogKey,
    SessionLogSessionInput, SessionLogStore,
};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody, ToolAction, ToolCall,
    ToolKind, ToolState,
};
use tokio_util::sync::CancellationToken;

fn assistant_item(id: &str, place: u64, body: AssistantBody) -> Item {
    Item {
        id: id.parse().expect("item"),
        turn: None,
        order: place.into(),
        first_seen_at_ms: FirstSeenAtMs::try_from(1_000).expect("time"),
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group".parse().expect("group"),
                order: place.into(),
            },
            body,
        },
    }
}

fn message(text: &str) -> Item {
    assistant_item(
        "reply",
        1,
        AssistantBody::Message {
            text: BoundedText::whole(text),
        },
    )
}

fn tool(output: Option<&str>) -> Item {
    assistant_item(
        "tool",
        2,
        AssistantBody::ToolCall {
            call: Box::new(ToolCall {
                source_name: None,
                kind: ToolKind::Execute,
                title: None,
                action: ToolAction::Shell {
                    command: BoundedText::whole("pwd"),
                    folder: None,
                },
                state: ToolState::Running {
                    output_so_far: output.map(BoundedText::whole),
                },
                locations: Vec::new(),
                omitted_locations: None,
            }),
        },
    )
}

fn append(writer: &SessionLogWriter, key: &SessionLogKey, item: &Item, from_byte: u32, text: &str) {
    writer
        .append_live_text(
            key,
            LiveTextAddition {
                item_id: item.id.clone(),
                part_id: "stream".parse().expect("part"),
                part_revision: 2,
                from_byte,
                text: text.into(),
            },
        )
        .expect("append");
}

#[tokio::test]
async fn startup_repairs_both_streams_to_their_last_interval_save() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("log.sqlite");
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (committed, mut commits) = tokio::sync::watch::channel(());
    let store = SessionLogStore::open(&path)
        .await
        .expect("open")
        .with_probe(Box::new(move |point| {
            if point == SessionLogFaultPoint::AfterCommit {
                committed.send_replace(());
            }
        }));
    let (writer, task) =
        SessionLogWriter::with_store(store, clock.clone(), RecordingBudget::default());
    writer.run_startup_recovery().await.expect("startup");
    let drafts = writer.attach_draft_journal(DraftLayoutRollout::ReplaceThenAppend);
    let stop = CancellationToken::new();
    let writing = tokio::spawn(task.run(stop.clone()));
    let ticking = tokio::spawn(drafts.run(stop.clone()));
    let key = SessionLogKey::new("stream");
    let reply = message("");
    let shell = tool(None);
    let opened = writer
        .commit_events(
            key.clone(),
            Some(SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: None,
                agent_session_id: None,
            }),
            [&reply, &shell]
                .map(|item| {
                    writer.new_event(SessionLogEventPayload::ItemOpened { item: item.clone() })
                })
                .into(),
        )
        .await
        .expect("open items");
    for (item, kind) in [
        (&reply, LivePartKind::Text),
        (&shell, LivePartKind::ToolOutput),
    ] {
        writer
            .begin_live_part(&key, &item.id, &"stream".parse().expect("part"), kind, 2)
            .expect("part");
    }

    for (revision, offset, chunk, expected) in [
        (1, 0, "draftword", "draftword"),
        (2, 9, " café", "draftword café"),
    ] {
        commits.mark_unchanged();
        append(&writer, &key, &reply, offset, chunk);
        append(&writer, &key, &shell, offset, &chunk.to_ascii_uppercase());
        clock
            .not_due_check_now(clock.monotonic_now().after(DRAFT_SAVE_TICK))
            .await;
        clock.advance(DRAFT_SAVE_TICK).expect("advance");
        commits.changed().await.expect("draft commit");
        for (item, part, text) in [
            (&reply, DraftPart::Text, expected.to_owned()),
            (&shell, DraftPart::ToolOutput, expected.to_ascii_uppercase()),
        ] {
            let saved = writer.draft_texts(&key, &item.id).await.expect("journal");
            assert_eq!(saved.len(), 1);
            let draft = saved.first().expect("saved stream");
            assert_eq!(
                (draft.part, draft.attempt, draft.revision, &draft.text),
                (part, 2, revision, &text)
            );
        }
        assert!(
            writer
                .events_after(&opened.history_id, 2, 1)
                .await
                .expect("events")
                .is_empty()
        );
        assert!(
            writer
                .search("draftword", &SearchReadScope::ThisMachine, 10)
                .await
                .expect("search")
                .is_empty()
        );
    }
    let mut reader = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(&path).read_only(true),
    )
    .await
    .expect("independent reader");
    let rows: Vec<(String, String, String, i64)> = sqlx::query_as(
        "SELECT item_id,layout,text,captured_at FROM session_drafts ORDER BY item_id,ordinal",
    )
    .fetch_all(&mut reader)
    .await
    .expect("draft rows");
    assert_eq!(
        rows,
        [
            ("reply".into(), "replace".into(), "draftword".into(), 100),
            ("reply".into(), "append".into(), " café".into(), 200),
            ("tool".into(), "replace".into(), "DRAFTWORD".into(), 100),
            ("tool".into(), "append".into(), " CAFé".into(), 200),
        ]
    );
    reader.close().await.expect("reader closes");

    append(&writer, &key, &reply, 15, " unsaved");
    stop.cancel();
    ticking.await.expect("journal stopped");
    writing.await.expect("writer stopped");
    let released = Arc::downgrade(&writer);
    drop(writer);
    assert!(released.upgrade().is_none());

    let (reopened, _task) = SessionLogWriter::open(&path, clock, RecordingBudget::default())
        .await
        .expect("reopen");
    let repair = reopened.run_startup_recovery().await.expect("repair");
    assert_eq!(repair.items, 2);
    let repaired = reopened
        .events_after(&opened.history_id, 2, 10)
        .await
        .expect("interrupted");
    assert_eq!(repaired.len(), 2);
    for item in [message("draftword café"), tool(Some("DRAFTWORD CAFé"))] {
        let interrupted = SessionLogEventPayload::ItemInterrupted { item: item.clone() };
        assert!(
            repaired
                .iter()
                .any(|event| event.record.payload == interrupted)
        );
        assert!(
            reopened
                .draft_texts(&key, &item.id)
                .await
                .expect("clean journal")
                .is_empty()
        );
    }
}
