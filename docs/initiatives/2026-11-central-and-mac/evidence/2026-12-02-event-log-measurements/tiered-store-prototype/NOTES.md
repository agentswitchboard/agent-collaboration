# x2 tiered store spike — notes

Throwaway prototype of the per-session append-only event log (hot SQLite + cold zstd segment files behind one read
interface). Numbers and pass/fail only; no session content is recorded here.

## Build and run

```sh
cd <this dir>
node reshape-to-events.mjs "$PWD"            # writes events/<kind>-<n>.jsonl (one file per session); prints counts only
CC=/usr/bin/clang CARGO_TARGET_DIR=$PWD/target cargo build --release
./target/release/tiered_store all events data        # checks 1-8 (check 9 runs inside 8)
./target/release/tiered_store 4 events data          # one check; also "1,2,3" etc.
TS_NO_SNAPSHOT=1 ./target/release/tiered_store 4 events data   # negative control for check 4 (must FAIL)
./target/release/tiered_store 7x events data         # one timed load; env toggles TS_FULL, TS_FULLFSYNC, TS_NO_FTS, TS_AUTOCKPT, TS_FTS_AUTOMERGE, TS_BUCKETS
./target/release/tiered_store fts-delete-probe       # can a contentless FTS5 row be deleted?
```

`CC=/usr/bin/clang` is needed because the shell's `CC` points at a Homebrew clang that is not installed.
Files: `src/lib.rs` (the store: append, seal, read_after, read_item, page, search, rebuild), `src/main.rs` (check driver),
`reshape-to-events.mjs` (copy of the input generator, edited to write one JSONL file per session).

## Input

90 sessions (Claude 32, Codex 18, Cursor 40), 34,061 events, 70,212,314 bytes of event JSON (70,246,375 as JSONL with
newlines). Largest session 10,206 events; largest single event 235,775 bytes. Every input event is `state: finished`;
turns are monotonic in seq; item ids are unique (one event per item).

Machine: Apple M4 Max, 64 GiB, internal APPLE SSD AP1024Z (APFS), volume 98% full (19 GiB free). Page cache warm (inputs
are read into memory first; check 7 runs a discarded warm-up load before each timed load). Load average was 12-20
during the runs because sibling spikes ran on the same machine: treat tail latencies (p99/max) as noisy upper bounds.
SQLite 3.54.1 (rusqlite 0.43 bundled), zstd crate 0.14 (libzstd 1.6.0), level 3.

## Results

| # | Check | Result | Key numbers |
|---|---|---|---|
| 1 | Round trip, hot then sealed | PASS | 34,061 events byte-identical before and after sealing (1,597 frames, 29,900 events cold) |
| 2 | Crash during seal (a)-(d) | PASS | 25 aborts per point, 25 sessions each, 100/100 verified, re-seal truncated all garbage |
| 3 | Crash during append | PASS | 50 SIGKILLs; seqs gap-free; items + FTS exactly match events present; integrity-check OK |
| 4 | Read while sealing | PASS | 0 gaps/repeats/errors in 253,531 reads, 20.9 M events checked; negative control FAILs as expected |
| 5 | Rebuild items + FTS | PASS | 34,061 item rows and 23,581 FTS rows identical; 40 queries over 20 words identical (3,045 hits) |
| 6 | Late correction | PASS for reads; 2 design defects | read_item new body, both events returned; superseded body still searchable 7/7; original-turn stamp seals real newest turn 7/7 |
| 7 | Append cost | measured | NORMAL p50 91-97 µs / p99 4.4-5.3 ms; FULL p50 132-141 µs / p99 8.0-8.1 ms; FULL+fullfsync p50 5.1 ms; FTS insert = most of the non-fsync cost |
| 8 | Size on disk | measured | raw 70.2 MB; hot 113.7 MB (1.62x); sealed 44.8 MB SQLite + 16.2 MB segments = 60.9 MB (0.87x); body-copy 193.0 MB |
| 9 | Read latency | measured | page(50) hot p50 56 µs vs cold 458-546 µs; read_after spanning p50 535-665 µs vs hot 139-144 µs |

