# Lead check: closing the three gaps the joined run found (client Sol, round 11)

Checked 2026-12-05 02:56 by the M3/M4 Lead. Findings in FINDINGS.md. Links point at the working folder `tmp/2026-12-04-experiments/sol-client/round11/`. My two reruns are in `lead-rerun/`.

## What I did myself

1. **Reran the joined journey twice on the phone link, same loss seed (29), short watch, real ten-second cut**, machine load about 4: once as it was, once with the Sol's full set of changes. Both completed with the exact transcript.

| Seed 29, mine | Open, to a readable transcript | Interrupt confirmed | Current again after the cut |
|---|---|---|---|
| As it was | 1,704 ms | 387 ms | 2,347 ms |
| With all changes | 749 ms | 407 ms | 374 ms |
| The Sol's short run with all changes | 746 ms | 402 ms | 385 ms |

2. **Recomputed the ten-seed table from each run's own result file** (30 runs: ten loss seeds by three arms). Equal to the Sol's in every cell.

| Step (limit = 1.5 times the first prediction) | As it was: typical / slow one in ten / worst, and how many of 10 inside the limit | The first set of changes | The follow-up set |
|---|---|---|---|
| Open (limit 780 ms) | 1,074 / 1,732 / 2,252 · 0 | 747 / 838 / 1,717 · 8 | 745 / 881 / 1,412 · 8 |
| Interrupt confirmed (limit 593 ms) | 401 / 1,798 / 3,374 · 8 | 406 / 414 / 432 · 10 | 413 / 431 / 439 · 10 |
| Current after the link returns (limit 1,650 ms) | 3,222 / 7,107 / 8,258 · 0 | 1,174 / 1,279 / 2,442 · 9 | 396 / 621 / 671 · 10 |
| All three on the same journey, transcript exact | 0 of 10 | 7 of 10 | 8 of 10 |

The transcript's tail was exact, the draft kept and Enter held while stale in all 30.

## The changes, in plain words

- **Open:** let the machine send 48 KiB in its first flight on a new connection (the library's default was 12,000 bytes), so a 38 KB first page crosses in one go and not four.
- **Interrupt:** put "the turn has stopped" in the same reply as "your interrupt was received", so confirmation waits for one message and not two that can each be delayed.
- **Return:** on the device's "network is up" signal, ask at once; and have the machine's answer carry the short stretch that changed, so there is no second request. Before, the device waited for proof the machine was answering and then fetched a whole 39 KB page.

## What I accept

- With ten loss seeds the baseline is clearer than my one-seed figures: opening was typically twice the first prediction (1.07 s), coming back about three times (3.2 s), and an interrupt was on prediction typically with a bad slow end (1.8 s for the slow one in ten).
- The changes close most of it: 8 of 10 journeys met all three limits, and coming back after a ten-second cut went from 3.2 s to 0.4 s typically.
- Cold open is what is left: two of ten seeds still opened in 0.9 and 1.4 s.

## Not checked by me

- Which single change did most (the Sol's one-at-a-time runs on three seeds), the split of the open into its parts, and that a repeated reply never won (0 of 5).
- The preview arm that failed to recover on one seed; the quiet-cut skip.

## Limits

- One connection throughout; a new connection after the old one dies was outside this test.
- The "network is up" signal was made by the test. A real device may get none when a path goes silent with the interface still attached; then the ordinary watchdog applies.
- Raising the first flight to 48 KiB was not tested with other traffic competing, and it sits beside our own 64 KB history budget. It is a setting to choose, not chosen.
- The reply that carries the changed stretch is capped at 1,000 bytes; anything larger falls back to the old path.
- One Mac, a test machine, made-up text.
