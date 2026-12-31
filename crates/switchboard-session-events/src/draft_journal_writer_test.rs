use router_clock::ClockNow as _;
use std::time::Duration;

use router_clock::{ManualClock, RuntimeClock};
use sqlx::Connection as _;
use switchboard_session_log::{
    SessionLogEventPayload, SessionLogFaultPoint, SessionLogSessionInput, SessionLogStore,
};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemOrder,
};

use super::*;
use crate::recording_health::{RecordingBehindReason, RecordingBudget, RecordingHealth};

#[path = "draft_save_window_test.rs"]
mod save_window;

struct Rig {
    writer: Arc<SessionLogWriter>,
    clock: Arc<ManualClock>,
    session: SessionLogKey,
    /// The history the session opened in; live text is told in it.
    history: SessionLogHistoryId,
    stop: CancellationToken,
    folder: tempfile::TempDir,
    groups: tokio::sync::watch::Receiver<usize>,
    lose_answer: Arc<std::sync::atomic::AtomicBool>,
}

/// Tells the scheduler `text` for the reply `id` in the rig's opening history.
fn note(drafts: &DraftJournalWriter, rig: &Rig, id: &str, attempt: u32, text: &str) {
    drafts.note_text(rig.key(id), &rig.history, attempt, text);
}

impl Rig {
    async fn open() -> Self {
        let folder = tempfile::tempdir().expect("temp folder");
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let (begun, groups) = tokio::sync::watch::channel(0);
        let lose_answer = Arc::default();
        let store = SessionLogStore::open(
            &folder
                .path()
                .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
        )
        .await
        .expect("open writer")
        .with_lost_answer_for_test(Arc::clone(&lose_answer))
        .with_probe(Box::new(move |point| {
            if point == SessionLogFaultPoint::GroupBegun {
                begun.send_modify(|count| *count += 1);
            }
        }));
        let (writer, task) = SessionLogWriter::with_store(
            store,
            Arc::clone(&clock) as Arc<dyn RuntimeClock>,
            RecordingBudget {
                behind_after: Duration::from_millis(500),
            },
        );
        writer.run_startup_recovery().await.expect("repair");
        let stop = CancellationToken::new();
        tokio::spawn(task.run(stop.clone()));
        let session = SessionLogKey::new("drafts");
        let history = writer
            .ensure_session(&SessionLogSessionInput {
                session_key: session.clone(),
                agent_kind: None,
                agent_session_id: None,
            })
            .await
            .expect("session")
            .history_id;
        Self {
            writer,
            clock,
            session,
            history,
            stop,
            folder,
            groups,
            lose_answer,
        }
    }

    async fn save(&self, payload: SessionLogEventPayload) {
        self.writer
            .commit_events(
                self.session.clone(),
                None,
                vec![self.writer.new_event(payload)],
            )
            .await
            .expect("saved");
    }

    async fn open_reply(&self, id: &str) {
        self.save(SessionLogEventPayload::ItemOpened {
            item: reply(id, ""),
        })
        .await;
    }

    fn key(&self, id: &str) -> DraftPartKey {
        DraftPartKey {
            session_key: self.session.clone(),
            item_id: id.parse().expect("item id"),
            part: DraftPart::Text,
        }
    }

    async fn saved_text(&self, id: &str) -> Option<(u32, u64, String)> {
        self.writer
            .draft_texts(&self.session, &id.parse().expect("item id"))
            .await
            .expect("drafts")
            .into_iter()
            .find(|draft| draft.part == DraftPart::Text)
            .map(|draft| (draft.attempt, draft.revision, draft.text))
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

fn reply(id: &str, text: &str) -> Item {
    Item {
        id: id.parse().expect("item id"),
        turn: Some("turn-1".parse().expect("turn id")),
        order: ItemOrder::from(1),
        first_seen_at_ms: FirstSeenAtMs::try_from(1_000).expect("first seen"),
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group-1".parse().expect("group id"),
                order: ItemOrder::from(1),
            },
            body: AssistantBody::Message {
                text: BoundedText::whole(text),
            },
        },
    }
}

