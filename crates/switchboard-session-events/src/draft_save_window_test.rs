//! Drive the real journal one poll at a time. SQLite and the session writer run normally.
use std::{
    collections::BTreeSet,
    future::poll_fn,
    pin::Pin,
    sync::{Arc, Mutex},
    task::Poll,
    time::Duration,
};

use hegel::{TestCase, generators as gs};
use router_clock::RuntimeClock;
use sqlx::{Connection as _, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_session_log::{
    SESSION_LOG_FILE_NAME, SessionLogEventPayload, SessionLogKey, SessionLogSessionInput,
};
use tokio_util::sync::CancellationToken;

use super::{
    DRAFT_SAVE_TICK, DraftJournalWriter, DraftLayoutRollout, JournalState, Rig, note, reply,
};

struct RunningJournal {
    rig: Rig,
    drafts: Arc<DraftJournalWriter>,
    running: Pin<Box<dyn Future<Output = ()>>>,
    shutdown: CancellationToken,
}

impl RunningJournal {
    async fn open() -> Self {
        let rig = Rig::open().await;
        let drafts = rig
            .writer
            .attach_draft_journal(DraftLayoutRollout::ReplaceThenAppend);
        rig.open_reply("reply").await;
        let shutdown = CancellationToken::new();
        let running = Box::pin(tokio::task::unconstrained(
            Arc::clone(&drafts).run(shutdown.clone()),
        ));
        let mut journal = Self {
            rig,
            drafts,
            running,
            shutdown,
        };
        journal.drive().await;
        journal
    }

    // Stop at the next input or clock wait. During a save, let the store read back
    // unknown rows and answer submissions before testing the next window.
    async fn drive(&mut self) {
        poll_fn(|cx| {
            assert!(
                self.running.as_mut().poll(cx).is_pending(),
                "unexpected stop"
            );
            let saving = self
                .drafts
                .lock()
                .values()
                .any(|part| part.in_flight || part.journal == JournalState::Unknown);
            if saving && self.rig.clock.active_waits().is_empty() {
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        })
        .await;
    }

    async fn advance(&mut self, step: Duration) {
        self.rig.clock.advance(step).expect("advance");
        self.drive().await;
    }

    fn groups(&self) -> usize {
        *self.rig.groups.borrow()
    }

    async fn assert_idle(&mut self) {
        let checkpoint = self.rig.clock.wait_checkpoint();
        let groups = self.groups();
        assert!(self.rig.clock.active_waits().is_empty());
        self.advance(Duration::from_secs(600)).await;
        assert!(
            self.rig
                .clock
                .wait_registrations_since(checkpoint)
                .is_empty()
        );
        assert_eq!(self.groups(), groups);
    }

    async fn fail_one_window(&mut self, remaining: Duration) {
        let mut db = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(self.rig.folder.path().join(SESSION_LOG_FILE_NAME)),
        )
        .await
        .expect("fixture connection");
        sqlx::query(
            "CREATE TRIGGER fail_draft BEFORE INSERT ON session_drafts \
                     BEGIN SELECT RAISE(ABORT, 'injected draft failure'); END",
        )
        .execute(&mut db)
        .await
        .expect("block draft inserts");
        let groups = self.groups();
        self.advance(remaining).await;
        assert_eq!(self.groups(), groups + 1);
        assert!(
            self.drafts
                .lock()
                .values()
                .any(|part| part.journal == JournalState::Unknown)
        );
        sqlx::query("DROP TRIGGER fail_draft")
            .execute(&mut db)
            .await
            .expect("enable draft inserts");
        db.close().await.expect("close fixture connection");
    }
}

#[tokio::test]
async fn idle_before_and_after_a_save_registers_no_timer_or_group() {
    let mut journal = RunningJournal::open().await;
    assert_eq!(journal.rig.clock.wait_checkpoint(), 0);
    journal.assert_idle().await;

    let rig = &journal.rig;
    assert!(
        journal
            .drafts
            .append_text(rig.key("reply"), &rig.history, 1, 0, "first")
    );
    journal.drive().await;
    journal.advance(DRAFT_SAVE_TICK).await;
    assert_eq!(
        journal.rig.saved_text("reply").await,
        Some((1, 1, "first".into()))
    );
    note(&journal.drafts, &journal.rig, "reply", 1, "first");
    journal.assert_idle().await;

    note(&journal.drafts, &journal.rig, "reply", 1, "edit");
    journal.drive().await;
    assert_eq!(journal.rig.clock.active_waits().len(), 1);
    note(&journal.drafts, &journal.rig, "reply", 1, "first");
    journal.drive().await;
    journal.assert_idle().await;
}

#[tokio::test]
async fn first_text_sets_one_hundred_ms_deadline_for_both_sessions() {
    let mut journal = RunningJournal::open().await;
    let other = SessionLogKey::new("other");
    let item = reply("other-reply", "");
    let opened = journal
        .rig
        .writer
        .commit_events(
            other.clone(),
            Some(SessionLogSessionInput {
                session_key: other.clone(),
                agent_kind: None,
                agent_session_id: None,
            }),
            vec![
                journal
                    .rig
                    .writer
                    .new_event(SessionLogEventPayload::ItemOpened { item: item.clone() }),
            ],
        )
        .await
        .expect("second session");
    let groups = journal.groups();
    let start = journal.rig.clock.monotonic_now();
    note(&journal.drafts, &journal.rig, "reply", 1, "prefix");
    journal.drive().await;
    assert!(
        journal
            .rig
            .clock
            .has_not_due_check_now(start.after(Duration::from_millis(100)))
    );

    journal.advance(Duration::from_millis(99)).await;
    note(&journal.drafts, &journal.rig, "reply", 1, "prefix and more");
    let mut second_key = journal.rig.key("other-reply");
    second_key.session_key = other.clone();
    journal
        .drafts
        .note_text(second_key, &opened.history_id, 1, "second");
    journal.drive().await;
    assert_eq!(journal.groups(), groups);
    assert_eq!(journal.rig.saved_text("reply").await, None);
    assert!(
        journal
            .rig
            .writer
            .draft_texts(&other, &item.id)
            .await
            .expect("before")
            .is_empty()
    );

    journal.advance(Duration::from_millis(1)).await;
    assert_eq!(journal.groups(), groups + 1);
    assert_eq!(
        journal.rig.saved_text("reply").await,
        Some((1, 1, "prefix and more".into()))
    );
    let rows = journal
        .rig
        .writer
        .draft_texts(&other, &item.id)
        .await
        .expect("after");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows.first().expect("second draft").text, "second");
    journal.assert_idle().await;
}

