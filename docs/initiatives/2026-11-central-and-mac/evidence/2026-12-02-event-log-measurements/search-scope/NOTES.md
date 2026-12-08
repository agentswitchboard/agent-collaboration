# x5 search scope / timing spike: notes

A throwaway measurement on a copy of the x2 tiered-store prototype. It records only numbers and pass/fail, with no
session text and no sampled words. The search-index code is new, in `src/bin/x5.rs`. `src/lib.rs` and `src/main.rs`
are unchanged copies from x2. Everything is hot (no sealing).

## Commands

```sh
cd <this dir>
node reshape-to-events.mjs "$PWD"                    # regenerate events/<kind>-<n>.jsonl (unchanged copy of x2's generator)
node inspect-tool-shapes.mjs events                  # tool names + input key shapes per agent kind (counts only)
CC=/usr/bin/clang CARGO_TARGET_DIR=$PWD/target cargo build --release --bin x5
./target/release/x5 scope-stats events data          # indexed text bytes per scope
./run-matrix.sh > results-matrix.txt                 # Part 1 + Part 2: 3 interleaved runs per scope/timing, sizes on run 1
./target/release/x5 load events data <S0|S1|S2|S3|S3x2> <same|batch|idle|idle-turn> <run> [size]   # one timed load
./target/release/x5 crash events data S2 30          # T-batch crash check, 30 SIGKILLs
./target/release/x5 forget events data <scope> <step> <rounds>   # Part 3 (step 2 = every second message item; rounds = replacements per item)
```

All loads run at `synchronous=FULL` in WAL mode, with plain fsync and no `fullfsync`. Each load uses a single
writer and a fresh database, and replays sessions one after another as fast as possible. There is no warm-up load, and
the inputs are in memory. The timer covers the `BEGIN IMMEDIATE ... COMMIT` of the event transaction.

## Input

Regenerated from the current logs. **90 sessions** (Claude 32, Codex 18, Cursor 40), **34,649 events**,
**71,489,717 bytes** of event JSON (without newlines). This is close to x2's 34,061 events and 70.2 MB, because the
logs on disk changed. Tool calls: Claude 8,330, Codex 4,327, Cursor 6,278. Cursor tool calls have no `output`.

Machine: Apple M4 Max, APFS, SQLite **3.54.1** (bundled, rusqlite 0.43). **The load average was 12-44 throughout**
(mostly 23-36) because sibling work was running. Treat every p99 and max as noise-dominated: the S0 baseline p99
alone ranged from 120 to 7,087 µs across runs.

## S2 "what it was asked" fields (exact)

The string comes from `body.input.raw`. If `raw` is a string that parses as a JSON object, it is parsed first. If
`raw` is a string that is not JSON, it is used whole. If `raw` is an object, the values of these fields are joined
with a space, in this order: `command`, `cmd`, `file_path`, `notebook_path`, `path`, `paths`, `glob_pattern`,
`target_directory`, `pattern`, `glob`, `query`, `url`. String values are used as they are; for array values, only
the string elements are joined. The result is capped at 2,048 bytes on a UTF-8 boundary. The indexed text is
`tool_text = name + " " + asked`.

What this means per agent kind in this input:
- **Claude**: `Bash`/`Monitor` use `command`. `Read`/`Edit`/`Write` use `file_path`. `ToolSearch` uses `query`.
  `ReadMcpResourceTool` and others have no listed field, so only the name is indexed. Not indexed: `description`,
  `old_string`/`new_string`/`content`, Agent `prompt`, SendMessage `message`/`content`.
- **Codex**: `exec` (3,781 of 4,327 calls) has a plain non-JSON string as `raw`, which is the code-mode command/script,
  so the whole string is used, capped at 2 KiB. `wait`, `sleep` and `send_message` are JSON strings with none of the
  listed fields, so only the name is indexed (`message` and `target` are not indexed).
