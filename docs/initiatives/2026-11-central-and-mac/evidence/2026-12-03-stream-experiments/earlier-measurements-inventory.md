# What we have already measured (numbers only, no session content)

Prefixes. I = docs/initiatives/2026-11-central-and-mac. E1 = I/evidence/2026-12-01-storage-measurements. E2 = I/evidence/2026-12-02-event-log-measurements. E3 = I/evidence/2026-12-03-opencode-surface-map. E3b = I/evidence/2026-12-03-opencode-screen-events. SS = I/projects/2026-11-session-stream. N26 = SS/evidence/2026-11-26-storage-measurement (and -2). DG = I/projects/2026-11-daemon-gateway-tui.
Lines for .html files are source lines (tags stripped, line numbers preserved). Machine for all of E2 and Nov 26: Apple M4 Max, 64 GiB, APFS SSD, shared with other agents (load average 5-45 in E2, 12-44 in search-scope).
No session content was read or copied; I ran no program. The 2026-11-25-reading-and-checks folder holds code reviews and investigations and no streaming sizes or timings (checked by grep; only unrelated timeouts such as a 300 s login callback).

(The tables are in the final report; this file is the same content.)

## 1. Sizes
| number | measures | conditions | where |
|---|---|---|---|
| event median 831 / p99 27,576 B (Claude); 409 / 54,712 (Codex); 317 / 6,504 (Cursor) | bytes per finished-item event, D22 cuts applied | real logs reshaped to Router-shaped events, odd-numbered sessions: Claude 17 sess 2,732 ev; Codex 11 sess 1,041; Cursor 20 sess 3,739 | E2 README:25-29 |
| raw log row median 1.35 KB, p99 34-40 KB | bytes per row of Claude's own log (not Router items) | 55 real logs, 315 MiB (40 largest 193 MiB; 15 typical 122 MiB) | E1 README:16 |
| 34,061 events, 70,212,314 B; mean about 2,061 B (derived); largest event 235,775 B; largest session 10,206 events | whole sample | 90 sessions (Claude 32, Codex 18, Cursor 40), real-shaped | E2 tiered-store-prototype/NOTES.md:25-27 |
| about 378 events per session (derived 34,061/90); about 18.7 events per sealed turn (derived 29,900 events / 1,597 frames) | mean items per session / turn | same | NOTES.md:25, 38 |
| per-turn raw size p50 10,250 B, p99 510,234 B, max 1,372,449 B | bytes of one turn | same | NOTES.md:144 |
| per-turn raw p50 18,767 / p99 516,389 / max 1,611,025 (Claude); 11,765 / 833,090 / 1,393,025 (Codex); 4,596 / 73,641 / 87,096 (Cursor) | same, other sample | Claude 32 sess 17,380 ev 33.8 MiB; Codex 18 sess 8,927 ev 28.3 MiB; Cursor 40 sess 7,852 ev 5.1 MiB | E2 frame-size-notes.md:37,44,51 |
| whole session raw: median 513,223 B, p99 16.2 MB (Claude); 381,324 / 18.4 MB (Codex); 68,640 / 953 KB (Cursor) | bytes per session | same | frame-size-notes.md:43,50,57 |
| session files 300 KB to 80 MB (Cursor 30 KB to 80 MB) | sample range | up to 40 files per kind spread by size, over 20 events | E2 README:13 |
| reply text median 167 B, p90 2,126, p99 4,334, max 25,884 (1,992 replies) | assistant text block size | 40 largest Claude logs | E2 README:41; event-log.html:47 |
| split of log bytes: messages 2.0-2.1%, tool calls and results 16-23%, images 8.5-16%, rest is Claude bookkeeping | where bytes go | both sets | E1 README:19; storage-options.html:50-52 says images "9 to 16%" |
| bookkeeping: second copy of tool results about 10%, API request copies 17%, hooks 9%, injected 6%, envelope 15%, conversation 27% | same | both sets | E1 README:20 |
| per-line envelope about 150 B around a few bytes of added text | cost of a one-piece line | stated, not measured in the folder | SS/index.html:125 |
| synthetic hour: 840 items, 11,100 updates, 7,020,000 B final payload, 48 tool outputs of 100,000 B; ten hours 8,400 items, 111,000 updates, 70.2 MB | fixture size, not real | made up: 60 turns/hour, 185 updates per turn, 200 B user msg, 2,000 B replies, 4,000 B tool output | N26/results.md:9-15 |
| 7.3 MiB per synthetic hour kept as latest-state rows (closed 7,688,192 B); 15.6 MiB if whole item kept per change; 7.8 MiB text deltas | disk per hour | synthetic | storage-what-the-router-keeps.html:113; N26/results.md:47-53,56 |
| 1,992 replies; "heavy hour 7.3 MiB without limits" | claim | cites 26 Nov | SS/specification.html:289 |
| tool text sizes: indexed output text cut to 48 KiB head + 16 KiB tail above 64 KiB; indexed "asked" text capped 2 KiB (105 of 184 command-line messages hit it) | cut sizes | rules, plus count | E2 search-scope/overlap-NOTES.md:41; SS/specification.html:508; search-scope/NOTES.md:41 |
| tool-writes-to-other-sessions: 59 messages about 165 KB, 103 sub-agent prompts about 158 KB, 184 CLI messages about 477 KB | text sizes | 95 sessions | SS/specification.html:513 |
| sealed frame raw: p50 295,053 / p99 871,564 / max 1,612,863 B at 256 KiB policy (Claude) | frame sizes | Claude 32 sess | frame-size-notes.md:40 |
| images: bytes share only (8.5-16% of raw as base64); image count printed by script but not recorded; no per-image size | image size | not recorded | E1 README:19, measure-compression.mjs:36 |
| diff sizes | none measured. Limit chosen only (all diffs in one item 192 KiB) | | SS/design-decisions.ts:311 |
| compaction effect: 8 compacted Claude sessions loaded return 268-1,631 messages vs 2,100-7,617 in the file; 443 compact boundaries in 62 files (417 auto, 26 manual) | size of replayed history | local transcripts | E2 compaction-and-load-survey.md:46-47 |