#[tokio::test]
async fn text_during_a_save_gets_the_next_window_without_another_edit() {
    let mut journal = RunningJournal::open().await;
    note(&journal.drafts, &journal.rig, "reply", 1, "first");
    journal.drive().await;
    let groups = journal.groups();
    let store = journal.rig.writer.store.lock().await;
    journal
        .rig
        .clock
        .advance(DRAFT_SAVE_TICK)
        .expect("first window");
    assert!(futures_util::poll!(journal.running.as_mut()).is_pending());
    assert!(journal.drafts.lock().values().any(|part| part.in_flight));

    note(
        &journal.drafts,
        &journal.rig,
        "reply",
        1,
        "first plus second",
    );
    journal
        .rig
        .clock
        .advance(DRAFT_SAVE_TICK)
        .expect("still held");
    assert!(futures_util::poll!(journal.running.as_mut()).is_pending());
    assert!(journal.rig.clock.active_waits().is_empty());
    drop(store);
    journal.drive().await;
    assert_eq!(
        journal.rig.saved_text("reply").await,
        Some((1, 1, "first".into()))
    );
    assert_eq!(journal.groups(), groups + 1);

    journal.advance(DRAFT_SAVE_TICK).await;
    assert_eq!(
        journal.rig.saved_text("reply").await,
        Some((1, 2, "first plus second".into()))
    );
    assert_eq!(journal.groups(), groups + 2);
    journal.assert_idle().await;
}

