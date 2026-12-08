# X3: Turso engine (local, crate `turso`) vs SQLite for a per-session event log

Date: 2026-12-02. Machine: macOS (Darwin 25.5.0, Apple Silicon), APFS SSD. Throwaway code: `spike/` (0.8.4), `spike09/` (0.9 pre).
No sync/cloud feature enabled. Note: `turso` 0.8.4 has a non-optional dependency on `turso_sync_sdk_kit` (compiled in), but the `sync` cargo feature (hyper/network) was NOT enabled; nothing ever opened a network connection.

## Versions (observed)
- `turso = "=0.8.4"` (latest stable on crates.io 2026-12-02; newest pre-release `0.9.0-pre.8`, published 2026-12-02). Default features: `mimalloc`, `fts`.
- `rusqlite 0.37.0` (bundled `libsqlite3-sys 0.35.0`), `SELECT sqlite_version()` = 3.50.4. Turso reports `sqlite_version()` = 3.50.4 as well.
- rustc/cargo 1.98.1.
- Build: `CC=/usr/bin/clang CXX=/usr/bin/clang++ CARGO_TARGET_DIR=<work>/target cargo build --release` (the shell exports `CC=/opt/homebrew/opt/llvm/bin/clang`, which does not exist; zstd-sys, pulled in via turso_core -> tantivy, failed until CC was overridden).

## Data
`spike gen data/base.db 50000` (rusqlite): 50,000 events, 20 sessions, JSON bodies 224..30,645 B (mean 6,526 B; log-uniform 300 B..30 KiB target), 30,241 items rows, 12,587 message texts (82.6 MB of text, 50-word vocabulary + a rare token `zanzibarunique`), contentless FTS5. File 464 MB. Schema in `spike/src/common.rs` (`BASELINE_SCHEMA`).

Harness: `spike probe <db> <flags> <file.sql>` runs `;;`-separated SQL through Turso (flags: `mv` = `Builder::experimental_materialized_views(true)`, `im` = `Builder::experimental_index_method(true)`); `spike sqlprobe <db> <file.sql>` does the same through rusqlite. All SQL files used are in this directory (`q_*.sql`, `repro/*.sql`).

## 1. File compatibility — FAILS (silent corruption)
- Turso opens the rusqlite-created file without error and reads it correctly (counts, sums match: 50,000 events, 30,241 items, sum(length(body)) 326,324,576).
- The FTS5 virtual table is invisible: `SELECT count(*) FROM msg_fts` -> `Parse error: no such table: msg_fts` (row is in sqlite_schema).
- **Wrong result / corruption:** when the schema contains an FTS5 virtual table, Turso stops enforcing/maintaining the composite-PRIMARY-KEY autoindexes:
  - `INSERT INTO events ... VALUES ('sess-00', 1, ...)` (duplicate PK) succeeds; `SELECT count(*) ... WHERE session='sess-00' AND seq=1` -> 2.
  - Upsert fails: `INSERT INTO items ... ON CONFLICT(session,item_id) DO UPDATE ...` -> `Parse error: ON CONFLICT clause does not match any PRIMARY KEY or UNIQUE constraint`.
  - Turso `PRAGMA integrity_check` on the untouched copy reports `Page 3: never used`, `Page 5: never used`, ... (pages of the autoindexes and FTS5 shadow tables); SQLite says `ok` for the same file.
  - Reopened with rusqlite: `PRAGMA integrity_check` -> `wrong # of entries in index sqlite_autoindex_events_1` / `row 50001 missing from index sqlite_autoindex_events_1`; `SELECT count(*) FROM events` returns 50000 while `... NOT INDEXED` returns 50002; `REINDEX` -> `UNIQUE constraint failed: events.session, events.seq` (a real duplicate now exists).
  - Minimal repro (`repro/create_fts.sql`, `repro/turso_dup.sql`, `repro/check.sql`):
    ```
    -- rusqlite:
    PRAGMA journal_mode=WAL; CREATE TABLE t(a TEXT, b INTEGER, c TEXT, PRIMARY KEY(a, b)); INSERT INTO t VALUES ('x',1,'sqlite');
    CREATE VIRTUAL TABLE f USING fts5(c);
    -- turso 0.8.4 (no flags):
    INSERT INTO t VALUES ('x', 1, 'turso-dup');   -- succeeds (should be UNIQUE constraint failed)
    -- rusqlite: PRAGMA integrity_check -> 'wrong # of entries in index sqlite_autoindex_t_1', 'row 2 missing from index ...'
    ```
    Same sequence WITHOUT the fts5 line: Turso correctly raises `UNIQUE constraint failed: t.(a, b)` and the upsert works; SQLite integrity `ok`.
