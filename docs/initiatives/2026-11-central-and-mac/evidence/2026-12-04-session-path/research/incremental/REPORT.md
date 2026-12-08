# Incremental view engines against V1–V4 (research lane, 4 December 2026)

Evidence only; no design recommendation. Labels: OBSERVED, SOURCE, INFERRED, UNRESOLVED.
Scratch work (installed packages, fetched docs, raw logs): `/private/tmp/claude-501/research-2026-12-04/incremental/`.
Benchmark sources are copied beside this report in `bench/`; raw run logs in `results.jsonl` and `followup.jsonl`.

## Conclusions first

### Q1. What each engine takes, produces, where it runs, how it holds state, maturity, published numbers

| Engine | Input (change format) | Versions/timestamps needed | Runs where | State | Maturity | Published performance (and how measured) |
|---|---|---|---|---|---|---|
| **TanStack DB live queries** (`@tanstack/db` 1.0.0-rc.1.7, published 2026-12-02; engine `@tanstack/db-ivm` 1.0.0-rc.1.5) | Keyed rows through a sync API: `begin()`, `write({type: insert/update/delete, value})`, `commit()`, `markReady()`, `truncate()`. Partial updates merge over the row. The collection keeps the old row and makes the ±1 retraction itself. | No versions or frontiers at the API. Commits are FIFO. | TypeScript, in browser or Node/Bun, synchronous in `commit()` (OBSERVED probe) | In memory. The ordered/limit operator keeps the **whole** sorted input in an array (`TopKArray #sortedValues`, inserts/deletes O(n) by its own comment), plus a hash per row value for consolidation | 1.0 release candidate; 40+ packages in the repo (adapters for Electric, PowerSync, RxDB, SQLite persistence) | SOURCE `docs/overview.md:157-159`: "usually sub-millisecond" and "Updating one row in a sorted 100,000-item collection completes in ~0.7ms on an M1 Pro MacBook". No benchmark harness found in `packages/db` or `packages/db/tests` listings: advertised, method not published. |
| **d2ts** (`@electric-sql/d2ts` 0.1.8, last published 2026-01-30) | `sendData(version, MultiSet[[value, ±n]])` then `sendFrontier(version)`; a delete or update must retract the **exact old row** | Yes: a version per batch and a frontier to close it | TypeScript | In memory; optional SQLite-backed operator state for join, reduce, topK, orderBy and others (README "Using SQLite Backend") | README badge "status-alpha"; TanStack forked it and dropped multidimensional versions (`db-ivm/README.md`) | None found |
| **Rocicorp Zero** (`@rocicorp/zero` 1.12.0, published 2026-12-04, Apache-2.0) | Internal IVM changes: Add, Remove, Edit (new **and old** node), Child (`out/zql/src/ivm/change.js`). Server side fed from Postgres logical replication into a SQLite replica; a hidden `custom` upstream accepts a change stream (begin with `commitWatermark`, insert/update(key, new)/delete, commit with `watermark`, `reset-required`, acks) | Yes: watermarks per commit; CVR versions per client | Both: client (in-memory B-tree sources) and `zero-cache` server (SQLite replica) | `Take` keeps only a bound and a count, refilling from the sorted source (`take.js` header comment); sources are B-trees or SQLite | 1.x since June 2026 (third-party article); tests for zql/zero-cache removed from the public repo on 2026-09-30 (repo README, via search snippet) | SOURCE Zero 1.8 release notes: maintaining a `where…orderBy…limit(50)` query, "Measured on M5 Pro", 255 updates/s with the last result at row 50, 14,977 updates/s at row 100,000. Harness not public. |
| **Electric shapes** (sync service; `@electric-sql/client` 1.5.28) | Server reads Postgres logical replication, matches each change against each shape's WHERE, appends matching rows to the shape's on-disk log | Offsets (log positions) and a shape handle; `up-to-date`, `must-refetch` controls | Server (Elixir) + any HTTP client; the client materialises | Append-only log per shape on disk with a sparse offset index (DeepWiki lead; v1.1 blog named as source) | Production product | SOURCE `website/docs/sync/guides/shapes.md:479-481`: non-optimised WHERE: 1,400 changes/s at 10 shapes, 140 at 100; optimised WHERE: "~5,000 row changes per second no matter how many shapes". Not a view engine: no ORDER BY/LIMIT on a live shape (only on subset snapshots), single table. |
| **differential-dataflow** (Rust crate 0.26.1, 2026-11-22) | `(data, time, diff)`; `InputSession insert/remove/advance_to/flush`; removal names the record | Yes: logical times and frontiers | Rust (timely dataflow, multi-worker) | Arrangements (indexed traces) in memory, compacted | Long-lived research/production lineage (Materialize) | SOURCE README: example graph (10M nodes, 50M edges) single-update rounds "about 230 microseconds"; "some hundreds of microseconds per update"; batched 100,000 at a time "about five microseconds on average". One machine, the author's laptop. |
| **DBSP** (Rust crate `dbsp` 0.394.0, 2026-12-02; Feldera platform) | Z-sets with integer weights (+ insert, − delete); `circuit.step()` / `transaction()` | Steps, not timestamps | Rust library embeddable without the Feldera server (DeepWiki lead; crate README points to examples and tutorial). Feldera itself is a server | In-memory spines; optional persistent storage | VLDB 2023 paper; frequent releases | Feldera exposes step/processing latency metrics but publishes no per-change number on the page read (SOURCE docs.feldera.com/pipelines/latency) |
| **Turso materialized views** (Rust SQLite-compatible database, not SQLite) | SQL DML on base tables; view kept current in the same transaction | No | Embedded Rust database | View stored on disk | "experimental and must be enabled" (`docs/sql-reference/statements/create-materialized-view.mdx:10`) | None found. **Sort and Limit are rejected** by its DBSP compiler (`core/incremental/compiler.rs:1459-1463`, local checkout commit 120511cb9, 2026-10-11) |
| **SQLite itself** | No incremental views. Triggers can keep hand-defined summary tables. The session extension records changesets: INSERT (new row), DELETE (whole old row), UPDATE (primary key + old and new values of changed fields). FTS5 updates its index on every row write (external-content tables need triggers); each committed transaction writes a new segment b-tree, merged by `automerge` | n/a | In process | On disk / in memory | Mature | n/a. No maintained SQLite IVM extension found. |