#[tokio::test]
async fn replace_then_append_rebuilds_exactly_the_live_text_after_a_replace_between_appends() {
    let rig = Rig::open().await;
    rig.open_reply("reply").await;
    let drafts = DraftJournalWriter::new(
        Arc::clone(&rig.writer),
        DraftLayoutRollout::ReplaceThenAppend,
    );
    let mut layouts = Vec::new();

    for text in ["abc", "abcdef", "é", "é!"] {
        let saved = match rig.saved_text("reply").await {
            Some((_, revision, saved)) => (revision, saved),
            None => (0, String::new()),
        };
        layouts.push(drafts.row_for(saved.0, &saved.1, text).0);
        note(&drafts, &rig, "reply", 1, text);
        let report = drafts.save_due().await;
        assert_eq!(report.saved, [rig.key("reply")], "{report:?}");
    }

    assert_eq!(
        layouts,
        [
            DraftLayout::Replace,
            DraftLayout::Append,
            DraftLayout::Replace,
            DraftLayout::Append
        ]
    );
    assert_eq!(rig.saved_text("reply").await, Some((1, 4, "é!".to_owned())));
}

#[tokio::test]
async fn while_append_is_not_enabled_every_row_replaces_the_whole_text() {
    let rig = Rig::open().await;
    let drafts = DraftJournalWriter::new(Arc::clone(&rig.writer), DraftLayoutRollout::ReplaceOnly);

    let rows = [
        ("abc", 0, ""),
        ("abcdef", 1, "abc"),
        ("abcdefg", 2, "abcdef"),
    ]
    .map(|(live, revision, saved)| drafts.row_for(revision, saved, live));

    assert_eq!(
        rows.map(|(layout, text)| (layout, text)),
        [
            (DraftLayout::Replace, "abc".to_owned()),
            (DraftLayout::Replace, "abcdef".to_owned()),
            (DraftLayout::Replace, "abcdefg".to_owned()),
        ]
    );
}

#[tokio::test]
async fn unchanged_text_saves_nothing_and_one_tick_saves_every_changed_part_together() {
    let rig = Rig::open().await;
    rig.open_reply("first").await;
    rig.open_reply("second").await;
    let drafts = DraftJournalWriter::new(Arc::clone(&rig.writer), DraftLayoutRollout::ReplaceOnly);
    note(&drafts, &rig, "first", 1, "one");
    note(&drafts, &rig, "second", 1, "two");

    let both = drafts.save_due().await;
    note(&drafts, &rig, "first", 1, "one");
    let idle = drafts.save_due().await;

    assert_eq!(both.saved, [rig.key("first"), rig.key("second")]);
    assert!(idle.saved.is_empty() && idle.not_saved.is_empty() && idle.refused.is_empty());
    assert_eq!(
        rig.saved_text("first").await,
        Some((1, 1, "one".to_owned()))
    );
    assert_eq!(
        rig.saved_text("second").await,
        Some((1, 1, "two".to_owned()))
    );
}

#[tokio::test]
async fn a_journal_that_moved_without_the_writer_is_read_back_before_the_next_row() {
    let rig = Rig::open().await;
    rig.open_reply("reply").await;
    let drafts = DraftJournalWriter::new(Arc::clone(&rig.writer), DraftLayoutRollout::ReplaceOnly);
    // A row this writer never saw already holds revision 1, as a save whose answer was lost
    // would leave it.
    let history_id = rig
        .writer
        .head(&rig.session)
        .await
        .expect("head")
        .expect("session log")
        .history_id;
    rig.writer
        .save_draft(
            DraftRowInput {
                session_key: rig.session.clone(),
                history_id,
                item_id: "reply".parse().expect("item id"),
                part: DraftPart::Text,
                attempt: 1,
                revision: 1,
                extends_revision: 0,
                layout: DraftLayout::Replace,
                text: "landed".to_owned(),
                captured_at_ms: 0,
            },
            rig.clock.monotonic_now(),
        )
        .await
        .expect("earlier row");
    note(&drafts, &rig, "reply", 1, "landed and more");

    let refused = drafts.save_due().await;
    let read_back = drafts.save_due().await;

    assert_eq!(
        refused.refused,
        [(rig.key("reply"), DraftRefusal::Duplicate)]
    );
    assert_eq!(read_back.saved, [rig.key("reply")]);
    assert_eq!(
        rig.saved_text("reply").await,
        Some((1, 2, "landed and more".to_owned()))
    );
}

