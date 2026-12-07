//! V37: the draft journal in both layouts, `Replace` only and `Replace` then `Append`, saving
//! "abc", "abcdef", "é", "é!" for one reply. At every reached cut of every save, and after a
//! restart repair that is itself cut, the rebuilt text, its revision, the item's final body,
//! the search index and the draft rows equal an independent record; a draft word is never
//! searchable. The wrong build that saves a `Replace` as an `Append` fails the record (R46).

use switchboard_session_log::{ItemState, SearchReadScope, SessionLogKey, SessionLogStore};

use crate::crash_child::{SESSION, Snapshot, read_snapshot, run_child};

const STEPS: usize = 7;
const LAYOUTS: [&str; 2] = ["v37-replace", "v37-append"];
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

/// The independent record: the reply's saved text and revision once `steps` steps are saved.
fn draft_after(steps: usize) -> Option<(&'static str, u64)> {
    match steps {
        3 => Some(("abc", 1)),
        4 => Some(("abcdef", 2)),
        5 => Some(("é", 3)),
        6 => Some(("é!", 4)),
        _ => None,
    }
}

fn after_steps(steps: usize) -> Snapshot {
    use ItemState::{Finished, Open};
    let open = Snapshot::default()
        .kinds(&["turnStarted", "itemOpened"])
        .view(&[("item-a", Open, "")]);
    match steps {
        0 | 1 => Snapshot::default(),
        2..=6 => match draft_after(steps) {
            Some((text, _)) => open.drafts(&[("item-a", text)]),
            None => open,
        },
        _ => Snapshot::default()
            .kinds(&["turnStarted", "itemOpened", "itemFinished", "turnEnded"])
            .view(&[("item-a", Finished, "é! final")]),
    }
}

fn after_repair(steps: usize) -> Snapshot {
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
                draft_after(steps).map_or("", |(text, _)| text),
            )]),
        _ => after_steps(steps),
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

async fn draft_words_found(store: &mut SessionLogStore) -> bool {
    for word in ["abc", "abcdef", "é"] {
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
async fn both_layouts_hold_exactly_the_record_at_every_cut_of_every_save() {
    let mut cuts = 0;
    for layout in LAYOUTS {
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
                let draft_words = draft_words_found(&mut store).await;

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
                    after_steps(landed),
                    "{layout}: cut at {point} of step {step}"
                );
                assert_eq!(
                    revision,
                    draft_after(landed).map(|(_, revision)| revision),
                    "{layout}: revision after a cut at {point} of step {step}"
                );
                assert_eq!(
                    draft_words,
                    landed == STEPS,
                    "{layout}: draft words are searchable only once the reply finished with them"
                );
            }
        }
    }
    assert!(cuts >= 2 * 20, "the workloads reached {cuts} cuts");
}

#[tokio::test]
async fn a_repair_cut_part_way_recovers_the_last_saved_text_in_both_layouts() {
    for layout in LAYOUTS {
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
                store
                    .repair_open_work(0)
                    .await
                    .expect("repair after the cut");
                let repaired = read_snapshot(&mut store).await;
                let again = store.repair_open_work(0).await.expect("a further start");
                let draft_words = draft_words_found(&mut store).await;

                assert!(
                    between == after_steps(steps) || between == after_repair(steps),
                    "{layout}: a repair cut at {point} after {steps} steps is whole or absent"
                );
                assert_eq!(
                    repaired,
                    after_repair(steps),
                    "{layout}: after {steps} steps and a repair cut at {point}"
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
        after_steps(6),
        "the record rejects this build before repair"
    );
    assert_ne!(repaired, after_repair(6), "and after repair");
}