- Turso-written plain WAL file (no Turso-only features) reopened by rusqlite: integrity `ok` (CDC db, `data/cdc.db`).
- Files become unreadable by SQLite once a Turso-only feature is used:
  - materialized view: `malformed database schema (mv_items) - near "MATERIALIZED": syntax error`
  - FTS index: `malformed database schema (__turso_internal_fts_dir_msg_fts_key) - near "USING": syntax error`
  - MVCC journal mode: `file is not a database`

## 2. Full-text search — FTS5 fails; Turso FTS works with a flag
- `CREATE VIRTUAL TABLE m_fts5 USING fts5(text)` -> `Parse error: no such module: fts5` (with or without flags).
- `CREATE INDEX m_fts ON m USING fts (role, text)` without flag -> `Parse error: index method is an experimental feature. Enable with --experimental-index-method flag`. Works with `Builder::experimental_index_method(true)` (`fts` cargo feature is on by default).
- Query forms observed working: `fts_match(role, text, 'q')`, `(role, text) MATCH 'q'`, `fts_score(...)`, phrase `'"alpha bravo"'`. EXPLAIN QUERY PLAN: `QUERY INDEX METHOD fts`.
- One-column restriction: works with tantivy field syntax inside the query: `fts_match(role, text, 'text:assistant')` -> 0, `'role:assistant'` -> 6293, `'text:zanzibarunique'` -> 3907, `'role:zanzibarunique'` -> 0. Same counts as SQLite FTS5 `MATCH 'role:assistant'` etc. `fts_match(text, 'zanzibarunique')` (subset of indexed columns) also returned 3907.
- Correctness: counts equal SQLite FTS5 and `LIKE` ground truth (3907 / 6293 / 3352 phrase). Insert, UPDATE, DELETE reflected immediately in the index.
- Partial FTS index: `CREATE INDEX ... USING fts (body) WHERE kind='message'` -> `Parse error: custom index module do not support partial indices`.
- Size (12,587 docs, 82.6 MB text, 2 columns): SQLite FTS5 contentless shadow tables 16,568,320 B (dbstat). Turso FTS index: file delta 14,540,800 B (index built after bulk load); ~14.96 MB when built incrementally. Caveat: tiny vocabulary, so both are compressed far below real-text sizes.
- Time: SQLite load+FTS5 in one txn ~1.0 s. Turso bulk load 0.39 s + `CREATE INDEX USING fts` 0.57 s. Turso with the index present before loading, 100-row transactions: **20.0 s** (≈160 ms per 100-row commit) — incremental FTS maintenance is expensive per commit.

## 3. Materialized views — needs flag; latest-row-per-item NOT expressible correctly; serious bugs
Flag: `Builder::experimental_materialized_views(true)` (feature string `views`). Without it: `Parse error: CREATE MATERIALIZED VIEW is an experimental feature. Enable with --experimental-views flag`.
Attempts (`q_mv.sql`):
- window function `row_number() OVER (PARTITION BY session, item_id ORDER BY seq DESC)` -> `Parse error: Unsupported expression type: window functions are not yet supported`.
- SQLite bare-column max `SELECT session, item_id, max(seq), kind, body ... GROUP BY session, item_id` -> `Parse error: Column 'kind' must appear in the GROUP BY clause or be used in an aggregate function`.
- `NOT EXISTS` anti-join -> `Parse error: Cannot convert LogicalExpr to AST Expr: UnaryExpr { op: Not, expr: Exists ...`.
- Join to a subquery aggregate -> `Parse error: Join condition column 'session' not found in either input`.
- Accepted: `CREATE MATERIALIZED VIEW mv_max AS SELECT session, item_id, max(seq) AS latest_seq, count(*) AS n FROM events GROUP BY session, item_id` — this is the closest accepted form (key + latest seq, not the row). It stayed correct across inserts (incl. a second event for an existing item), rollback, and DELETE of the max row (recomputed to the previous max). A plain `CREATE VIEW v_latest AS SELECT e.* FROM events e JOIN mv_max m ON ... e.seq=m.latest_seq` gives the full latest row correctly.
- Accepted but WRONG: MV joining the base table to another MV (`mv_join`): after inserts it never updates. Repro `q_mv_c.sql`: after `INSERT ('s1',3,'c','i2')`, `mv_max` shows i2 -> 3 but `mv_join` still shows `('s1','i2',2,'b')`.
- **Panic** (process abort, exit 101): `repro/mv_panic.sql` — table + mv_max + mv_join + a *failed* `CREATE MATERIALIZED VIEW mv_join2 ... JOIN (subquery)` then `INSERT INTO events VALUES ('s1',2,'i1')` -> `panicked at turso_core-0.8.4/storage/btree.rs:8840:9: self.current_page >= 0`. Without the mv_join line: no panic.
- **Wrong result / broken transactions with an MV present** (`spike mvfail data/mvfail.db`, source `mv_fail` in `spike/src/main.rs`): events table + `mv_items` (max(seq) GROUP BY session,item_id); loop `BEGIN; INSERT INTO events ...; COMMIT` with the synthetic stream. Txn #121 (session sess-03 seq 6 item-5, body 551 B): `COMMIT` -> `Transaction error: cannot commit - no transaction is active` (is_autocommit() was false just before COMMIT). After the failure the same connection sees 122 rows, a new connection sees 121; reopened file has 121 (row lost, error was reported). From then on, in a new process, EVERY explicit `BEGIN; INSERT; COMMIT` fails the same way (any item group) while the same connection reads the uncommitted row and MV value; autocommit single INSERTs still succeed. Retry on the same connection fails with `UNIQUE constraint failed: events.(session, seq)` (the rolled-back row is still visible to it). With 100-byte bodies it first fails at txn #171. Without the MV, 3000 txns commit fine.