/// The Reviewer's probe: a cut draft landed without the scheduler learning of it, and the live
/// text has since grown by one byte of the same character. Its kept start and end are a prefix
/// of the live text, but not the text it stands for, so appending the difference would count
/// bytes twice.
#[tokio::test]
async fn a_cut_journal_read_back_after_an_unconfirmed_save_is_replaced_whole_never_appended_to() {
    let rig = Rig::open().await;
    rig.open_reply("reply").await;
    let drafts = DraftJournalWriter::new(
        Arc::clone(&rig.writer),
        DraftLayoutRollout::ReplaceThenAppend,
    );
    rig.writer
        .save_draft(
            DraftRowInput {
                session_key: rig.session.clone(),
                history_id: rig.history.clone(),
                item_id: "reply".parse().expect("item id"),
                part: DraftPart::Text,
                attempt: 1,
                revision: 1,
                extends_revision: 0,
                layout: DraftLayout::Replace,
                text: "a".repeat(400_000),
                captured_at_ms: 0,
            },
            rig.clock.monotonic_now(),
        )
        .await
        .expect("the landed cut row");
    note(&drafts, &rig, "reply", 1, &"a".repeat(400_001));

    let refused = drafts.save_due().await;
    let read_back = drafts.save_due().await;
    let mut reader = sqlx::SqliteConnection::connect(&format!(
        "sqlite://{}",
        rig.folder
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME)
            .display()
    ))
    .await
    .expect("an independent reader");
    let rows: Vec<(i64, String, i64, Option<i64>, i64, String)> = sqlx::query_as(
        "SELECT ordinal, layout, cut, full_byte_len, byte_len, text FROM session_drafts \
         WHERE item_id = 'reply' ORDER BY ordinal",
    )
    .fetch_all(&mut reader)
    .await
    .expect("the reply's rows");
    let kept = "a".repeat(327_680);
    let stored: Vec<_> = rows
        .into_iter()
        .map(|(ordinal, layout, cut, full, bytes, text)| {
            (ordinal, layout, cut, full, bytes, text == kept)
        })
        .collect();

    assert_eq!(
        refused.refused,
        [(rig.key("reply"), DraftRefusal::Duplicate)]
    );
    assert_eq!(read_back.saved, [rig.key("reply")], "{read_back:?}");
    assert_eq!(
        stored,
        [(2, "replace".to_owned(), 1, Some(400_001), 327_680, true)],
        "one whole replace of the live text, kept as its exact first 256 KiB and last 64 KiB"
    );
}