## 2. Rates
| number | measures | conditions | where |
|---|---|---|---|
| Claude 31 pieces at 46.88 a second, 23.26 B each | agent text pieces in one live answer | ONE real answer, debug Router, 26 Nov, ACP | SS/design-assumptions.ts:11; I/projects/2026-11-harness-contract/plans/2026-11-25-part-two-the-rest-of-the-contract.md:397 |
| Cursor 187 pieces at 363.17 a second, 4.65 B each | same | ONE real answer | same; SS/index.html:125 |
| A1 (one record per piece is fast enough) is status "open"; an hour of real work was never recorded | | | SS/design-assumptions.ts:5-12 |
| arithmetic: 167 B reply = 4 pieces; 4.3 KB = 87; 25.9 KB = 518 (piece size 50 B ASSUMED); whole item resent per piece: 0.4 KB, 190 KB, 6.7 MB vs 0.3, 8.7, 52 KB with additions | read traffic per reply | arithmetic on measured reply sizes | SS/event-log.html:203-209 |
| synthetic burst: 185 updates per turn spaced 20 ms (50/s for 3.7 s, derived), one turn a minute; 100 ms window gives 5 updates per batch | what the Nov 26 tests replay | made up | N26/results.md:15 |
| replay pacing: 10 emitters, 0-20 ms random gap per event; prompt every 200 ms | E2 file-arrangement load | synthetic pacing of real-shaped events | E2 file-arrangement/NOTES.md:36-41 |
| hour of ten sessions written in about 3 s | load factor vs real | | SS/storage-the-tables.html:364 |
| OpenCode batches additions at 100 ms and never saves them; client flushes events in 10 ms batches | batching constants read from source | vendored OpenCode 521ceac | SS/design-decisions.ts:442; E3/screen-experiment/NOTES.md:124; DG/2026-12-03-findings.html:108 |
| TUI polls a running shell's output about every 1 s | poll rate | observed in experiment | E3/screen-experiment/NOTES.md:229; E3b/NOTES.md:258 |
| burstiness: only the two single-answer samples above and the synthetic burst. No real-hour rate, no peak, no inter-event gap distribution | | | |