Notable OBSERVED gotcha: a TanStack DB live query with no subscriber is collected after its default `gcTime` of 5,000 ms and then silently stops updating. My first 30-second runs read stale results (`correct: false` in round 1 of `results.jsonl`); adding a subscriber fixed it.

### Q2. Per view: who can maintain it, the cost, and the plain alternative

Measured facts used: 378 items per session typically, 10,206 max; items 0.3–0.8 KB, up to 235 KB; 47–363 changes/s on one open item; hundreds to a few thousand sessions.

**V1 (all items of one session in order; newest item rewritten many times a second).**
- Plain alternative: a keyed map plus an append-ordered array; a rewrite replaces one slot, O(1). (INFERRED; the V2 hand implementation does exactly this and measured in the microseconds.)
- TanStack DB / d2ts: fits. `orderBy(seq)` with no limit; each rewrite is a retraction plus an insertion in the sorted array (binary search plus `splice`, O(n) at n ≈ 10,206) and a structural hash of old and new row values (`db-ivm/dist/esm/operators/topKState.js:13-26`). Hash cost grows with row size; see the 235 KB sensitivity run below.
- Zero: fits on the client (Edit change), but only with Zero's server, which needs Postgres (below).
- Electric: a shape `WHERE session_id = X` streams each change; ordering is the client's job. Fits as transport, not as a view engine.
- differential-dataflow / DBSP: can express it; nothing in the sources shows a reason to bring a Rust dataflow runtime to one ordered list (INFERRED).
- Turso: a filter view fits; order is applied at read time (no ORDER BY in views).
- All of them treat the changed row (or changed column) as the unit of change. None models "append to this text". At 363 rewrites a second of an item that may reach 235 KB, each change carries and processes the whole value (INFERRED from the change formats above: TanStack `write({value})`, d2ts multiset values, Zero `update.new`, Electric changed columns, session-extension UPDATE values).

