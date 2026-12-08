# x6 file arrangement spike — notes

Question: should the session event log live in the same SQLite file as the awaited `provider_operations` writes, or in its
own file? Throwaway code; numbers only, no session content recorded.

## Build and run

```sh
cd <this dir>
node reshape-to-events.mjs "$PWD"        # regenerates events/<kind>-<n>.jsonl; prints counts only
CC=/usr/bin/clang CARGO_TARGET_DIR=$PWD/target cargo build --release --offline
./run-rounds.sh                          # 8 configs x 3 interleaved rounds -> results.jsonl (one JSON line per run)
node summarize.mjs results.jsonl         # per-round and median tables below
# one run: ./target/release/file_arrangement <A|B|C|D> <full|ff> events <fresh data dir> <round>
```

Files: `src/main.rs` (whole harness), `run-rounds.sh` (round order, load average, fresh DB per run, deletes DB after
recording), `summarize.mjs`, `reshape-to-events.mjs` (copy from x2, unchanged).

## Input

Regenerated today: 91 sessions (Claude 32, Codex 19, Cursor 40), 37,073 events, 75,026,374 bytes JSONL. (x2 had 90 /
34,061: the generator samples current logs by size, so the set drifted.)

## Harness (what each number means)

- Event writer schema = x2's hot tier without FTS: `events(session, seq, ..., body)` PK(session, seq) + `items` upsert
  with `place = max(place)+1` and a unique `(session, place)` index. One `BEGIN IMMEDIATE` transaction per event.
  Event body stored = the full JSON line (events up to ~236 KB).
- Operations: `provider_operations(operation_id TEXT PRIMARY KEY, stage, admitted_at_ms, dispatched_at_ms, updated_at_ms)`.
  One prompt every 200 ms on a fixed schedule (late ticks fire immediately, none skipped): INSERT stage='admitted'
  (own `BEGIN IMMEDIATE` txn, awaited), then UPDATE stage='may_have_been_sent' (own txn, awaited). Every awaited write
  is one latency sample (2 per prompt).
- Every write goes through a writer thread's queue; the caller blocks on a reply channel. Latency = from enqueue to the
  writer's reply after `COMMIT` returned (includes queueing, lock waits, busy retries).
- Event pacing: 10 emitter threads; session i is assigned to slot i mod 10 (static, so identical across arrangements);
  each slot replays its sessions in order, sleeping a uniform 0-20 ms gap (SplitMix64, fixed seed per slot) before each
  event, and awaits each save before the next. Closed loop per slot.
  Caveat: slots are unbalanced (events per slot 11,387 / 5,223 / 9,843 / 2,417 / 1,513 / 1,497 / 1,562 / 1,304 / 1,316 /
  1,011), so all 10 are active only for roughly the first 15-25 s; most of the run has 2-3 active sessions. A run
  lasts 160-175 s at FULL and 275-320 s with fullfsync (sleep overshoot under load stretches the 10 ms mean gap).
- Arrangements: A = `sessions.db` + `operations.db`, one connection + writer thread each. B = one `shared.db`, one
  connection, one writer, single FIFO queue. C = same as B but operation writes are dequeued before any pending event
  save (an in-flight event save is not preempted). D = one `shared.db`, two connections each with its own writer
  thread, `busy_timeout` 5 s; a SQLITE_BUSY that escapes the timeout is counted and the write retried (latency includes
  the retry).
- All: `journal_mode=WAL`, `synchronous=FULL`, default `wal_autocheckpoint` (1000 pages). "ff" adds
  `PRAGMA fullfsync=ON` (F_FULLFSYNC; bundled sqlite3.c pager sync-flag setup: checkpoints then also use F_FULLFSYNC). Fresh DB per run, deleted
  after the run is recorded.
- Machine: Apple M4 Max, internal APPLE SSD (APFS), volume 93-94% full. SQLite 3.54.1 (rusqlite 0.43 bundled).
  Sibling agents ran on the same machine throughout; load average (1-min) recorded at the start and end of each run.

## Runs

Rounds 1 (A,B,C,D,A-ff,B-ff,C-ff,D-ff) and 2 (reversed) ran in full: 16 runs, 10:37-11:38. **Round 3: NOT RUN** (all 8
configurations) — round 1 alone took 31 minutes, so round 3 would have taken the spike to ~100 minutes against a
~60-minute budget. The driver was stopped as round 3's first run (A FULL) began; that partial run was discarded and its
DB deleted. "Median of rounds" below is therefore the median of 2 rounds (= their mean). Every run saved all 37,073
events; no write failed.

Load average (1-min) ranged 5.2-45.0 across runs; 4 of 16 runs started above 20 (A FULL r1, C FULL r1, D FULL r1,
C ff r1) and B ff r1 ended at 45. Not "above 20 for most runs", but sibling work came and went during runs, and the
FULL tails track load more than arrangement (e.g. C FULL p99 22.9 ms at load 38 vs 2.8 ms at load 5-8). Treat
p99/max as noisy; the ff differences are large enough to stand out of the noise, the FULL differences are not.