## 3. Timings
| number | measures | conditions | where |
|---|---|---|---|
| append event+item+FTS: NORMAL p50 91-97 us, p99 4.4-5.3 ms; FULL p50 132-141 us, p99 8.0-8.1 ms; FULL+fullfsync p50 5,123 us, p99 25.4 ms | per-event write to SQLite | 34,061 events, single writer, WAL, M4 Max, load 12-20, tails noisy | E2 tiered NOTES.md:105-111 |
| without FTS: p50 37 us, p99 129-136 us; by size <4 KiB p50 75/p99 1,910 us; 4-32 KiB 176/3,410; >=32 KiB 563/9,460 | event write | same | NOTES.md:118-127 |
| append by index scope: S0 none p50 63-75 us; S1 65-80; S2 103-115; S3 114-120 (p99 0.5-7.8 ms, max up to 7.1 s noise) | write cost vs indexed rows | 90 sessions 34,649 ev, FULL, load 12-44 | E2 search-scope/NOTES.md:67-73 |
| search lag behind save, 64-row/100 ms batches: S2 p50 5.0-7.1 ms, p99 96-112 ms; supplementary quiet-ish runs p50 3.6-4.2, p99 15.9-95 ms | time from event commit to indexed | same | search-scope/NOTES.md:90,116-122 |
| batch index tx p50 595-692 us, p99 38-96 ms (S2); 1.5-1.8 ms/42-118 ms (S3) | indexing one batch | same | NOTES.md:90,93 |
| optimize 267-523 ms | FTS optimize | 23,895-row index | NOTES.md:165-169 |
| awaited prompt write (ops) p50 0.1 ms, p99 10.3 (own file), 14.9 (same file FIFO), 12.8 (prompts first), 12.6 (two connections), max 61-187 ms; with fullfsync p50 5.3-11.7 ms, p99 26.6-482 ms, max 90 ms to 14.7 s | caller-waited write beside event saves | 37,073 events, 2 rounds of 3 planned, load 5-45 | E2 file-arrangement/NOTES.md:89-98 |
| event save in that run p50 0.2 ms, p99 8.9-15 ms; fullfsync p50 9.8-12.4 ms, p99 70-202 ms | | same | NOTES.md:91-98 |
| 26 Nov: awaited write typical 0.5 ms, slow 1 in 100 1.3-2.3 today, 2.8-8.0 with view writes (writer first), 9.3-10.6 FIFO; worst one 4,179.6 ms (4,179.476 queued, 0.150 SQL) | caller write beside view batches | synthetic, ten sessions an hour each squeezed to ~3 s, 3 runs, test suite running | SS/storage-the-tables.html:358-365; N26-2/results.md:3,13-24 |
| view batch (5 upserts) median 0.58-0.63 ms, p99 3.3-8.2 ms, worst up to 8.4 s | | same | N26-2/results.md:49-62 |
| synthetic per-update flush: SQLite per update median 70 us, p99 320-540 us, worst 5.9 ms to 2.02 s (10 concurrent); per 100 ms median 77-89 us, p99 364-502 us; per turn median 1.26-1.32 ms | cost per update | synthetic, each scenario ONE run, cache warm | N26/results.md:31-39 |
| file shape per update median 4.0-4.4 ms (fsync per turn) | | synthetic | N26/results.md:25-30 |
| open whole session: SQLite 2.7-3.0 ms (1 h, 840 items), 28.7-29.7 ms (10 h, 8,400 items); file rebuild 4.1-6.5 ms / 42.7-65.7 ms | read a whole view from disk | synthetic, median of 10, warm cache | N26/results.md:67-83 |
| read page of 50: SQLite 0.28-0.35 ms newest, 0.21-0.31 previous at both sizes; file 3.9-7.8 ms (1 h), 43-78 ms (10 h) | | same | N26/results.md:75-83 |
| page(50) real-shaped, largest session 10,206 items: hot p50 55-56 us, p99 92-133 us; cold sealed p50 458-546 us, p99 557-9,515 us (no frame cache, 200 calls) | page read | E2 prototype | E2 tiered NOTES.md:150 |
| read_after 500 spanning cold+hot: hot p50 139-144 us; cold 535-665 us (returned 263-361 events) | catch-up read | same | NOTES.md:152-153,157 |
| rebuild items+FTS from both tiers 1.6 s for 34,061 events | rebuild | same | NOTES.md:88 |
| decode one frame: p50 0.019/0.193/0.498 ms at per-turn/256 KiB/1 MiB (Claude); p99 0.39/1.19/8.6 ms; Codex 256 KiB p99 6.3 ms (one 1.44 MB frame, load stalls; fastest pass 0.91 ms); whole session decode p99 11-18 ms | zstd decode, Node | M4 Max, load 7-40, no frame cache, Node not Rust | E2 frame-size-notes.md:37-50,63-76 |
| seekable read of one 166 KB frame from a 63-frame file: 151 us, 33,637 compressed B read | | zeekstd 0.6.3, local file | frame-size-notes.md:99 |
| compress 0.42 ms / decompress 0.18 ms for a 384 KiB slice | zstd-3 | 200 runs | E1 README:18; storage-options.html:69 |
| FTS per load: Turso 0.39 s + 0.57 s index vs SQLite ~1.0 s; Turso incremental 20.0 s for same load | engine comparison | | E2 turso-engine-notes.md:49 |
| SQLite WAL NORMAL single writer p50 23-33 us p99 93-1,469 us; FULL p50 50-77 us; 3,000 txns | engine baseline | | turso-engine-notes.md:86-92 |
| Router kill recovery: 100 aborts during seal and 50 SIGKILL during append all verified; 0 errors in 253,531 reads | correctness, not speed | | E2 tiered NOTES.md:38-41 |
| TUI startup (fixture shim, real compiled screen, ONE run): t=0 profile, 80-84 ms gateway inspect/observe/snapshot, 87 ms GET fs/list, 1,122 ms GET /api/event, 1,130 TUI sse connected, 1,162 first message page request, 1,221 last of 31 startup calls, 2,149 migration check | time to first calls | fixture session "ses_fixture" (tiny), not a long session | E3/tui-run/trace.jsonl records 1-39; DG/2026-12-03-findings.html:486-489 |
| the 1,000 ms gap: cause INFERRED (waitForThemeMode(1000)), "not timed" | | | E3/hiding-commands-branding-startup-NOTES.md:108-128; findings.html:495 |
| SSE keepalive every 15 s (16,122; 31,123; 46,123 ms) | | fixture | trace.jsonl records 40-43 |
| after SSE drop screen reconnects about 1.0 s later and refetches page limit=20 | reconnect delay | observed in experiment | E3/screen-experiment/NOTES.md:215,222 |
| refetch of page 36 ms after execution.succeeded | | fixture | screen-experiment/NOTES.md:135 |
| experiment script emits events 250 ms apart | synthetic scenario pacing, not a rate measurement | | screen-experiment/NOTES.md:24 |
| turn footer durations (2m 17s etc.) | fixture timestamps, not latencies | | screen-experiment/NOTES.md:80 |
| network or socket round trip: NONE. QUIC "proven only against a test peer", loopback only | | | DG/findings.html:106; DG/program-design.html:85 |
| end-to-end time: NONE | | | DG/one-pager.html:133 "No hop has been timed" |