## 4. Change data capture — works, no builder flag (per-connection pragma)
- On: `PRAGMA capture_data_changes_conn('full')` (modes `off|id|before|after|full`, optional `,table`). Query state: `PRAGMA capture_data_changes_conn` -> `('full','turso_cdc','v2')`. Per connection, not persisted: a new process reports `off` and its writes are not captured.
- Creates `turso_cdc(change_id INTEGER PRIMARY KEY AUTOINCREMENT, change_time INTEGER, change_txn_id INTEGER, change_type INTEGER, table_name TEXT, id, "before" BLOB, "after" BLOB, updates BLOB)` and `turso_cdc_version` (v2).
- An insert into `events` produced: `change_id=1, change_time=1796220908 (unix seconds), change_type=1 (insert), table_name='events', id=<rowid>, before=NULL, after=<record blob>, change_txn_id=1`; then a COMMIT record `change_type=2, table_name NULL`. Upsert-update of items -> `change_type=0` with before+after; DELETE -> `change_type=-1` with before only. Decode: `bin_record_json_object(table_columns_json_array(table_name), after)` -> `{"session":"s1","seq":1,...,"body":"..."}`.
- `id` is the rowid, not the (session, seq) PK.
- "Changes after N": `SELECT ... FROM turso_cdc WHERE change_id > 3 ORDER BY change_id` returns ordered rows (AUTOINCREMENT). Rolled-back transaction left no CDC rows. File stays readable by SQLite (integrity ok).

## 5. BEGIN CONCURRENT / MVCC — available on stable, no builder flag, persistent pragma
- In WAL mode: `BEGIN CONCURRENT` -> `Transaction error: Concurrent transaction mode is only supported when MVCC is enabled`.
- `PRAGMA journal_mode = 'mvcc'` (also accepts `experimental_mvcc`) -> `mvcc`; persists in the file (reopen reports `mvcc`), creates `<db>-log`. SQLite then refuses the file: `file is not a database`. No Builder option was needed in 0.8.4.
- Kill test (`spike crashparent <engine> <db> 30`): child commits events (+items upsert) in a loop, printing each seq after COMMIT returns; parent reads 1..39 acks then SIGKILLs; 30 rounds; reopen, check each acked seq.
  - turso-mvcc (BEGIN CONCURRENT): acked 639, present 639, missing 0, 28 extra unacked rows, integrity ok.
  - turso WAL default: 639/639, 3 extra, ok. sqlite FULL: 639/639. sqlite NORMAL: 639/639.
  - Caveat: SIGKILL does not drop the OS page cache; this proves process-crash durability only, not power-loss durability.

## 6. Partial indexes / contentless / external content
- Partial B-tree index: works (`CREATE INDEX ev_msg ON events(session, item_id) WHERE kind='message'`, plan `SEARCH events USING COVERING INDEX ev_msg (session=?)`); partial UNIQUE index accepted.
- FTS5 contentless (`content=''`) / external content (`content='events'`): fail, `no such module: fts5`.
- Turso FTS index is always attached to a real table column (it is "external content" by construction); no contentless mode, no partial FTS (`custom index module do not support partial indices`).

## 7. Write cost (single writer; txn = insert one event + upsert its items row; 200 warm-up then 3000 timed; bodies 300 B..30 KiB; fresh DB)
Turso default `PRAGMA synchronous` = 2 (FULL). SQLite WAL. Run-to-run variance on this machine was large (other work on the box); three runs each:

