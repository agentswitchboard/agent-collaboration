# Live edge and window in view: results (4 December 2026)

Written by the Lead at 18:57 ET from the helper's six report messages. The helper ran everything; the Lead recomputed the headline cells from the raw logs (see LEAD-CHECK.md). Made-up text, one busy machine (1-minute load 17 to 119 from other work), a userland relay, five runs per cell, BBR, quinn 0.11.12 / quinn-proto 0.11.19. 525 runs kept in all (A 300, B 90, serial 5, bounded-queue addition 130); one run lost to a port clash was set aside and rerun.

## Links
- phone: 300 ms round trip with jitter, about 5% loss in bursts, 256 KiB/s, 64 KB queue.
- bad: 600 ms round trip, 60 ms jitter each way, 10% loss in bursts, 128 KiB/s, 64 KB queue.
- cap: 50 ms round trip, no loss.

## Arrangements for live text (experiment A)
Text produced at 363 pieces a second of 4 or 5 bytes (about 1.7 KB/s). The full text always also goes on an ordered stream.
- R128: a datagram every 20 ms repeating the last 128 bytes. What every earlier experiment used.
- ACKDIFF: a datagram every 20 ms carrying everything since the offset the receiver last confirmed, up to 1,150 bytes. The receiver confirms every 20 ms.
- ACKDIFF-50: the same with confirmations every 50 ms.
- ACKDIFF-NEW: when the unconfirmed stretch exceeds one datagram, alternate the oldest and the newest 1,150 bytes.
- STREAM: the ordered stream only.
Lateness is per byte: from the piece's production to the first moment the receiver's unbroken prefix covers it.

## Results, median of five runs (typical / worst 1 in 100, ms)
| | phone | bad | cap |
|---|---|---|---|
| R128 | 176 / 207 | 355 / 1156 | 25 / 35 |
| ACKDIFF | 177 / 207 | 706 / 1024 | 25 / 47 |
| ACKDIFF-50 | 176 / 208 | 803 / 1111 | 25 / 44 |
| ACKDIFF-NEW | 177 / 209 | 365 / 415 | 25 / 47 |
| STREAM | 323 / 810 | 1000 / 2211 | 25 / 40 |

- On the phone link the confirmed-difference forms gain nothing over the fixed repeat, and send 30 KB/s of datagrams against 7.
- On the bad link plain ACKDIFF is worse than the fixed repeat. The unconfirmed stretch is about 1.2 KB (1.69 KB/s times a round trip of 0.67 s plus two ticks), more than one 1,150-byte datagram, so every datagram carries only the oldest bytes; 2.9% of its datagram bytes were new.
- Alternating oldest and newest had the best tail on the bad link.
- The ordered stream alone repeats the earlier result (341 / 825 in the priority experiment).

## After an outage
Time from the link's return until text is within 250 ms and stays so for 2 s (phone), median:
- 2 s outage: R128 484 ms, ACKDIFF 656, ACKDIFF-NEW 515, ACKDIFF-50 931, STREAM not reached in 4 of 5.
- 10 s outage: R128 584 ms, ACKDIFF 2,887, ACKDIFF-NEW 1,249 in 3 runs and not reached in 2, ACKDIFF-50 not reached in 3, STREAM not reached.
- cap link, 10 s outage: R128 and STREAM about 100 ms. All three ACKDIFF forms: nothing arrived for about 10 s after the link returned, in 5 of 5 runs. quinn's datagram buffer held up to 381 KB. The helper's reading, not measured directly: datagrams sent at 58 KB/s into the outage filled the congestion window with unacknowledged packets, so after the return the sender only probed on QUIC's backed-off timer. The ACKDIFF sender had no outage detection.

## A bounded datagram queue (the -Q1 addition)
quinn's default datagram send buffer is 1,048,576 bytes; when full, the oldest datagrams are dropped and the send is never refused (quinn-proto src/config/transport.rs:396, src/connection/datagrams.rs:36-40, 154-174; quinn src/connection.rs:448-454; read by the helper). Queued datagrams go into packets ahead of stream data.
- With R128 the queue was empty in every outage run. Bounding it to 1,500 bytes changed nothing, and datagrams arriving after a return carried text one one-way trip old in both settings. So the earlier caution that stale datagrams might have gone out first does not apply to the R128 results.
- With ACKDIFF after a 10 s outage on the phone link, in a paired run under the same load: the queue fell from about 95 KB to 1,192 bytes, datagrams more than 1 s old in the first 2 s after return fell from 99 to 23, and recovery from 2,164 to 1,617 ms.

## The window in view (experiment B)
Thirty pages of 50 KB, three pushed ahead. WINDOW: while the reader is scrolled up, pages go ahead of live text. UNPACED: pages are not held back, live text keeps its place. PACED: pages held to a quarter of the link.
| link, pace | arrangement | pages waiting over 100 ms | scroll time s | back to live after jumping back, ms | live text while away, typical / worst 1 in 100 |
|---|---|---|---|---|---|
| phone, 0.5 s | WINDOW | 0 | 15.1 | 498 | 346 / 884 |
| | UNPACED | 0 | 15.1 | 0 | 187 / 361 |
| | PACED | 19 | 21.7 | 0 | 180 / 228 |
| phone, 0.15 s | WINDOW | 9 | 8.4 | 517 | 723 / 2,426 |
| | UNPACED | 11 | 9.5 | 0 | 195 / 388 |
| | PACED | 27 | 18.2 | 0 | 180 / 233 |
| bad, 0.5 s | WINDOW | 13 | 23.7 | 1,858 (550 ms line) | 1,441 / 3,929 |
| | UNPACED | 12 | 23.8 | 0 | 390 / 1,424 |
| | PACED | 29 | 44.0 | 0 | 359 / 604 |
WINDOW saved no page waits over UNPACED at the slower pace and two pages at the faster one, and it cost half a second to two seconds of stale live text on jumping back.

## Limits
One machine, loopback, a userland relay whose own lateness reached 15.8 ms at the worst 1 in 100 on the cap link. Five runs per cell. One producer at a constant rate. No other session's catch-up competing in A. A deterministic reader in B. The 250 ms line cannot be met on the bad link, whose one-way delay is 300 ms; the helper added a 550 ms line. Raw runs are under /private/tmp and a reboot clears them; the tables and per-run JSON are in this folder.