#[tokio::test]
async fn a_finished_item_and_an_older_attempt_are_no_longer_saved() {
    let rig = Rig::open().await;
    rig.open_reply("reply").await;
    rig.open_reply("retried").await;
    let drafts = DraftJournalWriter::new(Arc::clone(&rig.writer), DraftLayoutRollout::ReplaceOnly);
    note(&drafts, &rig, "reply", 1, "partial");
    note(&drafts, &rig, "retried", 2, "second attempt");
    note(
        &drafts,
        &rig,
        "retried",
        1,
        "late text from the first attempt",
    );
    rig.save(SessionLogEventPayload::ItemFinished {
        item: reply("reply", "partial and done"),
    })
    .await;

    let report = drafts.save_due().await;
    note(&drafts, &rig, "reply", 1, "partial and done!");
    let after = drafts.save_due().await;

    assert_eq!(
        report.refused,
        [(rig.key("reply"), DraftRefusal::ItemNotOpen)]
    );
    assert_eq!(report.saved, [rig.key("retried")]);
    assert_eq!(
        rig.saved_text("retried").await,
        Some((2, 1, "second attempt".to_owned()))
    );
    assert_eq!(
        after.refused,
        [(rig.key("reply"), DraftRefusal::ItemNotOpen)],
        "a part told text again after its item finished is refused again, never saved"
    );
}

#[tokio::test]
async fn text_buffered_before_its_history_is_replaced_is_refused_and_never_saved_in_the_new_one() {
    let rig = Rig::open().await;
    rig.open_reply("reply").await;
    let drafts = DraftJournalWriter::new(Arc::clone(&rig.writer), DraftLayoutRollout::ReplaceOnly);
    note(&drafts, &rig, "reply", 1, "told in the opening history");
    // The history is replaced before the scheduler's first tick, through a second connection
    // to the same log file.
    let replaced = switchboard_session_log::SessionLogStore::open(
        &rig.folder
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
    )
    .await
    .expect("second connection")
    .replace_history(&rig.session, false, 0)
    .await
    .expect("replace history");
    // The new history opens an item with the same id, so a revision-1 row would fit it.
    rig.open_reply("reply").await;

    let report = drafts.save_due().await;
    let after = drafts.save_due().await;

    assert_ne!(replaced, rig.history);
    assert_eq!(
        report.refused,
        [(rig.key("reply"), DraftRefusal::ReplacedHistory)]
    );
    assert!(report.saved.is_empty());
    assert_eq!(
        rig.saved_text("reply").await,
        None,
        "nothing reached the new history's journal"
    );
    assert!(
        after.saved.is_empty() && after.refused.is_empty() && after.not_saved.is_empty(),
        "the refused part was dropped, not retried"
    );
}

#[tokio::test]
async fn a_late_refusal_of_the_old_historys_row_leaves_the_new_historys_text_to_be_saved() {
    let folder = tempfile::tempdir().expect("temp folder");
    let path = folder
        .path()
        .join(switchboard_session_log::SESSION_LOG_FILE_NAME);
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (writer, task) = SessionLogWriter::open(
        &path,
        Arc::clone(&clock) as Arc<dyn RuntimeClock>,
        RecordingBudget::default(),
    )
    .await
    .expect("open writer");
    writer.run_startup_recovery().await.expect("repair");
    let session = SessionLogKey::new("drafts");
    let history_a = writer
        .ensure_session(&SessionLogSessionInput {
            session_key: session.clone(),
            agent_kind: None,
            agent_session_id: None,
        })
        .await
        .expect("session")
        .history_id;
    let key = DraftPartKey {
        session_key: session.clone(),
        item_id: "reply".parse().expect("item id"),
        part: DraftPart::Text,
    };
    let drafts = Arc::new(DraftJournalWriter::new(
        Arc::clone(&writer),
        DraftLayoutRollout::ReplaceOnly,
    ));
    drafts.note_text(key.clone(), &history_a, 1, "told in history A");

    // 1. History A's row is queued; the writer's task is not running yet, so its answer is held.
    let first_tick = tokio::spawn({
        let drafts = Arc::clone(&drafts);
        async move { drafts.save_due().await }
    });
    for _ in 0..1_000 {
        if drafts.lock().get(&key).is_some_and(|part| part.in_flight) {
            break;
        }
        tokio::task::yield_now().await;
    }
    let a_in_flight = drafts.lock().get(&key).is_some_and(|part| part.in_flight);
    // 2. The agent replaces the history, and B's text is told for the same item, part and
    //    attempt while A's row is still unanswered.
    let history_b = switchboard_session_log::SessionLogStore::open(&path)
        .await
        .expect("second connection")
        .replace_history(&session, false, 0)
        .await
        .expect("replace history");
    drafts.note_text(key.clone(), &history_b, 1, "told in history B");
    // 3. The writer runs: A's row is refused as a replaced history, and that answer arrives.
    let stop = CancellationToken::new();
    tokio::spawn(task.run(stop.clone()));
    let first = first_tick.await.expect("first tick");
    writer
        .commit_events(
            session.clone(),
            None,
            vec![writer.new_event(SessionLogEventPayload::ItemOpened {
                item: reply("reply", ""),
            })],
        )
        .await
        .expect("B opens the item");
    // 4. The next tick saves B's text.
    let second = drafts.save_due().await;
    let saved_in_b = writer
        .draft_texts(&session, &key.item_id)
        .await
        .expect("drafts")
        .into_iter()
        .find(|draft| draft.part == DraftPart::Text)
        .map(|draft| (draft.attempt, draft.revision, draft.text));

    assert!(a_in_flight, "A's row was in flight when B's text was told");
    assert_ne!(history_a, history_b);
    assert_eq!(
        saved_in_b,
        Some((1, 1, "told in history B".to_owned())),
        "B's exact text is in the new history's journal"
    );
    assert_eq!(second.saved, std::slice::from_ref(&key), "{second:?}");
    assert!(
        first.saved.is_empty() && first.refused.is_empty() && first.not_saved.is_empty(),
        "A's answer is not reported against B's part: {first:?}"
    );
    stop.cancel();
}

