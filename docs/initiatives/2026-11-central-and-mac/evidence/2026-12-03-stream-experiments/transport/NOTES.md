# Transport experiment: one QUIC connection carrying a live text stream and a history transfer

Date: 2026-12-03, 22:52 to about 23:45 local. Throwaway code, synthetic bytes, loopback only. No product code changed.

Code and raw output: `/private/tmp/claude-501/-Users-shravansunder-code-projects-agentswitchboard-tui/b6c5a046-59b2-465e-b566-f57f0f06cf98/scratchpad/exp-transport/`
(`src/` Rust, `run.py` orchestrator, `report.py` tables, `out/` one directory per run holding `send.jsonl`, `recv.jsonl`, `relay.json`, `meta.json`;
`out-trial/` holds trial runs and superseded passes, kept as evidence). This is a session temp directory; a reboot can clear it.

## Versions

- quinn 0.11.12, quinn-proto 0.11.19, quinn-udp 0.5.16, rustls 0.23.48 (ring), rcgen 0.14.10, tokio 1.54.1, rustc 1.98.1.
- macOS Darwin 25.5.0, 16 cores, shared and busy: 1-minute load average ranged from about 5 to 23 during the runs (58 logged-in sessions,
  other agents working). Each table carries the load average at the start of its runs.
- Documentation: read the doc comments in the resolved crate sources under `~/.cargo/registry/src/` before use (the same text docs.rs
  renders for these versions): `TransportConfig` and its defaults, `SendStream::{write, write_all, set_priority, finish, stopped}`,
  `Connecting::into_0rtt`, `Endpoint::connect_with`, the rustls 0-RTT requirements, `congestion::BbrConfig`, and the stream write-limit
  code (`quinn-proto/src/connection/streams/{mod,state}.rs`).

## Setup

- `send` = QUIC server, stands in for the server. `recv` = QUIC client, stands in for the reader. `relay` = userland UDP relay between them.
- Self-signed certificate made by the sender at start (rcgen) and trusted by the receiver through a file.
- Relay, per direction, in this order: blackout drop, seeded random loss, rate cap, fixed one-way delay.
  - "RTT r" means a one-way delay of r/2 in each direction. "RTT 0" is plain loopback through the relay.
  - Loss p% is applied independently to every packet in BOTH directions (data and acknowledgements). Loss is random, not bursty.
  - The rate cap is strict serialisation at N bytes/s of UDP payload with a bounded tail-drop queue, each direction separately.
    Queue depth is my choice: 262,144 bytes for the 1 MiB/s cap (250 ms of link), 15,000 bytes for the 20,000 bytes/s cap (750 ms of link).
    Results on capped links depend on it.
  - The relay records its own lateness per packet (actual send minus intended release). Typical: median 0.02 to 0.07 ms, p99 under 0.2 ms
    in the light scenarios; p99 of a few ms during bulk transfers; isolated spikes up to about 85 ms when the machine was busiest.
- Clock: `SystemTime` (wall clock, microseconds), read by both processes on the same machine. Every frame carries the time it was produced.
  Frames are produced by a task independent of the stream writer, so time spent waiting for a blocked `write` counts as delay.
- Wire format on every stream: `[kind u8][len u32][payload]`. A live frame is exactly 100 bytes including that header.
- Every result is "reader holds the complete frame" (after `read_exact` returns), not "packet arrived".

## Transport settings used

All quinn defaults unless a row names an override. As printed by the processes at start:

| setting | value used | note |
|---|---|---|
| `max_idle_timeout` | 30,000 ms | default; effective timeout is the smaller of the two ends |
| `keep_alive_interval` | none | default; 5 s only in the two keep-alive rows |
| `stream_receive_window` | 1,250,000 bytes | default; per stream; this is what bounded sender-side backlog in T2(a) and T3 |
| `receive_window` (connection) | 2^62-1 (unlimited) | default |
| `send_window` | 10,000,000 bytes | default; per CONNECTION, across all streams; overridden to 2,048 / 8,192 / 32,768 (T3 latest-wins) and 65,536 (T2 extra rows), sender only |
| `max_concurrent_uni_streams` / `bidi` | 100 / 100 | default |
| congestion control | Cubic | default; BBR in one extra T2 row |
| `initial_rtt` | 333 ms | default; sets the first retransmission timer of a new connection to about 1 s |
| MTU | 1200 at start, discovery found 1452 | default |
| `send_fairness` | true | default; round-robin between streams of equal priority |

## What the numbers say

1. **Live stream alone (T1).** Median delay is half the round trip plus 0.3 ms at every loss level. Loss only shows in the tail: at 1% loss p99 is
   about one-way delay plus one round trip (20 / 76 / 228 ms at RTT 0 / 50 / 150), worst 24 / 137 / 248 ms; at 5% loss p99 41 / 116 / 377 ms, worst 80 / 197 / 484 ms.
   Nothing was lost or reordered in any run.
2. **Big transfer next to live text (T2).** Total history time is the same in all three arrangements.
   - One stream: live text is stuck behind history for seconds whenever the transfer is slower than instant (median 3.5 s at 1% loss, 1.1 s on a clean 1 MiB/s link).
   - Two streams: live median returns to within about 12 ms of normal when the network is not queueing (25.9 ms clean, 33 to 37 ms at 1% loss).
   - Stream priority: same median as no priority everywhere; better p99 on clean links only (57 vs 76 ms; 310 vs 543 ms).
   - Neither two streams nor priority helps against the bottleneck queue: on the clean capped link live median is 237 ms either way, which is the depth of
     the queue I configured (250 ms).
   - A small connection send window makes one stream workable (median 35 to 170 ms) but with two streams it starved the live stream for the length of the transfer.
3. **Slow reader (T3), 20,000 bytes/s.** Whole text on every piece: 14.7 MB sent for a 26 KB reply, reader up to 730 s behind, final text 754 s after the start.
   New piece only: 45 KB, 0.03 s behind. Latest-wins with a small send window: 0.49 MB, median 1.4 s and worst 3.0 s behind, final text 2 s after the last piece.
   Latest-wins with quinn defaults: about 60 s behind.
4. **Break in the link (T4).** A 3 s outage never killed the connection. After the link returned the next frame took 0.2 s (RTT 0), 0.96 s (RTT 50), 1.35 s (RTT 150);
   with other outage lengths anywhere from 0.08 s to 2.2 s. An outage longer than the 30 s idle timeout kills the connection at 30.0 s.
   Reconnect and resume from a frame number: 2 round trips with a full handshake (103 ms at RTT 50, 303 ms at RTT 150), 1 round trip with 0-RTT (52 ms, 152 ms).
   0-RTT worked in 75 of 75 attempts.