- **Cursor**: `Shell` uses `command`. `Read`/`StrReplace`/`Write`/`Delete` use `path`. `Grep` uses `path`, `pattern`
  and `glob`. `Glob` uses `glob_pattern` and `target_directory`. `WebFetch` uses `url`. `SearchConversations` uses
  `query`. Not indexed: `old_string`/`new_string`/`contents`, `description`, `todos`, `arguments` of
  MCP/dynamic tools, Task `prompt`.

S3 = S2 plus `" " + output.text`. **S3 is not byte-identical to what x2 indexed**, because x2 indexed the whole
uncapped `input.raw` JSON. The extra reference row S3x2 reproduces x2's extraction exactly. `agent_thought` is never
indexed. Only `state: finished` events are indexed, and every input event is finished.

Indexed text bytes: S1 8,339,370 (4,960 rows); S2 16,964,535 (23,895 rows); S3 54,338,212; S3x2 63,083,266.

## Part 1: what is indexed (T-same, FTS insert in the event transaction)

Index size is the SQLite file size minus S0's file size (89,649,152), measured after
`PRAGMA wal_checkpoint(TRUNCATE)`. It includes `fts_map`. The dbstat split is in brackets.

| Scope | Indexed rows | Index bytes (ckpt) | % of raw | after VACUUM | dbstat fts shadow / fts_map | Append p50 / p99 / max µs, run 1; run 2; run 3 |
|---|---|---|---|---|---|---|
| S0 none | 0 | 0 | 0 | 0 | - | 63 / 478 / 47,971; 72 / 7,087 / 1,483,742; 75 / 5,326 / 2,567,403 |
| S1 user + reply | 4,960 | 3,858,432 | 5.4% | 3,846,144 (5.4%) | 3,641,344 / 208,896 | 65 / 2,220 / 219,061; 68 / 931 / 40,676; 80 / 1,400 / 188,299 |
| S2 + tool name + asked | 23,895 | 9,732,096 | 13.6% | 9,662,464 (13.5%) | 8,749,056 / 974,848 | 103 / 1,195 / 76,930; 112 / 5,399 / 7,117,848; 115 / 6,791 / 3,398,699 |
| S3 + output.text | 23,895 | 23,527,424 | 32.9% | 23,433,216 (32.8%) | 22,536,192 / 974,848 | 114 / 2,328 / 240,416; 119 / 7,585 / 168,377; 120 / 2,732 / 205,743 |
| S3x2 (x2's exact extraction, 1 run) | 23,895 | 28,540,928 | 39.9% | 26,583,040 (37.2%) | 25,681,920 / 974,848 | 128 / 7,842 / 632,646 |

S3x2 after VACUUM (26.6 MB) reproduces x2's "~26 MB". The append p50 follows the number of indexed rows more than
the bytes of text: S1 to S2 adds about 40 µs, while S2 to S3 adds about 10 µs even though S3 has 3.2 times the text.

## Part 2: when it is indexed (event-transaction cost and search lag)

"Event tx" is the transaction that saves the event. "Batch tx" is the separate transaction that indexes the pending
rows and writes `search_progress`. Lag is measured per indexed event, from the commit of its event to the commit of
its batch. Lag in events is the number of events appended in between. T-same rows are the Part 1 runs.

| Scope | Timing | Event tx p50 / p99 / max µs (runs 1; 2; 3) | Batch tx p50 / p99 µs | Lag events p50 / p99 / max | Lag ms p50 / p99 / max |
|---|---|---|---|---|---|
| S1 | same | see Part 1 | - | 0 | 0 |
| S1 | batch | 76 / 3,489 / 7,803,925; 82 / 3,262 / 1,916,532; 84 / 4,265 / 95,906 | 824 / 24,776; 898 / 47,914; 915 / 120,235 | 133 / 831 / 981; 144 / 799 / 986; 157 / 708 / 910 | 21.6 / 107 / 7,861; 21.8 / 200 / 313; 24.1 / 175 / 249 |
| S1 | idle | 68 / 2,140 / 117,231; 78 / 2,924 / 65,968; 79 / 4,919 / 432,059 | one batch of 4,960 rows: 91,246; 119,867; 108,704 | 13,461 / 34,303 / 34,648 (all runs) | 1,381 / 6,489 / 6,534; 1,731 / 7,393 / 7,436; 2,357 / 12,842 / 12,879 |
| S2 | same | see Part 1 | - | 0 | 0 |
| S2 | batch | 77 / 7,609 / 601,646; 91 / 7,665 / 575,917; 84 / 4,185 / 575,595 | 595 / 96,059; 692 / 48,991; 646 / 38,213 | 41 / 114 / 140; 41 / 115 / 139; 42 / 115 / 139 | 5.0 / 112 / 383; 7.1 / 103 / 632; 6.1 / 96 / 648 |
| S2 | idle | 69 / 2,680 / 149,728; 78 / 1,011 / 112,052; 80 / 1,855 / 3,130,845 | one batch of 23,895 rows: 244,012; 694,519; 256,769 | 14,667 / 34,295 / 34,648 (all runs) | 2,816 / 6,828 / 6,879; 2,409 / 5,129 / 5,521; 2,229 / 10,734 / 10,834 |
| S3 | same | see Part 1 | - | 0 | 0 |
| S3 | batch | 84 / 7,820 / 330,761; 89 / 6,507 / 3,110,432; 76 / 1,063 / 50,428 | 1,520 / 117,681; 1,848 / 42,384; 1,497 / 23,226 | 40 / 114 / 140; 41 / 113 / 139; 43 / 115 / 140 | 7.8 / 128 / 393; 9.6 / 119 / 3,127; 6.4 / 37 / 309 |
| S3 | idle | 62 / 506 / 74,950; 88 / 4,346 / 889,148; 87 / 7,427 / 433,513 | one batch of 23,895 rows: 878,646; 962,865; 686,274 | 14,667 / 34,295 / 34,648 (all runs) | 2,343 / 4,626 / 4,705; 3,262 / 13,070 / 13,192; 9,033 / 16,463 / 16,500 |

Batches in T-batch: S1 107-110 batches (mostly triggered by the 100 ms timer, because only 1 in 7 events is indexed);
S2 and S3 374-430 batches of 64 rows (triggered by the 64-pending rule).

**T-idle in a replay with no pauses never fires until the end of input.** It produces one batch, and search trails
the entire load. The replay has no real gaps, so this result says nothing about live use. As an extra variant
(IdleAtTurn, one run, not in the brief), I assumed an idle gap of at least 500 ms before every new user turn, without
sleeping. That gave 1,493 batches, with batch rows p50 6 and max 478:

| Scope | Event tx p50 / p99 / max µs | Batch tx p50 / p99 µs | Lag events p50 / p99 / max | Lag ms p50 / p99 / max (wall time, excluding the imagined gaps) |
|---|---|---|---|---|
| S1 | 69 / 537 / 175,609 | 144 / 3,918 | 8 / 326 / 548 | 1.0 / 35 / 249 |
| S2 | 70 / 4,177 / 2,518,867 | 204 / 7,877 | 23 / 385 / 548 | 2.9 / 80 / 3,551 |
| S3 | 70 / 488 / 788,821 | 240 / 13,608 | 23 / 385 / 548 | 3.6 / 65 / 839 |

### Supplementary S2 runs (extra evidence; the official numbers are the 3 runs above)

These are 5 more interleaved triples (S0 same, S2 same, S2 batch), runs 4-8, with load average 29-38. They also
report "caller", which is the event transaction plus any batch that the same `append` call triggered. With one
connection, that is what the writer actually waits for.

| Run | S0 event p99 | S2 same event p99 | S2 batch event p99 | S2 batch caller p99 | S2 batch tx p50 / p99 | S2 batch lag ms p50 / p99 / max |
|---|---|---|---|---|---|---|
| 4 | 868 | 1,150 | 130 | 663 | 489 / 11,956 | 3.7 / 17.0 / 41.9 |
| 5 | 120 | 1,123 | 193 | 801 | 486 / 10,960 | 4.0 / 28.2 / 336 |
| 6 | 1,498 | 7,071 | 7,674 | 7,686 | 504 / 16,128 | 4.2 / 95.0 / 192 |
| 7 | 183 | 2,189 | 143 | 671 | 484 / 9,763 | 3.6 / 15.9 / 48.5 |
| 8 | 2,120 | 7,554 | 167 | 721 | 495 / 9,901 | 4.2 / 18.5 / 147 |

Event tx p50 was 98-111 µs for S2 same and 56-65 µs for S2 batch, the same as S0's 58-64 µs. The event-tx count over
1 ms was 418-906 for same and 171-787 for batch.

## Crash check (T-batch, scope S2)

**PASS.** The parent started a child that ran catch-up, loaded with T-batch, and was SIGKILLed after a random 0.1-4.1
s. Children that finished before their kill time completed their load, and the store was restarted fresh 15 times.
This repeated until there were 30 SIGKILLs. 29 of the 30 kills left search trailing the log in at least one session.
The median number of events present at a kill was 26,537 of 34,649 (max 33,820).

After every kill the parent reopened the store and checked:
- (a) seq is gap-free from 1 to max in every session, and every body is byte-identical to the input.
- (b) `search_progress.indexed_through_seq` is at most the max seq. The `fts_map` rows at or below progress are
  exactly the indexable events at or below progress. No `fts_map` row is above progress. The `fts` rowids equal the
  `fts_map` rowids.
- (c) One catch-up step indexed 849 rows in total across the kills. After it, progress equals the max seq for every
  session. The indexed (session, seq) set equals that of a from-scratch rebuild in a temp FTS table. 20 words
  sampled from the rebuild's vocabulary per kill (5+ letters, in 2-2,000 docs) returned identical (session, seq)
  results: 600 queries and 26,317 hits compared.

Zero failures.

## Part 3: forgetting replaced text (`contentless_delete=1`, T-same)

SQLite **3.54.1**. A replacement event appends a new event with the same item id. In the same transaction, the
earlier latest event's `fts` row (`DELETE FROM fts WHERE rowid=?`) and its `fts_map` row are deleted, and the new
body is indexed. Replacement bodies are the original text of a different message item plus a unique marker word. Test
words are 50 terms that occurred in exactly one indexed row before replacement, where that row is a replaced item.

| Variant | Replacements | Replace append p50 / p99 µs | Old-only words found in their item | Old-word hits as expected | Markers from earlier rounds found | Latest markers found exactly once | integrity-check |
|---|---|---|---|---|---|---|---|
| S3, every 2nd message item, 1 round | 2,480 | 276 / 17,879 | 0 / 50 | 50 / 50 | - | 2,480 / 2,480 | ok |
| S3, every message item, 3 rounds | 14,880 | 133 / 5,292 | 0 / 50 | 50 / 50 | 0 / 9,920 | 4,960 / 4,960 | ok |
| S2, every message item, 3 rounds | 14,880 | 131 / 4,528 | 0 / 50 | 50 / 50 | 0 / 9,920 | 4,960 / 4,960 | ok |

"As expected": with rotating donors, an old-only word legitimately reappears in the replaced body of the item that
borrowed its text. The check requires the hit set to equal exactly that one row, or no rows.

FTS shadow-table bytes (dbstat, after checkpoint). "Fresh" means a from-scratch index over each item's latest event
only, built with 2,000 rows per transaction.

| Variant | Built | After replacements | After `optimize` (ms) | Fresh | Fresh + optimize | Optimized vs fresh | vs fresh + optimize |
|---|---|---|---|---|---|---|---|
| S3, 1 round | 22,609,920 | 23,912,448 | 22,556,672 (281) | 22,867,968 | 22,462,464 | -1.4%, within 5% | +0.4%, within 5% |
| S3, 3 rounds | 22,609,920 | 23,363,584 | 22,724,608 (523) | 23,007,232 | 22,564,864 | -1.2%, within 5% | +0.7%, within 5% |
| S2, 3 rounds | 8,818,688 | 11,526,144 (+23.7% vs fresh) | 9,244,672 (267) | 9,314,304 | 9,109,504 | -0.7%, within 5% | +1.5%, within 5% |

**PASS.** Replaced text is no longer found, new text is found, and after `optimize` the index is within 5% of a
fresh build. Only the S2 3-round variant really tests the size criterion: before `optimize` it was +23.7% over fresh.
In S3, replaced message rows are a small share of the index, so it was already within 5% before `optimize`. Part 3's
appends use the T-same path with `contentless_delete=1`. Parts 1 and 2 used the plain `content=''` table, to compare
with x2.

## Deciding numbers (written before the run, applied unchanged)

1. **"A scope pays for itself" if its index is under 15% of the raw event bytes** (71,489,717):
   - S1: 5.4%. **Pays for itself.**
   - S2: 13.6%. **Pays for itself, with little margin.**
   - S3: 32.9%. **Does not.** (S3x2 is 39.9%.)
2. **Moving the index out of the event transaction is "worth it" if it cuts the event-transaction p99 by at least half
   at S2.**
   - Official 3 runs: same p99 is 1,195 / 5,399 / 6,791 (median 5,399). Batch p99 is 7,609 / 7,665 / 4,185 (median
     7,609). Idle p99 is 2,680 / 1,011 / 1,855. **Not met for T-batch on the 3 specified runs. Met for T-idle in
     runs 2 and 3, but T-idle only had one end-of-load batch.**
   - The 3-run result cannot resolve the effect: in the same runs, S0, which has no index, had p99 values of 478 /
     7,087 / 5,326.
   - In the 5 supplementary runs, the batch event p99 was below half of the same event p99 in 4 of 5 pairs (130-193
     µs against 1,123-7,554 µs).
   - In those runs, the caller-visible p99 (event plus a batch run inline) was 663-801 µs against 1,123-7,554. That
     is only about a 30-40% cut in the quiet runs, because one append in 64 pays for a whole batch transaction (batch
     p99 10-16 ms).

## Surprises

- Append p50 cost follows the number of indexed rows, not the bytes of text (S2 to S3 adds only ~10 µs). Index size
  follows the bytes of text.
- T-batch removes the FTS cost from the event transaction: its p50 matches S0. But on one connection, whichever
  append triggers the batch pays 0.5-100 ms. To remove the cost for the writer, the batch has to run off the
  append path, and SQLite's single write lock still serializes it with appends.
- T-idle depends entirely on real gaps between events. On a fast replay it degrades to "search after the load ends".
- S1 lags more events than S2 under T-batch (p50 ~140 against ~41). With few indexable events, the 100 ms timer
  triggers the batch instead of the 64-row rule, so more unindexed events pile up between batches.
- A plain-fsync `synchronous=FULL` append p50 was 56-120 µs here, against x2's 132-141 µs. Machine load and macOS
  fsync behavior vary; the two runs are not comparable.

## Not covered

- Power loss and `fullfsync=ON` durability. The crash check only used SIGKILL.
- A negative control for the crash check: progress written in a separate transaction before the FTS rows. NOT RUN
  for lack of time. The check has not been shown to fail.
- The crash check was run at S2 only, not at S1 or S3. T-idle had no crash check (the brief did not ask for one).
- T-idle with real inter-event gaps: the input has no timestamps.
- A batch on a separate thread or connection.
- Concurrent readers during batches.
- Search quality or usefulness of S1/S2/S3 (whether the "asked" string finds what people search for).
- Index sizes after sealing.
- `contentless_delete=1` cost in the Part 1/2 timings.
- Tail latencies on an idle machine: the load average was 12-44 throughout.
- Antigravity logs.

## Cleanup

Deleted: `events/`, `data/` (all databases), `target/`. Kept: the sources, `reshape-to-events.mjs`,
`inspect-tool-shapes.mjs`, `run-matrix.sh`, and `results-*.txt` (numbers only).