### 1. Round trip
PASS. 34,061 appends; `read_after(0)` in chunks of 1,000 returned every event byte-identical and in order (34,061).
Sealed everything except each session's newest turn: 1,597 frames, 29,900 events moved cold, 4,161 left hot; the same
read returned the same 34,061 events byte-identical. Tier check (segments chained by frame_no / seq / file offset, no
event in both tiers, hot contiguous after cold) passed for all 90 sessions.

### 2. Crash during seal
PASS at all four points. Each point: 25 child processes, each on a different session, `std::process::abort()` at the
point; parent reopens, verifies every seq 1..last via `read_after` (chunks of 333, so reads cross the boundary),
tier check, then seals again normally and re-verifies.

| Point | Aborted runs | Sessions | Verified | Unindexed bytes in file after crash | Truncated by next seal |
|---|---|---|---|---|---|
| (a) part of frame written | 25 | 25 | 25 | 64,924 | 64,924 |
| (b) whole frame, before fsync | 25 | 25 | 25 | 393,596 | 393,596 |
| (c) after fsync, before commit | 25 | 25 | 25 | 152,167 | 152,167 |
| (d) after commit | 25 | 25 | 25 | 0 | 0 |

Final verify of all 90 sessions after the 100 crashes: PASS (117 segments).
Process abort keeps written bytes in the page cache, so (a)-(c) leave real garbage tails; power loss was not simulated.

### 3. Crash during append (SIGKILL)
PASS. 50 SIGKILLs at random times (30-430 ms after start) while a child appends every session from `last_seq+1`;
all 50 kills landed after progress (events present at kill: p50 15,419 and 15,983 of 34,061 in two runs); one load ran to completion and the
DB was restarted. After every kill: every seq 1..last readable and byte-identical, no gaps; `items` rows equal the rows
recomputed from the events present (place, turn, kind, state, latest_seq); `fts_map` seqs equal the finished
user/reply/tool events present; every `fts_map` rowid exists in `fts` and vice versa; FTS5 `integrity-check` passes.
801,072 and 866,977 event verifications in the two runs (checks 1-3 were rerun on the final binary with identical results).

### 4. Read while sealing
PASS, two variants, two reader threads each doing repeated full scans `read_after(cursor, random 1..300)`, checking
seq = cursor+1 and byte identity, plus a final scan after the sealer finished:
- seal + 2 readers: 114,279 reads, 10,014,630 events checked, 27,485 full scans, 1,597 frames sealed during reads, 0 errors.
- seal + concurrent appender (sessions half-loaded) + 2 readers: 139,252 reads, 10,910,168 events checked, 1,597 frames, 0 errors.
Negative control (`TS_NO_SNAPSHOT=1`: cold query and hot query in separate implicit snapshots): FAIL in both variants,
e.g. "expected seq 18 got 168" — readers skip whole frames sealed between the two queries. So the check can fail, and
the design only works if `read_after` runs both tier queries inside one read transaction.

### 5. Rebuild
PASS. On the sealed store (1,597 frames + hot tails): dropped `items`, `fts`, `fts_map`, rebuilt from `read_after`
over both tiers in 1.6 s. 34,061 item rows identical; 23,581 `fts_map` (session, seq) pairs identical; 20 words sampled
from the FTS vocabulary (5+ letters, in 2-2,000 docs; not printed), 2 queries each with rotating column filters
(none, user_text, reply_text, tool_text, user+reply) = 40 queries, 3,045 hits, identical before and after;
integrity-check passes. FTS rowids are renumbered by the rebuild (compared through (session, seq)).