#[tokio::test]
async fn rejected_submission_preserves_the_change_until_the_next_window() {
    let mut journal = RunningJournal::open().await;
    let groups = journal.groups();
    // The queue is unbounded. Fail one submission before it reaches the writer.
    journal
        .rig
        .writer
        .reject_next_draft
        .store(true, std::sync::atomic::Ordering::Relaxed);
    note(&journal.drafts, &journal.rig, "reply", 1, "waiting");
    journal.drive().await;

    journal.advance(DRAFT_SAVE_TICK).await;
    assert_eq!(journal.groups(), groups);
    assert_eq!(journal.rig.saved_text("reply").await, None);
    assert_eq!(journal.rig.clock.active_waits().len(), 1);
    assert!(
        !journal
            .rig
            .writer
            .reject_next_draft
            .load(std::sync::atomic::Ordering::Relaxed)
    );
    journal.advance(DRAFT_SAVE_TICK).await;

    assert_eq!(journal.groups(), groups + 1);
    assert_eq!(
        journal.rig.saved_text("reply").await,
        Some((1, 1, "waiting".into()))
    );
    journal.assert_idle().await;
}

#[tokio::test]
async fn failed_insert_retries_without_new_text_and_saves_once() {
    let mut journal = RunningJournal::open().await;
    note(&journal.drafts, &journal.rig, "reply", 1, "retry");
    journal.drive().await;

    journal.fail_one_window(DRAFT_SAVE_TICK).await;
    assert_eq!(journal.rig.saved_text("reply").await, None);
    let failed = journal.groups();
    journal.advance(DRAFT_SAVE_TICK).await;

    assert_eq!(journal.groups(), failed + 1);
    assert_eq!(
        journal.rig.saved_text("reply").await,
        Some((1, 1, "retry".into()))
    );
    journal.assert_idle().await;
}

#[tokio::test]
async fn finish_or_history_replacement_cancels_the_last_pending_window() {
    for replace in [false, true] {
        let mut journal = RunningJournal::open().await;
        note(&journal.drafts, &journal.rig, "reply", 1, "pending");
        journal.drive().await;
        assert_eq!(journal.rig.clock.active_waits().len(), 1);

        if replace {
            journal
                .rig
                .writer
                .replace_history(&journal.rig.session, false)
                .await
                .expect("replace");
        } else {
            journal
                .rig
                .save(SessionLogEventPayload::ItemFinished {
                    item: reply("reply", "done"),
                })
                .await;
        }
        journal.drive().await;

        journal.assert_idle().await;
        assert_eq!(journal.rig.saved_text("reply").await, None);
        // A late producer can still offer stale text. The store's refusal must also end retries.
        note(&journal.drafts, &journal.rig, "reply", 1, "late");
        journal.drive().await;
        let groups = journal.groups();
        journal.advance(DRAFT_SAVE_TICK).await;
        assert_eq!(journal.groups(), groups + 1);
        assert_eq!(journal.rig.saved_text("reply").await, None);
        journal.assert_idle().await;
    }
}

#[tokio::test]
async fn shutdown_wins_over_a_ready_deadline_without_saving() {
    let mut journal = RunningJournal::open().await;
    let groups = journal.groups();
    note(&journal.drafts, &journal.rig, "reply", 1, "unsaved");
    journal.drive().await;
    journal.rig.clock.advance(DRAFT_SAVE_TICK).expect("due");

    journal.shutdown.cancel();
    journal.running.await;

    assert_eq!(*journal.rig.groups.borrow(), groups);
    assert_eq!(journal.rig.saved_text("reply").await, None);
    assert!(journal.rig.clock.active_waits().is_empty());
}

