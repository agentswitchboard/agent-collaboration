//! V21: a writer stopped outright at any point of any save leaves the store exactly as it
//! was before that save or exactly as it was after it; the restart repair closes what was
//! open exactly once, and a repair stopped part way is finished by the next start.
//! A process kill proves atomicity here; physical power loss is V35's, and held.

use switchboard_session_log::{ItemState, SessionLogKey, SessionLogStore, WaitLocalState};

use crate::crash_child::{SESSION, Snapshot, read_snapshot, run_child};

const STEPS: usize = 9;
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

/// The independent record: what a reader must see once the first `steps` steps are saved.
fn after_steps(steps: usize) -> Snapshot {
    use ItemState::{Finished, Open};
    let base = Snapshot::default();
    match steps {
        0 | 1 => base,
        2 => base
            .kinds(&["turnStarted", "itemOpened"])
            .view(&[("item-a", Open, "")]),
        3 => after_steps(2).drafts(&[("item-a", "alpha draft")]),
        4 => after_steps(2).drafts(&[("item-a", "alpha draft more")]),
        5 => base
            .kinds(&["turnStarted", "itemOpened", "itemFinished"])
            .view(&[("item-a", Finished, "alpha final")])
            .searchable(&["alpha"]),
        6 => base
            .kinds(&["turnStarted", "itemOpened", "itemFinished", "itemCorrected"])
            .view(&[("item-a", Finished, "bravo final")])
            .searchable(&["bravo"]),
        7 => after_steps(6)
            .kinds(&[
                "turnStarted",
                "itemOpened",
                "itemFinished",
                "itemCorrected",
                "itemOpened",
                "approvalWaitOpened",
            ])
            .view(&[("item-a", Finished, "bravo final"), ("item-b", Open, "")])
            .waits(&[("wait-1", WaitLocalState::Open)]),
        8 => after_steps(7).drafts(&[("item-b", "charlie draft")]),
        _ => base
            .kinds(&[
                "turnStarted",
                "itemOpened",
                "itemFinished",
                "itemCorrected",
                "itemOpened",
                "approvalWaitOpened",
                "approvalWaitClosed",
                "itemFinished",
                "turnEnded",
            ])
            .view(&[
                ("item-a", Finished, "bravo final"),
                ("item-b", Finished, "delta final"),
            ])
            .searchable(&["bravo", "delta"])
            .waits(&[("wait-1", WaitLocalState::Closed)]),
    }
}

/// The independent record after the restart repair of `after_steps(steps)`.
fn after_repair(steps: usize) -> Snapshot {
    use ItemState::{Finished, Interrupted};
    let saved = after_steps(steps);
    let saved_kinds = saved.event_kinds.clone();
    let mut kinds: Vec<&str> = saved_kinds.iter().map(String::as_str).collect();
    match steps {
        2..=4 => {
            let text = match steps {
                3 => "alpha draft",
                4 => "alpha draft more",
                _ => "",
            };
            kinds.extend(["itemInterrupted", "turnInterrupted"]);
            Snapshot::default()
                .kinds(&kinds)
                .view(&[("item-a", Interrupted, text)])
        }
        5 | 6 => {
            kinds.push("turnInterrupted");
            saved.kinds(&kinds).drafts(&[])
        }
        7 | 8 => {
            let text = if steps == 8 { "charlie draft" } else { "" };
            kinds.extend(["approvalWaitClosed", "itemInterrupted", "turnInterrupted"]);
            saved
                .kinds(&kinds)
                .view(&[
                    ("item-a", Finished, "bravo final"),
                    ("item-b", Interrupted, text),
                ])
                .drafts(&[])
                .waits(&[("wait-1", WaitLocalState::Interrupted)])
        }
        _ => saved,
    }
}

async fn reopen(log: &std::path::Path) -> SessionLogStore {
    SessionLogStore::open(log).await.expect("reopen log")
}

#[tokio::test]
async fn every_cut_of_every_save_leaves_the_whole_save_or_none_of_it() {
    let mut cuts = 0;
    for step in 1..=STEPS {
        for point in SAVE_POINTS {
            let folder = tempfile::tempdir().expect("temp folder");
            let log = folder
                .path()
                .join(switchboard_session_log::SESSION_LOG_FILE_NAME);

            let run = run_child(&log, "v21", Some((step, point)), &[]);
            let mut store = reopen(&log).await;
            let seen = read_snapshot(&mut store).await;

            if !run.aborted {
                assert_eq!(
                    run.confirmed, STEPS,
                    "{point} is not a point of step {step}"
                );
                assert_eq!(seen, after_steps(STEPS));
                continue;
            }
            cuts += 1;
            assert_eq!(
                run.confirmed,
                step - 1,
                "nothing after the cut was confirmed"
            );
            let landed = if point == "AfterCommit" {
                step
            } else {
                step - 1
            };
            assert_eq!(
                seen,
                after_steps(landed),
                "cut at {point} of step {step}: the save is whole or absent"
            );
        }
    }
    assert!(cuts >= 40, "the workload reached {cuts} cuts");
}

