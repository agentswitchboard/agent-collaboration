# Lead check: record Sol round 2 (saved before shown, D28)

Written 2026-12-05 00:04 EST by the Lead. The Sol's report is [FINDINGS.md](FINDINGS.md); its drivers and raw output stay in `tmp/2026-12-04-experiments/record/` (`d28/`, `out/d28/`).

## What I reran myself

| Check | Command | Result |
| --- | --- | --- |
| The 32 kill cases | `node d28/test-publish-crash.ts <my folder>` (Node 26.11.1, load about 12) | exit 0; all 32 receipts byte-identical to the Sol's `crash-02` |
| The checkpoint cost check, 48 cases | `node d28/checkpoint-witness.ts <my folder>` | exit 0; same direction, smaller numbers: ordinary setting, small backlog 0.10 ms with automatic checkpoint off against 6.1 ms on (the Sol: 0.13 against 10.3); large backlog 0.12 against 58 ms (0.13 against 90); forced flush, small backlog 5.0 against 14.9 ms (4.5 against 22.0) |
| The timing suite, 16 cells, one run | `node d28/measure-save-first.ts <my folder> repeat`, summarised with the Sol's `summarize-timing.ts` (load 9 to 53 while three other Sols were building) | exit 0; table below |

## The 32 kill cases, read from my own receipts

- Shown first, Router killed before the save, at "answer finished", "tool result", "permission request" and "action outcome": the phone ended at number 3 holding the unsaved event and the laptop ended at number 3 holding "interrupted" (`converged: false` in all four). At "live text mid-sentence" both converged.
- The permission case had `clickable: true` on the phone while the authority answered `permission-unknown`.
- The action case: a retry with the same id returned `stale-turn` while the phone still showed "accepted".
- Before the restarted Router wrote anything, a phone resuming from 3 was answered `ahead` (head 2). After the Router saved its own event 3, the same resume got an empty suffix (36 bytes) and kept the wrong event. So a "you are past the end" check only works until the number is used again.
- New identity per Router start (reset), saved first, and preview with a saved-through mark: converged in every case. Saved first with the kill after the save and before the send: the unseen event was replayed (both ended at 4).

## Timing: mine against the Sol's, whole items, milliseconds, typical / slow 1 in 100 / worst

| Setting | Group | The Sol (two runs) | Mine (one run) |
| --- | --- | --- | --- |
| Ordinary | per event | 0.34 / 8.02 / 33 | 0.57 / 31.4 / 169 |
| Ordinary | 1 ms | 1.56 / 13.0 / 30 | 1.62 / 28.8 / 48 |
| Ordinary | 5 ms | 5.36 / 18.1 / 52 | 5.44 / 30.1 / 67 |
| Ordinary | 20 ms | 20.6 / 29.5 / 88 | 20.6 / 31.8 / 61 |
| Forced flush | per event | 9.45 / 40.3 / 73 | 9.29 / 104 / 133 |
| Forced flush | 1 ms | 6.88 / 52.4 / 97 | 7.37 / 61.1 / 109 |

The typical values agree. The slow end does not: mine is two to four times the Sol's on the ordinary setting. In my run the COMMIT itself stayed at 7.5 to 9.1 ms at the slow 1 in 100 for those cells; the rest is waiting (the group's collection, the writer lock, the scheduler on a loaded machine). So: typical cost is solid; the slow end depends on what else the machine is doing and is not pinned down.

## Not rerun, not shown

- The "none of 636 live-text packets waited" count is the Sol's.
- The spare Mac run did not happen (its lock was held).
- A real power cut; the real Router; the real client's first frame.

## What it means

Saved first for lasting events, live text at once, is supported by the crash half without reservation and by the timing half for the typical case. The decision is the owner's (D28, open since 2 December). The report section is `transport-paths.html#d28`.

## Correction, 2026-12-05 00:23 EST (after the challenger's round 9)

Two statements above are wrong or too broad, and I confirmed both in my own files:

- "The rest is waiting (the group's collection, the writer lock, the scheduler)". Not for the worst event. In my per-event ordinary cell the worst release was 169.43 ms and the worst COMMIT was 169.28 ms (`lead-rerun/repeat-summary.json`); in the 1 ms cell 48.15 against 46.55. The sub-10 ms figures are COMMIT at the slow 1 in 100, a different sample. What inside the COMMIT call took the time was not recorded.
- Saved first, action outcome, kill before the save: both devices converge with no false "accepted", and a retry with the same id returns `stale-turn`, not the original answer. The original answer comes back only once the action's own result has been saved (the committed-unsent and ledger-only cases).