5. **Defaults observed.** Idle timeout 30 s, enforced by both ends. No keep-alive packets unless `keep_alive_interval` is set (one end is enough).

## Surprises

- `send_window` is per connection, and a writer blocked on it is woken without regard to stream priority. With that window small and a bulk stream running,
  a 100-byte write on the high-priority live stream blocked for up to 52.7 s.
- Stream priority did not move the median delay of the live stream in any condition.
- Latest-wins "write when the stream accepts more" does nothing useful with default windows: the stream accepts about 1.25 MB before it pushes back,
  which is a minute of data at 20 KB/s. The bound that matters is the receiver's per-stream window, not the sender's 10 MB send window.
- After an outage the wait for the first frame is set by where the sender's back-off timer happens to be: a 3.9 s outage recovered in 0.09 s, a 4.2 s outage in 2.23 s.
- The idle timeout ended a connection whose sender was writing frames the whole time (35 s outage).
- One lost handshake packet costs about 1 s (the first timer of a new connection comes from a fixed 333 ms guess, not the real round trip). Seen once, caused by my relay.
- quinn's BBR finished the lossy uncapped transfer 28 times faster than Cubic (1.59 s vs 44.5 s) but on the capped link it made live delay worse and dropped
  thousands of packets at the queue.
- Sending 23-byte pieces as they come doubles the bytes on the wire (91 KB for 45 KB of stream data: per-packet overhead), still about 175 times less on the wire than whole-text.
- The 0-RTT gain only appears if the server takes the connection with `into_0rtt()`; a server that awaits the handshake answers a 0-RTT request no sooner than a full handshake.
- Plain timers on this Mac are late by roughly a third of their length; a relay built on ordinary sleeps added 2 to 5 ms to every packet until rewritten.
- The harness itself caused two wrong readings before they were caught (see T4b notes) and one stall: an early logger flushed to disk while holding
  a lock and once held the sender's writer for about 160 ms. That run was set aside and repeated; a check of all 75 runs made before the fix found no other sender-side stall.
  The receiver has no equivalent check, so isolated worst values in runs made before the fix (T1, T2 a/b/c, T3, T4a, idle) could include such a stall.

## Results

### T1 baseline live stream (100-byte frames, 50/s, 20 s, one stream)

Delay = receiver holds full frame minus frame production time, ms. Pooled over runs; per-run p99 and worst listed.

| RTT ms | loss % | runs | frames got/sent | median | p99 | worst | per-run p99 | per-run worst | sender lost pkts | relay overshoot p50 / max ms | load avg at start |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 0 | 3 | 3000/3000 | 0.3 | 0.5 | 9.3 | 0.4 0.5 0.6 | 2.8 1.1 9.3 | 0 0 0 | 0.03 / 4.8 | 6.8/6.1/6.5 |
| 0 | 1 | 3 | 3000/3000 | 0.3 | 20.2 | 23.7 | 20.5 0.9 20.3 | 23.7 23.0 21.3 | 17 9 12 | 0.03 / 3.2 | 6.8/6.1/6.5 |
| 0 | 5 | 3 | 3000/3000 | 0.3 | 40.6 | 80.1 | 40.6 40.8 40.2 | 62.4 62.2 80.1 | 40 50 50 | 0.03 / 3.5 | 6.8/6.1/6.5 |
| 50 | 0 | 3 | 3000/3000 | 25.3 | 25.5 | 29.1 | 25.5 25.4 25.5 | 29.1 27.0 28.7 | 0 0 0 | 0.02 / 2.4 | 6.1/6.1/6.4 |
| 50 | 1 | 3 | 3000/3000 | 25.3 | 75.9 | 137.0 | 75.8 94.7 75.8 | 97.1 137.0 97.0 | 8 10 8 | 0.02 / 4.5 | 6.1/6.1/6.4 |
| 50 | 5 | 3 | 3000/3000 | 25.3 | 115.8 | 196.9 | 135.7 115.7 98.0 | 196.9 154.9 156.4 | 58 61 49 | 0.02 / 8.5 | 6.1/6.1/6.4 |
| 150 | 0 | 3 | 3000/3000 | 75.3 | 75.4 | 80.5 | 75.4 75.4 75.5 | 76.3 80.5 78.4 | 0 0 0 | 0.02 / 5.2 | 6.7/7.3/5.6 |
| 150 | 1 | 3 | 3000/3000 | 75.3 | 228.3 | 248.3 | 227.1 227.2 244.9 | 245.8 246.7 248.3 | 10 8 11 | 0.02 / 1.2 | 6.7/7.3/5.6 |
| 150 | 5 | 3 | 3000/3000 | 75.3 | 376.9 | 484.4 | 397.3 375.7 327.4 | 484.4 436.0 428.6 | 61 49 58 | 0.02 / 0.1 | 6.7/7.3/5.6 |

Observed:

- Median delay is the one-way delay plus about 0.3 ms at every loss level (0.3 / 25.3 / 75.3 ms). Loss does not move the median.
- No loss: p99 is within 0.2 ms of the median. The worst single frames (9.3, 29.1, 80.5 ms) are 4 to 9 ms above the median; the relay's own worst
  lateness in those runs was 2 to 5 ms, the rest is scheduling on a busy machine.
- With loss every frame still arrived, in order (3000 of 3000 in every cell). The cost is delay in the tail:
  1% loss: p99 20 / 76 / 228 ms and worst 24 / 137 / 248 ms at RTT 0 / 50 / 150. 5% loss: p99 41 / 116 / 377 ms and worst 80 / 197 / 484 ms.
- Share of frames more than 5 ms above the median: 1% loss: 1.3% (RTT 0), 3.6% (RTT 50), 8.5% (RTT 150); 5% loss at RTT 50: 20.6%.
  One lost packet delays more than one frame because the frames behind it on the same stream wait for the retransmission.

Inferred (fits the numbers, not separately instrumented): a lost packet on this thin stream is noticed when the next frame's packet (20 ms later)
is acknowledged, then retransmitted, so one loss costs about one frame interval at RTT 0 and about one extra RTT otherwise:
p99 at 1% loss is close to one-way delay + one RTT (75.9 vs 75, 228.3 vs 225).