## 4. Compression
| number | measures | conditions | where |
|---|---|---|---|
| whole file zstd-3 5.7x; each row alone 2.4x; per row with dictionary 3.3x; images about 1x | Claude's own log rows | 55 logs 315 MiB; dictionary trained on 10 large logs, applied to typical set | E1 README:16-17; storage-options.html:65-68 |
| shaped events: row 2.8x / 3.2x / 1.7x (Claude/Codex/Cursor); row+own dict 3.3/3.6/2.9; row+shared dict 3.3/3.6/2.7; frame per turn 4.0/3.9/3.3; session L3 4.4/4.6/4.4; session L19 5.3/5.7/5.0 | by granularity | odd sessions, dicts trained on even sessions | E2 README:25-29 |
| frame policies Claude/Codex/Cursor: per turn 3.62/4.08/3.40; 16 KiB 3.69/4.23/3.73; 64 KiB 3.83/4.43/4.06; 256 KiB 4.05/4.71/4.35; 1 MiB 4.28/5.00/4.49; 4 MiB 4.42/5.17/4.49; whole 4.44/5.23/4.49 | frame size | all sampled sessions, 16 B index per frame | frame-size-notes.md:35-57 |
| 256 KiB frames reach 90-97% of whole-session ratio | | | frame-size-notes.md:107 |
| level sweep at 256 KiB (Claude): L3 4.05x 453 MB/s, L9 4.47x 118, L19 4.77x 3 MB/s | compress speed | Node single thread, loaded | frame-size-notes.md:86-91 |
| zstd CLI 1.5.7 1 KiB blocks: compress 275-308 MB/s, decompress 690-775 MB/s with dictionary; 212-216 and 490-526 without | | | E2 README:31 |
| on-wire claim: turn together 3.3-4.0x, single event 1.7-3.2x at about 215 MB/s | proposed transport compression | measured on stored events, NOT on the wire | SS/transport.html:258,262 |
| on disk: rows 113.7 MB (1.62x of 70.2 MB raw); sealed 60.9 MB (44.8 SQLite + 16.2 frames); sealed no search 35.0 MB; rows with body copy 193.0 MB; search index about 26 MB | | 34,061 events | E2 tiered NOTES.md:135-144 |
| FTS: messages 1.6 MiB text -> 2.7 MiB db; messages+tool text 14.1 -> 21.9 MiB; contentless about 1 and 8 MiB | | typical 15 logs | E1 README:21; storage-options.html:76-79 |
| index size by scope: 5.4% (S1), 13.6% (S2), 32.9% (S3) of 71.5 MB raw | | | search-scope/NOTES.md:67-73 |

