# Lead check: which controller brings live text back after an outage (congestion Sol, round 2)

Checked 2026-12-05 01:56 by the M3/M4 Lead. Findings in FINDINGS.md, method in METHOD.md. The raw trials (51,200 stock, 181,600 in all) are in the working folder `tmp/2026-12-04-experiments/sol-congestion/round2/tables/`.

## What I did myself

1. **Reran the three named cells** (400 trials each, injected clock, 2 to 8 s each): all three outputs byte-identical to the saved files.
2. **Recomputed the 16-row table from all 51,200 raw stock trials** with my own script (counting a trial that never recovered as beyond every percentile). Equal to the Sol's table to within a few milliseconds of percentile rounding; the counts of trials that never recovered are equal in every row.

Median / slow one in ten / slowest seen / never by 30 s, in ms, 3,200 trials a row (two links, history on and off, the device also sending or not, 20 moments of cut, 20 seeds):

| Controller | Outage | First fresh text | Steady again (80 updates in a row inside the link's bound) |
|---|---|---|---|
| quinn Cubic | 2 s | 866 / 1,926 / 10,304 / 0 | 5,028 / 23,352 / 28,055 / 244 |
| quinn Cubic | 5 s | 1,204 / 5,996 / 22,539 / 0 | 6,326 / 26,408 / 28,066 / 284 |
| quinn Cubic | 10 s | 2,049 / 10,731 / 28,095 / 12 | 8,151 / none / 28,166 / 390 |
| quinn Cubic | 30 s | 13,081 / 26,437 / 29,957 / 118 | none / none / 28,142 / 1,698 |
| quinn BBR | 2 s | 480 / 831 / 4,337 / 0 | 10,302 / none / 28,186 / 712 |
| quinn BBR | 5 s | 639 / 1,236 / 6,912 / 0 | 11,186 / none / 28,263 / 589 |
| quinn BBR | 10 s | 748 / 9,689 / 23,275 / 6 | 11,494 / none / 28,256 / 601 |
| quinn BBR | 30 s | 1,054 / none / 29,989 / 644 | 14,854 / none / 27,708 / 1,478 |
| quiche Cubic | 2 s | 791 / 1,596 / 6,764 / 0 | 5,498 / none / 28,015 / 506 |
| quiche Cubic | 5 s | 867 / 3,056 / 16,883 / 0 | 6,102 / none / 28,231 / 507 |
| quiche Cubic | 10 s | 1,043 / 4,264 / 24,709 / 4 | 7,062 / none / 28,264 / 535 |
| quiche Cubic | 30 s | 3,405 / 22,745 / 29,913 / 15 | 16,037 / none / 28,279 / 1,078 |
| quiche BBR v2 | 2 s | 742 / 1,742 / 5,922 / 0 | 7,406 / none / 28,118 / 366 |
| quiche BBR v2 | 5 s | 766 / 2,410 / 12,299 / 0 | 7,549 / none / 28,172 / 365 |
| quiche BBR v2 | 10 s | 937 / 3,689 / 23,974 / 0 | 8,130 / none / 28,240 / 369 |
| quiche BBR v2 | 30 s | 1,317 / 13,519 / 29,366 / 11 | 10,510 / none / 28,271 / 647 |

"none" means more than that share of trials never got there inside 30 s.

For the one cell in the Sol's second paragraph (phone link, 5 s, history capped, device also sending) mine from the rerun: BBR v2 first fresh 645 ms typical, steady again 14.3 s; quiche Cubic 1,605 ms and 6.9 s.

## What I accept

- Which controller "recovers first" depends on which question is asked. For the first fresh text, quinn's BBR is quickest at the median at every length, and quiche's BBR v2 is the quicker of the two quiche controllers. For steady text again, the Cubics lead after short outages and BBR v2 after 30 s.
- The slow end is long for every controller: at the slow one in ten, 1 to 6 s for the first fresh text after a 5 s outage, and steady text often not back within 30 s.
- quinn's BBR has the worst long-outage tail: after 30 s, 644 of 3,200 trials showed no fresh text within another 30 s.

## Not checked by me

- The causes read from sender state, and the four fixes (the device probing on return, a new stream for live text after return, setting history aside on return, the acknowledgement settings). The figures for them are the Sol's from its own paired trials; I did not rerun those arms.
- The Sol's corrections to its own clock and test isolation (it reports finding and fixing two leaks between trials, with receipts).

## Limits

- Simulated links on an injected clock; a test receiver, no screen. The pooled rows mix quite different conditions; conditions.tsv has them apart.
- "Steady" is the Sol's definition (80 updates in a row inside the link's bound) and is strict.