### T2 live stream while 16 MiB of history is sent (RTT 50 ms)

Live delay is for frames produced between history start and the receiver holding the last history byte. ms. Pooled over runs.

| link | loss % | arrangement | runs | history time s (median; each run) | live median | live p99 | live worst | per-run worst | live median before history | longest wait from production until the stream accepted the live frame, ms (each run) | sender lost pkts | relay queue drops | relay lateness p99 ms (each run) | load avg at start |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| no cap | 0 | a | 4 | 1.11; 1.13 1.11 1.11 1.12 | 31.5 | 382.2 | 390.0 | 390.0 382.2 379.1 384.7 | 25.4 | 222.6 217.5 211.9 213.9 | 0 0 0 0 | 0 0 0 0 | 3.3 0.3 0.4 0.3 | 5.5/11.8/12.7/12.3 |
| no cap | 0 | b | 4 | 1.12; 1.12 1.31 1.12 1.11 | 25.9 | 76.4 | 105.2 | 68.3 105.2 54.8 55.3 | 25.4 | 2.5 4.6 2.1 1.8 | 0 0 0 0 | 0 0 0 0 | 0.4 80.1 0.4 0.5 | 5.8/10.6/10.6/10.7 |
| no cap | 0 | c | 4 | 1.12; 1.12 1.13 1.13 1.11 | 25.5 | 57.0 | 77.2 | 55.9 56.1 77.2 57.7 | 25.4 | 2.2 3.3 2.4 2.1 | 0 0 0 0 | 0 0 0 0 | 0.4 3.9 0.5 0.3 | 6.1/10.9/23.1/13.2 |
| no cap | 0 | a-sw64k | 3 | 14.12; 14.03 14.12 14.25 | 34.7 | 68.8 | 164.3 | 164.3 152.8 145.1 | 25.4 | 122.1 106.0 104.6 | 0 0 0 | 0 0 0 | 0.2 0.8 1.6 | 15.9/12.2/21.3 |
| no cap | 0 | c-sw64k | 3 | 14.13; 14.13 14.00 14.29 | 5550.9 | 13409.7 | 13831.1 | 13831.1 12705.3 8768.8 | 25.3 | 13804.8 12679.2 8743.4 | 0 0 0 | 0 0 0 | 0.3 0.8 2.8 | 15.9/12.2/21.3 |
| no cap | 0 | c-bbr | 3 | 0.89; 0.86 0.96 0.89 | 26.3 | 59.8 | 60.2 | 56.9 60.2 46.7 | 25.4 | 5.1 19.9 6.0 | 0 0 0 | 0 0 0 | 6.4 13.1 14.7 | 15.9/12.2/21.3 |
| no cap | 1 | a | 3 | 44.52; 43.96 51.20 44.52 | 3473.9 | 4674.9 | 5198.6 | 4565.2 5198.6 4347.9 | 25.3 | 738.2 1050.1 741.5 | 115 127 117 | 0 0 0 | 0.2 2.2 1.8 | 5.0/11.8/19.4 |
| no cap | 1 | b | 3 | 44.52; 43.92 50.64 44.52 | 36.9 | 82.9 | 185.6 | 119.0 135.8 185.6 | 25.3 | 0.2 1.9 1.9 | 115 127 117 | 0 0 0 | 0.2 1.4 2.0 | 5.4/7.7/13.5 |
| no cap | 1 | c | 3 | 44.29; 44.26 49.89 44.29 | 36.2 | 79.8 | 148.0 | 119.6 148.0 120.4 | 25.4 | 0.2 0.3 0.2 | 115 127 117 | 0 0 0 | 0.2 0.2 0.2 | 5.2/13.6/11.1 |
| no cap | 1 | a-sw64k | 3 | 47.28; 46.22 50.28 47.28 | 147.6 | 338.8 | 527.4 | 348.2 527.4 349.3 | 25.3 | 162.1 157.9 135.8 | 115 127 118 | 0 0 0 | 1.4 0.8 0.5 | 16.7/13.4/24.3 |
| no cap | 1 | c-sw64k | 3 | 47.05; 46.00 50.25 47.05 | 23541.0 | 48196.6 | 49612.3 | 45335.4 49612.3 46109.2 | 25.3 | 45280.4 49586.9 46083.7 | 115 127 118 | 0 0 0 | 1.1 0.7 0.4 | 16.7/13.4/24.3 |
| no cap | 1 | c-bbr | 3 | 1.59; 1.59 1.59 1.71 | 25.3 | 58.9 | 79.6 | 79.6 58.1 79.5 | 25.3 | 4.9 20.6 2.1 | 124 137 124 | 0 0 0 | 2.1 9.5 8.4 | 16.7/13.4/24.3 |
| 1 MiB/s cap | 0 | a | 3 | 16.57; 16.57 16.57 16.56 | 1115.8 | 1438.6 | 1616.2 | 1531.5 1541.0 1616.2 | 25.5 | 435.0 435.2 465.0 | 335 333 318 | 335 333 318 | 5.2 0.1 15.8 | 6.5/11.3/11.8 |
| 1 MiB/s cap | 0 | b | 3 | 16.58; 16.58 16.58 16.58 | 236.8 | 543.1 | 844.4 | 555.1 578.6 844.4 | 25.5 | 1.4 3.6 9.4 | 332 331 311 | 332 331 311 | 2.8 0.1 14.3 | 6.5/11.3/11.8 |
| 1 MiB/s cap | 0 | c | 3 | 16.58; 16.58 16.58 16.58 | 236.5 | 309.7 | 521.8 | 276.5 521.8 521.6 | 25.4 | 2.6 3.6 11.6 | 337 331 310 | 337 331 310 | 3.0 0.1 36.3 | 6.5/11.3/11.8 |
| 1 MiB/s cap | 0 | a-sw64k | 3 | 17.16; 16.96 17.16 17.67 | 39.9 | 69.7 | 146.1 | 145.8 141.0 146.1 | 25.5 | 87.8 86.9 88.6 | 0 0 0 | 0 0 0 | 0.0 0.1 7.3 | 22.9/9.1/14.6 |
| 1 MiB/s cap | 0 | c-sw64k | 3 | 17.27; 17.22 17.27 17.82 | 8665.7 | 17184.6 | 17681.4 | 17195.9 16246.8 17681.4 | 25.5 | 17169.3 16220.1 17655.7 | 0 0 0 | 0 0 0 | 0.1 0.1 14.6 | 22.9/9.1/14.6 |
| 1 MiB/s cap | 0 | c-bbr | 3 | 16.80; 16.69 16.88 16.80 | 271.7 | 730.0 | 882.7 | 882.7 870.1 882.5 | 25.5 | 0.5 1.6 4.9 | 8291 9288 11680 | 8291 9288 11680 | 0.1 0.1 16.2 | 22.9/9.1/14.6 |
| 1 MiB/s cap | 1 | a | 4 | 50.43; 51.99 47.21 51.33 49.53 | 3603.6 | 4888.5 | 5347.3 | 4923.5 4974.8 5002.0 5347.3 | 25.5 | 787.8 825.3 932.0 822.2 | 115 269 122 236 | 0 146 0 113 | 0.1 0.9 0.1 15.9 | 15.4/11.9/16.6/13.9 |
| 1 MiB/s cap | 1 | b | 3 | 51.71; 52.63 51.71 49.91 | 35.3 | 127.9 | 321.2 | 141.6 127.9 321.2 | 25.5 | 0.4 0.1 22.3 | 116 123 215 | 0 0 92 | 0.1 0.1 13.0 | 15.4/16.6/13.9 |
| 1 MiB/s cap | 1 | c | 4 | 50.80; 52.16 47.54 51.88 49.72 | 33.6 | 198.0 | 563.0 | 126.6 275.6 128.0 563.0 | 25.5 | 3.0 0.5 0.1 4.6 | 116 268 123 209 | 0 145 0 86 | 0.1 0.6 0.1 11.3 | 15.4/11.9/16.6/13.9 |
| 1 MiB/s cap | 1 | a-sw64k | 3 | 52.80; 52.80 54.34 52.25 | 170.1 | 407.2 | 545.6 | 517.0 545.6 501.2 | 25.4 | 171.9 259.2 185.2 | 115 123 122 | 0 0 0 | 0.4 4.0 0.9 | 20.0/9.5/22.5 |
| 1 MiB/s cap | 1 | c-sw64k | 3 | 52.38; 52.38 54.27 52.16 | 25977.5 | 51474.2 | 52715.9 | 51790.7 52715.9 49119.0 | 25.5 | 51759.8 52671.4 49089.7 | 115 123 122 | 0 0 0 | 0.3 3.8 1.5 | 20.0/9.5/22.5 |
| 1 MiB/s cap | 1 | c-bbr | 3 | 16.73; 16.71 16.73 16.82 | 272.4 | 844.4 | 1195.0 | 848.2 1195.0 876.8 | 25.5 | 0.3 11.8 10.8 | 7402 5816 10981 | 7228 5620 10741 | 0.1 8.0 7.7 | 20.0/9.5/22.5 |

