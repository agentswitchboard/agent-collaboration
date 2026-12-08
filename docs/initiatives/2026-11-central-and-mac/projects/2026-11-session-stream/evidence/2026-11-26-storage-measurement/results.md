# Synthetic session-view storage measurement

Commit `f12b3f8531479cef0946c547e2a6dc9b8d0b2a10` on the temporary local measurement branch. Apple M4 Max (Mac16,5), 16 logical CPUs, 64 GiB RAM, macOS 26.5.2 (25F84). The worktree is on the internal Apple Fabric SSD, on the APFS Data volume. It reported 926 GiB total and 160 GiB free before the run.

The temporary program ran through the repository’s release signing runner with `CARGO_BUILD_JOBS=4 CC=/usr/bin/clang CXX=/usr/bin/clang++ cargo run --locked -p switchboard-session-store --example storage_measurement --release -- "$PWD/tmp/2026-11-26-storage-measurement/data"` and exited 0. The same signed executable ran the kill trials as child processes. The status after removing the example is `## tmp/session-view-storage-measurement`. The benchmark retains the measured files under `data/` and takes a fresh output directory for each run.

## Fixture

| Workload | Items | Updates | 100,000 B tool calls | Final payload B | Final JSON-body B |
| --- | --- | --- | --- | --- | --- |
| 1 × 1 hour | 840 | 11,100 | 48 | 7,020,000 | 7,058,340 |
| 1 × 10 hours | 8,400 | 111,000 | 480 | 70,200,000 | 70,583,400 |
| 10 × 1 hour, concurrent | 8,400 | 111,000 | 480 | 70,200,000 | 70,583,400 |

The seeded generator places 185 updates in each of 60 one-minute turns per hour. The 185 updates are spaced 20 ms apart in a synthetic burst at the start of each turn. Exactly one tool call in each consecutive randomized group of ten has the larger output. The ten-hour fixture extends the one-hour stream, and concurrent sessions use ten adjacent seeds with the same recipe. Real-time waits are removed; the 100 ms window is applied to virtual time within each session, giving five updates per batch.

## One update through its flush or commit

The clock starts before writing each update. The first update in a SQLite batch also includes beginning the transaction. The clock stops for each update when its batch completes, so earlier updates in larger batches include the rest of that batch. Timed work includes JSON serialization and SQLite lock contention. Overall wall time per update includes task setup and joining, and divides wall time by all updates across sessions.

Each file session has a 64 KiB buffer and a flush plus sync_data at turn end. File delta stores only newly appended text for text updates after the first record. Tool bodies always use full records. SQLite uses one database, WAL and synchronous FULL, with a 1,000-page automatic checkpoint and a 30-second busy timeout. Ten concurrent sessions each use one of ten connections to that database and transact in per-session batches.

| Shape | Workload | Boundaries | Median µs | P99 µs | Worst µs | Wall µs/update |
| --- | --- | --- | --- | --- | --- | --- |
| File, whole record | 1 × 1 hour | 60 | 4446.15 | 9509.88 | 9584.88 | 25.90 |
| File, whole record | 1 × 10 hours | 600 | 4353.81 | 7897.96 | 32544.29 | 25.47 |
| File, whole record | 10 × 1 hour, concurrent | 600 | 32022.40 | 58191.92 | 71540.83 | 20.31 |
| File, text delta | 1 × 1 hour | 60 | 4034.52 | 5416.42 | 5435.92 | 22.62 |
| File, text delta | 1 × 10 hours | 600 | 4081.92 | 5769.13 | 8868.00 | 23.05 |
| File, text delta | 10 × 1 hour, concurrent | 600 | 26027.21 | 53046.63 | 66965.46 | 15.19 |
| SQLite, per update | 1 × 1 hour | 11,100 | 70.54 | 319.83 | 5882.29 | 92.59 |
| SQLite, per update | 1 × 10 hours | 111,000 | 67.88 | 390.21 | 242678.21 | 98.91 |
| SQLite, per update | 10 × 1 hour, concurrent | 111,000 | 69.38 | 536.33 | 2018592.33 | 93.51 |
| SQLite, per 100 ms | 1 × 1 hour | 2,220 | 89.25 | 502.46 | 5965.00 | 28.64 |
| SQLite, per 100 ms | 1 × 10 hours | 22,200 | 77.04 | 364.46 | 8429.13 | 24.42 |
| SQLite, per 100 ms | 10 × 1 hour, concurrent | 22,200 | 77.88 | 390.83 | 2244152.79 | 27.00 |
| SQLite, per turn | 1 × 1 hour | 60 | 1264.13 | 11872.42 | 12862.00 | 13.11 |
| SQLite, per turn | 1 × 10 hours | 600 | 1319.21 | 9104.96 | 14774.29 | 13.68 |
| SQLite, per turn | 10 × 1 hour, concurrent | 600 | 1245.75 | 7590.08 | 1507220.54 | 14.70 |

