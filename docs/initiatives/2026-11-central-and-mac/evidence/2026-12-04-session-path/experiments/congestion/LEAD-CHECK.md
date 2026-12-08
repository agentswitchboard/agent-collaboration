# Lead check: congestion Sol (which controller, and what the phone feels)

Written 2026-12-05 00:57 EST by the Lead. The Sol's report is [FINDINGS.md](FINDINGS.md), its method [tables/method.md](tables/method.md); code, binaries and full receipts (with queue samples) stay in `tmp/2026-12-04-experiments/sol-congestion/`. The summaries in tables/*-summary.json are the per-run rows I read, without the queue samples.

## What I did

These runs use a real clock, so I did not rerun them. I read every run in four receipt files (phone first batch, phone with the corrected BBR v2 driver, phone second seed, worse phone) and checked the Sol's three tables against them, value by value: all equal.

## What the tables do not show, from the same rows

- **One run per cell.** Seed 4104 for everything; a second seed (4105) for the phone link, with 3 failed cells.
- **Machine load.** The first phone batch ran with a load of 75 to 115 on the machine; the corrected BBR v2 rows at 22 to 47; the worse-phone rows at 7 to 27; the second seed at 8 to 16. The harness rejects runs whose timer was late, but the first batch is the least trustworthy for small differences.
- **After a 5 s outage, BBR v2 was the slowest of the three that matter on the phone link** (live text's worst 1 in 100 over the window: quinn Cubic 1,994 ms, quiche Cubic 3,245, quiche BBR v2 5,890; quinn BBR 11,525). On the worse link: quiche Cubic 1,603, quiche BBR v2 4,326. The Sol says this in prose; it is not in its tables.
- **Second seed, phone link, history capped:** quiche BBR v2 571 ms and 20.6 s; quinn BBR 832 ms and 18.2 s; quinn Cubic 709 ms and 44.5 s; quiche Cubic 603 ms and unfinished (2.74 of 3 MB at the cutoff).

## Not checked by me

The rate-drop table, the two-machine and cross-traffic cells, the ten-second blackout probes on the spare Mac, the reading of other libraries' source (s2n-quic, TQUIC), and the explanation of the pacing effect in quiche's source.

## What it means

- With history flowing under our budget, the newer controllers roughly halve the time for history at a similar worst-case delay for live text. On the worse link they are the only ones that finish 3 MB at all.
- quinn's BBR (version 1, marked experimental in its source) must have history capped: uncapped it made live text 2.5 s late, and stream priority alone did not help.
- quiche's BBR v2 only behaves when the sending loop asks the library when to release a packet before building it (838 ms against 4,430 ms). The draft number I passed on at 22:10 on 4 December was the wrong driver.
- Recovery after an outage is mixed and depends on the run. That part needs a real phone before anything is chosen.