#[test]
fn any_edit_finish_failure_and_clock_order_converges_to_live_text() {
    let reach = Mutex::new(BTreeSet::new());
    hegel::Hegel::new(|case: TestCase| {
        let actions = case.draw(
            gs::vecs(gs::integers::<u8>().max_value(5))
                .min_size(8)
                .max_size(24),
        );
        let checked = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(check_history(&actions));
        reach.lock().expect("reach").extend(checked);
    })
    .settings(hegel::Settings::new().test_cases(40))
    .run();

    let reached = reach.into_inner().expect("reach");
    for path in ["note", "append", "finish", "failure", "advance", "partial"] {
        assert!(reached.contains(path), "missing generated path {path}");
    }
}

// The writer doubles from 50 ms, bounded below by the journal's 100 ms
// window and above by the writer's 5 s ceiling. Index zero is the first save.
fn expected_window(failures: usize) -> Duration {
    let millis = [100, 100, 100, 200, 400, 800, 1600, 3200];
    Duration::from_millis(millis.get(failures).copied().unwrap_or(5000))
}

// The model tracks what readers saw, the last successful save and the time
// left in this window, independently of the journal's state.
async fn check_history(actions: &[u8]) -> BTreeSet<&'static str> {
    let mut journal = RunningJournal::open().await;
    let mut reached = BTreeSet::new();
    let mut id = "reply".to_owned();
    let mut opened_at = 1;
    let mut live = String::new();
    let mut saved = String::new();
    let mut failures = 0;
    let mut remaining = expected_window(failures);
    for &action in actions {
        let path = match action {
            0 => {
                live.push('é');
                note(&journal.drafts, &journal.rig, &id, 1, &live);
                journal.drive().await;
                "note"
            }
            1 => {
                assert!(journal.drafts.append_text(
                    journal.rig.key(&id),
                    &journal.rig.history,
                    1,
                    live.len(),
                    "!"
                ));
                live.push('!');
                journal.drive().await;
                "append"
            }
            2 => {
                let finish = SessionLogEventPayload::ItemFinished {
                    item: reply(&id, &live),
                };
                journal.rig.save(finish.clone()).await;
                journal.drive().await;
                let events = journal
                    .rig
                    .writer
                    .events_after(&journal.rig.history, opened_at, 1)
                    .await
                    .expect("finished item");
                assert_eq!(events.first().expect("finish").record.payload, finish);
                assert_eq!(journal.rig.saved_text(&id).await, None);
                assert!(journal.rig.clock.active_waits().is_empty());
                opened_at += 2;
                id = format!("reply-{opened_at}");
                journal.rig.open_reply(&id).await;
                live.clear();
                saved.clear();
                remaining = expected_window(failures);
                "finish"
            }
            3 if live != saved => {
                journal.fail_one_window(remaining).await;
                failures += 1;
                remaining = expected_window(failures);
                "failure"
            }
            _ => {
                let partial = action == 5;
                let step = if partial {
                    Duration::from_millis(49)
                } else {
                    DRAFT_SAVE_TICK
                };
                journal.advance(step).await;
                if live != saved {
                    remaining = remaining.saturating_sub(step);
                    if remaining.is_zero() {
                        saved.clone_from(&live);
                        failures = 0;
                        remaining = expected_window(failures);
                    }
                }
                if partial { "partial" } else { "advance" }
            }
        };
        let text = journal.rig.saved_text(&id).await.map(|(_, _, text)| text);
        assert_eq!(
            text.as_deref().unwrap_or_default(),
            saved,
            "{actions:?} at {path}"
        );
        assert_eq!(
            journal.rig.clock.active_waits().len(),
            usize::from(live != saved),
            "{actions:?} at {path}"
        );
        reached.insert(path);
    }

    journal.advance(remaining).await;
    journal.advance(DRAFT_SAVE_TICK).await;
    let text = journal.rig.saved_text(&id).await.map(|(_, _, text)| text);
    assert_eq!(text.as_deref().unwrap_or_default(), live);
    assert!(journal.rig.clock.active_waits().is_empty());
    reached
}

#[path = "draft_recovery_test.rs"]
mod recovery;