Arrangements: `a` one stream, live frames interleaved with 16 KiB history chunks (every due live frame is written before the next chunk);
`b` two streams, same priority; `c` two streams, live stream at priority 1 and history at 0 (`SendStream::set_priority`).
Extra rows, not asked for, added because of what the first results showed: `a-sw64k` and `c-sw64k` are `a` and `c` with the sender's connection
`send_window` cut to 65,536 bytes; `c-bbr` is `c` with quinn's (experimental) BBR congestion controller instead of Cubic.
History starts 2 s after the live stream. Uncapped rows ran one at a time; capped rows and all extra rows ran three at a time.
The 1 MiB/s cap has a 262,144-byte queue. With 1% loss Cubic never reaches 1 MiB/s, so the cap barely binds in those rows.

Observed, the three arrangements asked for (quinn defaults):

- History transfer time does not depend on the arrangement: 1.11 to 1.13 s uncapped and clean (one run 1.31 s; it overlapped another batch and the relay
  was up to 80 ms late in it), 44 to 51 s uncapped at 1% loss (Cubic collapses to about 0.35 MB/s under random loss), 16.6 s on the clean 1 MiB/s link,
  47 to 53 s capped at 1% loss. The live stream costs the history nothing measurable.
- (a) one stream: live frames wait behind history bytes. Median / p99 / worst live delay: 31.5 / 382 / 390 ms uncapped clean (the transfer only lasts 1.1 s),
  3.47 / 4.67 / 5.20 s uncapped at 1% loss, 1.12 / 1.44 / 1.62 s capped clean, 3.60 / 4.89 / 5.35 s capped at 1% loss.
  Before the history starts the same stream delivers at 25.3 to 25.5 ms.
- (b) two streams, same priority: median 25.9 / 36.9 / 236.8 / 35.3 ms in the same four conditions; p99 76 / 83 / 543 / 128 ms; worst 105 / 186 / 844 / 321 ms.
- (c) two streams, live at higher priority: median 25.5 / 36.2 / 236.5 / 33.6 ms; p99 57 / 80 / 310 / 198 ms; worst 77 / 148 / 522 / 563 ms.
- Priority did not change the median in any condition. It lowered p99 on the clean links (57 vs 76 ms, 310 vs 543 ms). At 1% loss (b) and (c) are within
  run-to-run noise of each other (the 563 ms worst in (c) is from a run started at load average 14 with the relay up to 11 ms late at p99).
- On the clean capped link the live median is 237 ms in both (b) and (c), against 25.5 ms before the transfer starts: 97.9% of live frames were more than
  75 ms late in both. The configured relay queue is 250 ms deep and Cubic keeps it nearly full (310 to 337 queue drops per run).
- At 1% loss about 70% of live frames in (b) and (c) are more than 5 ms late during the transfer; with the live stream alone on the same link (T1) it is 4%.
- In (b) and (c) a live frame was accepted by its stream within 5 ms of being produced in 24 of 27 runs (worst 22 ms): the default windows never
  blocked the live writer. In (a) frames waited up to 0.2 to 1.05 s before the stream took them, then the rest of the delay inside the transport.

Observed, extra rows:

- `a-sw64k` (one stream, sender `send_window` 65,536): live median 35 to 40 ms on clean links and 148 to 170 ms at 1% loss; p99 69 to 70 ms and 339 to 407 ms;
  worst 146 to 164 ms and 527 to 546 ms. The price: the uncapped clean transfer takes 14.1 s instead of 1.1 s (65,536 bytes per round trip). Where loss or
  the cap already limited the transfer there was little or no price (17.2 vs 16.6 s, 47.3 vs 44.5 s, 52.8 vs 50.4 s).
