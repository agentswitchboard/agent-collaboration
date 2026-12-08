# Translating-layer cost benchmark (synthetic)

Runtime: bun 1.4.4 (JavaScriptCore), Apple M4 Max, 16 cores. Shared busy machine: load average 4.6 to 8.5 (1 min) and 8 to 15 (15 min) during the runs; each output file records load before and after. All data is seeded random filler (seed 20261203); no real transcripts, no network.
Timing method: 1 discarded warm-up run, then 7 measured runs; each run is hundreds to thousands of iterations; tables show median and worst run (per-op mean). Memory: a fresh process per run (1 warm-up + 7), Bun.gc(true) twice before each reading.

Files: gen.ts (generator + converter), bench.ts (all measurements), out-*.txt (raw outputs of the last run).

## Rerun
    cd tmp/2026-12-03-first-principles-experiments/shim-cost
    B=/opt/homebrew/bin/bun
    $B gen.ts                      # generator distribution
    $B bench.ts mem                # 1. memory
    $B bench.ts page               # 2. page building
    $B bench.ts update             # 3. applying an update
    $B bench.ts tail               # 4. working out an addition
    $B bench.ts sustained 363 60 whole   # 5. also: 363 60 tail, 2400 60 whole, 2400 60 tail

## Generator distribution (10,206 items, seed fixed)
| series | n | median | p90 | p99 | max |
|---|---|---|---|---|---|
| item JSON bytes | 10206 | 800 | 4983 | 27318 | 233085 |
| assistant text bytes | 3560 | 176 | 2114 | 5511 | 24907 |
total JSON bytes for 10206 items: 27524538 (mean 2697); kinds: {"text:assistant":3560,"text:user":1049,"reasoning:assistant":1464,"tool":4133}
first 378 items total bytes: 1271436  first 2000: 5793306

Target: item median 830, p99 27,500, max 235,000; assistant text median 167, p90 2,100, p99 4,300, max 25,900. Got item 800 / 27,318 / 233,085; assistant text 176 / p90 2,114 / p99 5,511 / max 24,907. Assistant text tail is a little heavy at p99. The 378- and 2,000-item sessions are the first 378 / 2,000 items of the same seeded stream.

## 1. Memory
load before: 6.17 12.31 14.81
| items | representation | heapUsed MB (med / worst) | RSS MB (med / worst) | JSON bytes of what is held (MB) |
|---|---|---|---|---|
| 378 | parsed (378 held) | 1.4 / 1.4 | 3.2 / 3.2 | 1.27 |
| 378 | raw (378 held) | 1.4 / 1.4 | 2.4 / 3.2 | 1.27 |
| 378 | window200 (200 held) | 0.6 / 0.6 | 3.2 / 3.6 | 0.53 |
| 2000 | parsed (2000 held) | 6.3 / 6.3 | 9.6 / 10.2 | 5.79 |
| 2000 | raw (2000 held) | 6.3 / 6.3 | 12.1 / 13.0 | 5.79 |
| 2000 | window200 (200 held) | 0.8 / 0.8 | 6.3 / 7.2 | 0.60 |
| 10206 | parsed (10206 held) | 29.2 / 29.2 | 48.9 / 51.0 | 27.52 |
| 10206 | raw (10206 held) | 29.1 / 29.1 | 78.1 / 79.7 | 27.52 |
| 10206 | window200 (200 held) | 0.9 / 0.9 | 13.3 / 14.6 | 0.65 |
load after: 5.92 12.15 14.74

Notes: heapUsed is JSC heap after a forced full GC (stable run to run, since the data is deterministic). RSS is noisier and includes allocator slack from generation, so RSS can exceed heap (raw strings at 10,206: 79 MB RSS vs 29 MB heap). The heap cost of parsed objects is almost the same as raw strings because large strings dominate bytes; parsed would cost relatively more for many small items.

## 2. Build a page (convert + JSON.stringify)
load before: 5.92 12.15 14.74
| session items | page size | µs per page (med / worst of 7 runs) | pages/s (med) | mean output KB |
|---|---|---|---|---|
| 378 | 20 | 28.9 / 30.7 | 34661 | 41.7 |
| 378 | 200 | 328.0 / 361.7 | 3049 | 530.4 |
| 2000 | 20 | 28.6 / 30.5 | 35010 | 44.3 |
| 2000 | 200 | 385.5 / 396.6 | 2594 | 586.1 |
| 10206 | 20 | 55.9 / 57.9 | 17891 | 78.6 |
| 10206 | 200 | 426.5 / 438.1 | 2345 | 654.8 |
load after: 5.92 12.15 14.74