### 6. Late correction
Reads PASS in both variants (7 sessions each; corrected item's earlier event was in a cold frame):
`read_item` returns the new body, `read_after` returns both events (old at its seq, new at the end), item place
unchanged, new body searchable; after a re-seal everything still verifies.
Two design problems found (see edge cases 2 and 3):
- 7 of 7: the superseded body is still a search hit (stale FTS entry), because the FTS table is contentless.
- Variant "correction carries the item's original turn": 7 of 7 re-seals sealed the real newest turn.
  Variant "correction carries the current turn": 0 of 7.

### 7. Cost of one append transaction (event + items upsert + FTS insert)
All 34,061 events replayed as fast as possible, single writer, WAL, one timed load after a warm-up load.

| synchronous | Sessions interleaved | p50 µs | p99 µs | max µs | mean µs | total s |
|---|---|---|---|---|---|---|
| NORMAL | 1 (session after session) | 96.5 | 5,324 | 154,413 | 389 | 13.3 |
| NORMAL | 10 round-robin | 91.2 | 4,357 | 1,143,894 | 385 | 13.1 |
| FULL | 1 | 140.8 | 8,101 | 4,078,848 | 860 | 29.3 |
| FULL | 10 round-robin | 132.2 | 7,994 | 2,014,921 | 624 | 21.3 |
| FULL + `PRAGMA fullfsync=ON` (F_FULLFSYNC, truly durable on macOS) | 1 | 5,122.9 | 25,410 | 353,967 | 6,176 | 210.4 |

The plain `FULL` rows use `fsync()`, which on macOS does not flush the drive cache; only the last row is durable
against power loss on this machine, and it costs ~5 ms per append (every append > 1 ms).

Attribution runs (NORMAL, sequential, single load each; machine load lower):

| Variant | p50 µs | p90 µs | p99 µs | appends > 1 ms |
|---|---|---|---|---|
| as designed | 79-83 | 189-205 | 2,133-2,517 | 684-727 |
| without the FTS insert (attribution only) | 37 | 57 | 129-136 | 230-259 |
| wal_autocheckpoint off | 86 | 198 | 2,770 | 527 |
| wal_autocheckpoint off, no FTS | 45 | 73 | 153 | 139 |
| FTS automerge=0 / 16 | 83 / 83 | 201 / 202 | 2,234 / 2,353 | 646 / 665 |

By event size (as designed): <4 KiB n=29,805 p50 75 / p99 1,910 µs; 4-32 KiB n=4,088 p50 176 / p99 3,410;
>=32 KiB n=168 p50 563 / p99 9,460. Without FTS: 35/129, 54/133, 101/2,787.
So the FTS insert in the append transaction doubles p50 and raises p99 about 15x even for small events; changing FTS5
automerge does not move it; WAL checkpoints are not the cause.

### 8. Size on disk (after `wal_checkpoint(TRUNCATE)` + `VACUUM`)

| State | SQLite bytes | Segment bytes | Total | vs raw 70,212,314 |
|---|---|---|---|---|
| (i) hot only | 113,733,632 | - | 113,733,632 | 1.62x |
| (ii) sealed all but newest turn (frame = one turn) | 44,777,472 | 16,168,192 (72 files) | 60,945,664 | 0.87x |
| (ii-b) same, frame = whole turns up to >=256 KiB raw | 44,662,784 | 13,941,280 | 58,604,064 | 0.83x |
| (iii) hot, `items` also stores latest body | 193,015,808 | - | 193,015,808 | 2.75x |

Same runs without the FTS table (attribution only): (i) 87,789,568; (ii) SQLite 18,833,408 + segments 16,168,192 =
35,001,600 (0.50x); (iii) 167,071,744. So the contentless FTS index is ~26 MB (37% of raw), stays in SQLite
uncompressed forever, and after sealing is larger than all cold segments together. After sealing, 4,161 events /
11,967,980 raw bytes (17% of raw) remain hot because they are in each session's newest turn; 18 of 90 sessions have
only one turn and are never sealed at all. Per-turn frames: raw size p50 10,250 B, p99 510,234 B, max 1,372,449 B.

### 9. Read latency (200 calls each)

| Call | Hot p50 / p99 µs | Cold p50 / p99 µs |
|---|---|---|
| `page(largest session, place 5,078, 50)` (10,206 items) | 55-56 / 92-133 | 458-546 / 557-9,515 |
| same, frames >=256 KiB | - | 484 / 642 |
| `read_after(boundary-251, 500)` largest session (250 cold + 13 hot = 263 returned) | 139-144 / 213-253 (all hot) | 535-630 / 741-1,474 |
| `read_after(boundary-251, 500)` session with the longest hot tail among sessions with >= 250 cold events (250 cold + 111 hot = 361 returned) | - | 665 / 1,007 |

No frame cache across calls: every cold call decompresses every frame it touches. Cold page is about 9x hot at p50.
A full 500-event span crossing the boundary could not be built: no session with >= 250 cold events keeps more than
111 hot events after sealing (newest turn only), so the spanning reads returned 263 and 361 events.
A rerun gave hot page p50 57 / p99 109 µs, cold page 469 / 593 µs, spanning read_after 595 / 826 µs vs hot 141 / 242 µs.

## Failures and reproductions

1. Late correction stamped with the item's original turn makes the sealer seal the real newest turn.
   Repro: `./target/release/tiered_store 6 events data` → line `variant=correction-carries-original-turn ...
   sessions_where_reseal_sealed_the_real_newest_turn=7`. Smallest case: turns 1,2,3 (seq 1-30); item X in turn 1 is
   cold; append correction of X with `turn: 1` at seq 31. "Newest turn" read as the turn of the latest event is now 1;
   the cutoff is the first hot event of turn 1 = seq 31, so seqs up to 30, including all of turn 3, are sealed. And
   "whole turns only" can no longer hold for turn 1: it is split across a cold frame and the hot tier.
   Reads stay correct (verified); the invariant "never the newest turn" is what breaks.
2. Superseded bodies stay searchable. Repro: same run → `stale_fts_hits_for_superseded_body=7`. A contentless FTS5
   table rejects DELETE (`fts-delete-probe`: "cannot DELETE from contentless fts5 table"); the 'delete' command needs
   the original column values, which for a cold event means decompressing its frame on the write path.
   `contentless_delete=1` (SQLite >= 3.43; works in bundled 3.54.1 per the probe) removes the row by rowid.
3. (Negative control, not a design failure) `read_after` without one snapshot across both tier queries skips events
   while the sealer runs: `TS_NO_SNAPSHOT=1 ./target/release/tiered_store 4 events data`.

## Choices I made

- `body` = the whole input event line verbatim (envelope + body), so byte identity is trivial; the store assigns
  seq = last_seq + 1 and the loader asserts it equals the input's seq.
- `item_id` = the event's `id`; events.kind = item kind; format_version 1; encoding 'json'; frames 'zstd3'.
- `place` = dense ordinal of the item's first event in its session (1, 2, 3...); a later event for the same item
  keeps the place and overwrites turn, kind, state, latest_seq.
- FTS: only finished `user_message` (user_text), `agent_message` (reply_text), `tool_call` (tool_text = name + raw
  input + output text). `agent_thought` is not indexed. FTS rowid comes from `fts_map` (INTEGER PRIMARY KEY,
  UNIQUE(session, seq)).
- "Newest turn" = the turn of the session's latest event (highest seq); the sealable range is every hot event with
  seq below the first hot event of that turn. One frame = one turn by default; variant (ii-b) packs whole turns until
  >= 256 KiB raw.
- Frame payload: length-prefixed binary records (seq, turn, format_version, kind, item_id, encoding, body), one
  zstd-3 frame, `raw_len` stored in `segments`. One segment file per session, `seg/<session>.seg`.
- Sealer: read the run in one snapshot, then truncate file to the last indexed end (`max frame_no`'s offset+len),
  write, `File::sync_all` (F_FULLFSYNC on macOS), then one BEGIN IMMEDIATE transaction: insert segment row, delete the
  events, check the delete count equals the run length. The sealer has its own connection and waits on the write lock
  (busy_timeout 30 s).
- Reads: `read_after`, `read_item`, `page` each run inside one deferred read transaction (one WAL snapshot);
  `search` is a single statement. `search` takes words ANDed, each quoted, with an optional `{cols} :` filter.
- `last_seq` = max(hot max seq, cold max last_seq).
- No frame cache, no prepared dictionary, no directory fsync.

## Edge cases the design does not answer

1. **Late corrections and turns.** Which turn does a correction carry? With the original turn, "whole turns only,
   never the newest turn" is undefined (the turn is split across tiers) and the "newest turn" rule chosen above seals
   the real newest turn (failure 1). Either corrections carry the current turn, or the seal boundary must be defined
   by seq (e.g. below the first seq of max(turn)), not by turn identity.
2. **Contentless FTS cannot forget.** Superseded item bodies remain search hits; `search` returns (session, seq) of
   a body that `read_item` no longer serves. Needs `contentless_delete=1`, or a filter joining hits to
   `items.latest_seq`, or acceptance that search is over history. Rebuild reproduces whatever the live path does, so
   both must agree.
3. **One snapshot across tiers is load-bearing.** `read_after` must read `segments` and `events` in one read
   transaction; without it readers skip whole frames (check 4 negative control). Reading the frame file outside SQLite
   is safe only because indexed frames are immutable and truncation never goes below the newest indexed end.
4. **"One writer" vs the sealer.** The sealer's commit (insert segment + delete events) is a second SQLite writer.
   It worked with busy_timeout, but the design should say whether the sealer runs on the writer's thread or contends
   for the lock. Two sealers on one session would truncate each other's frames: a per-session seal lock is implied.
5. **Single-turn sessions never seal.** 18 of 90 sessions had one turn; 17% of raw bytes stay hot after sealing.
   A long one-prompt agent run stays entirely in SQLite. A frame-size or age rule inside a turn is not allowed by
   "whole turns only".
6. **Unbounded frame size.** "Whole turns only" makes a frame as big as the turn: max 1.37 MB raw here; any cold
   `read_item` of one item in that turn decompresses the whole turn.
7. **The FTS index is the largest permanent cost.** ~26 MB for 70 MB raw, never shrinks, larger than all cold
   segments; and its insert is most of the append cost (p50 x2, p99 x15).
8. **Durability mismatch on macOS.** `synchronous=FULL` uses plain fsync unless `PRAGMA fullfsync=ON`, while Rust's
   `sync_all` uses F_FULLFSYNC, so the segment file is more durable than the SQLite commit. The order frame→fsync→
   commit is still safe (a lost commit leaves a garbage frame). Not answered: fsync of the segment directory when a
   segment file is first created; without it a power loss could keep the `segments` row while losing the file entry.
9. **Garbage frames persist** until that session is sealed again; a session that never seals again keeps an
   unindexed tail forever (harmless to reads, wastes bytes).
10. **What "body" is.** If `body` is only the item body (not the envelope), byte-identical round trip needs the
    envelope reconstructed from the columns; the design should say which bytes are "the event".
11. **Non-finished events.** The design says FTS on item-finished events only, but not what `items.state` and
    `latest_seq` do for in-progress events of the same item (input has only finished events).
12. **FTS rowids are not stable across rebuild.** Anything that stores an FTS rowid outside SQLite breaks on rebuild;
    (session, seq) is the stable key.

## Not covered

- Power loss / OS crash (only process abort and SIGKILL were tested), torn writes inside the indexed range,
  directory-entry durability.
- Non-finished (streaming) events, deltas, and items with many updates; inputs have exactly one finished event per
  item except the 14 synthetic corrections in check 6.
- Concurrent sealers, multiple processes writing, very long sessions (> 10k events), segment compaction or deletion.
- zstd dictionaries; frame caching for reads.
- Antigravity logs; Cursor transcripts have tool calls without outputs.
- Tail latencies on an idle machine (load average 12-20 throughout).