**V2 (newest N items of one session).**
- TanStack DB: fits; measured below. With a B-tree index on the order key it lazy-loads; without it the engine warns it may scan (OBSERVED warning text).
- d2ts / db-ivm: fits (`orderByWithFractionalIndex` with `limit`); measured below; holds all 10,206 rows in its sorted array, not just N.
- Zero: fits (`Take` with a bound, O(1) extra state).
- DBSP: fits (`topk_desc(k)` per key, `crates/dbsp/src/operator/group/topk.rs:42`).
- differential-dataflow: no top-k operator established in the sources read; it would be written with `reduce` per key, which sees the key's whole group (INFERRED, UNRESOLVED).
- Electric: does not fit as a live view (no LIMIT on live shapes).
- Turso: does not fit (LIMIT rejected).
- Plain alternatives measured below: a hand-kept tail of the array, and an indexed SQLite query run again.

**V3 (all sessions by last activity, status, filtered by project).**
- TanStack DB, d2ts, Zero, DBSP: fit (filter plus order). Measured below for TanStack and db-ivm.
- Electric: `project = X` is an optimised WHERE; ordering is client-side. Fits as transport.
- Turso: a filtered view fits; order applied on read (fits with a cost).
- If "status" were derived from items (for example "the newest item is a question to the person") rather than stored, every engine above would need a join or group-by over items; TanStack, Zero and DBSP document incremental joins/group-by (INFERRED; not measured).
- Plain alternatives measured below.

**V4 (text search across sessions, kept current).**
- No engine in this list has a text index inside its incremental operators. TanStack DB and Zero offer `like`/`ilike` as a filter: per change it evaluates the predicate on the changed row only (cheap), but the first evaluation scans every item of every session, and every item must be loaded into the engine. For 1,000 sessions × 378 items × 0.3–0.8 KB that is roughly 110–300 MB held in memory before indexes (INFERRED arithmetic from the measured sizes).
- Electric: LIKE/ILIKE supported; full-text operators (`@@`, `to_tsvector`…) explicitly unsupported (`shapes.md:224`). A shape definition is immutable, so each search term is a new shape with its own initial snapshot.
- DBSP / differential-dataflow / Turso: not established.
- Plain alternative: SQLite FTS5 (index kept current per row write) with the MATCH query run again, or a per-change check of the changed row against the active query to patch the result list (INFERRED).

### Q3. What these engines need from the sync layer underneath

