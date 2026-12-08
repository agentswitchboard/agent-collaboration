# Lead check: hold-back Sol round 6 (the composed journey again, with everything learned since)

Written 2026-12-05 00:45 EST by the Lead. The Sol's report is [FINDINGS.md](FINDINGS.md), every step of every run in [TABLES.md](TABLES.md); code, binaries and the 216 cells stay in `tmp/2026-12-04-experiments/sol-holdback/round6/`.

## What I did myself

1. Reran six journeys with `bin/compose-six <library> <controller> <link> full <seed>`. The four quinn ones (BBR capped 29, Cubic phone 29, BBR worse 29, Cubic phone 181) are byte-identical to the Sol's cells, step file and trace. The two quiche ones (Cubic phone 83, BBR v2 worse 29) differ in times, as quiche has all night, and miss on the same first steps (reading coverage; cold window).
2. Recomputed the score from the 36 composed step files with my own script and the Sol's target list: capped and phone links 19 of 24 (quinn Cubic phone 1 of 3, quiche Cubic phone 0 of 3, everything else 3 of 3); worse phone link 0 of 12. Equal to the Sol's table.
3. From the same files: End reached fresh text in all 24 capped and phone journeys, in 67 to 3,016 ms.

A note on the scoring, which is the Sol's from round 3 and unchanged: the "page across the address change" target counts as met if the page finishes by any of three routes (carried across, retried on the same connection, or fetched on a replacement). That is why quiche scores 3 of 3 with BBR v2 even though it never carries the page across on a hard cut.

## Not rerun

The five "one addition removed" sweeps (180 cells), the 16 forced controls, the 10 inherited guard removals.

## What it means

- The bet (everything now fits and all 24 pass) lost. The score did not move: the same five journeys miss, all Cubic on the phone link, and all on getting pages in time (reading three pages ahead; finishing a part-fetched page after an outage; a switch).
- What did change: End now gets back to fresh text every time on those two links, including the two journeys that had ended stale.
- On the worse phone link nothing meets every target, with either library or any controller. The targets were set for the phone link.
- Putting the four additions together exposed two ordering bugs, each fixed with a failing control: End and its request for the current view must be one command; and live text can arrive before the End window and must be held until it does.
