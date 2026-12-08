# SQLite view batches beside awaited session-store writes

One shared connection with awaited writes first had lower median run P99 than FIFO in both groups. The comparison was 7.958 vs 10.582 ms at the default setting and 2.787 vs 9.304 ms with the threshold set explicitly. The slowest awaited write took 4,179.625 ms in the awaited-first layout, at the default setting in repetition 2. The sample spent 4,179.476 ms queued and 0.150 ms in the SQL transaction. Its snapshots showed no backfill advance in the window or around the transaction. The benchmark does not identify what stalled the queue.

All six configurations were run three times with each checkpoint setting, for 36 fresh-database runs. None of the 64,800 awaited writes or 666,000 view batches returned busy. SQLite 3.50.2 reported 1,000 pages on every connection, including those left at the default. Differences between the two settings show run variation at the same effective threshold.

## Awaited write latency

Latency runs from synthetic queue arrival through commit or a busy return. Median and P99 columns are medians of the three individual run statistics. The P99 range shows the smallest and largest run P99. Worst is the maximum observed write across all three runs. Percentiles use nearest rank. Threshold counts sum the three runs and use strict greater-than.

| Arrangement | Checkpoint | Median ms | P99 ms | P99 range ms | Worst ms | >5 ms | >50 ms | >500 ms |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Baseline | Default | 0.507 | 1.313 | 1.149–2.752 | 3.792 | 0 | 0 | 0 |
| Baseline | Explicit 1,000 | 0.499 | 2.286 | 1.140–3.102 | 8.620 | 17 | 0 | 0 |
| One connection, FIFO | Default | 1.122 | 10.582 | 8.778–15.954 | 31.109 | 215 | 0 | 0 |
| One connection, FIFO | Explicit 1,000 | 1.083 | 9.304 | 7.430–9.467 | 14.092 | 226 | 0 | 0 |
| One connection, awaited first | Default | 0.516 | 7.958 | 4.665–8.206 | 4179.625 | 85 | 7 | 7 |
| One connection, awaited first | Explicit 1,000 | 0.506 | 2.787 | 2.528–4.746 | 10.740 | 37 | 0 | 0 |
| Two connections, 1 s | Default | 0.593 | 6.365 | 5.827–16.016 | 47.961 | 249 | 0 | 0 |
| Two connections, 1 s | Explicit 1,000 | 0.542 | 5.841 | 5.710–16.001 | 87.913 | 120 | 6 | 0 |
| Two connections, 5 s | Default | 0.546 | 7.504 | 6.613–10.227 | 198.185 | 113 | 9 | 0 |
| Two connections, 5 s | Explicit 1,000 | 0.525 | 7.246 | 6.172–15.829 | 27.707 | 173 | 0 | 0 |
| Two files | Default | 0.623 | 2.107 | 1.542–22.905 | 203.287 | 170 | 5 | 0 |
| Two files | Explicit 1,000 | 0.598 | 4.213 | 1.451–23.896 | 158.491 | 101 | 3 | 0 |

## SQLite busy results

| Arrangement | Checkpoint | Awaited attempted | Awaited busy | Dependent writes skipped | View batches busy |
| --- | --- | --- | --- | --- | --- |
| Baseline | Default | 5,400 | 0 | 0 | — |
| Baseline | Explicit 1,000 | 5,400 | 0 | 0 | — |
| One connection, FIFO | Default | 5,400 | 0 | 0 | 0 |
| One connection, FIFO | Explicit 1,000 | 5,400 | 0 | 0 | 0 |
| One connection, awaited first | Default | 5,400 | 0 | 0 | 0 |
| One connection, awaited first | Explicit 1,000 | 5,400 | 0 | 0 | 0 |
| Two connections, 1 s | Default | 5,400 | 0 | 0 | 0 |
| Two connections, 1 s | Explicit 1,000 | 5,400 | 0 | 0 | 0 |
| Two connections, 5 s | Default | 5,400 | 0 | 0 | 0 |
| Two connections, 5 s | Explicit 1,000 | 5,400 | 0 | 0 | 0 |
| Two files | Default | 5,400 | 0 | 0 | 0 |
| Two files | Explicit 1,000 | 5,400 | 0 | 0 | 0 |

