# UW-22 • SQLx keeps transaction depth after SQLite runs out of space

SQLx SQLite 0.9.0 can reject every later save on the writer connection after SQLite has rolled back a full-disk write. Freeing disk space alone did not restore recording in the two-session test. The first attempt reported Full, then repeated attempts reported Unavailable, including the attempt after the page cap was removed.

## Evidence and reproduction

In `sqlx-sqlite-0.9.0/src/connection/worker.rs`, the rollback handler at lines 291–298 decrements transaction depth only after SQLite accepts its rollback. SQLite can already have rolled back on error 13. The begin handler at lines 213–222 rejects a custom begin statement when that depth remains positive. The transaction-state note on `sqlx-core-0.9.0/src/connection.rs` describes automatic rollbacks.

Run the [isolated SQLx check](../../crates/switchboard-session-log/src/writer_connection_test.rs) and the real log recovery test with the repository runner.

```sh
cargo gc nextest run -j 2 -p switchboard-session-log --lib writer_connection::tests
cargo gc nextest run -j 2 -p switchboard-session-events --lib five_minutes_of_file_trouble_keep_every_sessions_answers_in_order
```

The isolated check uses an in-memory two-page database. It forces a large insert, drops the transaction and synchronizes with the worker. SQLx reports a transaction and refuses a new immediate transaction. SQLite accepts the same statement directly. The store test repeats a capped save, lifts the cap and checks the original history, durability, event ID and contents.

## Workaround and retirement

After a full-disk failure, [the store](../../crates/switchboard-session-log/src/session_log_store.rs) waits for the queued rollback before checking SQLx's depth. If depth remains nonzero, [the connection owner](../../crates/switchboard-session-log/src/writer_connection.rs) closes that connection first, then opens the existing file with the same writer settings. The exclusive store borrow spans this operation. The new connection runs neither migrations nor startup repair. If reopening fails, the next access must reopen successfully before it can use the store. Test builds reapply the page cap.

Recheck when SQLx changes. If the isolated test fails because SQLx now accepts the second begin, remove the reconnect workaround in a candidate and run both file recovery tests plus the session log and events suites. Retire this entry only when those pass without it.