The window of "newest N" slides over the newest 50 positions per iteration so one big item does not decide the result; the output size per page still depends on which items are newest (10,206-item session has a few large items near the end, hence bigger pages).

## 3. Apply one update
Frame sizes shown are actual (the 100 B target has a 153 B minimum envelope). 1 in 8 frames is a new id (push), the rest replace an existing item. Each update emits 1 to 3 small events, all stringified. Store of 2,000 items.
load before: 5.92 12.15 14.74
| frame bytes (actual) | µs per update (med / worst) | updates/s one core (med / worst-run) | of which JSON.parse µs (med) |
|---|---|---|---|
| 153 | 0.32 / 0.37 | 3159348 / 2731621 | 0.15 |
| 4096 | 0.57 / 0.74 | 1745010 / 1346763 | 0.63 |
| 51200 | 3.74 / 4.42 | 267167 / 226039 | 3.14 |
load after: 5.92 12.15 14.74

## 4. Tail from whole text (ns per op)
load before: 5.92 12.15 14.74
| text size | method | ns per op (med / worst) |
|---|---|---|
| 1024 | tail = whole.startsWith(prev) ? whole.slice(prev.length) : null (verified prefix) | 43 / 48 |
| 1024 | tail = whole.slice(prev.length) (length only, unverified) | 12 / 16 |
| 1024 | verify only last 64 chars of prev, then slice (cheap guard) | 16 / 28 |
| 1024 | stream already sends tail: read delta field (no diff) | 3 / 4 |
| 1024 | JSON.parse of whole-text frame (1049 B) | 148 / 171 |
| 1024 | JSON.parse of delta-only frame (26 B) | 50 / 53 |
| 26624 | tail = whole.startsWith(prev) ? whole.slice(prev.length) : null (verified prefix) | 640 / 641 |
| 26624 | tail = whole.slice(prev.length) (length only, unverified) | 13 / 30 |
| 26624 | verify only last 64 chars of prev, then slice (cheap guard) | 23 / 37 |
| 26624 | stream already sends tail: read delta field (no diff) | 2 / 3 |
| 26624 | JSON.parse of whole-text frame (26649 B) | 1508 / 1563 |
| 26624 | JSON.parse of delta-only frame (26 B) | 51 / 61 |
| 240640 | tail = whole.startsWith(prev) ? whole.slice(prev.length) : null (verified prefix) | 4875 / 5017 |
| 240640 | tail = whole.slice(prev.length) (length only, unverified) | 7 / 17 |
| 240640 | verify only last 64 chars of prev, then slice (cheap guard) | 23 / 25 |
| 240640 | stream already sends tail: read delta field (no diff) | 3 / 4 |
| 240640 | JSON.parse of whole-text frame (240665 B) | 13823 / 14506 |
| 240640 | JSON.parse of delta-only frame (26 B) | 49 / 157 |
load after: 5.92 12.15 14.74

"Stream sends the tail" row is only a field read (floor). The real saving is the parse row: parsing the whole-text frame costs 148 ns / 1.5 us / 13.8 ms per frame at 1 KB / 26 KB / 235 KB versus about 50 ns for a delta-only frame.

## 5. Sustained (60 s each, one run each, 10 ms scheduling tick)
Updates are produced and consumed in one process, one thread. "whole" = whole text in each frame, consumer parses, diffs with startsWith+slice, stores, emits 2 to 3 events. "tail" = frame carries only the 5-byte piece.
{"rate":363,"variant":"whole","seconds":60,"wallSec":60,"scheduled":21780,"processed":21777,"finalTextBytes":108885,"bytesParsed":1186650507,"MBparsed":1186.7,"eventBytes":2021360,"consumerCpuSec":2.66,"producerCpuSec":0.04,"consumerBusyPct":4.4,"maxBacklogUpdates":10,"tickLateMs":{"p50":0.95,"p99":2.39,"max":18.17},"loadBefore":"5.84 12.03 14.68","loadAfter":"5.95 11.02 14.12"}
{"rate":363,"variant":"tail","seconds":60,"wallSec":60,"scheduled":21780,"processed":21777,"finalTextBytes":108885,"bytesParsed":1088850,"MBparsed":1.1,"eventBytes":2021360,"consumerCpuSec":0.08,"producerCpuSec":0.01,"consumerBusyPct":0.1,"maxBacklogUpdates":10,"tickLateMs":{"p50":1.08,"p99":2.01,"max":18.6},"loadBefore":"5.95 11.02 14.12","loadAfter":"5.24 9.89 13.49"}
{"rate":2400,"variant":"whole","seconds":60,"wallSec":60,"scheduled":144000,"processed":141563,"finalTextBytes":707815,"bytesParsed":50107073228,"MBparsed":50107.1,"eventBytes":13139908,"consumerCpuSec":38.1,"producerCpuSec":1.09,"consumerBusyPct":63.5,"maxBacklogUpdates":2380,"tickLateMs":{"p50":0.64,"p99":4753.04,"max":15408.53},"loadBefore":"5.24 9.89 13.49","loadAfter":"6.16 9.39 13.06"}
{"rate":2400,"variant":"tail","seconds":60,"wallSec":60,"scheduled":144000,"processed":143982,"finalTextBytes":719910,"bytesParsed":7199100,"MBparsed":7.2,"eventBytes":13364424,"consumerCpuSec":0.16,"producerCpuSec":0.02,"consumerBusyPct":0.3,"maxBacklogUpdates":57,"tickLateMs":{"p50":1.11,"p99":2.1,"max":16.83},"loadBefore":"6.16 9.39 13.06","loadAfter":"4.56 8.31 12.40"}