/// A row carries the age of the oldest text in it: text told 2 s ago marks the session behind
/// while its row waits in the writer, and once that row is saved nothing waits, with no later
/// save needed.
#[tokio::test]
async fn text_whose_row_waits_past_the_budget_marks_the_session_behind_until_it_is_saved() {
    let rig = Rig::open().await;
    rig.open_reply("reply").await;
    let drafts = DraftJournalWriter::new(Arc::clone(&rig.writer), DraftLayoutRollout::ReplaceOnly);
    note(&drafts, &rig, "reply", 1, "waited");
    rig.clock.advance(Duration::from_secs(2)).expect("advance");

    // Queued, not yet taken: this test's one-thread runtime runs the writer only once the
    // test awaits.
    let rows = drafts.submit_changed_parts();
    let while_queued = rig.writer.recording_health(&rig.session);
    let mut saved = Vec::new();
    for row in rows {
        saved.push(
            row.answer
                .await
                .expect("answered")
                .map(|saved| saved.revision),
        );
    }
    let once_saved = rig.writer.recording_health(&rig.session);

    assert_eq!(
        while_queued,
        RecordingHealth::Behind(RecordingBehindReason::Overdue)
    );
    assert_eq!(saved, [Ok(1)]);
    assert_eq!(once_saved, RecordingHealth::Current);
}

#[tokio::test]
async fn the_running_writer_saves_on_the_injected_clock_only() {
    let mut rig = Rig::open().await;
    rig.open_reply("reply").await;
    rig.groups.mark_unchanged();
    let drafts = Arc::new(DraftJournalWriter::new(
        Arc::clone(&rig.writer),
        DraftLayoutRollout::ReplaceOnly,
    ));
    let stop = CancellationToken::new();
    let running = tokio::spawn(Arc::clone(&drafts).run(stop.clone()));
    note(&drafts, &rig, "reply", 1, "ticked");
    rig.clock
        .not_due_check_now(rig.clock.monotonic_now().after(DRAFT_SAVE_TICK))
        .await;
    let before_tick = rig.saved_text("reply").await;

    rig.clock.advance(DRAFT_SAVE_TICK).expect("advance");
    rig.groups.changed().await.expect("draft transaction began");
    // The writer holds the store through commit, so this read follows the answer.
    let after_tick = rig.saved_text("reply").await;

    assert_eq!(before_tick, None);
    assert_eq!(after_tick, Some((1, 1, "ticked".to_owned())));
    stop.cancel();
    running.await.expect("draft writer stopped");
}

