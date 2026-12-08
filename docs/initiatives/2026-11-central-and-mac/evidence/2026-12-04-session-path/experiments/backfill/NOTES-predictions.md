# Backfill beside live text: plan and predictions (written 2026-12-04 08:35, before any measured run)

## Interpretation choices (made before running)
- Live text: alternating 1-second phases, even seconds 47 pieces/s of 23 bytes, odd seconds 363 pieces/s of 5 bytes.
  Each piece on the wire carries a 13-byte frame header (seq u32, produced-time u64, len u8) so the receiver can time it.
- History: one uni stream, 64 KiB chunks numbered newest first, numbered filler. Sizes in decimal bytes: 500,000 / 18,000,000 / 150,000 / 5,500,000.
  "Compressed" sizes are only smaller byte counts; no compression is run (its CPU time is not measured).
- History is started by the near side (receiver) at 2 s after connect, for every treatment; all history times are from that request (same clock, one machine).
- Links: L1 RTT 50 no cap 1% loss both directions; L2 RTT 50 cap 1 MiB/s queue 262,144 B (250 ms); L3 RTT 150 cap 256 KiB/s queue 65,536 B (250 ms); L4 RTT 20 no cap no loss.
- Small receive window: quinn has no per-stream setting; `TransportConfig::stream_receive_window` on the RECEIVER is advertised as
  initial_max_stream_data_uni for every stream (quinn-proto 0.11.19 `transport_parameters.rs:158-160`). So it is set to 65,536 on the receiver
  and applies to the live stream too (live needs about 3 KB/s, so it cannot bind there). Connection send_window untouched.
- Sender pacing: application token bucket, 2 ms ticks, bucket depth max(2,400 B, 10 ms of the rate).

## Predictions from the brief
1. Unpaced on a capped link makes live text late by more than 100 ms at the median.
2. Sender pacing at 25% of the cap keeps the live-text median within 10 ms of the control and the p99 within 50 ms.
3. Receiver pull with one 64 KB chunk at a time does about as well as sender pacing on the uncapped links and worse than 25% pacing on the capped ones.
4. A typical session (0.5 MB, or 0.15 MB compressed) finishes in under 2 seconds on every link except L3 even when paced.
5. The largest session takes over a minute on L3 however it is sent.

## My own predictions
6. Small receive window (64 KB) on L3: in flight can exceed the link's BDP (about 39 KB) by about 25 KB, so live median rises by roughly 100 ms; on L2 (BDP about 52 KB) by about 10 to 20 ms.
7. Paced at 50% of the cap: median still within 10 ms of control, but p99 higher than at 25%.
8. L1 (1% loss, uncapped): unpaced raises the live median by about 10 ms (yesterday's two-stream rows: 36 vs 25 ms) and pacing at 1 or 4 MiB/s changes nothing, because Cubic under 1% random loss already runs below 1 MiB/s.
9. L4: unpaced 0.5 MB arrives in under 0.3 s; 18 MB in about 1 to 2 s.
10. BBR unpaced on L3 fills the 65 KB queue and is no better than Cubic for live text.