SQLite primary error code 5 is counted as busy, including extended busy codes. The benchmark does not retry beyond SQLite's configured timeout. A failed admission prevents its mark and terminal writes. A failed mark prevents its terminal write. The trial recorded 0 busy awaited attempts and 0 skipped dependent writes.

## View batch latency

Each batch holds five upserts and completes at commit or a busy return. Its latency includes queue time. Summaries use the same method as the awaited write table.

| Arrangement | Checkpoint | Batches | Median ms | P99 ms | Worst ms |
| --- | --- | --- | --- | --- | --- |
| Baseline | Default | 0 | — | — | — |
| Baseline | Explicit 1,000 | 0 | — | — | — |
| One connection, FIFO | Default | 66,600 | 0.579 | 5.884 | 288.667 |
| One connection, FIFO | Explicit 1,000 | 66,600 | 0.576 | 3.485 | 279.732 |
| One connection, awaited first | Default | 66,600 | 0.597 | 8.168 | 8446.833 |
| One connection, awaited first | Explicit 1,000 | 66,600 | 0.594 | 3.667 | 272.457 |
| Two connections, 1 s | Default | 66,600 | 0.632 | 6.004 | 3368.558 |
| Two connections, 1 s | Explicit 1,000 | 66,600 | 0.593 | 4.696 | 7729.109 |
| Two connections, 5 s | Default | 66,600 | 0.589 | 4.821 | 266.602 |
| Two connections, 5 s | Explicit 1,000 | 66,600 | 0.575 | 4.544 | 2782.190 |
| Two files | Default | 66,600 | 0.596 | 3.330 | 3999.997 |
| Two files | Explicit 1,000 | 66,600 | 0.566 | 3.552 | 3475.035 |

## Checkpoint coincidence

The example samples the awaited database's WAL index at each window's release and immediately before and after each awaited transaction. It reads SQLite's two WAL header copies and `nBackfill` from the existing shared-memory file, without issuing a checkpoint or replacing SQLite's automatic hook. A positive observation means backfill advanced between samples. It can reflect another connection's checkpoint, and multiple awaited writes can count the same checkpoint. A reset or inconsistent snapshot can hide work. The counters bound timing and cannot establish the cause of a slow return. The two-file layout observes the operations database only.

| Arrangement | Checkpoint | Worst sample across runs, window / service | Run-worst witnesses, window / service | All awaited with backfill, window / service | Unresolved samples |
| --- | --- | --- | --- | --- | --- |
| Baseline | Default | No advance seen / No advance seen | 0/3 / 0/3 | 12 / 12 | 0 |
| Baseline | Explicit 1,000 | No advance seen / No advance seen | 0/3 / 0/3 | 12 / 12 | 0 |
| One connection, FIFO | Default | No advance seen / No advance seen | 1/3 / 1/3 | 21 / 21 | 0 |
| One connection, FIFO | Explicit 1,000 | No advance seen / No advance seen | 0/3 / 0/3 | 21 / 21 | 0 |
| One connection, awaited first | Default | No advance seen / No advance seen | 0/3 / 0/3 | 12 / 12 | 0 |
| One connection, awaited first | Explicit 1,000 | No advance seen / No advance seen | 1/3 / 1/3 | 12 / 12 | 0 |
| Two connections, 1 s | Default | No advance seen / No advance seen | 0/3 / 0/3 | 31 / 26 | 0 |
| Two connections, 1 s | Explicit 1,000 | No advance seen / No advance seen | 0/3 / 0/3 | 28 / 23 | 0 |
| Two connections, 5 s | Default | No advance seen / No advance seen | 0/3 / 0/3 | 25 / 20 | 0 |
| Two connections, 5 s | Explicit 1,000 | Seen / Seen | 1/3 / 1/3 | 33 / 25 | 0 |
| Two files | Default | No advance seen / No advance seen | 0/3 / 0/3 | 12 / 12 | 0 |
| Two files | Explicit 1,000 | No advance seen / No advance seen | 0/3 / 0/3 | 12 / 12 | 0 |

Window begins at the synthetic release and can precede a mark becoming eligible. Service is the interval bounded by the two immediately adjacent samples. Each run's five slowest awaited attempts, queue and service components, and raw snapshots are in the NDJSON.

## Elapsed time and footprint

Write wall time starts before the first window and stops after the last commit. It includes queue scheduling and checkpoint observation. Database creation, fixture generation, validation and close happen outside that window. Disk sizes are logical bytes. Active bytes include the database and sidecars while connections are open. Closed database columns report the database files, and the raw results retain the per-file database, WAL, and shared-memory byte counts.