## Per-round results

| Config | Round | load1 start/end | ops p50 / p99 / max ms | ops >5 / >50 / >500 ms | event p50 / p99 / max ms | events saved | ops done (prompts) | BUSY | events wall s |
|---|---|---|---|---|---|---|---|---|---|
| A FULL | 1 | 20.64 / 10.2 | 0.1 / 4.8 / 103.4 | 15 / 1 / 0 | 0.2 / 4.0 / 127.4 | 37073 | 797 | 0 | 159 |
| A FULL | 2 | 13.77 / 21.48 | 0.1 / 15.9 / 85.0 | 95 / 3 / 0 | 0.2 / 19.9 / 142.1 | 37073 | 856 | 0 | 170.9 |
| B FULL | 1 | 10.2 / 37.65 | 0.1 / 23.9 / 104.4 | 84 / 7 / 0 | 0.2 / 13.0 / 180.9 | 37073 | 845 | 0 | 168.8 |
| B FULL | 2 | 7.94 / 13.77 | 0.1 / 5.9 / 18.2 | 19 / 0 / 0 | 0.2 / 4.7 / 57.6 | 37073 | 793 | 0 | 158.3 |
| C FULL | 1 | 37.65 / 30.09 | 0.1 / 22.9 / 102.0 | 105 / 6 / 0 | 0.2 / 26.2 / 116.0 | 37073 | 876 | 0 | 174.9 |
| C FULL | 2 | 5.22 / 7.94 | 0.1 / 2.8 / 34.4 | 7 / 0 / 0 | 0.1 / 3.7 / 118.2 | 37073 | 790 | 0 | 157.7 |
| D FULL | 1 | 30.09 / 24.77 | 0.1 / 20.8 / 128.8 | 72 / 6 / 0 | 0.2 / 17.8 / 232.4 | 37073 | 837 | 0 | 167.1 |
| D FULL | 2 | 8 / 5.22 | 0.1 / 4.4 / 245.3 | 10 / 2 / 0 | 0.2 / 4.0 / 209.1 | 37073 | 784 | 0 | 156.4 |
| A FULL+fullfsync | 1 | 24.77 / 6.3 | 7.9 / 20.1 / 42.9 | 2102 / 0 / 0 | 9.6 / 76.5 / 187.4 | 37073 | 1373 | 0 | 274.3 |
| A FULL+fullfsync | 2 | 9.73 / 8 | 7.9 / 33.2 / 138.1 | 2092 / 14 / 0 | 9.9 / 64.8 / 313.0 | 37073 | 1411 | 0 | 281.9 |
| B FULL+fullfsync | 1 | 6.3 / 44.96 | 13.5 / 132.3 / 1064.8 | 2732 / 272 / 5 | 14.2 / 92.3 / 1169.8 | 37073 | 1606 | 0 | 320.9 |
| B FULL+fullfsync | 2 | 13.64 / 9.73 | 10.0 / 105.8 / 1297.4 | 2283 / 226 / 4 | 10.6 / 82.5 / 1204.0 | 37073 | 1476 | 0 | 295 |
| C FULL+fullfsync | 1 | 44.96 / 15.78 | 8.2 / 48.9 / 143.7 | 2529 / 29 / 0 | 10.7 / 130.2 / 447.5 | 37073 | 1541 | 0 | 307.9 |
| C FULL+fullfsync | 2 | 19.25 / 13.64 | 8.5 / 30.7 / 120.1 | 2448 / 9 / 0 | 11.6 / 83.7 / 247.5 | 37073 | 1465 | 0 | 292.8 |
| D FULL+fullfsync | 1 | 15.78 / 8.71 | 5.6 / 480.9 / 15427.0 | 1786 / 135 / 28 | 10.1 / 227.7 / 757.7 | 37073 | 1535 | 7 | 306.7 |
| D FULL+fullfsync | 2 | 8.71 / 19.25 | 5.1 / 482.7 / 13937.4 | 1627 / 182 / 31 | 11.3 / 177.3 / 1389.7 | 37073 | 1551 | 7 | 310 |

## Median of rounds (2 rounds)