#[tokio::test]
async fn a_restart_repair_cut_part_way_is_finished_once_by_the_next_start() {
    for steps in 1..=STEPS {
        for point in REPAIR_POINTS {
            let folder = tempfile::tempdir().expect("temp folder");
            let log = folder
                .path()
                .join(switchboard_session_log::SESSION_LOG_FILE_NAME);
            let prefix = run_child(&log, "v21", Some((steps + 1, "GroupBegun")), &[]);
            assert_eq!(prefix.confirmed, steps.min(STEPS));

            let cut = run_child(&log, "repair", Some((1, point)), &[]);
            let mut store = reopen(&log).await;
            let between = read_snapshot(&mut store).await;
            let first = store
                .repair_open_work(0)
                .await
                .expect("repair after the cut");
            let repaired = read_snapshot(&mut store).await;
            let again = store.repair_open_work(0).await.expect("a further start");

            assert!(
                between == after_steps(steps) || between == after_repair(steps),
                "a cut repair at {point} after {steps} steps is whole or absent: {between:?}"
            );
            if cut.aborted && point == "RepairAfterCommit" {
                assert_eq!(between, after_repair(steps));
            }
            assert_eq!(
                repaired,
                after_repair(steps),
                "after {steps} steps and a repair cut at {point}"
            );
            assert!(
                !again.closed_anything(),
                "a repair already saved is skipped"
            );
            assert!(first.items + first.turns + first.waits <= 3);
        }
    }
}

#[tokio::test]
async fn the_wrong_build_that_splits_one_save_into_several_fails_the_record() {
    let folder = tempfile::tempdir().expect("temp folder");
    let log = folder
        .path()
        .join(switchboard_session_log::SESSION_LOG_FILE_NAME);

    // Step 2 saves the turn's start and its first item together; this build commits each
    // event alone and is stopped after the first.
    let run = run_child(&log, "v21", Some((2, "AfterCommit")), &["--split-commit"]);
    let mut store = reopen(&log).await;
    let seen = read_snapshot(&mut store).await;

    assert!(run.aborted);
    assert_eq!(run.confirmed, 1);
    assert_eq!(seen.event_kinds, ["turnStarted"]);
    assert_ne!(seen, after_steps(1), "the cut save is not absent");
    assert_ne!(
        seen,
        after_steps(2),
        "nor whole: the record rejects this build"
    );
}

#[tokio::test]
async fn the_wrong_build_that_writes_its_repair_twice_fails_the_record() {
    let folder = tempfile::tempdir().expect("temp folder");
    let log = folder
        .path()
        .join(switchboard_session_log::SESSION_LOG_FILE_NAME);
    let prefix = run_child(&log, "v21", Some((5, "GroupBegun")), &[]);
    assert_eq!(
        prefix.confirmed, 4,
        "an open turn and an open item with a draft"
    );

    let repaired = run_child(&log, "repair-duplicate", None, &[]);
    let mut store = reopen(&log).await;
    let head = store
        .head(&SessionLogKey::new(SESSION))
        .await
        .expect("head")
        .expect("session log");
    let kinds = store
        .events_after(&head.history_id, 0, 100)
        .await
        .expect("events")
        .into_iter()
        .map(|event| event.record.payload.kind().to_owned())
        .collect::<Vec<_>>();

    assert!(!repaired.aborted);
    assert_eq!(
        kinds
            .iter()
            .filter(|kind| *kind == "itemInterrupted")
            .count(),
        2
    );
    assert_ne!(
        kinds,
        after_repair(4).event_kinds,
        "exactly one interrupted per open item and turn: the record rejects this build"
    );
}

#[tokio::test]
async fn the_wrong_build_that_confirms_before_its_forced_save_fails_the_record() {
    let folder = tempfile::tempdir().expect("temp folder");
    let log = folder
        .path()
        .join(switchboard_session_log::SESSION_LOG_FILE_NAME);

    let run = run_child(&log, "v21", Some((5, "BeforeCommit")), &["--confirm-early"]);
    let mut store = reopen(&log).await;
    let seen = read_snapshot(&mut store).await;

    assert_eq!(
        run.confirmed, 5,
        "the wrong build told readers step 5 was saved"
    );
    assert_ne!(
        seen,
        after_steps(run.confirmed),
        "the store lacks a fact a reader was told is confirmed: the oracle rejects this build"
    );
}