| Arrangement | Checkpoint | Median wall s | Wall range s | Active all files B | Closed awaited database B | Closed view database B |
| --- | --- | --- | --- | --- | --- | --- |
| Baseline | Default | 0.136 | 0.125–0.146 | 4,386,320 | 245,760 | — |
| Baseline | Explicit 1,000 | 0.130 | 0.129–0.141 | 4,386,320 | 245,760 | — |
| One connection, FIFO | Default | 3.283 | 3.216–3.744 | 79,618,056 | 76,353,536 | — |
| One connection, FIFO | Explicit 1,000 | 3.182 | 3.020–3.270 | 79,618,056 | 76,353,536 | — |
| One connection, awaited first | Default | 8.387 | 3.278–12.704 | 79,798,400 | 76,353,536 | — |
| One connection, awaited first | Explicit 1,000 | 3.614 | 3.190–3.722 | 79,798,400 | 76,353,536 | — |
| Two connections, 1 s | Default | 4.017 | 3.563–12.860 | 80,352,656 | 76,353,536 | — |
| Two connections, 1 s | Explicit 1,000 | 3.401 | 3.205–13.316 | 79,864,320 | 76,353,536 | — |
| Two connections, 5 s | Default | 3.483 | 3.164–3.591 | 80,315,576 | 76,353,536 | — |
| Two connections, 5 s | Explicit 1,000 | 3.199 | 3.059–7.406 | 80,616,240 | 76,353,536 | — |
| Two files | Default | 2.930 | 2.876–13.266 | 84,401,688 | 245,760 | 76,111,872 |
| Two files | Explicit 1,000 | 3.089 | 2.987–8.655 | 84,401,688 | 245,760 | 76,111,872 |

## Workload and limits

- Ten sessions deliver 60 one-minute synthetic turns each. The view fixture reuses the first measurement's ten seeds, 185 updates per turn, 20 ms virtual spacing, and the same indexed item table and body encoding. Each view-enabled run attempts 22,200 transactions and 111,000 upserts. The program checks 8,400 visible items and 70,583,400 body bytes after error-free writes.
- The awaited lane inserts, marks, and finishes one row per turn using the provider operation migration's columns and index. Each is a separate immediate transaction, with deterministic synthetic IDs and JSON. The program reconciles persisted row, mark, and terminal counts. The production store's additional guard, read-back and commit notification are outside this microbenchmark.
- One 100 ms window is admitted at a time, across all ten sessions, and it drains before the next window. Session order rotates by turn. Admit is released with the first window, mark follows its successful admit, and terminal is released with the last batch to measure end-of-turn overlap. There are no real-time waits. The one-connection priority lane picks the oldest ready awaited write before a waiting batch. An active transaction runs to completion. The paired connections run concurrently via separate SQLx workers. A busy timeout applies to both connections in a run.
- Each trial uses a fresh physical database in this worktree, WAL, synchronous FULL, and the built-in or explicit automatic checkpoint threshold. All layouts use a one-second busy timeout except the five-second two-connection layout. Layout order rotates across repetitions.
- The measurement was on Apple Silicon with macOS 26.5.2 (25F84) on APFS. The fixture is already in memory and filesystem caches are warm or uncontrolled. This measures fixed bursts with a bounded backlog and synthetic records. Production scheduling, background readers and jobs, persistent backlog growth, cold-cache behavior, power loss, and process-kill recovery are outside this measurement.

The run used repo commit `15fc43366b5c7425fe465b156b64a680fcfbab0d` and the repository's signing runner. The signed command exited 0.

`CARGO_BUILD_JOBS=4 CC=/usr/bin/clang CXX=/usr/bin/clang++ cargo run --locked -p switchboard-session-store --example view_write_contention --release -- "$PWD/tmp/2026-11-26-storage-measurement-2/data"`

[Example source](view_write_contention.rs) · [Per-run measurements](measurements.ndjson) · [Signed runner output](run.stderr.log) · [Worktree after cleanup](git-status.txt)

Example SHA-256 `e7c74d152b9cfc10e15437b5b43a8fb8d984a9c1b3d9e7d23e1d7dd69feaf6e6`. The original example and all 42 synthetic database files were removed after copying the source and validating the records.
