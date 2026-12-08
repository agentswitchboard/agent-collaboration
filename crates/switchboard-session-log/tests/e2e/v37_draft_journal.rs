//! V37: the draft journal in three journals of one reply: `Replace` only and `Replace` then
//! `Append` saving "abc", "abcdef", "é", "é!", and appends past an 8-byte bound saving "abc",
//! "abcde", "abcdefgh", "abcdefghij". At every reached cut of every save, and after a restart
//! repair that is itself cut, the rebuilt text, its revision, the journal's own rows, the
//! item's final body and the search index equal an independent record; a draft word is never
//! searchable. The save that passes the byte bound retires every older row in that same save.
//! The wrong build that saves a `Replace` as an `Append` fails the record (R46).

use sqlx::{Connection, SqliteConnection};
use switchboard_session_log::{ItemState, SearchReadScope, SessionLogKey, SessionLogStore};

use crate::crash_child::{SESSION, Snapshot, read_snapshot, run_child};

const STEPS: usize = 7;
const SAVE_POINTS: [&str; 9] = [
    "GroupBegun",
    "EventInserted",
    "ViewUpdated",
    "SearchUpdated",
    "DraftsDeleted",
    "HeadMoved",
    "DraftSaved",
    "BeforeCommit",
    "AfterCommit",
];
const REPAIR_POINTS: [&str; 4] = [
    "RepairBegun",
    "RepairEventInserted",
    "RepairBeforeCommit",
    "RepairAfterCommit",
];

/// One stored draft row: the revision it makes, the revision it extends, its layout, its text.
type DraftRow = (i64, i64, &'static str, &'static str);