## Disk footprint

Logical byte counts sum every data file for the workload. SQLite active measurements include the database, WAL and shared memory files at the end of updates while writer connections are open. Closed measurements follow writer-pool shutdown and reader handle release. Allocated counts sum the reported file blocks at 512 bytes per block. The one-database concurrent figures are totals for ten sessions.

| Shape | Workload | Active logical B | Closed logical B | Active allocated B | Closed allocated B | Active WAL + SHM B |
| --- | --- | --- | --- | --- | --- | --- |
| File, whole record | 1 × 1 hour | 16,376,995 | 16,376,995 | 16,379,904 | 16,379,904 | 0 |
| File, whole record | 1 × 10 hours | 164,101,340 | 164,101,340 | 168,153,088 | 168,153,088 | 0 |
| File, whole record | 10 × 1 hour, concurrent | 163,769,950 | 163,769,950 | 169,181,184 | 169,181,184 | 0 |
| File, text delta | 1 × 1 hour | 8,207,695 | 8,207,695 | 8,208,384 | 8,208,384 | 0 |
| File, text delta | 1 × 10 hours | 82,408,340 | 82,408,340 | 84,881,408 | 84,881,408 | 0 |
| File, text delta | 10 × 1 hour, concurrent | 82,076,950 | 82,076,950 | 87,158,784 | 87,158,784 | 0 |
| SQLite, per update | 1 × 1 hour | 11,513,336 | 7,688,192 | 11,513,856 | 8,404,992 | 4,156,920 |
| SQLite, per update | 1 × 10 hours | 80,756,744 | 76,701,696 | 89,444,352 | 84,238,336 | 4,247,560 |
| SQLite, per update | 10 × 1 hour, concurrent | 81,091,688 | 76,443,648 | 90,169,344 | 84,828,160 | 4,791,400 |
| SQLite, per 100 ms | 1 × 1 hour | 11,017,768 | 7,688,192 | 11,018,240 | 7,688,192 | 4,165,160 |
| SQLite, per 100 ms | 1 × 10 hours | 80,035,968 | 76,701,696 | 89,919,488 | 84,631,552 | 4,268,160 |
| SQLite, per 100 ms | 10 × 1 hour, concurrent | 80,803,720 | 76,693,504 | 89,403,392 | 84,824,064 | 4,577,160 |
| SQLite, per turn | 1 × 1 hour | 11,604,048 | 7,688,192 | 11,608,064 | 7,688,192 | 4,259,920 |
| SQLite, per turn | 1 × 10 hours | 78,857,208 | 76,701,696 | 89,653,248 | 84,234,240 | 4,420,600 |
| SQLite, per turn | 10 × 1 hour, concurrent | 79,298,600 | 76,750,848 | 89,583,616 | 84,623,360 | 4,956,200 |

## Reopen and 50-item reads

Each result is the median of ten repetitions using a fresh file handle or read-only SQLite connection. The full open reconstructs or reads and decodes the latest view. Each file page request rebuilds the view from the log and takes a slice. Each SQLite page request uses the session/order index and a limited query. These are disk-to-result measurements, with the cost of a fresh read handle included. Already-materialized in-memory pages fall outside this timing. Concurrent workload read samples target one session after all writes finish. The measurements follow normal writes and reads with an uncontrolled, likely warm OS cache. I did not evict the shared filesystem cache.

| Shape | Workload | Open median ms | Newest 50 median ms | Previous 50 median ms | Previous anchor (exclusive order) |
| --- | --- | --- | --- | --- | --- |
| File, whole record | 1 × 1 hour | 6.48 | 6.83 | 6.39 | 790 |
| File, whole record | 1 × 10 hours | 65.71 | 66.12 | 78.00 | 8,350 |
| File, whole record | 10 × 1 hour, concurrent | 6.45 | 6.44 | 6.24 | 790 |
| File, text delta | 1 × 1 hour | 4.09 | 3.93 | 4.16 | 790 |
| File, text delta | 1 × 10 hours | 42.69 | 43.38 | 43.02 | 8,350 |
| File, text delta | 10 × 1 hour, concurrent | 4.18 | 4.13 | 4.14 | 790 |
| SQLite, per update | 1 × 1 hour | 2.99 | 0.35 | 0.24 | 790 |
| SQLite, per update | 1 × 10 hours | 28.95 | 0.35 | 0.27 | 8,350 |
| SQLite, per update | 10 × 1 hour, concurrent | 2.93 | 0.31 | 0.22 | 790 |
| SQLite, per 100 ms | 1 × 1 hour | 2.77 | 0.31 | 0.21 | 790 |
| SQLite, per 100 ms | 1 × 10 hours | 28.69 | 0.31 | 0.29 | 8,350 |
| SQLite, per 100 ms | 10 × 1 hour, concurrent | 2.84 | 0.30 | 0.22 | 790 |
| SQLite, per turn | 1 × 1 hour | 2.68 | 0.33 | 0.25 | 790 |
| SQLite, per turn | 1 × 10 hours | 29.69 | 0.30 | 0.31 | 8,350 |
| SQLite, per turn | 10 × 1 hour, concurrent | 2.80 | 0.28 | 0.22 | 790 |

