# Fetching pages ahead under the scheduler (experiment, 4 December 2026)

Condensed by the Lead from the helper's five messages (helpers cannot write report files). The helper's full tables are in `tables/table-main.md`; code in `code/`; raw runs in `/private/tmp/claude-501/research-2026-12-04/exp-demand/out/`. The Lead's own recomputation is in `LEAD-CHECK.md`. 380 runs, 0 failed; every page byte-checked.

## Setup
- Base: the scheduler arrangement of the priority experiment (quinn 0.11.12, BBR, one scheduler as the only writer, send window limited, viewed live text as 20 ms datagrams plus a stream, five other sessions sending status only).
- New: a reader scrolling back through the viewed session, 30 pages, one page every T seconds (0.5 s and 0.15 s). Pages of 50 KB unless stated. The client side sends a demand message; the machine pushes the next N pages (PUSH). "Nearby" pages sit below live text and status in the order and, unless stated, are paced at a quarter of the link rate.
- Links: phone (300 ±30 ms, ~5% bursty loss, 256 KiB/s), cap (50 ms, 1 MiB/s), good (50 ms, 1% loss, uncapped).

## Departures from the commissioned design (helper's list, shortened)
- Nearby fetching starts when the view opens, about 3 s before scrolling; an extra ALL3 cell starts it at t = 3 s.
- N = all pages share the nearby pace.
- A requested page already handed to QUIC cannot be moved up.
- PULL is one outstanding request at a time.
- On the good link a 1 MiB/s floor always bound the pace, so good says nothing about pacing from a measured rate.
- OUTAGE has no resume protocol; QUIC's own timers decide.

## Main results, phone link (median of 5, range in the tables)
| Arrangement | Pages of 30 that waited >100 ms | Typical wait | Scroll time (ideal 15 s) | Live text typical / worst 1 in 100 | Seconds >250 ms behind |
|---|---|---|---|---|---|
| N = 0 (only when asked), T 0.5 | 30 | 699 ms | 37.2 s | 179 / 352 | 3.78 |
| N = 1 | 24 | 403 | 26.4 | 178 / 223 | 0.14 |
| N = 3 | 20 | 298 | 21.7 | 178 / 207 | 0.00 |
| N = 8 | 18 | 259 | 21.0 | 178 / 208 | 0.00 |
| N = all | 17 | 295 | 21.0 | 178 / 209 | 0.00 |
| N = 3, not paced | 0 (0..1) | none | 15.15 | 187 / 354 | 3.14 |
| N = 3, client asks (PULL) | 27 | 562 | 31.1 | 178 / 270 | 0.49 |
| N = 3, 20 KB pages | 0 | none | 15.05 | 177 / 206 | 0.00 |
| N = 3, 100 KB pages | 29 | 587 | 33.3 | 180 / 300 | 1.40 |
| No scrolling | | | | 175 / 204 | 0.00 |
At T = 0.15 s (held key) no arrangement kept up: 25 to 30 pages waited; not paced, 15 waited and the scroll took 9.2 s against 4.5 s ideal.

## Other links
- cap: N = 1 removed every wait over 100 ms at both speeds. N = 0: 1 to 7 waits of 101 to 171 ms.
- good: N = 1 at T 0.5; N = 8 at T 0.15.

## Variants
- STOP after 5 pages: bytes never shown were 50 / 150 / 400 KB for N = 1 / 3 / 8 and 2,750 KB for N = all; with N = all on phone the machine kept sending for about 45 s after the reader stopped.
- MOVE to another session mid-scroll: no history for the old session was handed to QUIC after the machine received the move, in 20 of 20 runs. On phone the new session's newest page was complete 755 ms (564..960) after the move with N = 8, 1,142 ms (495..1,532) with N = all. The move message itself took 389 ms (195..587) to reach the machine on phone.
- HOME (jump to the top, six 500 KB pages): phone 22.8 s in all, live text 192 / 609 ms, 5.6 s more than 250 ms behind, 107 queue drops. cap 3.4 s.
- OUTAGE of 5 s mid-scroll, phone: after the link returned, the first live datagram arrived at 177 ms, the page the reader was waiting on at 540 ms (467..935), the live stream caught up at 878 ms. The order after return was QUIC's retransmission order, not the scheduler's, because everything was already inside QUIC.

## Helper's surprises
- With paced nearby and N ≥ 3 at T 0.5 on phone, every page the reader waited on was already fully inside QUIC: the wait was delivery and loss recovery, not scheduling.
- A page the reader is waiting on moved at about 140 KB/s on phone, 53% of the link.
- Not pacing cost live text about as much as fetching nothing ahead (worst 1 in 100 of 354 against 352 ms).

## Limits
One machine, loopback, a userland relay, load 7 to 79 from other work. Five runs per cell. BBR only; one window setting and one pace. Capped links use the known rate. A deterministic reader with no pauses or reversals. Pages ready at once on the machine. No other session's catch-up competing. One outage length.