## 5. Limits chosen in the design (and source)
| limit | source | where |
|---|---|---|
| frame 512 KiB; item 384 KiB; finished output 64 KiB (first 48 + last 16); running output latest 16 KiB; raw input 64 KiB; all diffs in one item 192 KiB | D22, owner chose 1 Dec; numbers "follow what T3 Code and Orca do" (diffs cut around 32 KiB), a proposal, not measured | SS/design-decisions.ts:298-314; SS/m3-stage-1-design.html:346-359 |
| additions at most about ten a second per reader, not saved | R37 | SS/design.ts:253,258 |
| viewer batches saves about every 0.1 s, one writer, caller write first | D17, measured 26 Nov | SS/program-design.html:186; storage-the-tables.html:352 |
| seal whole ended turns up to about 256 KiB plain per frame (frames seen 1.4-1.6 MB for one turn) | frame-size rule written before run | event-log.html:327-330; frame-size-notes.md:105 |
| page of 50 items (server contract); search batch 64 rows or 100 ms | design/prototype | design.ts:231,334; search-scope/NOTES.md:96-97 |
| screen page 20 messages; session list limit=50; shell output poll cap 1 MiB, 10 lines collapsed; SSE event cap 16 MiB (client); OpenCode trims tool output to 2,000 lines or 50 KiB | OpenCode source | DG/findings.html:403; E3/hiding-NOTES.md:176; E3b/NOTES.md:23,188 |
| current local wire: SSE frame up to 1 MiB (SSE_DATA_BYTES); QUIC proof reply up to 4 MiB (REPLY_LIMIT) | today's code; D22's 512 KiB is the planned limit | DG/program-design.html:84-85; SS/transport.html:121 |
| Quinn idle timeout 30 s default, keep-alive off by default; stream/connection windows, keep-alive interval, blocked-write deadline NOT chosen | documentation read, not measured | SS/transport.html:239,293 |
| OpenTUI connect timeout 2,000 ms; theme wait 1,000 ms; frame batch 10 ms | source | hiding-NOTES.md:122-124 |
| hub to reader: "bounded channel per session", slow reader cut off | capacity value not stated in any page, only anchor provider_session_event_hub.rs:48,75 | DG/findings.html:105 |
| "Memory on every hop is one frame" | design claim | transport.html:242 |