| engine | p50 us | p99 us | max us | tx/s |
|---|---|---|---|---|
| SQLite WAL sync=NORMAL | 25 / 33 / 23 | 122 / 1469 / 93 | 13473 / 65706 / 54759 | 17324 / 7796 / 9386 |
| SQLite WAL sync=FULL | 52 / 77 / 50 | 141 / 4184 / 165 | 28268 / 21010 / 66288 | 12323 / 2904 / 7395 |
| Turso WAL default (FULL) | 85 / 83 / 94 | 3073 / 6460 / 3103 | 30730 / 116796 / 16075 | 3055 / 1784 / 3202 |
| Turso MVCC (BEGIN CONCURRENT, 1 writer) | 63 / 61 / 66 | 2094 / 8263 / 1731 | 153380 / 506444 / 49354 | 5075 / 1155 / 5684 |
| Turso + MV replacing items | NOT MEASURABLE: run aborts at txn #121 with `cannot commit - no transaction is active` (item 3); retries on fresh connections fail identically. |

(a 4th SQLite-FULL/Turso run hit a slow-disk period: SQLite FULL 1138 tx/s p99 2594, Turso 533 tx/s p99 43610.)
macOS: SQLite default `fullfsync=off` (plain fsync). Turso source has F_FULLFSYNC behind `PRAGMA fullfsync`; its default was not verified.

Ten concurrent tasks, each to its own session, 300 txns each (3000 total):
| engine | p50 wait us | p99 us | worst single wait us | total tx/s |
|---|---|---|---|---|
| SQLite NORMAL, one connection behind tokio Mutex | 508 | 32599 | 45977 | 4847 |
| SQLite FULL, one connection behind Mutex | 3368 / 3104 | 33315 / 14804 | 75450 / 43325 | 2027 / 2452 |
| Turso MVCC, connection per task, BEGIN CONCURRENT | 1776 / 270 | 16185 / 9383 | 663437 / 377052 | 1856 / 4346 (0 conflicts/retries) |
| Turso WAL, connection per task, plain BEGIN + retry | 99 | 136825 | 552397 | 1905 (10458 busy retries) |
All rows verified present (3000 events, 10 sessions).

## 8. Crashes / hangs / wrong results (most important first)
1. WRONG RESULT + CORRUPTION: Turso opening an SQLite file whose schema contains an FTS5 table silently stops enforcing composite PRIMARY KEY / maintaining its autoindex; duplicates are inserted and SQLite then sees index corruption. Repro in §1.
2. WRONG RESULT: with a materialized view, explicit transactions start failing at COMMIT (`cannot commit - no transaction is active`); the failing connection keeps reading the uncommitted (rolled-back) row and MV value; state persists across process restart. Repro: `spike mvfail` (§3).
3. WRONG RESULT: MV defined as join of base table with another MV is never updated after inserts (`q_mv_c.sql`).
4. PANIC: `btree.rs:8840 self.current_page >= 0` after a failed CREATE MATERIALIZED VIEW in a schema with an MV-on-MV join (`repro/mv_panic.sql`). Panic aborts the embedding process.
5. Turso `PRAGMA integrity_check` reports "Page N: never used" for valid SQLite autoindex/FTS5 pages (false report on an SQLite-valid file).
No hangs observed.

## 0.9.0-pre.8
Built `spike09/` with `turso = "=0.9.0-pre.8"` (same Builder API). Script: `run09.sh`. Only the bug repros + flags + two benchmarks were re-run.
- Bug 1 (fts5 in schema): FIXED as a refusal. Opening the file fails: `Error: Extension error: Virtual table module not found: fts5`. No write happened; SQLite integrity `ok`. (So 0.9 cannot open our baseline file at all while it has an FTS5 table.)
- Bug 2 (MV + explicit txn): `spike09 mvfail` -> `with_mv=true: 3000 txns committed OK`.
- Bug 3 (MV-on-MV join stale): FIXED; `mv_join` updates (i2 -> 3 'c', i1 -> 4 'd').
- Bug 4 (panic): no panic; `CREATE MATERIALIZED VIEW mv_join2 ... JOIN (SELECT session, max(seq) ... GROUP BY session)` is now ACCEPTED and returned correct rows after two further inserts. The per-(session,item_id) version of that MV (full latest row in one MV) was NOT tested on 0.9.
- Flags unchanged: fts5 `no such module: fts5`; `USING fts` needs `experimental_index_method`; `BEGIN CONCURRENT` needs `PRAGMA journal_mode='mvcc'`.
- Single writer, 3000 txns: Turso WAL default p50 103 us / p99 3436 / max 35210 / 2610 tx/s. Turso + MV (events insert only, `mv_items` replacing items): p50 176 us / p99 10073 / max 45232 / 1058 tx/s, all 3000 committed, MV verified equal to GROUP BY ground truth (1867/1867 groups).
- Not re-run on 0.9: FTS size/correctness, CDC, crash test, concurrency benchmark, file compat for plain files.

## Not covered
- Power-loss durability (only SIGKILL).
- Turso MV write cost (blocked by bug 2).
- FTS query latency comparison; FTS index size on realistic-vocabulary text.
- CDC overhead on write latency.
- Whether Turso's macOS default uses F_FULLFSYNC.