Re-runs of 2400 whole after adding tick-body timing and RSS:
{"rate":2400,"variant":"whole","seconds":60,"wallSec":60,"scheduled":144000,"processed":140527,"finalTextBytes":702635,"bytesParsed":49376409882,"MBparsed":49376.4,"eventBytes":13043735,"consumerCpuSec":38.14,"producerCpuSec":0.99,"consumerBusyPct":63.6,"maxBacklogUpdates":3285,"tickLateMs":{"p50":0.47,"p99":2255.16,"max":12906.93},"loadBefore":"4.59 8.25 12.36","loadAfter":"6.64 8.11 12.02","rssMB":1870,"cpuUserSec":39.2,"cpuSysSec":3}
{"rate":2400,"variant":"whole","seconds":60,"wallSec":60,"scheduled":144000,"processed":138491,"finalTextBytes":692455,"bytesParsed":47956109516,"MBparsed":47956.1,"eventBytes":12854742,"consumerCpuSec":38.71,"producerCpuSec":1.14,"consumerBusyPct":64.5,"maxBacklogUpdates":5224,"tickBodyMs":{"p50":5.02,"p99":59.58,"max":2174.86},"tickLateMs":{"p50":0.55,"p99":6990.85,"max":18682.94},"loadBefore":"6.36 8.01 11.94","loadAfter":"7.67 7.94 11.63","rssMB":976,"cpuUserSec":39,"cpuSysSec":2.9}

Reading: at 363/s whole-text costs 1.19 GB parsed and 2.7 s CPU (4.4% of a core), keeps up (tick lateness p99 2.4 ms). At 2,400/s whole-text parses about 48 to 50 GB, burns 38 s of consumer CPU in 60 s, falls behind (processed 138,491 to 141,563 of 144,000; backlog up to 3,285 to 5,224 updates; one tick body up to 2.2 s). The tail-only stream at 2,400/s parses 7.2 MB, 0.16 s CPU, keeps up. tickLateMs for the overloaded case is cumulative schedule lag (ticks run back-to-back while behind), not a single block; single blocks are in tickBodyMs.

## Surprises
- Overloaded case: process CPU was about 42 s of 60 s wall (consumer 38 s plus producer 1 s), yet it still fell behind by tens of seconds. About 20 s of wall is not in my timed sections. Not diagnosed (GC of ~50 GB of short-lived strings, memory pressure up to 1.9 GB RSS, or machine contention are candidates). Reproduced in 3 of 3 runs.
- startsWith verification of a 235 KB prefix costs 4.9 us, but parsing the 235 KB frame costs 13.8 ms: the diff is not the expensive part, the parse is (about 2,800x).
- Raw JSON strings use the same heap as parsed objects here; windowing to 200 items cuts heap to under 1 MB.

## What this does not show
- Not the real client, not the real item type, not the real transport (no socket, no UTF-8 decode of bytes, no backpressure, no SSE framing).
- Synthetic filler text (random syllables, 3% newlines) compresses and parses differently from real transcripts; escape-heavy content (quotes, unicode, backslashes) would parse slower. All frames are ASCII/latin1 (JSC one-byte strings); non-Latin1 text would double string memory and slow parse.
- Single process, one thread; producer and consumer share the event loop, so the sustained figure is pessimistic for a split design and ignores the real client's rendering cost.
- Memory runs use one fixed seed, so the spread shown is process noise only, not data variance. Page and update timings are warm, hot-loop numbers (JIT warmed, caches hot); a cold first request will be slower.
- Sustained test: one 60 s run per cell (plus two repeats for the overloaded cell); busy shared machine, so lateness figures at the millisecond level are noisy.
- Event-loop delay was measured with my own 10 ms timer lateness, not perf_hooks.monitorEventLoopDelay.
