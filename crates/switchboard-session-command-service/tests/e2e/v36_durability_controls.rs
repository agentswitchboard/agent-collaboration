//! V36, software half: every receipt, claim, queue change and body the command owner answers
//! from is forced by the log's one connection, which commits with WAL, `synchronous = FULL` and
//! `fullfsync` on. The killed child records the settings its own writer connection reported,
//! and a save handed to the writer but never forced before the kill is absent after it while
//! the forced save beside it stands. A software kill cannot tell a forced commit from an
//! unforced one that reached the operating system; a real power cut on a sacrificial Mac stays
//! unverified until it is run.

use switchboard_session_log::SessionLogStore;

use crate::child_runs::{first_request, kill_child, second_request};
use crate::support::command_rig::count_events_of_request;

#[tokio::test]
async fn the_log_the_command_owner_answers_from_forces_every_commit() {
    let run = kill_child("queue", "ReceiptFlushed");
    assert_eq!(
        run.writer_durability(),
        [
            "journal_mode=wal",
            "synchronous=2",
            "fullfsync=1",
            "checkpoint_fullfsync=1"
        ],
        "the killed child's own writer connection forced its commits"
    );
    let mut store = SessionLogStore::open(&run.log_path()).await.expect("store");
    let durability = store.durability().await.expect("durability");
    assert_eq!(durability.journal_mode, "wal");
    assert_eq!(durability.synchronous, 2, "synchronous = FULL");
    assert!(durability.fullfsync, "fullfsync on");
    assert!(durability.checkpoint_fullfsync, "checkpoint_fullfsync on");
}

#[tokio::test]
async fn a_save_never_forced_before_the_kill_leaves_no_row_and_the_forced_save_stands() {
    let run = kill_child("unforced", "UnforcedSave");
    let path = run.log_path();
    assert_eq!(
        count_events_of_request(&path, &first_request()).await,
        1,
        "the queued receipt was forced before the kill"
    );
    assert_eq!(
        count_events_of_request(&path, &second_request()).await,
        0,
        "the receipt handed to the writer and never forced is gone"
    );
    let (rig, session) = run.reopen().await;
    assert!(
        rig.writer
            .receipt(&session.key, first_request().as_str())
            .await
            .expect("receipt")
            .is_some()
    );
    assert_eq!(
        rig.writer
            .receipt(&session.key, second_request().as_str())
            .await
            .expect("receipt"),
        None
    );
}