## Process kill

The same ten seeded update positions are used for every variant. At each target, the file child writes an interior prefix of the next record through its actual buffer and signals without adding a newline or forcing a flush. The SQLite child has executed the selected upsert inside an uncommitted transaction when it signals. The parent sends SIGKILL and reaps exactly that child. These points stage real interrupted work. Power loss and a kill during SQLite’s COMMIT are outside this run.

For files, the reader validates the complete record prefix and counts any unterminated tail separately. For SQLite, the expected committed prefix ends just before the witnessed open batch, and the reopened view is compared item for item against that prefix. Lost updates include the interrupted update; the second loss column covers previously applied updates in that run which were still uncommitted or buffered. All reopened item bodies were checked against the corresponding seeded prefix.

| Shape | Validated reopened views | Lost updates range | Previously applied updates lost | Trials with a raw partial tail | Largest partial tail B |
| --- | --- | --- | --- | --- | --- |
| File, whole record | 10 / 10 | 6–43 | 5–42 | 8 | 106 |
| File, text delta | 10 / 10 | 8–161 | 7–160 | 0 | 0 |
| SQLite, per update | 10 / 10 | 1 | 0 | 0 | 0 |
| SQLite, per 100 ms | 10 / 10 | 1–5 | 0–4 | 0 | 0 |
| SQLite, per turn | 10 / 10 | 8–161 | 7–160 | 0 | 0 |