- **TanStack DB** (SOURCE `packages/db/src/types.ts:446-511`, `collection/sync.ts:327-336`, `collection/state.ts:944-961`): transactions (begin, writes, commit) applied in FIFO order; an initial load then `markReady`; `truncate` (or a `snapshot: true` transaction) to replace everything after a reset. Inserting a key that exists with a **different** value throws `DuplicateKeySyncError`; an **equal** re-insert is accepted. So replays after a reconnect must be idempotent at row level or start from a truncate. No versions or exactly-once delivery are required by the engine itself.
- **d2ts** (OBSERVED `node_modules/@electric-sql/d2ts/dist/electric/index.js`): versions (it uses the Postgres LSN) and frontiers; for every update the **old row** (it rebuilds it from Electric's `old_value`, lines 108-121); and on `must-refetch` it throws: "incompatible with a D2 pipeline and unresolvable … remove all state and start the pipeline again" (lines 93-95).
- **Zero**: its server wants a Postgres upstream, or (hidden option) a change-source stream framed as begin(`commitWatermark`) … commit(`watermark`) with acks and `reset-required` (`out/zero-cache/src/services/change-source/protocol/current/*.d.ts`). Its CVRs and change log are stored in Postgres ("The Postgres database used to store CVRs", `zero-config.js:409-414`; change DB `:653-658`). Clients receive pokes from the server, not raw changes.
- **Electric**: a client reads an offset-ordered log; resumes with `handle` + `offset`; `up-to-date` marks a consistent point; `must-refetch` means discard and resync (`website/docs/sync/api/http.md:55-96`).
- **differential-dataflow**: `(data, time, diff)` with time advancement (`advance_to`, `flush`) and removals that name the removed record (README; DeepWiki lead for InputSession).
- **DBSP**: weighted Z-set changes per step; a delete must carry the row (or use an upsert/set input handle; upsert API not verified).

## Measurement (OBSERVED)

**Question, written before running:** is a general engine slower or faster than a hand-kept structure for V2 and V3 at this system's sizes, and by how much? "No difference that matters" was defined as: both stay under 1 ms per change at the 99th percentile.

**Setup.** Bun 1.4.4, Mac16,5, 16 cores, shared and busy (1-minute load average 7–38 during the main runs). Each run is its own process and runs one at a time. The content is made up (filler text with counters). Packages: `@tanstack/db` 1.0.0-rc.1.7, `@tanstack/db-ivm` 1.0.0-rc.1.5, `bun:sqlite` in memory. Per-change time is measured from handing over the change until the view is current: TanStack `commit()` (propagation into the live query and its subscriber is synchronous, as the probe showed), db-ivm `sendData` plus `graph.run()`, SQLite `UPDATE` plus running the view query again, and the hand-kept structure's update. Changes run in real time on a 5 ms timer. Every run checks its final view against the expected rows (`correct`). Memory is the heap and RSS growth from building and loading the view, taken after a forced GC. The input objects themselves exist before that and are not counted.
- V2: 10,206 items (300–800 B each); view = newest 20; newest item's text replaced 363 times a second for 30 s, a new item every 2 s (10,905 changes per run).
- V3: 2,000 sessions in 10 projects; view = one project sorted by last activity; 50 updates a second for 30 s to random sessions (1,500 changes per run, about 10% of them inside the filtered project). With only 1,500 samples, the p99 is the 15th-worst change and is noisy.
- Sensitivity (added): V2 with the newest item about 235 KB, replaced 363 times a second for 10 s. The new row is built before the timer starts.

**Results (ranges across runs; runs = separate processes).**

| view | impl | mode | runs | changes/run | median ms | p99 ms | worst ms | heap MB after load | RSS MB after load | correct |
|---|---|---|---|---|---|---|---|---|---|---|
| v2 | hand | n/a | 3 | 10905 | 0.0003–0.0004 | 0.005–0.008 | 0.07–3.41 | 0.7–0.7 | 0.9–1.3 | True/True/True |
| v2 | ivm | n/a | 3 | 10905 | 0.0103–0.0142 | 0.062–0.103 | 0.49–9.61 | 12.1–12.1 | 23.4–24.5 | True/True/True |
| v2 | sqlite | n/a | 3 | 10905 | 0.0164–0.0312 | 0.085–0.220 | 0.40–20.09 | 5.0–5.0 | 14.8–15.1 | True/True/True |
| v2 | tsdb | dev | 3 | 10905 | 0.0261–0.0326 | 0.140–0.238 | 1.70–2.41 | 15.8–15.8 | 46.5–48.0 | True/True/True |
| v2 | tsdb | dev-NO-SUBSCRIBER(invalid) | 1 | 10905 | 0.0144 | 0.211 | 15.05 | 24.9 | 41.7 | False |
| v2 | tsdb | production | 3 | 10905 | 0.0260–0.0629 | 0.138–0.904 | 1.12–8.13 | 14.8–14.8 | 45.8–48.0 | True/True/True |
| v2-235KB | hand | n/a | 3 | 3630 | 0.0001–0.0002 | 0.001–0.006 | 0.02–0.13 | - | - | True/True/True |
| v2-235KB | ivm | n/a | 3 | 3630 | 0.0142–0.0447 | 0.052–0.438 | 0.32–2.24 | - | - | True/True/True |
| v2-235KB | sqlite | n/a | 3 | 3630 | 0.0477–0.1438 | 0.267–1.278 | 0.60–13.77 | - | - | True/True/True |
| v2-235KB | tsdb | production | 3 | 3630 | 0.0408–0.1077 | 0.150–1.213 | 0.49–25.33 | - | - | True/True/True |
| v3 | hand | n/a | 3 | 1500 | 0.0053–0.0058 | 0.025–0.058 | 0.14–17.47 | 0.2–0.2 | 0.3–0.4 | True/True/True |
| v3 | ivm | n/a | 3 | 1500 | 0.0168–0.0185 | 0.121–0.150 | 0.45–48.30 | 0.5–0.6 | 2.3–4.7 | True/True/True |
| v3 | sqlite | n/a | 3 | 1500 | 0.1190–0.1263 | 0.229–0.492 | 0.40–29.07 | 0.2–0.2 | 1.4–1.5 | True/True/True |
| v3 | tsdb | dev | 3 | 1500 | 0.0494–0.0908 | 0.307–0.658 | 2.12–4.68 | 2.8–3.0 | 11.8–13.1 | True/True/True |
| v3 | tsdb | dev-NO-SUBSCRIBER(invalid) | 1 | 1500 | 0.0648 | 0.530 | 10.73 | 2.9 | 12.2 | False |
| v3 | tsdb | production | 3 | 1500 | 0.0751–0.1334 | 1.115–1.629 | 2.99–6.57 | 2.7–2.7 | 12.0–12.6 | True/True/True |

V3 recheck at lower load (1-minute load average 5–9), same code (`recheck.jsonl`): everything was about 2× slower than in the busier main runs. TanStack p99 was 1.79 / 2.03 ms in development mode and 1.79 / 1.82 / 1.18 ms in production. Hand-kept 0.105, db-ivm 0.370, SQLite 1.264 ms. My guess is macOS putting a lightly loaded, timer-paced process on efficiency cores or at lower clock (INFERRED; not verified).

**What the runs show, against the threshold written beforehand.**
- V2: every implementation stayed under 1 ms at p99 in every valid run (TanStack 0.14–0.90 ms, db-ivm 0.06–0.10, SQLite run again 0.09–0.22, hand-kept 0.005–0.008). By the prior definition, no difference that matters. Medians: hand-kept about 0.0004 ms; the three others 0.01–0.06 ms, roughly 25–200× the hand-kept structure but still far below a millisecond.
- V2 with a 235 KB newest item: p99 TanStack 0.15–1.21 ms (one of three runs above 1 ms), SQLite 0.27–1.28 ms (one of three above), db-ivm 0.05–0.44, hand-kept ≤ 0.006. Worst single change: TanStack 25 ms, SQLite 14 ms.
- V3: hand-kept (p99 0.03–0.11 ms) and db-ivm used directly (0.12–0.37 ms) stayed under 1 ms in every run. **TanStack DB live query exceeded 1 ms at p99 in 8 of 11 valid runs** (range 0.31–2.03 ms; medians 0.05–0.18 ms). The indexed SQLite query run again exceeded it in 1 of 4 runs (0.23–1.26 ms). By the prior definition, V3 shows a difference that matters for TanStack DB on this machine under this load. The engine underneath it (db-ivm) does not. The extra cost sits in the collection and live-query layer above the dataflow (INFERRED from the db-ivm vs TanStack comparison; I did not profile which part).
- Production mode (`NODE_ENV=production`, which turns off TanStack's development checks) made no consistent difference.
- Worst single changes of 3–48 ms appeared in every implementation, the hand-kept one included (17 ms). They follow machine load and GC, not the engine.
- Memory after load, V2: hand-kept 0.7 MB heap; SQLite 5 MB heap + 15 MB RSS (it copies the text); db-ivm 12 MB heap (the whole sorted array, hashes and fractional indexes); TanStack 15 MB heap, about 47 MB RSS. V3: hand-kept 0.2 MB, SQLite 0.2 MB heap / 1.4 MB RSS, db-ivm 0.5 MB, TanStack 2.7–3.0 MB heap / 12 MB RSS.
- Lines of code (non-blank, non-comment, both views per file, dense style; harness excluded): TanStack 27, db-ivm 33, SQLite 33, hand-kept 37. Dependency weight: the TanStack DB entry points used, minified for the browser, come to 0.27 MB (85 KB gzipped). The hand-kept and SQLite versions add none (SQLite is built into Bun).
- Expressiveness: every engine expressed both views. db-ivm used directly needs the caller to keep the old row so it can be retracted (`impl-ivm.ts`, `keyedPipeline`). TanStack needs a B-tree index on the order key for lazy loading (it warns otherwise) and needs a live subscriber (see the gcTime gotcha).
- Invalid data kept for the record: round 1 TanStack rows in `results.jsonl` (no subscriber; the view stopped updating after 5 s; `correct: false`). They are excluded from every number above.

## Summary table (engines by view)

| Engine | V1 ordered items, hot newest | V2 newest N | V3 sessions by activity, filtered | V4 text search kept current |
|---|---|---|---|---|
| TanStack DB live query | fits with a cost: O(n) splice and a structural hash per rewrite, whole row per change (topKArray.js, topKState.js); not measured | fits, p99 under 1 ms at 10,206 items (OBSERVED); 1 of 3 runs over 1 ms with a 235 KB item | fits with a cost: p99 over 1 ms in 8 of 11 runs at 2,000 sessions (OBSERVED) | fits with a cost: `ilike` filter only, no text index, every item in memory (INFERRED from docs) |
| d2ts / db-ivm used directly | fits with a cost: same operators; the caller must keep old rows | fits, p99 under 0.5 ms (OBSERVED) | fits, p99 under 0.4 ms (OBSERVED) | not established (filter only, no text operator found) |
| Rocicorp Zero | fits with a cost: needs zero-cache with Postgres for CVRs and the change log (zero-config.js:409-414, 653-658) | fits: `Take` keeps a bound only (take.js); vendor numbers only (Zero 1.8 notes) | fits with the same server cost | fits with a cost: ILIKE only, no full-text (zql.mdx:221) |
| Electric shapes | fits as transport only; the client materialises (http.md:55-60) | does not fit: no LIMIT on live shapes (http.md:237-257 subset only) | fits as transport: equality WHERE is optimised (shapes.md:490); ordering on the client | does not fit: full-text operators unsupported (shapes.md:224); a new shape per term |
| differential-dataflow (Rust) | fits with a cost: Rust runtime, times and frontiers (README) | not established: no top-k operator found | fits with a cost (INFERRED) | not established |
| DBSP crate (Rust) | fits with a cost: Rust, Z-set weights | fits: `topk_desc` per key (topk.rs:42) | fits (INFERRED) | not established |
| Turso materialized views | fits with a cost: filter view, order on read; experimental | does not fit: Limit/Sort rejected (compiler.rs:1459-1463) | fits with a cost: filter view, order on read | not established |
| SQLite (trigger tables, session changesets, FTS5) | plain alternative: query run again or a hand-kept structure; changesets are change capture, not views (sessionintro) | plain alternative measured: p99 under 0.25 ms (OBSERVED) | plain alternative measured: p99 0.23–1.26 ms (OBSERVED) | fits with a cost: FTS5 index kept current per write; results need MATCH again or a per-change check (fts5.html §4.4.3, §6.1) |
| Hand-kept TypeScript structure | fits: O(1) slot replace (INFERRED from the V2 code) | fits, p99 under 0.01 ms (OBSERVED) | fits, p99 under 0.11 ms (OBSERVED) | n/a |

## Evidence index

| Claim | Label | Anchor |
|---|---|---|
| TanStack live queries use d2ts; "~0.7ms" for one row in a sorted 100,000-item collection, M1 Pro | SOURCE | https://github.com/TanStack/db/blob/main/docs/overview.md lines 157-159: "Updating one row in a sorted 100,000-item collection completes in ~0.7ms on an M1 Pro MacBook" |
| db-ivm is a fork of d2ts without multidimensional versions | SOURCE | `@tanstack/db-ivm` README: "forked from @electric-sql/d2ts, but simplified and without the complexities of multi-dimensional versioning" |
| TopK holds the whole sorted input; O(n) insert/delete | OBSERVED | `node_modules/@tanstack/db-ivm/dist/esm/operators/topKArray.js:18-22,64-79` |
| A live query with no subscriber is collected after 5 s | SOURCE + OBSERVED | `@tanstack/db/skills/db-core/live-queries/SKILL.md`: "Live query collections default to `gcTime: 5_000`"; run 1 `correct:false`, fixed by subscribing |
| Sync API, FIFO commits, duplicate-insert rule | OBSERVED | `@tanstack/db/src/types.ts:446-511`, `src/collection/sync.ts:327-336`, `src/collection/state.ts:944-961` |
| Propagation is synchronous in `commit()` | OBSERVED | probe: subscriber fired before `commit()` returned (`fired=1` immediately after) |
| d2ts needs versions, frontiers, old rows; must-refetch is unrecoverable | OBSERVED | `node_modules/@electric-sql/d2ts/dist/electric/index.js:49-63, 93-95, 108-121` |
| d2ts is alpha; SQLite-backed operators | SOURCE | d2ts README line 21 "status-alpha"; lines 987-999 |
| Zero change format Add/Remove/Edit(old)/Child | OBSERVED | `@rocicorp/zero@1.12.0 out/zql/src/ivm/change.js` |
| Zero Take keeps a bound | OBSERVED | `out/zql/src/ivm/take.js:8-18` (header comment) |
| Zero custom upstream (hidden), Postgres for CVR and change DB | OBSERVED | `out/zero-cache/src/config/zero-config.js:245-259, 409-414, 653-658`; protocol `out/zero-cache/src/services/change-source/protocol/current/{data,downstream,upstream}.d.ts` |
| Zero 1.8 limit() maintenance numbers | SOURCE | https://github.com/rocicorp/zero-docs/blob/main/contents/docs/release-notes/1.8.mdx lines 62-113: "Measured on M5 Pro" |
| Zero tests removed from public repo 2026-09-30 | SOURCE (search snippet of repo README, not opened) | https://github.com/rocicorp/mono |
| Electric throughput and optimised WHERE | SOURCE | https://github.com/electric-sql/electric/blob/main/website/docs/sync/guides/shapes.md lines 470-498 |
| Electric: single table, no FTS, LIKE/ILIKE supported | SOURCE | same file lines 54-55, 208, 224 |
| Electric offsets, live mode, must-refetch, subset ORDER BY/LIMIT | SOURCE | https://github.com/electric-sql/electric/blob/main/website/docs/sync/api/http.md lines 55-96, 119-160, 214-257 |
| differential-dataflow per-update and batched numbers | SOURCE | https://github.com/TimelyDataflow/differential-dataflow README lines 82-217: "we get our changes in about 230 microseconds"; "about five microseconds on average" |
| DBSP theory | SOURCE | arXiv 2203.16684 abstract: "a general algorithm for solving the incremental view maintenance problem for arbitrary DBSP programs" |
| DBSP top-k per key | OBSERVED | https://raw.githubusercontent.com/feldera/feldera/main/crates/dbsp/src/operator/group/topk.rs lines 20, 42 |
| DBSP embeddable without Feldera; Java SQL compiler separate | lead (DeepWiki), partly SOURCE | crate README links examples and a tutorial for direct use |
| Turso MV experimental; Sort/Limit rejected | OBSERVED | `~/code/opensource/turso` commit 120511cb9: `docs/sql-reference/statements/create-materialized-view.mdx:10`, `core/incremental/compiler.rs:1459-1463` |
| SQLite changeset contents | SOURCE | https://www.sqlite.org/sessionintro.html: UPDATE carries "The PRIMARY KEY values … The new values for each modified field … The original values for each modified field" |
| FTS5 external content needs triggers; new b-tree per transaction | SOURCE | https://www.sqlite.org/fts5.html §4.4.3 ("It is still the responsibility of the user to ensure that the contents of an external content FTS5 table are kept up to date"), §6.1 |

## Searches that found nothing
- TanStack DB benchmark harness for the 0.7 ms claim: listed `packages/db`, `packages/db/tests`, `packages/db-ivm` via the GitHub contents API; no bench files. GitHub code search requires authentication (401), so it was not used.
- "SQLite extension incremental view maintenance materialized view live query" (Tavily): only experimental, unnamed GitHub-topic entries, a 2023 Ask HN asking whether such a project exists, and Turso. No maintained extension.
- Published per-change latency for DBSP/Feldera: the latency docs page defines metrics but gives no numbers.

## Gaps (not established)
- V1 and V4 were not measured; their cells rest on code reading and arithmetic.
- Why TanStack's V3 p99 is several times db-ivm's: I did not profile the collection layer.
- The 2× slowdown at lower load (efficiency-core scheduling or clock) is a guess. The absolute numbers on this shared machine should be read as relative.
- Zero was not run; its fit rests on its source and docs, and the 1.8 numbers come from the vendor with no public harness.
- differential-dataflow top-k, and DBSP's upsert input API, were not verified in source.
- Whether DBSP can be embedded in practice (build size, compile time, `RootCircuit` threading) was not tried.
- Electric's on-disk log format details come from a DeepWiki answer, not read in source.
- Whether a TanStack DB collection can keep its data in SQLite (the `*-db-sqlite-persistence` packages) and still lazy-load windows was not read.

