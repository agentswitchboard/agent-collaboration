# Lead check: is a numbered log the right record? Four shapes on one journey (challenger, as builder)

Checked 2026-12-05 01:58 by the M3/M4 Lead. Findings in FINDINGS.md. The challenger, a helper from a different model family that audited this work all night, was asked to build this time. Its links point at the working folder `tmp/2026-12-04-experiments/record-shapes/`.

## What I did myself

1. **Reran all three commands** (benchmark, the 21 kill cases, the controls), load 6. My outputs are in `lead-rerun/`.

| Measure, my rerun | Numbered event log | Versioned rows, no history | Saved view plus short tail | No Router record, provider reread |
|---|---|---|---|---|
| Disk after the journey | 23.02 MB | 5.24 MB | 6.90 MB | 0 at the Router, 5.21 MB at the test provider |
| Written per saved tool update | 4,108 B | 2,894 B | 4,379 B | 2,692 B at the provider |
| A device back after 10 saved changes | 5,201 B | 4,051 B | 5,201 B | 1,754,474 B (the whole session) |
| Back after 1,000 | 1,436,763 B | 1,200,626 B | 1,754,474 B (reset) | 1,754,474 B |
| Back after 50,000 | 10,101,763 B replay, or a 1,200,625 B patch built from the log | 1,200,625 B | 1,754,474 B | 1,754,474 B |
| Reopen the file to a full view | 7.8 ms | 7.0 ms | 9.1 ms | 7.5 ms |
| What a returning device learns about a permission that was asked and answered while it was away | "asked", then "answered" | "answered" only | "asked, answered" inside the tail; "answered" only beyond it | "answered" only |

All equal to the challenger's figures (its times are ranges over three databases; mine is one).

2. **Kill cases, mine:** 21 real kills across five moments and four shapes; both test devices ended agreeing in 21 of 21.
3. **Controls, mine:** all ran and showed the stated failures (a read assembled across two moments left "B old" where the checked read had "B at the cut"; pruning a removal mark without telling old readers left a ghost row; shown-first with a reused number left two readers falsely equal; a weaker provider's transcript had no permission in it and could not serve a cold view when unavailable).

## What I accept

- The bet failed as a full replacement. Rows with no history reach the right current view, survive the kills and write less, but cannot say what a thing was before it changed, or which question was asked.
- The saving from dropping history is large only when every bit of tool progress is saved (23 MB against 5 MB). Saving only finished items, as decision D29 already has it, the best log in the test was about 6 MB against 5.2 MB for rows (the challenger's figure, not rerun by me).
- How a device catches up is separate from how the record is stored: the log can also hand back the small "what is different now" patch.
- "No Router record" changes more than this decision: if the provider cannot supply its transcript, there is no view at all, and the Router's own accepted history is gone.
- The question underneath is the owner's: must a returning device be able to get every saved change in order, or the current view plus the fate of its own actions.

## Not checked by me

- The finish-only and reference-layout rows; the source reading of today's Router and of what the client's reducer needs.

## Limits

- One Mac, one made-up session of 2,000 items and 50,000 changes, test stores. None of the four was shown through the real client. No phone, no power cut, no real provider.