| Shape | Trial | Interrupted position | In-progress batch start | Recovered prefix updates | Lost updates | Reopened items | Raw tail B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| File, whole record | 1 | 1,182 | 1,111 | 1,176 | 6 | 87 | 103 |
| File, whole record | 2 | 3,121 | 2,961 | 3,078 | 43 | 228 | 68 |
| File, whole record | 3 | 4,725 | 4,626 | 4,691 | 34 | 353 | 105 |
| File, whole record | 4 | 5,839 | 5,736 | 5,801 | 38 | 437 | 105 |
| File, whole record | 5 | 5,341 | 5,181 | 5,298 | 43 | 396 | 68 |
| File, whole record | 6 | 5,379 | 5,366 | 5,365 | 14 | 406 | 0 |
| File, whole record | 7 | 3,708 | 3,701 | 3,700 | 8 | 280 | 0 |
| File, whole record | 8 | 10,070 | 9,991 | 10,056 | 14 | 759 | 106 |
| File, whole record | 9 | 9,210 | 9,066 | 9,183 | 27 | 690 | 68 |
| File, whole record | 10 | 2,559 | 2,406 | 2,523 | 36 | 186 | 68 |
| File, text delta | 1 | 1,182 | 1,111 | 1,110 | 72 | 84 | 0 |
| File, text delta | 2 | 3,121 | 2,961 | 2,960 | 161 | 224 | 0 |
| File, text delta | 3 | 4,725 | 4,626 | 4,625 | 100 | 350 | 0 |
| File, text delta | 4 | 5,839 | 5,736 | 5,735 | 104 | 434 | 0 |
| File, text delta | 5 | 5,341 | 5,181 | 5,180 | 161 | 392 | 0 |
| File, text delta | 6 | 5,379 | 5,366 | 5,365 | 14 | 406 | 0 |
| File, text delta | 7 | 3,708 | 3,701 | 3,700 | 8 | 280 | 0 |
| File, text delta | 8 | 10,070 | 9,991 | 9,990 | 80 | 756 | 0 |
| File, text delta | 9 | 9,210 | 9,066 | 9,065 | 145 | 686 | 0 |
| File, text delta | 10 | 2,559 | 2,406 | 2,405 | 154 | 182 | 0 |
| SQLite, per update | 1 | 1,182 | 1,182 | 1,181 | 1 | 87 | 0 |
| SQLite, per update | 2 | 3,121 | 3,121 | 3,120 | 1 | 230 | 0 |
| SQLite, per update | 3 | 4,725 | 4,725 | 4,724 | 1 | 354 | 0 |
| SQLite, per update | 4 | 5,839 | 5,839 | 5,838 | 1 | 438 | 0 |
| SQLite, per update | 5 | 5,341 | 5,341 | 5,340 | 1 | 398 | 0 |
| SQLite, per update | 6 | 5,379 | 5,379 | 5,378 | 1 | 408 | 0 |
| SQLite, per update | 7 | 3,708 | 3,708 | 3,707 | 1 | 282 | 0 |
| SQLite, per update | 8 | 10,070 | 10,070 | 10,069 | 1 | 759 | 0 |
| SQLite, per update | 9 | 9,210 | 9,210 | 9,209 | 1 | 692 | 0 |
| SQLite, per update | 10 | 2,559 | 2,559 | 2,558 | 1 | 188 | 0 |
| SQLite, per 100 ms | 1 | 1,182 | 1,181 | 1,180 | 2 | 87 | 0 |
| SQLite, per 100 ms | 2 | 3,121 | 3,121 | 3,120 | 1 | 230 | 0 |
| SQLite, per 100 ms | 3 | 4,725 | 4,721 | 4,720 | 5 | 354 | 0 |
| SQLite, per 100 ms | 4 | 5,839 | 5,836 | 5,835 | 4 | 438 | 0 |
| SQLite, per 100 ms | 5 | 5,341 | 5,341 | 5,340 | 1 | 398 | 0 |
| SQLite, per 100 ms | 6 | 5,379 | 5,376 | 5,375 | 4 | 408 | 0 |
| SQLite, per 100 ms | 7 | 3,708 | 3,706 | 3,705 | 3 | 282 | 0 |
| SQLite, per 100 ms | 8 | 10,070 | 10,066 | 10,065 | 5 | 759 | 0 |
| SQLite, per 100 ms | 9 | 9,210 | 9,206 | 9,205 | 5 | 691 | 0 |
| SQLite, per 100 ms | 10 | 2,559 | 2,556 | 2,555 | 4 | 188 | 0 |
| SQLite, per turn | 1 | 1,182 | 1,111 | 1,110 | 72 | 84 | 0 |
| SQLite, per turn | 2 | 3,121 | 2,961 | 2,960 | 161 | 224 | 0 |
| SQLite, per turn | 3 | 4,725 | 4,626 | 4,625 | 100 | 350 | 0 |
| SQLite, per turn | 4 | 5,839 | 5,736 | 5,735 | 104 | 434 | 0 |
| SQLite, per turn | 5 | 5,341 | 5,181 | 5,180 | 161 | 392 | 0 |
| SQLite, per turn | 6 | 5,379 | 5,366 | 5,365 | 14 | 406 | 0 |
| SQLite, per turn | 7 | 3,708 | 3,701 | 3,700 | 8 | 280 | 0 |
| SQLite, per turn | 8 | 10,070 | 9,991 | 9,990 | 80 | 756 | 0 |
| SQLite, per turn | 9 | 9,210 | 9,066 | 9,065 | 145 | 686 | 0 |
| SQLite, per turn | 10 | 2,559 | 2,406 | 2,405 | 154 | 182 | 0 |

## Code and observations

The file module takes 131 physical lines and the SQLite module takes 132. Both file variants share one module, and all three SQLite schedules share the other. The 543 remaining lines cover shared fixture generation, timing, validation and process control. The full example is 806 lines.

- At ten hours, text delta cut the file footprint by 49.8% compared with whole records. Both file variants still retain the history of updates and replay it on a fresh open.
- At one hour, SQLite per-update had 3.96 MiB of active WAL and shared memory data, in addition to the database. Closed footprint is shown separately to expose that difference.
- With ten sessions, SQLite per-update P99 completion was 536.33 µs. The same schedule at one session measured 319.83 µs.
- The delta log ended on a complete-record boundary in all ten kill trials. Its worst loss was 161 updates. The whole-record log exposed a partial tail in eight trials and its worst loss was 43 updates.

The synthetic session omits providers, transcripts, real arrival jitter, interleaved tool progress, attachments, background readers, operational retention, sync across machines and schema migrations. It uses fixed-size ASCII payload families and retains all generated updates in memory outside timing. Each write scenario ran once. File cache state and background machine activity were uncontrolled.

[Example source](storage_measurement.rs) · [Raw measurement rows](measurements.ndjson) · [Signed runner output](run.stderr.log) · [Worktree status after cleanup](git-status.txt)

Example SHA-256 `fc92d7eb576b7e8cbcdbeefbcd748df1e25f429f297239a4c7bb3ccb061ed816`.
