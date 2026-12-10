//! V36, software half: every receipt, claim, queue change and body the command owner answers
//! from is forced by the log's one connection, which commits with WAL, `synchronous = FULL` and
//! `fullfsync` on. A real power cut on a sacrificial Mac stays unverified until it is run.

use switchboard_session_log::SessionLogStore;

use crate::child_runs::kill_child;

#[tokio::test]
async fn the_log_the_command_owner_answers_from_forces_every_commit() {
    let run = kill_child("queue", "ReceiptFlushed");
    let mut store = SessionLogStore::open(&run.folder.path().join("session-log.sqlite"))
        .await
        .expect("store");
    let durability = store.durability().await.expect("durability");
    assert_eq!(durability.journal_mode, "wal");
    assert_eq!(durability.synchronous, 2, "synchronous = FULL");
    assert!(durability.fullfsync, "fullfsync on");
    assert!(durability.checkpoint_fullfsync, "checkpoint_fullfsync on");
}