| Config | rounds | ops p50 / p99 / max ms | ops >5 / >50 / >500 (median) | any round >500 ms | event p50 / p99 / max ms | events saved | ops done | BUSY total |
|---|---|---|---|---|---|---|---|---|
| A FULL | 2 | 0.1 / 10.3 / 94.2 | 55 / 2 / 0 | no | 0.2 / 11.9 / 134.8 | 37073 | 826.5 | 0 |
| B FULL | 2 | 0.1 / 14.9 / 61.3 | 51.5 / 3.5 / 0 | no | 0.2 / 8.9 / 119.3 | 37073 | 819 | 0 |
| C FULL | 2 | 0.1 / 12.8 / 68.2 | 56 / 3 / 0 | no | 0.2 / 15.0 / 117.1 | 37073 | 833 | 0 |
| D FULL | 2 | 0.1 / 12.6 / 187.1 | 41 / 4 / 0 | no | 0.2 / 10.9 / 220.7 | 37073 | 810.5 | 0 |
| A FULL+fullfsync | 2 | 7.9 / 26.6 / 90.5 | 2097 / 7 / 0 | no | 9.8 / 70.6 / 250.2 | 37073 | 1392 | 0 |
| B FULL+fullfsync | 2 | 11.7 / 119.0 / 1181.1 | 2507.5 / 249 / 4.5 | yes | 12.4 / 87.4 / 1186.9 | 37073 | 1541 | 0 |
| C FULL+fullfsync | 2 | 8.3 / 39.8 / 131.9 | 2488.5 / 19 / 0 | no | 11.1 / 107.0 / 347.5 | 37073 | 1503 | 0 |
| D FULL+fullfsync | 2 | 5.3 / 481.8 / 14682.2 | 1706.5 / 158.5 / 29.5 | yes | 10.7 / 202.5 / 1073.7 | 37073 | 1543 | 14 |

`ops` = every awaited operations write (2 per prompt). BUSY = SQLITE_BUSY returned after the 5 s busy timeout
(arrangement D only; all 14 were on the operations connection; each was retried and the retry counted in latency).

## Deciding numbers applied (written before the run, unchanged)

"Acceptable for prompts" = median-of-rounds ops p99 < 10 ms AND no round with an ops write > 500 ms.

| Config | median ops p99 ms | any round > 500 ms | Acceptable? |
|---|---|---|---|
| A FULL | 10.3 | no | NO (just over; rounds 4.8 / 15.9) |
| B FULL | 14.9 | no | NO |
| C FULL | 12.8 | no | NO |
| D FULL | 12.6 | no | NO |
| A ff | 26.6 | no | NO |
| B ff | 119.0 | yes (5, 4 writes) | NO |
| C ff | 39.8 | no | NO |
| D ff | 481.8 | yes (28, 31 writes; max 15.4 s) | NO |

No configuration meets the bar. At FULL every arrangement sits around 10-15 ms median p99 with per-round values
2.8-23.9 ms that follow machine load. With fullfsync the bar is unreachable by any arrangement: a single F_FULLFSYNC
commit costs ~5-8 ms at p50, so p99 < 10 ms cannot happen on this machine whatever the file layout.

"A no worse than sharing" = A's median ops p99 within 25% of the best same-file arrangement's.

| Sync | A median ops p99 | best same-file | limit (+25%) | Verdict |
|---|---|---|---|---|
| FULL | 10.3 ms | D 12.6 ms | 15.8 ms | YES (A lower) |
| FULL+fullfsync | 26.6 ms | C 39.8 ms | 49.8 ms | YES (A 33% lower) |

## Observations

- D (two connections, one file) is the worst arrangement for prompts: with fullfsync the operations connection waits
  out the whole 5 s busy timeout 7 times per run and the worst write took 13.9-15.4 s (busy-handler starvation: the
  event connection keeps re-taking the write lock while the waiter sleeps). Also the worst event p99 (177-228 ms).
- B (one connection, FIFO) with fullfsync puts every prompt behind queued event saves: ops p99 106-132 ms, 4-5 writes
  over 500 ms per run (max ~1.3 s, matching the worst event save — a large event or checkpoint holds the queue).
- C (operations jump the queue) removes the >500 ms writes and cuts p99 to 31-49 ms; the remaining cost is waiting
  for the one in-flight event save plus its F_FULLFSYNC.
- A (own file) is best at fullfsync for both operations (p99 20-33 ms, max 43-138 ms) and events (p99 65-77 ms), but
  its operations p50 (7.9 ms) is not better than the same-file arrangements': F_FULLFSYNC flushes the whole drive cache,
  so two files on one SSD still share the flush; separate files remove lock/queue coupling, not device coupling.
- At FULL (plain fsync, which on macOS does not survive power loss) the four arrangements are within load noise of each
  other for both operations and events.

## Not covered

- Round 3 (all 8 configurations): NOT RUN, time budget.
- No FTS index (as specified); x2 showed FTS roughly doubles event-save p50 and raises p99 ~15x, which would lengthen
  the queue that B/C/D operations wait behind.
- No readers, no sealing/compaction running concurrently; no `wal_autocheckpoint` tuning; default 1000-page autocheckpoint.
- Emitter load is unbalanced across slots (see Harness), so sustained 10-session concurrency was not tested.
- C prioritises only at dequeue; it does not preempt an in-flight event transaction or split large events.
- D with a `BEGIN IMMEDIATE` retry/backoff policy other than SQLite's busy handler (e.g. app-level lock) was not tried.
- Power-loss behaviour not tested; only latency.
- Single machine, shared with other agents' work; no quiet-machine baseline.
