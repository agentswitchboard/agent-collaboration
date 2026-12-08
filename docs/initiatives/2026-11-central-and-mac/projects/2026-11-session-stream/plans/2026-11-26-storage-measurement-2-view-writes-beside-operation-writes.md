# Measurement brief 2 · View writes beside the session store's own writes, in one database

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 21:22 EST.

**Why.** The owner decided tonight that a session's view is kept in a database (D17). His earlier records fix where: a Mac holds exactly four database files after the cut-over, one of them "provider sessions" (mac cut-over R24), so the view's tables go into the session store's existing database, not a fifth file. That database's writes today are ones a caller waits for: an operation is admitted and marked "may have been sent" before the agent is asked (`switchboard-session-store/src/provider_operation_store.rs`: one connection, WAL, synchronous FULL, busy timeout 1 second). Your first measurement showed ten writer connections on one database produced a wait of 2 seconds. I need to know what the view's writes do to the writes a caller waits for, before I draw the tables for the owner.

**Role and rules.** As the first measurement: one uncommitted example file in `crates/switchboard-session-store/examples/`, run with `cargo run -p switchboard-session-store --example … --release` through the signing runner, in your worktree's own `target`; no new dependency; nothing committed; the file removed afterwards with a copy kept beside the results; data under `tmp/2026-11-26-storage-measurement-2/`, removed when you are done except the results; no Router; no real session data; no Python. New branch not needed: stay on `feat/session-item-types` or switch to `origin/main`, your choice, tracked files untouched.

## The two kinds of write

- **Awaited writes**, shaped like the store's own: a table with the columns of `provider_operations` (read the migration `202609200001_provider_operations.sql`); for each made-up turn: insert one row (admit), then update it (mark sent), then at the turn's end update it again (terminal). Each is its own committed transaction, and its latency is what a caller waits for. Same database settings as the store: WAL, synchronous FULL.
- **View writes**, as in your first measurement's SQLite shape with 100 ms batches: the same made-up hour of work per session (185 updates per turn), each batch one transaction of upserts.

Ten sessions at once, one hour of made-up work each, real-time waits removed as before.

## The arrangements

1. **Baseline:** awaited writes only, one connection.
2. **One connection, one lane:** awaited writes and view batches go through the same single connection, in arrival order.
3. **One connection, awaited first:** as 2, but when both are waiting the awaited write goes first, and a view batch is never more than one transaction.
4. **Two connections:** awaited writes on one connection, all view batches on a second, with busy timeouts of 1 second and of 5 seconds.
5. **Two files:** awaited writes in one database file, the view in another (the arrangement the four-files rule forbids; measured so the cost of the rule is known).

## What to report, per arrangement

- Latency of an awaited write: median, 99th percentile, worst; and the count over 5 ms, over 50 ms and over 500 ms.
- Any awaited write that failed with "busy", with its count.
- View batch latency: median, 99th percentile, worst.
- Whether any automatic checkpoint coincided with the worst awaited writes, if you can tell; and the same with `wal_autocheckpoint` at its default and at 1,000 pages.
- Total wall time and the database's size at the end.

Say what is not measured: one run each unless you have time for three; a warm cache; a process kill is not part of this one.

## What you return

`tmp/2026-11-26-storage-measurement-2/results.md` with one table per question, the example file's copy, and one message to the Lead with the path and, for each arrangement, the awaited write's 99th percentile and worst.