- `c-sw64k` (two streams, priority, sender `send_window` 65,536): the live stream was starved in all 12 runs. A single 100-byte `write` call on the live
  stream blocked for between 2.5 s and 52.7 s (in 5 of the 12 runs, for the whole transfer) while the history stream kept writing; the longest wait
  before a live frame was accepted was 8.7 to 52.7 s, which is 61% to 100% of that run's history transfer. Live median 5.6 to 26 s. Priority did not help.
- `c-bbr`: uncapped, history took 0.89 s clean and 1.59 s at 1% loss (Cubic: 44.5 s), with live median 25.3 to 26.3 ms, p99 59 to 60 ms, worst 60 to 80 ms.
  On the capped link, history took 16.7 to 16.8 s with or without loss (Cubic at 1% loss: 51 s), but live delay was worse than with Cubic: median 272 ms,
  p99 730 to 844 ms, worst 883 to 1,195 ms, and the relay queue dropped 5,600 to 11,700 packets per run (Cubic: 310 to 337). quinn documents its BBR as experimental.

Inferred:

- In (a) the history ahead of a live frame is bounded by the receiver's per-stream window (1,250,000 bytes): the stream stops accepting data when that credit
  is used, long before the 10 MB send window fills. Delay is about that backlog divided by throughput: 1.25 MB at 0.38 MB/s is 3.3 s (measured median 3.47 s);
  1.25 MB at 1 MiB/s is 1.19 s (measured 1.12 s).
- Priority chooses which stream's bytes go into the next packet. It does not decide when the next packet may leave (one congestion window for the whole
  connection), and it cannot overtake packets already queued in the network. That is why (b) and (c) have the same median, why the bottleneck queue sets
  the delay on the capped link, and why most live frames are a few ms late under loss even with priority.
- `c-sw64k`: the source shows writers blocked on the connection send window are woken one at a time from a list with no regard to priority
  (`StreamsState::poll` pops `connection_blocked`), and the first one woken can take the whole freed budget. A bulk writer that is always blocked
  wins that race. With defaults and ONE bulk stream this cannot happen (the bulk stream stops at its own 1.25 MB credit); several bulk streams at once
  could reach the 10 MB budget. Not tested.

### T3 slow reader: link capped at 20,000 bytes/s, reply grows to 26,000 bytes in 23-byte pieces, 47 pieces/s (about 24 s of production)

Lag = time from a state being produced until the reader holds that state or a newer one, seconds. Pooled over runs.

| way | runs | stream bytes written (each run) | UDP bytes sender→relay (each run) | messages the reader got | lag median | lag p99 | lag worst | lag for the state produced at 2 / 5 / 10 / 15 / 20 / 24 s (median of runs) | reader holds final text, s after production started (each run) | ...s after the final piece was produced | relay queue drops | load avg at start |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| i | 3 | 14742572 14742572 14742572 | 15998837 15999008 16000448 | 1131 1131 1131 | 177.62 | 716.14 | 730.38 | 3.91 / 29.01 / 121.00 / 278.99 / 501.91 / 726.79 | 754.4 754.4 754.4 | 730.38 730.38 730.38 | 626 626 627 | 7.8/7.8/7.8 |
| ii | 3 | 45227 45227 45227 | 91101 91099 91107 | 1131 1131 1131 | 0.03 | 0.03 | 0.09 | 0.03 / 0.03 / 0.03 / 0.03 / 0.03 / 0.03 | 24.1 24.1 24.1 | 0.03 0.03 0.03 | 0 0 0 | 7.8/7.8/7.8 |
| iii-sw2k | 3 | 422615 426870 430837 | 452050 456484 461233 | 80 80 82 | 1.27 | 3.07 | 3.31 | 0.31 / 0.60 / 0.90 / 1.84 / 2.28 / 3.03 | 27.0 27.3 26.0 | 2.99 3.25 1.98 | 0 0 0 | 7.8/7.8/7.8 |
| iii-sw8k | 3 | 491064 493364 491225 | 521904 524367 522117 | 99 99 99 | 1.37 | 2.84 | 3.02 | 0.51 / 0.88 / 1.02 / 1.93 / 2.15 / 2.02 | 26.0 26.1 26.0 | 1.95 2.08 1.96 | 0 0 0 | 7.8/7.8/7.8 |
| iii-sw32k | 3 | 519643 528912 502859 | 598352 598692 572147 | 116 116 115 | 2.44 | 3.96 | 4.37 | 1.96 / 2.08 / 2.17 / 2.41 / 2.93 / 2.99 | 27.0 27.4 26.1 | 2.93 3.34 2.02 | 42 34 34 | 7.8/7.8/7.8 |
| iii-default | 3 | 1611479 1612330 1611111 | 1774490 1779816 1773664 | 357 357 357 | 59.83 | 65.60 | 65.88 | 3.88 / 28.18 / 64.20 / 59.20 / 62.84 / 58.84 | 82.8 82.8 82.8 | 58.80 58.75 58.78 | 81 84 81 | 7.8/7.8/7.8 |

Rows: `i` whole text on every piece; `ii` only the new piece; `iii-*` latest-wins with the sender's `send_window` set to 2,048 / 8,192 / 32,768 bytes,
and `iii-default` with quinn's defaults. RTT 50 ms, no random loss, relay queue 15,000 bytes. All three runs of each row ran at the same time
(the link is the bottleneck, not the CPU); way `i` takes 12.6 minutes per run.

Observed:

- (i) whole text every piece: 14,742,572 bytes handed to the stream (16.0 MB on the wire, including about 0.9 MB retransmitted after 626 queue drops)
  for a 26,000-byte reply. The reader falls behind without bound while the reply is being produced: 3.9 s behind for the state produced at 2 s,
  29 s at 5 s, 121 s at 10 s, 279 s at 15 s, 502 s at 20 s, 727 s at 24 s. The reader holds the final text 754.4 s after production started,
  730.4 s after the last piece was produced (identical in all three runs to 0.1 s). Nothing is lost and nothing is skipped: the reader
  receives all 1131 states in order, each one stale. On the sender, states waited up to 667 s in the application queue before the stream took them.
- (ii) new piece only: 45,227 stream bytes (91.1 KB on the wire: 1131 small packets). Lag median 0.03 s, worst 0.09 s. Final text 0.03 s after the last piece.
  Uses about 3.8 KB/s of the 20 KB/s link.
