# Lead's check of "fresh stream on focus change" and "send urgent things twice", 4 Dec 2026 22:43 ET

Injected clock, both libraries in one process, so load does not enter. I ran the Sol's command for the quinn BBR urgent trials (cargo-local.sh run --release -- urgent quinn bbr 240 all, exit 0, 8 s) and recomputed nearest-rank typical and worst 1 in 100 from my own output (lead-rerun-urgent-quinn-bbr.csv, 4,320 rows).

| Phone link, 240 seeds | Machine acted p50 / p99 | Phone knows p50 / p99 | First window p50 / p99 | Median bytes |
|---|---|---|---|---|
| One copy | 155 / 895 | 310 / 1,055 | 310 / 1,055 | 592 |
| Two, 10 ms apart | 155 / 890 | 310 / 1,050 | 310 / 1,040 | 1,039 |
| Two, 30 ms apart | 155 / 890 | 310 / 1,040 | 310 / 1,035 | 1,082 |
| Two, 100 ms apart | 155 / 280 | 310 / 735 | 310 / 435 | 1,099 |
| Two data + one parity | 170 / 895 | 330 / 1,045 | 340 / 1,060 | 1,127 |
| Repeat only if no receipt | 155 / 525 | 310 / 1,305 | 310 / 985 | 592 |

Every row equals the Sol's table. Deep link rows also equal (one 310/1,675 and 610/3,395; two at 100 ms 310/1,630 and 610/2,560; receipt-gated 310/985 and 610/2,415). In all 4,320 rows the action ran exactly once.

Not rerun by me: quiche, the busy-link variants, the focus matrix (Part A), the stream-credit control, the guard-removal tests of this round.
What I accept: a second copy helps only when spaced longer than a fade (100 ms here against 55 ms fades); it roughly halves the bytes' worth of nothing otherwise. Part A is taken on the Sol's tables, consistent with the source point I opened earlier (quinn keeps the old priority until served).
