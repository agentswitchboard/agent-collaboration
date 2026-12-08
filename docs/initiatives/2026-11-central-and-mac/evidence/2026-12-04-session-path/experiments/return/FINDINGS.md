# Returning to a session from the device

**INFERRED · Verdict.** SQLite can make the *data* available on every kind of return. It is decisive after a kill. It does not establish that unchanged OpenCode restores its viewport after a kill. With a living view, the way to keep one's place is to hide the link loss and keep the existing feed. Replay is cheap for small gaps. For large gaps or a cold device, a newest window is much faster to obtain, but can omit the gap and leave already-loaded old rows stale. The Router needs two fast reads, plus explicit coverage and a handoff into live updates.

```text
                              Short gap → apply ordered missed facts
 TUI retained → held view ───┤
                              Long gap  → hold old view while repairing it

 TUI killed ──→ SQLite available → boot page from local rows
          └───→ memory only     → empty transcript, then newest remote page

 A newest window is a cut at H. Repairing version N through H is a different
 promise from returning the newest rows at H.
```

## What the person gets

SOURCE · In the link-hidden experiment the scrolled-up matrix started with 80 rows in all cells. The six hidden-burst and six hidden-whole cases held the first visible transcript row at 10 seconds after return and at turn end, with zero post-drop page reads. The six matching shown cases fetched one newest page of 20 and lost the old first visible row. Those cases covered 3, 30 and 120 seconds. Four extra 30-second plugin cases per relevant mode have a different viewport setup and are excluded from these counts. Client probe P1 independently showed that a page/live crossing can erase or double text even when a fact was written before the page response, because the client queued it for 10 ms. P2 showed duplicate starts/deltas and misordered tool transitions can corrupt a row. [Link-hidden runs](../../../docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/experiments/link-hidden/results/summary.json) · [Client probes P1 and P2](../../../docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/experiments/client-probes/REPORT.md)

| Return | First transcript the person can see | Loaded rows and place |
|---|---|---|
| Hidden short drop, with either store | Already-drawn transcript. Fresh facts enter when the shim has a safe sequence to project. | Held in RAM if the shim keeps the client connected and avoids a replacing read. A change can edit or remove the anchor itself. |
| Suspension retaining the TUI and shim, with either store | The same held transcript when the process resumes, under the same feed condition. | Same inference as a hidden drop. Mobile suspension and wake were not run. |
| Kill with SQLite | Blank shell on boot until ordinary local page reads complete. Before link return the shim can answer from cached rows, including the old anchor page if asked. | The original TUI rows were lost with RAM. Cached rows can be read again. Exact viewport restore and automatic reopening of all 80 rows are unresolved. |
| Kill with memory only | Blank transcript until a remote page is available. Replay from zero can begin sooner than its final response, but loading the oldest items first does not give the newest screen. | Neither the old loaded set nor its viewport is available locally. |

INFERRED · The table applies to either order. For a retained view, “window first” means the shim can have a fresh bounded view before it has recovered the gap. It must stage that view without blindly replacing the TUI transcript. Such a replacement trades away the loaded rows. For a fresh bootstrap, the window can supply the first interpreted rows once the new feed is bound to the same cut. For a killed app with SQLite, serving from the cache first is independent of which remote request wins.

