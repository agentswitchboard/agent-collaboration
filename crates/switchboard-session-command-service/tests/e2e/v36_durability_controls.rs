//! V36, software half: every receipt, claim, queue change and body the command owner answers
//! from is forced by the log's one connection, which commits with WAL, `synchronous = FULL` and
//! `fullfsync` on. The killed child reads the settings of the very connection that committed
//! its confirmed save, right after that commit, and forces them beside the kill marker; the
//! check below fails when those settings do not force, and a control child whose writer stops
//! forcing before the save proves it does. A software kill cannot tell a forced commit from an
//! unforced one that reached the operating system, so the reopened file alone never decides
//! this; a real power cut on a sacrificial Mac stays unverified until it is run.

use switchboard_session_log::SessionLogStore;

use crate::child_runs::{KilledRun, first_request, kill_child, second_request};
use crate::support::command_rig::count_events_of_request;

/// What the connection committing a save reports when every commit and checkpoint is forced.
const FORCED: [&str; 4] = [
    "journal_mode=wal",
    "synchronous=2",
    "fullfsync=1",
    "checkpoint_fullfsync=1",
];

/// V36's check of one killed `durable` run: the save the owner answered from is in the file
/// after the kill, and the writer connection that committed it reported forcing right after
/// the commit. Each failure names what is missing.
async fn committed_save_was_forced(run: &KilledRun) -> Result<(), Vec<String>> {
    let mut missing = Vec::new();
    if count_events_of_request(&run.log_path(), &first_request()).await != 1 {
        missing.push("the answered receipt is not in the file".to_owned());
    }
    let after_commit = run.post_commit_durability();
    for setting in FORCED {
        if !after_commit.iter().any(|reported| reported == setting) {
            missing.push(format!("the committing connection lacked {setting}"));
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(missing)
    }
}

#[tokio::test]
async fn the_connection_that_committed_the_answered_save_was_forcing_it() {
    let run = kill_child("durable", "AfterCommittedSave");
    assert_eq!(
        run.post_commit_durability(),
        FORCED,
        "read on the writer connection right after its commit"
    );
    assert_eq!(committed_save_was_forced(&run).await, Ok(()));
    assert_eq!(
        run.writer_durability(),
        FORCED,
        "the same connection when the child opened it"
    );
    let (rig, session) = run.reopen().await;
    assert!(
        rig.writer
            .receipt(&session.key, first_request().as_str())
            .await
            .expect("receipt")
            .is_some(),
        "the committed receipt survived the kill"
    );
}

#[tokio::test]
async fn the_check_fails_when_the_committing_connection_stopped_forcing() {
    let run = KilledRun::kill_unforced("durable", "AfterCommittedSave");
    // The unforced commit completed and is in the file: a check that only reopens it passes.
    assert_eq!(
        count_events_of_request(&run.log_path(), &first_request()).await,
        1
    );
    let mut store = SessionLogStore::open(&run.log_path()).await.expect("store");
    let reopened = store.durability().await.expect("durability");
    assert_eq!(
        (reopened.synchronous, reopened.fullfsync),
        (2, true),
        "a new connection forces again, whatever the killed one did"
    );
    store.close().await.expect("the store closes");
    assert_eq!(
        run.writer_durability(),
        FORCED,
        "the settings when the child opened the connection hide the change"
    );
    assert_eq!(
        run.post_commit_durability(),
        [
            "journal_mode=wal",
            "synchronous=0",
            "fullfsync=0",
            "checkpoint_fullfsync=1"
        ]
    );
    assert_eq!(
        committed_save_was_forced(&run).await,
        Err(vec![
            "the committing connection lacked synchronous=2".to_owned(),
            "the committing connection lacked fullfsync=1".to_owned(),
        ]),
        "V36's check finds the completed commit that was never forced"
    );
}

#[tokio::test]
async fn a_save_handed_to_the_writer_but_never_run_before_the_kill_leaves_no_row() {
    let run = kill_child("pending", "PendingSave");
    let path = run.log_path();
    assert_eq!(
        count_events_of_request(&path, &first_request()).await,
        1,
        "the queued receipt was committed before the kill"
    );
    assert_eq!(
        count_events_of_request(&path, &second_request()).await,
        0,
        "the receipt handed to the writer and never run is gone"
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