- (iii) latest-wins, send window 8,192: 491 to 493 KB on the stream (30 times less than (i), 11 times more than (ii)); the reader got 99 of the 1131 states.
  Lag median 1.37 s, p99 2.84 s, worst 3.02 s; it grows as the text grows (0.5 s at 2 s, 1.0 s at 10 s, about 2 s from 15 s on). Final text 1.95 to 2.08 s after the last piece.
- (iii) with other windows: 2,048 bytes is about the same (median 1.27 s, worst 3.31 s). 32,768 bytes is worse (median 2.44 s, worst 4.37 s, and 34 to 42 queue drops).
- (iii) with quinn defaults does NOT behave as latest-wins on a slow link: the stream keeps accepting data until about 1.25 MB is waiting
  (the receiver's default per-stream window; the 10 MB send window is never reached), so the reader runs about 60 s behind (median 59.8 s, worst 65.9 s),
  gets 357 states, and holds the final text 58.8 s after the last piece. 1.61 MB on the stream.

Inferred:

- The floor for (iii) is the time to push one whole state through the link: 26,000 bytes at 20,000 bytes/s is 1.3 s, and a state goes stale while it is
  being sent, so 1.3 to 2.6 s of lag near the end is what whole-state latest-wins can do on this link regardless of window. Only deltas get under that.
- "When the stream can take more" is only a usable signal if the bytes allowed to wait (the smaller of the sender's `send_window` and the receiver's
  `stream_receive_window`, plus whatever the bottleneck queue holds) are small compared with link rate times the lag you accept.

### T4a relay drops everything for a while, then recovers (live stream 50/s)

| condition | run | blackout starts at s | connection survived | frames got/sent | blackout length s | first frame after recovery, ms after blackout end | worst frame delay ms | caught up (delay back under baseline+20 ms), ms after blackout end | error | load avg |
|---|---|---|---|---|---|---|---|---|---|---|
| rtt0-blackout3s | 0 | 5.00 | yes | 1000/1000 | 3.0 | 219.6 | 3201.4 | 248.0 | - | 5.0 |
| rtt0-blackout3s | 1 | 5.37 | yes | 1000/1000 | 3.0 | 199.9 | 3196.5 | 228.6 | - | 5.0 |
| rtt0-blackout3s | 2 | 5.71 | yes | 1000/1000 | 3.0 | 185.9 | 3181.5 | 215.2 | - | 5.0 |
| rtt150-blackout3s | 0 | 5.00 | yes | 1000/1000 | 3.0 | 1340.7 | 4321.5 | 1970.9 | - | 5.2 |
| rtt150-blackout3s | 1 | 5.37 | yes | 1000/1000 | 3.0 | 1355.7 | 4342.4 | 1986.5 | - | 5.2 |
| rtt150-blackout3s | 2 | 5.71 | yes | 1000/1000 | 3.0 | 1369.5 | 4362.1 | 1998.9 | - | 5.2 |
| rtt50-blackout35s | 0 | 5.00 | NO | 246/1746 | 35.0 | none | 25.6 | never | connection lost: timed out at 30.0 s after blackout start | 5.1 |
| rtt50-blackout35s | 1 | 5.30 | NO | 261/1763 | 35.0 | none | 25.5 | never | connection lost: timed out at 30.0 s after blackout start | 5.1 |
| rtt50-blackout35s | 2 | 5.60 | NO | 276/1778 | 35.0 | none | 25.6 | never | connection lost: timed out at 30.0 s after blackout start | 5.1 |
| rtt50-blackout3s | 0 | 5.00 | yes | 1000/1000 | 3.0 | 966.7 | 3959.6 | 1119.4 | - | 5.2 |
| rtt50-blackout3s | 1 | 5.37 | yes | 1000/1000 | 3.0 | 968.1 | 3954.5 | 1148.3 | - | 5.2 |
| rtt50-blackout3s | 2 | 5.71 | yes | 1000/1000 | 3.0 | 975.9 | 3959.3 | 1156.2 | - | 5.2 |
| rtt50-blackout3s | 3 | 6.13 | yes | 1000/1000 | 3.0 | 961.7 | 3941.7 | 1141.0 | - | 4.8 |
| rtt50-blackout3s | 4 | 6.49 | yes | 1000/1000 | 3.0 | 954.4 | 3937.4 | 1107.6 | - | 4.8 |
| rtt50-blackout3s | 5 | 6.85 | yes | 1000/1000 | 3.0 | 954.7 | 3937.5 | 1135.1 | - | 4.8 |
| rtt50-sweep-blackout01000ms | 0 | 5.00 | yes | 1500/1500 | 1.0 | 80.7 | 1077.2 | 159.2 | - | 9.6 |
| rtt50-sweep-blackout02000ms | 0 | 5.00 | yes | 1500/1500 | 2.0 | 142.6 | 2136.7 | 244.8 | - | 9.6 |
| rtt50-sweep-blackout02500ms | 0 | 5.00 | yes | 1500/1500 | 2.5 | 236.5 | 2733.0 | 366.6 | - | 9.6 |
| rtt50-sweep-blackout03500ms | 0 | 5.00 | yes | 1500/1500 | 3.5 | 457.9 | 3957.3 | 637.5 | - | 9.6 |
| rtt50-sweep-blackout03900ms | 0 | 5.00 | yes | 1500/1500 | 3.9 | 94.6 | 3980.2 | 247.5 | - | 7.2 |
| rtt50-sweep-blackout04200ms | 0 | 5.00 | yes | 1500/1500 | 4.2 | 2234.5 | 6424.2 | 2675.0 | - | 7.2 |
| rtt50-sweep-blackout06000ms | 0 | 5.00 | yes | 1500/1500 | 6.0 | 474.6 | 6465.9 | 863.0 | - | 7.2 |
| rtt50-sweep-blackout10000ms | 0 | 5.00 | yes | 1500/1500 | 10.0 | 1315.2 | 11312.2 | 1750.5 | - | 7.2 |

Observed (T4a):

- A 3 s blackout never killed the connection (12 of 12 runs; all 1000 frames delivered, in order, no error on either side).
- After the link came back, the next frame arrived after about 0.19 to 0.22 s at RTT 0, 0.95 to 0.98 s at RTT 50 and 1.34 to 1.37 s at RTT 150.
  The run-to-run spread is small because the timing is set by the sender's retransmission schedule, not by chance.
- The frames produced during the blackout then arrive in a burst; the worst frame delay is the blackout plus that wait (3.2 / 3.96 / 4.36 s),
  and delay is back to normal 0.03 s (RTT 0), 0.15 to 0.2 s (RTT 50) and 0.63 s (RTT 150) after the first frame.
- Sweep of blackout length at RTT 50 (one run each): the wait after recovery is not proportional to the outage. 1.0 s outage: 0.08 s. 2.0 s: 0.14 s.
  2.5 s: 0.24 s. 3.5 s: 0.46 s. 3.9 s: 0.09 s. 4.2 s: 2.23 s. 6.0 s: 0.47 s. 10 s: 1.32 s.
- A 35 s blackout killed the connection: both ends reported `TimedOut` 30.0 s after the blackout began (the idle timeout; frames sent into the void
  do not keep it alive). The reader's stream read fails with "connection lost: timed out". 246 to 276 of about 1750 frames had been delivered.

Inferred: the sender probes with exponential back-off while nothing is acknowledged (in the sweep, successive probes land roughly 1.1, 2.1, 2.7, 4.0, 6.4
and 11.3 s after the blackout starts), and nothing moves until the first probe after the link returns. So the wait after an outage of length B is
anywhere between almost nothing and roughly B again. The reader cannot shorten it: it has nothing in flight, so it sends no probes of its own.
Not tested: whether an application-level ping from the reader, or closing and resuming with 0-RTT, recovers faster than waiting for the probe.

### T4b close, reconnect, continue from a frame number

Time from calling connect until the first resumed frame is held, ms. 5 reconnects per process.

| RTT ms | handshake | samples | 0-RTT data sent / accepted | median | p99 | worst | best | load avg at start |
|---|---|---|---|---|---|---|---|---|
| 0 | first connection of the process (full) | 10 | 0 / 0 | 33.3 | 48.9 | 48.9 | 28.7 | 19.4/16.9/15.5/13.0/14.3/19.4/16.9/15.5/13.0/14.3 |
| 0 | full (fresh client state) | 25 | 0 / 0 | 3.7 | 10.1 | 10.1 | 2.6 | 19.4/16.9/15.5/13.0/14.3 |
| 0 | 0-RTT resumption | 25 | 25 / 25 | 2.2 | 5.6 | 5.6 | 1.6 | 19.4/16.9/15.5/13.0/14.3 |
| 50 | first connection of the process (full) | 10 | 0 / 0 | 129.6 | 151.0 | 151.0 | 125.5 | 19.4/16.9/14.9/13.0/14.3/19.4/16.9/14.9/13.0/14.3 |
| 50 | full (fresh client state) | 25 | 0 / 0 | 103.1 | 109.0 | 109.0 | 102.7 | 19.4/16.9/14.9/13.0/14.3 |
| 50 | 0-RTT resumption | 25 | 25 / 25 | 52.0 | 57.8 | 57.8 | 51.4 | 19.4/16.9/14.9/13.0/14.3 |
| 150 | first connection of the process (full) | 10 | 0 / 0 | 327.5 | 350.4 | 350.4 | 320.7 | 19.4/16.5/14.9/13.5/13.0/19.4/16.5/14.9/13.5/13.0 |
| 150 | full (fresh client state) | 25 | 0 / 0 | 303.1 | 311.1 | 311.1 | 302.7 | 19.4/16.5/14.9/13.5/13.0 |
| 150 | 0-RTT resumption | 25 | 25 / 25 | 151.9 | 156.2 | 156.2 | 151.5 | 19.4/16.5/14.9/13.5/13.0 |

Method: one receiver process makes a first connection, then five times: reads live frames for 1.5 s, closes the connection, immediately connects again
and asks to continue from the last frame number it holds; the sender replays from that number and carries on live. The clock starts at the `connect` call.
"Full" uses the same UDP socket with a brand-new client config (no TLS session ticket, no address token). "0-RTT" reuses the client config; the request
is sent as 0-RTT data. Five processes per cell, so 25 reconnects per cell. The sender takes every connection with `Connecting::into_0rtt()`.

Observed:

- 0-RTT resumption worked every time with quinn's stock rustls configs: 75 of 75 attempts sent 0-RTT data and all 75 were accepted.
- Full handshake: first frame after 2 round trips (103 ms at RTT 50, 303 ms at RTT 150). 0-RTT: after 1 round trip (52 ms, 152 ms).
  At RTT 0: 3.7 ms full, 2.2 ms 0-RTT (handshake computation only).
- The very first connection a process makes is 20 to 30 ms slower than later full handshakes at every RTT (33 / 130 / 328 ms). Cause not investigated.
- The first resumed frame carried exactly the requested frame number in every reconnect.

Two measurement mistakes found and fixed on the way (superseded passes are kept under `out-trial/`):

1. First pass asked for "last frame + 1". At RTT 0 the reader is fully caught up, so that measured the wait for the next 20 ms production tick
   (median 13 to 16 ms) instead of the reconnect. Now it asks for the last frame it holds.
2. Second pass made a new endpoint (new source port) for each full handshake. 1 of 45 full reconnects took 1,455 ms at RTT 150: the handshake's first
   flight was not answered and was retransmitted after quinn's initial 1 s timer. Probable cause (inferred, no packet capture): the relay sends replies to
   the most recent client address, and the old endpoint's close packet reached the relay after the new endpoint's first packet. After switching to
   one socket there were 0 such cases in 75 full reconnects. The number is still worth keeping in mind: ONE lost handshake packet costs about 1 s,
   because a new connection's first timer comes from `initial_rtt` = 333 ms, not from the path's real RTT.

Not done: 0-RTT across a process restart of either side (the client's ticket cache and the server's ticket state are in memory only here), and the
rejection path (what the reader sees when the server refuses 0-RTT). quinn's docs say a rejected 0-RTT attempt fails the early streams with
`ZeroRttRejected` and the application must redo the request; that path was not exercised. 0-RTT data can be replayed by an attacker, so the
resume request has to be harmless if repeated (here it is a read).

### Idle timeout and keep-alive (RTT 50 ms, no application data after the hello)

| condition | run | receiver saw | after s | reason | sender saw close after s (since hello) | relay packets per second after the first 2 s, receiver→sender | sender→receiver |
|---|---|---|---|---|---|---|---|
| defaults | 0 | idle_closed | 30.15 | TimedOut | 30.20 (TimedOut) | none | none |
| defaults | 1 | idle_closed | 30.15 | TimedOut | 30.20 (TimedOut) | none | none |
| defaults | 2 | idle_closed | 30.15 | TimedOut | 30.20 (TimedOut) | none | none |
| recv-keepalive5s | 0 | idle_still_open | 45.00 | - | 45.05 (ApplicationClosed(ApplicationClose { err) | 1@5s 1@10s 1@15s 1@20s 1@25s 1@30s 1@35s 1@40s 1@45s | 1@5s 1@10s 1@15s 1@20s 1@25s 1@30s 1@35s 1@40s 1@45s |
| recv-keepalive5s | 1 | idle_still_open | 45.00 | - | 45.05 (ApplicationClosed(ApplicationClose { err) | 1@5s 1@10s 1@15s 1@20s 1@25s 1@30s 1@35s 1@40s 1@45s | 1@5s 1@10s 1@15s 1@20s 1@25s 1@30s 1@35s 1@40s 1@45s |
| recv-keepalive5s | 2 | idle_still_open | 45.00 | - | 45.05 (ApplicationClosed(ApplicationClose { err) | 1@5s 1@10s 1@15s 1@20s 1@25s 1@30s 1@35s 1@40s 1@45s | 1@5s 1@10s 1@15s 1@20s 1@25s 1@30s 1@35s 1@40s 1@45s |
| send-keepalive5s | 0 | idle_still_open | 45.00 | - | 45.05 (ApplicationClosed(ApplicationClose { err) | 1@5s 1@10s 1@15s 1@20s 1@25s 1@30s 1@35s 1@40s 1@45s | 1@5s 1@10s 1@15s 1@20s 1@25s 1@30s 1@35s 1@40s 1@45s |
| send-keepalive5s | 1 | idle_still_open | 45.00 | - | 45.05 (ApplicationClosed(ApplicationClose { err) | 1@5s 1@10s 1@15s 1@20s 1@25s 1@30s 1@35s 1@40s 1@45s | 1@5s 1@10s 1@15s 1@20s 1@25s 1@30s 1@35s 1@40s 1@45s |
| send-keepalive5s | 2 | idle_still_open | 45.00 | - | 45.05 (ApplicationClosed(ApplicationClose { err) | 1@5s 1@10s 1@15s 1@20s 1@25s 1@30s 1@35s 1@40s 1@45s | 1@5s 1@10s 1@15s 1@20s 1@25s 1@30s 1@35s 1@40s 1@45s |

Observed:

- Default idle timeout is 30 s and it is enforced: with no application data, both ends reported `TimedOut` 30.15 to 30.20 s after the last exchange.
- Default keep-alive is off: the relay saw zero packets in either direction during those 30 s.
- With `keep_alive_interval` = 5 s on EITHER end, one packet each way crosses every 5 s and the connection was still open at 45 s (when the test closed it).
- In T4a the same 30 s timer ended the connection during a 35 s blackout even though the sender kept writing frames the whole time.

## Commands to rerun

```sh
cd /private/tmp/claude-501/-Users-shravansunder-code-projects-agentswitchboard-tui/b6c5a046-59b2-465e-b566-f57f0f06cf98/scratchpad/exp-transport
CC=/usr/bin/clang CXX=/usr/bin/clang++ cargo build --release   # this shell's CC points at a clang that does not exist
python3 run.py t1                 # 27 runs, 3 at a time, about 3.5 min
python3 run.py t2                 # 36 runs; uncapped one at a time, capped 3 at a time; about 15 min
python3 t2_extra_rep.py           # one more uncapped 0%-loss repetition per arrangement, alone
python3 run.py t2x                # extra rows: small send window, BBR; 3 at a time; about 8 min
python3 run.py t3                 # 12 runs in parallel; way (i) takes 12.6 min
python3 run.py t3sweep            # latest-wins with send window 2,048 and 32,768
python3 run.py t4a                # 3 s blackout at RTT 50 (6 runs), 0 and 150 (3 each)
python3 run.py t4a-sweep          # blackout length 1 to 10 s at RTT 50, one run each
python3 run.py t4a-long           # 35 s blackout, 3 runs
python3 run.py t4b --reps 5       # reconnect: full vs 0-RTT at RTT 0 / 50 / 150
python3 run.py idle               # idle timeout and keep-alive
python3 report.py                 # prints every table from out/
```

A single trio by hand (what `run.py` launches; exact command lines of every run are in its `meta.json`):

```sh
B=target/release/exp-transport; O=out/manual; mkdir -p $O
$B send  --listen 127.0.0.1:47001 --mode t2c --live-secs 20 --cert $O/cert.der --out $O/send.jsonl &
$B relay --listen 127.0.0.1:47002 --upstream 127.0.0.1:47001 --delay-ms 25 --loss-pct 1 --seed 1 \
         --rate-bps 1048576 --queue-bytes 262144 --out $O/relay.json &
$B recv  --connect 127.0.0.1:47002 --mode t2c --cert $O/cert.der --out $O/recv.jsonl
kill -TERM %1 %2    # the relay writes relay.json on SIGTERM
```

Sender modes: `t1`, `t2a`, `t2b`, `t2c`, `t3i`, `t3ii`, `t3iii`, `resume`, `idle`. Transport overrides on either end: `--send-window`,
`--stream-recv-window`, `--recv-window`, `--keep-alive-ms`, `--idle-timeout-ms`, `--cc cubic|bbr|newreno`. Relay: `--blackout-at-ms`, `--blackout-ms`.

## What could not be measured, and why

- A real network. Everything is loopback through a relay I wrote. No kernel shaping (no sudo), so the bottleneck queue is my model:
  one FIFO, tail drop, fixed depth. No reordering, no jitter, no bursty loss, no path change.
- A quiet machine. Load average was 5 to 23 with other agents running. Medians and p99s were stable across runs; single worst values include
  machine noise that I cannot separate out (see the relay lateness column and the notes on stalls).
- Tuned timers. Sender and receiver use ordinary tokio/quinn timers, which on this machine fire late (a 25 ms sleep came back a median 8 ms late
  in a plain process). Only the relay was tuned.
- Memory and CPU cost of each arrangement (not instrumented).
- 0-RTT across process restarts, and the 0-RTT rejection path (not built).
- An address change without closing (connection migration), and a NAT rebinding. Not built.
- More than one reader or more than one session per connection. Not built.
- QUIC datagrams (unreliable delivery for live frames). Not built; the task was about streams.
- History sizes other than 16 MiB, frame sizes other than 100 bytes, and rates other than 50/s and 47/s.
- Sample sizes are small: 3 runs per cell (1 for each point of the blackout sweep). A p99 over 3 runs of 1000 frames is 30 frames.