SOURCE · The pinned client source walk reports a newest page of 20 on a fresh open, scroll-anchor storage on route cleanup, and scroll restore after syncs. The cached first read we timed is a separate thing. That source walk and the link-hidden probe establish neither disk-backed viewport state nor abrupt-kill behavior. [OpenCode client source walk, opening a session](../../../docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/research/client/REPORT.md#3-opening-and-switching)

## What crosses the link

OBSERVED · Each number is serialized, uncompressed fixture JSON. Each reply has a session, record incarnation and cut. A same-base replay request is 128 B, a from-zero request 124 B, and the count-only window request 125 B. The table gives reply rows and reply bytes, excluding those request bytes. The 60-row matrix gives the explicit cross-product of three lifecycles, five absences, two stores and two orders, including request bytes, first-view expectations and full-repair arithmetic. The same base is usable after a hidden drop or retained suspension in either store, and after a kill only with SQLite. [60-case matrix](local/matrix.csv)

| Turns missed | Replay from the held cut | Newest first reply | Replay from zero after a kill without a file | New rows outside newest with a base |
|---:|---:|---:|---:|---:|
| 0.1 | 2 / 362 B | 50 / 7,121 B | 10,217 / 22,347,013 B | 0 |
| 1 | 21 / 5,054 B | 50 / 10,042 B | 10,236 / 22,351,705 B | 0 |
| 5 | 87 / 47,934 B | 50 / 36,790 B | 10,302 / 22,394,585 B | 34 |
| 20 | 374 / 482,447 B | 50 / 46,119 B | 10,589 / 22,829,098 B | 319 |
| 100 | 1,854 / 3,810,302 B | 50 / 23,542 B | 12,069 / 26,156,953 B | 1,799 |

OBSERVED · At 5 turns the 50-row window also missed the finish of an already cached partial row. At 20 and 100 turns, three cached rows were stale after overlaying the window, including an edit to the old anchor and a deletion just after it. The full changes reply corrected all three. To reach the same coverage after a window, the fixture requests the same replay as a bridge. With a base the two replies plus both requests total 7,736 / 15,349 / 84,977 / 528,819 / 3,834,097 B in increasing absence order. For a cold device the window alone can bootstrap, then fetch older pages only on demand. Requiring both a cold window and a full bridge sends that window and the full from-zero replay. The matrix exposes this extra cost as an optional full-equivalence comparison.

OBSERVED · The count-only window failed as a byte bound. Across 996 turn-end windows in the generated size distribution it was 46,677 B at median, 1,132,493 B at p99, and 1,486,177 B at max. In a separate SQLite cut a 100 KiB budget reduced 268,517 B / 50 rows to 81,534 B / 2 rows. At another cut it reduced 617,787 B / 50 to 106,164 B / 1 because the fixture must emit at least one whole row. To claim a hard first-paint bound, specify how a lone large item is represented, chunked or deferred. A count-only cutoff and a turn-count replay rule are both brittle. [Shape, query plans and stress receipts](local/results.json)

### Link arithmetic

INFERRED · Seconds to finish the modeled application reply, **arithmetic only**. Each cell is `RTT + (request bytes + reply bytes) / rate cap`. It assumes an already usable connection and a full-rate transfer. Phone-grade is 300 ms / 256 KiB/s. Bad is 600 ms / 128 KiB/s. The clean 50 ms case uses the evidence's loss-free 1 MiB/s capped arrangement. The evidence also has a 50 ms uncapped experiment with 1% loss, which provides no fixed transfer rate. The calculation omits retransmits, jitter, QUIC overhead, reconnect, compression, concurrent streams, parsing and render. More requests add a round trip only under the matrix's explicitly serial comparison. [Edge links](../../../docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/experiments/edge/REPORT.md#links) · [Clean cap in the demand experiment](../../../docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/experiments/demand/REPORT.md)

| Turns | Same-base replay phone / bad / clean | Newest phone / bad / clean | Cold full replay phone / bad / clean |
|---:|---:|---:|---:|
| 0.1 | 0.302 / 0.604 / 0.050 | 0.328 / 0.655 / 0.057 | 85.55 / 171.10 / 21.36 |
| 1 | 0.320 / 0.640 / 0.055 | 0.339 / 0.678 / 0.060 | 85.57 / 171.13 / 21.37 |
| 5 | 0.483 / 0.967 / 0.096 | 0.441 / 0.882 / 0.085 | 85.73 / 171.46 / 21.41 |
| 20 | 2.141 / 4.282 / 0.510 | 0.476 / 0.953 / 0.094 | 87.39 / 174.77 / 21.82 |
| 100 | 14.836 / 29.671 / 3.684 | 0.390 / 0.781 / 0.073 | 100.08 / 200.16 / 25.00 |

INFERRED · At 100 turns the first 16 same-base replay records are only 2,723 reply B, about 0.311 s at phone-grade cap plus RTT with a bounded first reply. This is a probe for first *oldest missing* data, with no guarantee of first current data. The fixture measures full replies and that first bounded query. It does not schedule chunks or drive an OpenCode feed. At 100 turns, fetching newest before an unpruned full bridge took 15.226 s in the same phone arithmetic, from two serial requests.

## Local work and provenance

SOURCE · The inventory gives about 18.7 finished items per turn and aggregate turn sizes 10,250 B p50, 510,234 B p99, and 1,372,449 B max. Its per-provider shaped event medians span 317–831 B and p99s span 6,504–54,712 B. The indexed page precedent is 50 items. [Earlier measurement inventory](../../../docs/initiatives/2026-11-central-and-mac/evidence/2026-12-03-stream-experiments/earlier-measurements-inventory.md)

OBSERVED · One synthetic heavy session, 1,000 turns, 18,550 finished items. The generator fits the aggregate turn anchors with a deterministic rank ordering and interpolated interior points. It has 18.55 items/turn, item bodies of 331 B p50 / 35,133 B p99 / 243,627 B max and 2,135 B mean, before a JSON envelope. Measured source event sizes include an envelope and mix providers, so these sizes are a calibration, not a distribution fit per provider. The comparison starts at sequence 10,215 in turn 550 with the first row open and the newest 80 rows cached. The 0.1 gap is two committed replacement records for that open row, not a fraction of a finished payload or a time conversion. Whole-turn arrivals seal it. A later edit and tombstone exercise old rows. The 5/20/100-turn replay bodies over all synthetic placements have medians 112 KB / 687 KB / 3.91 MB, compared with 48 KB / 482 KB / 3.81 MB wire replies at the selected cut. The first two sampled turns are light. Device data starts at 24,576 B after WAL checkpoint and reaches 4,018,176 B after the 100-turn replay without eviction. A production cache size depends on its retention policy.

OBSERVED · Local Mac, Node 26.13.1 / SQLite 3.54.1, 1-minute load 48.37 → 47.46 for the complete run. Same-process reopen of the seeded file and selection of an anchored 20-row page with warm OS cache took 0.388 ms median, 0.722 ms p95, 5.505 ms max (21). Warm SQLite page p50/p95 was 0.018/0.023 ms (101) and the warm memory slice p50 was 0.0005 ms (101). That excludes process/app startup. No timing from a phone. [Raw receipt including per-phase loads](local/results.json)

| Gap turns | Router replay SQL p50 ms | Router newest SQL + budget serialization p50 ms | Memory apply p50 ms | Device SQLite apply + FULL commit p50 ms |
|---:|---:|---:|---:|---:|
| 0.1 | 0.010 | 0.062 | 0.002 | 0.097 |
| 1 | 0.013 | 0.051 | 0.004 | 0.114 |
| 5 | 0.031 | 0.067 | 0.005 | 0.333 |
| 20 | 0.130 | 0.074 | 0.017 | 2.244 |
| 100 | 1.204 | 0.059 | 0.217 | 20.596 |

OBSERVED · Router replay uses a revision range seek, window uses a visible-slot index walked newest-first to the limit, and latest-state changes use a revision index. Reads materialize JS rows. Replay SQL timing excludes encoding. Newest times include per-row byte accounting. SQL and memory medians use 21 samples, SQLite replay uses nine seeded replicas per case. RAM application excludes decoding. Cold replay SQL was 9.05–11.30 ms median, full cold JSON parse 8.75–10.63 ms and fresh memory projection 1.54–1.77 ms on this Mac. A 50-row SQLite preview staging commit took 0.128–0.246 ms across the five cells. At 100 turns, SQLite replay p95 was 31.55 ms in nine samples. Router writes, search maintenance, live-traffic contention, and real TUI/phone CPU remain unmeasured here.

## What survives a process kill

INFERRED · Persist the derived rows, covered range and applied position in one SQLite transaction per durable batch. Bind the position to an immutable record incarnation and session identity. Accept a batch only if its starting position matches the file and it accounts for the whole advertised interval. The Router must advertise its retained floor and current head, with an explicit reset response on a wrong incarnation, an expired cut or a cursor beyond head. A window has its own cut and coverage. An ahead-of-replay window must be staged separately or used to establish a fresh sparse baseline. It cannot silently advance the older interval's replay cursor. A client can discard an uncertain cache and bootstrap again. Volatile text offsets must stay separate from the durable cursor.

| Deliberate kill barrier | WAL bytes at barrier | Reopened durable position and rows | Result |
|---|---:|---|---|
| Cursor committed alone. Row writes in a second open transaction | 181,312 | Position 3. Only the revision-1 row is present. | Expected counterexample. Reconnect from 3 would skip both mutations. |
| Both row writes and position in one uncommitted transaction, pages already spilled into the WAL | 185,432 | Position 1 and the original row. | Retry from 1 reaches position 3 and both correct rows. |
| One transaction committed, then killed before normal close | 210,152 | Position 3, replacement and new row. | Committed state survives. |

OBSERVED · The parent waited for the child to declare its exact barrier, checked WAL size and sent SIGKILL. All three processes exited by SIGKILL. All reopened databases passed `integrity_check`, including the logically inconsistent split write. The reopened position 1 also rejected a foreign record ID and a sequence gap. The separately staged previews retained the old replay cursor across all five fixture cases, then converged byte-for-byte in visible row digest after the bridge. Kill proof covers process loss with WAL/FULL, including dirty pages in the WAL. Power loss and mobile filesystem behavior were outside the run. [Crash receipt](local/results.json)

## What the Router's record must answer

INFERRED · A returning device asks **which durable facts changed after my cut?** and **what rows form a coherent window at a named cut?** A complete read path also needs older windows on demand and a cut-consistent turn onto live updates. It needs stable transcript identity and order, edits/reverts/deletions that can affect retained old rows, and a way to tell stale position from up-to-date data. This fits Router-only writes. For any lasting fact that a device can acknowledge by cursor, commit must precede certifying that cursor. A provisional display can precede commit only if recovery and cursor tracking treat it as provisional. An open live answer needs its own restartable state or offset plus a finished durable replacement. This fixture does not determine the live-text carrier or D28's visible timing. [D26–D30](../../../docs/initiatives/2026-11-central-and-mac/projects/2026-11-session-stream/design-decisions.ts#L383)

OBSERVED · As a countermodel, indexed latest-state replacements with tombstones produced the same visible digest as ordered replay in all five fixture cases. At 0.1 turns it used 1 row / 269 B against 2 / 362 B. At 100 it used 1,852 / 3,810,097 B against 1,854 / 3,810,302 B. The 205 B savings barely affected the large gap. Almost every body was a unique finished item. A plain newest view missed an old deletion. Tombstones or an equivalent ordered invalidation are necessary for a device that keeps old rows.

INFERRED · Use a durable, numbered change record for ordered repair and a materialized transcript for bounded newest and older reads. A latest-state table with a monotone change index and retained tombstones can satisfy a final-state sync contract. The fixture does not show that it can regenerate every ordered fact needed by an already-running unchanged TUI. Coalescing intermediate updates is useful only once the shim can translate the resulting state into safe operations for its particular client view. An event log is therefore the clearer starting point for held-view repair. Give it an explicit retention/window-reset policy so replay length does not decide first paint.

INFERRED · With a surviving view, repair the current feed in place for a small byte gap. For a large byte gap, let the old view stay readable and expose freshness through the plugin. Use a bounded newest preview or an explicit jump to live where the shim can safely establish a new cut and the person accepts leaving the old view. Fetch by current view and demand. With a cold view, bootstrap from local SQLite if possible, otherwise fetch a coherent newest window rather than replaying the prefix. Test the safe handoff with the TUI's own event queue. A shim-only pause around a page is insufficient by itself.

## Reproduce and scope

OBSERVED · Predictions were written first and hash to `c93fa97481300386694996a97fc8d2b61305d187b2c2868ff55c2f5b45f7733b`. The local fixture command exited 0 with 60 scenario rows, five replay/patch/window digest comparisons, two window stress cuts and three actual process kills. Strict TypeScript checking exited 0. An early run with a relative child database path failed before the crash barrier. Resolving the output directory in the runner fixed that route. All timings and byte figures above use the final absolute-child-path run. [Predictions](PREDICTIONS.md) · [Router and device fixture](fixture.ts) · [Runner](run.ts)

```sh
node tmp/2026-12-04-experiments/sol-return/run.ts measure tmp/2026-12-04-experiments/sol-return/local
verification/node_modules/.bin/tsc --noEmit --strict --target esnext --module esnext --moduleResolution bundler --allowImportingTsExtensions --typeRoots verification/node_modules/@types --types node tmp/2026-12-04-experiments/sol-return/{fixture,run}.ts
```

UNRESOLVED · Real app restart and viewport restore, actual mobile suspension, page-to-event handoff, real link time and compression, concurrent writers/readers, and cold device storage. Local design/evidence and the fixture are the source routes. The supplied client reports and raw link-hidden summary cover the pinned OpenCode client. The pinned vendor tree is absent from this checkout, so I did not inspect or rerun it. External research and new link runs were unnecessary for this scoped fixture and prior-client-evidence comparison.

## Comparison with the Router-side experiment

OBSERVED · The preceding device findings were written before opening the sibling directory. That pre-comparison file hashed to `5c9258f42e5e7c97dd9024b0909b1ef414921bf77887fc44a9eefb1054ec9`.

SOURCE · At the sibling's 10-hour live-only cut, a 50-record page was 62,220 B for all four arrangements and its full state was 20,845,187 B. Its replay of 100 turns was 3,789,243 B from the ordered log versus 3,656,745 B for coalesced state. The grouped-write run was 4,059,131 B versus 3,656,748 B. That is about 3.5% and 9.9% saved respectively. At five turns it already had 630,839 B to replay, while my lighter fixture sent 47,934 B. The sibling workload includes item opens, ends, a mid-item return cut, and a live suffix. Mine mostly sends finished items with three old-row changes. [Sibling warm reads](../record/tables/warm.md) · [Sibling cold and second-device reads](../record/tables/opens.md) · [Sibling workload](../record/tables/fixture.md)

SOURCE · At 10 hours the sibling's live-only latest-state arm used 21.39 MiB checkpointed versus 24.53 MiB for the log. The log sent already-packed durable event bodies and finished the 100-turn read in 4.16 ms p50 including UTF-8 serialization. Latest-state did it in 5.83 ms, a log plus indexed projection in 8.92 ms and a log plus a distinct-ID scan in 18.27 ms. The log-backed arms store a pointer to a body rather than its second full copy. I measured separate device and read-query costs under a different host load and timing boundary. This is complementary evidence for storage and packing cost. [Sibling store implementation](../record/record-store.ts) · [Sibling write and disk receipts](../record/tables/writes-disk.md) · [Sibling warm receipts](../record/tables/warm.md)

SOURCE · The sibling's Router-side kill in the middle of an open item lost all 621 shown provisional bytes in live-only mode, or recovered 460 B when some batches had committed. Its durable frontier survived consistently and it wrote explicit interruption markers. My kill covered the opposite end of the sync path, with a device deriving rows and committing its cursor. Together they show why a device's committed revision and an open item's provisional offset need separate recovery. [Sibling process-kill receipts](../record/tables/kill.md)

INFERRED · Both experiments support a separate bounded window and a replay budget measured in bytes. Our absolute sizes differ where the turn mix and phase differ. Coalescing can save more than my finished-item fixture showed, particularly when the Router logs intermediate changes. The savings here are small compared with choosing a window over megabytes of replay. The choice between authoritative ordered history and latest state still depends on whether the product needs the intervening facts, including what safely preserves a live OpenCode view. The Router evidence strengthens the case for testing a log with an indexed, pointer-based view before duplicating bodies, and for defining the view's reset and retention semantics in either case.

## Spare Mac repeat

OBSERVED · After the shared measurement lock became available, the same fixture exited 0 on the spare Mac at 1-minute load 5.50 → 5.50, Node 26.13.0 / SQLite 3.54.1. Its full 60-case matrix was byte-identical to the local matrix. It reproduced all three SIGKILL outcomes and both tail-window stress cases. Anchored SQLite page p50/p95 was 0.028/0.037 ms warm and 0.548/0.788 ms for same-process reopen plus first read of the OS-cached file. At 100 turns its median Router replay/newest queries were 1.679/0.093 ms and its SQLite device apply-and-commit was 21.846 ms. Raw SQLite files remain on the spare Mac under `/private/tmp/claude-experiments-2026-12-04/sol-return/run-lbP5Y1`. The shared lock was released. [Spare receipt](spare/results.json)