## 6. Memory
No measurement of memory (client, shim, gateway, daemon or Router, per session or total) exists. DG/findings.html:276 says plainly that TUI memory for a long session is unmeasured. E2 measured disk only. Only memory-like numbers are the 4 MiB WAL/shm working files per hour of synthetic work (N26/results.md:53-61).

## Differences between files for the same thing
- Whole-session zstd-3: 5.7x (E1, Claude raw log rows) vs 4.4/4.6/4.4 (E2 README, odd sessions) vs 4.44/5.23/4.49 (frame-size-notes, all sessions). Codex 4.6 vs 5.2 is the same data type, different sample.
- Row alone: 2.4x (E1 raw log rows) vs 2.8x Claude / 3.2x / 1.7x (E2 shaped events).
- Per-turn frame: 4.0/3.9/3.3 (E2 README) vs 3.62/4.08/3.40 (frame-size-notes) vs "3.3 to 4.0" (transport.html:258).
- Row size: median 1.35 KB p99 34-40 KB (E1) vs 831 / 27,576 (E2, Claude).
- Page of 50: 0.3 ms (N26, synthetic, 840-8,400 items; program-design.html:187 repeats "within 1 ms (0.3 ms)") vs 0.06 ms hot, 0.5 ms sealed (E2, real-shaped, 10,206 items).
- Cost of one append: "0.09 ms with FTS, 0.04 without" (event-log.html:455) vs "0.07 to 0.11 ms" (specification.html:516) vs tiered 91-97/37 us p50 vs search-scope 63-75 (none) to 103-115 (S2).
- Images share 8.5-16% (E1 README:19) vs 9-16% (storage-options.html:52).
- E1 inputs look internally inconsistent: 40 largest logs 193 MiB (4.8 MiB mean) vs 15 logs "every 25th by size" 122 MiB (8.1 MiB mean); every 25th cannot average larger than the largest 40. Not re-run (forbidden); flagged only.
- Frame/size caps for one item on the wire: 512 KiB (D22) vs 1 MiB today vs 4 MiB QUIC proof limit.
- The 4.2 s write is a stall of unknown cause in a test queue, quoted three ways: "4.2 s" (storage-options.html:195), 4,179.6 ms (N26-2), worst 4.18 s "one of 4,180" (tables page:358); consistent, but program-design.html:189 makes re-measure on a quiet Mac a gate on M4.

## NOT measured anywhere in these files
1. Per-hop latency: Router -> daemon -> gateway -> shim -> screen. No hop timed ("No hop has been timed", one-pager:133).
2. End-to-end agent-to-screen latency. Nothing, including the 10 ms client batch and 100 ms addition batch beyond reading constants.
3. Time to first screen opening a long session (page 20 vs whole history "Not measured", findings:189,197,403). Startup trace is on a tiny fixture only: 1,162 ms first message page request, 1,000 ms of it likely the terminal-theme wait (inferred, untimed).
4. Memory per open session or per client/shim/daemon; shim in-memory copy cost; TypeScript translation keeping up with a fast turn (findings:276).
5. Slow, lossy or high-latency link behaviour: QUIC only against a test peer on loopback; no bandwidth, loss, RTT or reconnect-time measurement; catch-up burst time for a long session over a network; window sizes unchosen.
6. Update rates during a live turn: two single-answer samples (47/s Claude, 363/s Cursor); no hour of real traffic (A1 open); no per-tool-output streaming rate; no peak or burst distribution; no Codex or Antigravity rate; no rate of items per second from the Router's hub.
7. Real Router-produced items: all sizes are Claude/Codex/Cursor logs reshaped by a script; Router items never measured. Antigravity absent; Cursor has no tool outputs.
8. Image sizes and counts; diff sizes; running-tool output growth.
9. Quiet-machine numbers: every E2 and Nov 26 number was taken at load 5-45; the 4.2 s stall unexplained, re-run planned.
10. Power loss durability; cold file cache reads (all warm); sealed reads with frame cache or Rust decoder; sealing running beside readers/writers under load; sustained ten concurrent live sessions (slots unbalanced, mostly 2-3 active).
11. Real client rendering cost (screen redraw time per event, fps), key-to-prompt round trip, prompt-to-first-token time.
12. Hub channel capacity and slow-reader cut-off point; gateway buffering.