#[tokio::test]
async fn a_late_attachment_receives_the_prefix_then_only_deltas_until_the_next_revision() {
    let rig = Rig::open().await;
    rig.open_reply("reply").await;
    let key = rig.key("reply");
    let part = "text".parse().expect("part");
    let begin = |revision| {
        rig.writer
            .begin_live_part(
                &rig.session,
                &key.item_id,
                &part,
                crate::LivePartKind::Text,
                revision,
            )
            .expect("begin")
    };
    let append = |revision, offset, text: &str| {
        rig.writer
            .append_live_text(
                &rig.session,
                crate::LiveTextAddition {
                    item_id: key.item_id.clone(),
                    part_id: part.clone(),
                    part_revision: revision,
                    from_byte: offset,
                    text: text.into(),
                },
            )
            .expect("append")
    };
    begin(1);
    append(1, 0, "café");
    let attach = || {
        rig.writer
            .attach_draft_journal(DraftLayoutRollout::ReplaceThenAppend)
    };
    let first = attach();
    append(1, 5, " ");
    assert_eq!(
        first.lock().get(&key).expect("late attachment").live_text,
        "café "
    );
    drop(first);
    let drafts = attach();
    append(1, 6, "a");
    append(1, 7, "u");
    assert_eq!(drafts.save_due().await.saved, std::slice::from_ref(&key));
    assert_eq!(
        rig.saved_text("reply").await,
        Some((1, 1, "café au".into()))
    );
    append(1, 8, " la");
    append(1, 11, "it");
    assert_eq!(drafts.save_due().await.saved, std::slice::from_ref(&key));
    assert_eq!(
        rig.saved_text("reply").await,
        Some((1, 2, "café au lait".into()))
    );

    let mut reader = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(
                rig.folder
                    .path()
                    .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
            )
            .read_only(true),
    )
    .await
    .expect("reader");
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT layout,text FROM session_drafts WHERE item_id='reply' ORDER BY ordinal",
    )
    .fetch_all(&mut reader)
    .await
    .expect("journal");
    assert_eq!(
        rows,
        [
            ("replace".into(), "café au".into()),
            ("append".into(), " lait".into())
        ]
    );
    reader.close().await.expect("close reader");

    begin(2);
    append(2, 0, "new");
    append(2, 3, " text");
    assert_eq!(drafts.save_due().await.saved, std::slice::from_ref(&key));
    assert_eq!(
        rig.saved_text("reply").await,
        Some((2, 1, "new text".into()))
    );
}

#[tokio::test]
async fn delta_requires_the_same_attempt_and_exact_byte_offset() {
    let rig = Rig::open().await;
    rig.open_reply("reply").await;
    let drafts = rig
        .writer
        .attach_draft_journal(DraftLayoutRollout::ReplaceThenAppend);
    let append = |attempt, offset, text: &str| {
        drafts.append_text(rig.key("reply"), &rig.history, attempt, offset, text)
    };
    assert!(!append(1, 4, "gap"));
    assert!(append(1, 0, "é"));
    assert!(!append(1, 1, "inside a character"));
    assert!(!append(2, 2, "no prefix"));
    assert!(append(1, 2, "!"));
    assert_eq!(drafts.save_due().await.saved, [rig.key("reply")]);
    assert_eq!(rig.saved_text("reply").await, Some((1, 1, "é!".into())));
    assert!(append(2, 0, "fresh"));
    assert!(!append(1, 0, "old"));
    assert!(append(2, 5, ""));
    assert_eq!(drafts.save_due().await.saved, [rig.key("reply")]);
    assert_eq!(rig.saved_text("reply").await, Some((2, 1, "fresh".into())));
}
