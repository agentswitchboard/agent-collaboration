# Lead check: does a budget sized to the link replace the single scheduler (priorities Sol, round 2)

Checked 2026-12-05 04:11 by the M3/M4 Lead. Findings in FINDINGS.md; every row in results.md and score.md. The raw per-run file is in the working folder `tmp/2026-12-04-experiments/sol-priorities/round2/tables/per-run.json` (232 runs). These runs used a real clock on the spare Mac, so I did not rerun them.

## What I did myself

**Recomputed the headline table from the 232 per-run rows** with my own script: for each run, the session switched to, its time to a current view, the run's time to deliver all history, and its live text's slow one in a hundred. The switch and history medians equal the Sol's in every row; my live-text figure is the median of per-run values where the Sol pools, and differs by up to 0.1 s.

| Link | Arrangement | Runs | Switch to a current view | All history delivered |
|---|---|---|---|---|
| Good | A: our single scheduler | 2 | 0.086 s | 1.3 s |
| Good | E: plain shared budget | 2 | 0.78 s | 12.1 s |
| Good | 64 KiB budget plus a burst for the session switched to | 2 | 0.080 s | 3.8 s |
| Good | budget sized from what the device applied, plus a burst | 2 | 0.052 s | 0.9 s |
| Capped | A | 2 | 0.15 s | 3.9 s |
| Capped | 64 KiB plus a burst | 2 | 0.18 s | 4.0 s |
| Phone | A | 3 | 1.22 s | 23.1 s |
| Phone | E | 3 | 6.04 s | 87.5 s |
| Phone | 64 KiB with no burst | 3 | 17.6 s | 33.9 s |
| Phone | 64 KiB plus a burst | 3 | 1.98 s (1.6 to 3.6 times A, by seed) | 31.4 s (1.2 to 1.4 times A) |
| Phone | sized from what the device applied, plus a burst | 3 | 2.52 s (2.0 to 2.4 times A) | 25.2 s (1.0 to 1.1 times A) |

## What I accept

- The Sol's bet (a budget that sizes itself to the link can replace the single scheduler everywhere) fails on the phone link: no sizing rule got a switch within 1.5 times the single scheduler's on all three seeds.
- On good and capped links a 64 KiB budget with a burst for the session switched to is about as quick to switch as the single scheduler; a self-sized one was quicker still on the good link.
- A shared budget with no burst is the worst on a switch (17.6 s on the phone link): the session switched to gets almost none of the room.
- So a budget by itself bounds bytes; what it lacks is a way to say which waiting stream gets the next room. That choosing is what the single scheduler does.

## Not checked by me

- The fault cells (speed drops, a paused device, omitted and reordered reports), the 32-session and saturation rows, and the source reading. 22 planned cells did not run.

## Limits

- Real clock on a shared machine, load 7 to 52; two or three seeds a cell. A test device and machine; quinn with BBR only.
