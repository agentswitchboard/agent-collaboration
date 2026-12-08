# Predictions (helper, written 4 Dec 2026 before any run of the edge experiments)

Lateness is per byte (production on the machine -> inside the receiver's contiguous prefix). "p99" = worst 1 in 100. Values are medians of 5 runs.
Anchor used: demand experiment, phone, no scrolling, R128: live 175 / 204 ms (median / p99).

## Experiment A, scenario 1 steady FAST
| link | variant | median ms | p99 ms | s >250 ms | one-line reason |
|---|---|---|---|---|---|
| phone | R128 | 175 | 210 | 0.05 | as the demand base; a loss run of 3-8 packets is mostly covered by the 128-byte tail (~76 ms of text) or the 30/100 ms repeats are absent because text grows every tick |
| phone | ACKDIFF | 172 | 185 | 0.00 | every datagram carries all unconfirmed text (~600 B), so any later datagram repairs a loss run |
| phone | ACKDIFF-50 | 172 | 190 | 0.00 | span grows by ~30 ms of text; same repair |
| phone | ACKDIFF-NEW | 172 | 185 | 0.00 | span never exceeds 1,150 B in steady state, so identical to ACKDIFF |
| phone | STREAM | 175 | 520 | 1.5 | every loss run waits for QUIC loss detection (~1.25 RTT) plus a one-way trip |
| bad | R128 | 330 | 800 | 1.0 | 10% bursty loss; the 128-byte tail covers too little, stream recovery takes ~1 s |
| bad | ACKDIFF | 325 | 400 | 0.1 | span ~0.65 s x 1.69 KB/s = 1.1 KB fits one datagram |
| bad | ACKDIFF-50 | 325 | 420 | 0.1 | same, span slightly longer |
| bad | STREAM | 330 | 1,100 | 4 | loss detection at 600 ms RTT |
| cap | all with datagrams | 30 | 40 | 0 | no loss; stream and datagram tie |
| cap | STREAM | 30 | 40 | 0 | no loss |

## Experiment A, outages (recovery = link return -> within 250 ms and holding for 2 s)
| link | outage | R128 | ACKDIFF | ACKDIFF-NEW | STREAM | reason |
|---|---|---|---|---|---|---|
| phone | 2 s | 0.9 s | 0.7 s | 0.9 s | 1.4 s | datagrams sent after return elicit acks and let QUIC detect stream loss early; STREAM waits for its next backed-off probe |
| phone | 10 s | 2.5 s | 2.3 s | 2.5 s | 3.0 s | PTO back-off to several seconds dominates; queued datagrams are congestion-blocked like stream data |
| bad | 2 s | 1.6 s | 1.3 s | 1.6 s | 2.5 s | twice the round trip |
| bad | 10 s | 4 s | 3.5 s | 4 s | 5 s | same |
| cap | 2 s / 10 s | 0.3 / 1.5 s | 0.3 / 1.5 s | 0.3 / 1.5 s | 0.5 / 2 s | short round trip; back-off still dominates the 10 s case |

## Experiment A, bytes and sources (phone, steady)
- Datagram bytes down: R128 ~6.9 KB/s (50/s x 138 B); ACKDIFF ~30 KB/s (span ~600 B); ACKDIFF-50 ~38 KB/s; bad ACKDIFF ~55 KB/s. Up (acks): ~1.5 KB/s payload at 20 ms, 0.6 KB/s at 50 ms.
- Share of displayed bytes that first arrived by datagram: R128 90%, ACKDIFF 97%, STREAM 0%.
- Datagram loss at the relay: ~5% phone, ~10% bad (the configured rate), plus queue drops in ACKDIFF on bad when the link fills.
- BURSTY burst completion (20 KB): phone R128 260 ms, ACKDIFF 290 ms (its 1,150-byte datagrams compete with the stream), STREAM 250 ms; bad 500 / 600 / 480 ms. Steady-state lateness p99 under BURSTY: +100 ms on phone for all, more for ACKDIFF.

## Experiment B (phone, T = 0.5 s first, then T = 0.15 s)
| arrangement | waits >100 of 30 (T0.5 / T0.15) | return to live | behind at jump | live p99 after return | reason |
|---|---|---|---|---|---|
| UNPACED | 0 / 15 | 0.0 s | 0.2 s, ~300 B | 210 | live never held; pages finish ahead at T 0.5 |
| PACED | 20 / 27 | 0.0 s | 0.2 s | 210 | as the demand experiment |
| WINDOW | 0 / 13 | 0.4 s | 0.4 s at T 0.5; 1.5 s at T 0.15 | 230 | pages go first while away; the 2 s at the top lets most held text through before the jump |
- bad link: UNPACED and WINDOW wait on ~10 of 30 pages at T 0.5 (pages need ~76% of 128 KiB/s); PACED ~28. WINDOW return to live ~1 s.
- cap: no arrangement waits at T 0.5; WINDOW return to live < 0.1 s.
- Relay queue drops: UNPACED and WINDOW > PACED on phone and bad.