/// One V37 workload and its independent record.
struct Journal {
    workload: &'static str,
    /// The reply's text after each of the four draft steps.
    texts: [&'static str; 4],
    /// The journal's rows after each of the four draft steps.
    rows: [&'static [DraftRow]; 4],
    finished: &'static str,
    /// Words only the drafts hold until the reply finishes.
    draft_words: [&'static str; 3],
}

const REPLACE_ONLY: Journal = Journal {
    workload: "v37-replace",
    texts: ["abc", "abcdef", "é", "é!"],
    rows: [
        &[(1, 0, "replace", "abc")],
        &[(2, 1, "replace", "abcdef")],
        &[(3, 2, "replace", "é")],
        &[(4, 3, "replace", "é!")],
    ],
    finished: "é! final",
    draft_words: ["abc", "abcdef", "é"],
};

const REPLACE_THEN_APPEND: Journal = Journal {
    workload: "v37-append",
    texts: ["abc", "abcdef", "é", "é!"],
    rows: [
        &[(1, 0, "replace", "abc")],
        &[(1, 0, "replace", "abc"), (2, 1, "append", "def")],
        &[(3, 2, "replace", "é")],
        &[(3, 2, "replace", "é"), (4, 3, "append", "!")],
    ],
    finished: "é! final",
    draft_words: ["abc", "abcdef", "é"],
};

/// Three appended rows fill the 8-byte bound; the fourth append is saved as one `Replace` of
/// the whole text and retires the three in the same save.
const PAST_THE_BYTE_BOUND: Journal = Journal {
    workload: "v37-byte-bound",
    texts: ["abc", "abcde", "abcdefgh", "abcdefghij"],
    rows: [
        &[(1, 0, "replace", "abc")],
        &[(1, 0, "replace", "abc"), (2, 1, "append", "de")],
        &[
            (1, 0, "replace", "abc"),
            (2, 1, "append", "de"),
            (3, 2, "append", "fgh"),
        ],
        &[(4, 3, "replace", "abcdefghij")],
    ],
    finished: "abcdefghij final",
    draft_words: ["abcde", "abcdefgh", "abcdefghij"],
};

const JOURNALS: [Journal; 3] = [REPLACE_ONLY, REPLACE_THEN_APPEND, PAST_THE_BYTE_BOUND];

impl Journal {
    /// The reply's saved text and revision once `steps` steps are saved.
    fn draft_after(&self, steps: usize) -> Option<(&'static str, u64)> {
        let draft = steps.checked_sub(3)?;
        let text = self.texts.get(draft)?;
        Some((*text, u64::try_from(draft).ok()? + 1))
    }

    /// The journal's rows once `steps` steps are saved; none before the first draft or after
    /// the finish deletes them.
    fn rows_after(&self, steps: usize) -> Vec<(i64, i64, String, String)> {
        steps
            .checked_sub(3)
            .and_then(|draft| self.rows.get(draft))
            .map_or_else(Vec::new, |rows| {
                rows.iter()
                    .map(|(revision, extends, layout, text)| {
                        (
                            *revision,
                            *extends,
                            (*layout).to_owned(),
                            (*text).to_owned(),
                        )
                    })
                    .collect()
            })
    }

    fn after_steps(&self, steps: usize) -> Snapshot {
        use ItemState::{Finished, Open};
        let open = Snapshot::default()
            .kinds(&["turnStarted", "itemOpened"])
            .view(&[("item-a", Open, "")]);
        match steps {
            0 | 1 => Snapshot::default(),
            2..=6 => match self.draft_after(steps) {
                Some((text, _)) => open.drafts(&[("item-a", text)]),
                None => open,
            },
            _ => Snapshot::default()
                .kinds(&["turnStarted", "itemOpened", "itemFinished", "turnEnded"])
                .view(&[("item-a", Finished, self.finished)]),
        }
    }

    fn after_repair(&self, steps: usize) -> Snapshot {
        match steps {
            2..=6 => Snapshot::default()
                .kinds(&[
                    "turnStarted",
                    "itemOpened",
                    "itemInterrupted",
                    "turnInterrupted",
                ])
                .view(&[(
                    "item-a",
                    ItemState::Interrupted,
                    self.draft_after(steps).map_or("", |(text, _)| text),
                )]),
            _ => self.after_steps(steps),
        }
    }
}

async fn saved_revision(store: &mut SessionLogStore) -> Option<u64> {
    store
        .draft_texts(&SessionLogKey::new(SESSION), "item-a")
        .await
        .expect("drafts")
        .first()
        .map(|draft| draft.revision)
}

/// Every draft row in the file, read through a connection of its own.
async fn draft_rows(log: &std::path::Path) -> Vec<(i64, i64, String, String)> {
    let mut raw = SqliteConnection::connect(&format!("sqlite://{}", log.display()))
        .await
        .expect("raw connection");
    let rows = sqlx::query_as(
        "SELECT ordinal, extends_revision, layout, text FROM session_drafts ORDER BY ordinal",
    )
    .fetch_all(&mut raw)
    .await
    .expect("draft rows");
    raw.close().await.expect("close raw");
    rows
}

async fn draft_words_found(store: &mut SessionLogStore, journal: &Journal) -> bool {
    for word in journal.draft_words {
        if !store
            .search(word, &SearchReadScope::ThisMachine, 10)
            .await
            .expect("search")
            .is_empty()
        {
            return true;
        }
    }
    false
}

async fn reopen(log: &std::path::Path) -> SessionLogStore {
    SessionLogStore::open(log).await.expect("reopen log")
}

#[tokio::test]
async fn every_journal_holds_exactly_the_record_at_every_cut_of_every_save() {
    let mut cuts = 0;
    for journal in &JOURNALS {
        let layout = journal.workload;
        for step in 1..=STEPS {
            for point in SAVE_POINTS {
                let folder = tempfile::tempdir().expect("temp folder");
                let log = folder
                    .path()
                    .join(switchboard_session_log::SESSION_LOG_FILE_NAME);

                let run = run_child(&log, layout, Some((step, point)), &[]);
                let mut store = reopen(&log).await;
                let seen = read_snapshot(&mut store).await;
                let revision = saved_revision(&mut store).await;
                let rows = draft_rows(&log).await;
                let draft_words = draft_words_found(&mut store, journal).await;

                let landed = if !run.aborted {
                    STEPS
                } else if point == "AfterCommit" {
                    step
                } else {
                    step - 1
                };
                if run.aborted {
                    cuts += 1;
                    assert_eq!(
                        run.confirmed,
                        step - 1,
                        "nothing after the cut was confirmed"
                    );
                }
                assert_eq!(
                    seen,
                    journal.after_steps(landed),
                    "{layout}: cut at {point} of step {step}"
                );
                assert_eq!(
                    revision,
                    journal.draft_after(landed).map(|(_, revision)| revision),
                    "{layout}: revision after a cut at {point} of step {step}"
                );
                assert_eq!(
                    rows,
                    journal.rows_after(landed),
                    "{layout}: the journal's rows after a cut at {point} of step {step}"
                );
                assert_eq!(
                    draft_words,
                    landed == STEPS,
                    "{layout}: draft words are searchable only once the reply finished with them"
                );
            }
        }
    }
    assert!(cuts >= 3 * 20, "the workloads reached {cuts} cuts");
}

#[tokio::test]
async fn a_repair_cut_part_way_recovers_the_last_saved_text_in_every_journal() {
    for journal in &JOURNALS {
        let layout = journal.workload;
        for steps in 2..=6 {
            for point in REPAIR_POINTS {
                let folder = tempfile::tempdir().expect("temp folder");
                let log = folder
                    .path()
                    .join(switchboard_session_log::SESSION_LOG_FILE_NAME);
                let prefix = run_child(&log, layout, Some((steps + 1, "GroupBegun")), &[]);
                assert_eq!(prefix.confirmed, steps);

                let _cut = run_child(&log, "repair", Some((1, point)), &[]);
                let mut store = reopen(&log).await;
                let between = read_snapshot(&mut store).await;
                let rows_between = draft_rows(&log).await;
                store
                    .repair_open_work(0)
                    .await
                    .expect("repair after the cut");
                let repaired = read_snapshot(&mut store).await;
                let rows_repaired = draft_rows(&log).await;
                let again = store.repair_open_work(0).await.expect("a further start");
                let draft_words = draft_words_found(&mut store, journal).await;

                assert!(
                    (between == journal.after_steps(steps)
                        && rows_between == journal.rows_after(steps))
                        || (between == journal.after_repair(steps) && rows_between.is_empty()),
                    "{layout}: a repair cut at {point} after {steps} steps is whole or absent, \
                     its rows included: {rows_between:?}"
                );
                assert_eq!(
                    repaired,
                    journal.after_repair(steps),
                    "{layout}: after {steps} steps and a repair cut at {point}"
                );
                assert!(
                    rows_repaired.is_empty(),
                    "{layout}: the repair retires the journal it recovered: {rows_repaired:?}"
                );
                assert!(!again.closed_anything(), "a saved repair is not repeated");
                assert!(
                    !draft_words,
                    "{layout}: recovered draft text is not searchable"
                );
            }
        }
    }
}

#[tokio::test]
async fn the_wrong_build_that_saves_a_replace_as_an_append_fails_the_record() {
    let folder = tempfile::tempdir().expect("temp folder");
    let log = folder
        .path()
        .join(switchboard_session_log::SESSION_LOG_FILE_NAME);

    let run = run_child(&log, "v37-replace-as-append", Some((7, "GroupBegun")), &[]);
    let mut store = reopen(&log).await;
    let seen = read_snapshot(&mut store).await;
    store.repair_open_work(0).await.expect("repair");
    let repaired = read_snapshot(&mut store).await;

    assert_eq!(run.confirmed, 6);
    assert_eq!(seen.drafts, [("item-a".to_owned(), "abcdefé!".to_owned())]);
    assert_ne!(
        seen,
        REPLACE_THEN_APPEND.after_steps(6),
        "the record rejects this build before repair"
    );
    assert_ne!(
        repaired,
        REPLACE_THEN_APPEND.after_repair(6),
        "and after repair"
    );
}
