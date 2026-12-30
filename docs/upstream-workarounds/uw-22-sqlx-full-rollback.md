# UW-22 • SQLx keeps transaction depth after SQLite runs out of space

SQLx SQLite 0.9.0 can reject every later save on the writer connection after SQLite has rolled back a full-disk write. Freeing disk space alone did not restore recording in the two-session test. The first attempt reported Full, then repeated attempts reported Unavailable, including the attempt after the page cap was removed.

## Evidence and reproduction

In `sqlx-sqlite-0.9.0/src/connection/worker.rs`, the rollback handler at lines 291–298 decrements transaction depth only after SQLite accepts its rollback. SQLite can already have rolled back on error 13. The begin handler at lines 213–222 rejects a custom begin statement when that depth remains positive. The transaction-state note on `sqlx-core-0.9.0/src/connection.rs` describes automatic rollbacks.

Run the [isolated SQLx and store checks](../../crates/switchboard-session-log/src/writer_connection_test.rs) and the two-session recovery test with the repository runner.

```sh
cargo gc nextest run -j 2 -p switchboard-session-log --lib writer_connection::tests
cargo gc nextest run -j 2 -p switchboard-session-events --lib five_minutes_of_file_trouble_keep_every_sessions_answers_in_order
```

The isolated check uses an in-memory two-page database. It forces a large insert, drops the transaction and synchronizes with the worker. SQLx reports a transaction and refuses a new immediate transaction. SQLite accepts the same statement directly.

The file-backed checks cap the page count during a group save, a body write, a history replacement and session creation. After lifting the cap, they check recovery through the same store. With recovery confined to group failures, a full disk during a body write or history replacement left the next group unable to begin with `InvalidSavePointStatement`.

## Workaround and retirement

[WriterConnection::get](../../crates/switchboard-session-log/src/writer_connection.rs#L26) lends the writer only between transactions. It reads SQLx's transaction depth once in the normal case. A nonzero depth can mean a dropped transaction still has a rollback queued. A ping waits for that rollback. If the depth clears, the store keeps the connection.

If depth remains nonzero, the connection owner closes the stale writer before reopening the existing file with the same settings. The exclusive store borrow spans this operation. The new connection runs neither migrations nor startup repair. If reopening fails, the next access must reopen successfully before it can use the store. Test builds reapply the page cap. The original operation returns its own error, and the next borrower sees any recovery error.

Recheck when SQLx changes. If the isolated test fails because SQLx now accepts the second begin, remove the reconnect workaround in a candidate and run all file recovery cases plus the session log and events suites. Retire this entry only when those pass without it.

## Other SQLite owners

The machine, operation and credentials stores check SQLx transaction depth between borrows. A stale connection is closed and replaced with an existing-file connection without migrations. The operation store installs the session row update hook again. Credentials must match the original file identity before and after reconnect. A failed reopen leaves the writer unavailable and the next borrow retries.

The state and policy mutation pools, UI preferences and Tokio object storage discard stuck writers on release. The standalone account profile store performs autocommit writes after its initial migration. It keeps the same connection.

Run nextest with the `full_disk` filter across these packages. The fixtures cap SQLite pages, force a write to exceed the cap, then retry through the same store and check database integrity. They model SQLite allocation failure, not physical filesystem exhaustion. Remove the guards only after both the upstream reproducer and all store recovery cases pass without them.
