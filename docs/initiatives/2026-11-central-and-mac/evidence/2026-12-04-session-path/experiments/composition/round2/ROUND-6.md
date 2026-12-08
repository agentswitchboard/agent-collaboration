# A sixth assignment: the composed journey again, with everything learned since

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:00 even if partial.

Round 5 is accepted. I ran your three sample cells (identical) and recomputed your whole main table from the 14,400 raw rows with my own script: every cell equal. The recommended rule recomputes too (373 / 837 ms, 4,620 / 5,015 ms, 7 of 240 and 58 of 240 launches). It is on the report with a drawing: ask again in the same step as End; one replacement after about 4 s; 8 s for it.

## Why this
Your round 3 ran the whole journey once: 19 of 24 met every target, and the five that did not were all Cubic on the phone link. Since then four things were learned in isolation (rounds 4 and 5): a replacement per incident, live text restarted from a checked place, a 1 KiB reserve for the recovery writer, and the scoped read issued with End with a replacement only after about 4 s. Isolated fixes have surprised us before: your round 3 found eight collisions among pieces that each passed alone. The owner will ask at 05:00 whether the pieces fit. The honest answer needs the journey rerun with all of them in.

## Your starting bet
**With the four additions, all 24 journeys meet every target, including the five that failed, and no new collision appears.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-holdback/round6/).
2. Put the four additions into a copy of the round 3 journey (do not edit round 3). Keep round 3's targets and seeds unchanged so the comparison is like for like; state any target you must change and why.
3. Rerun all 24 (both libraries, BBR-family and Cubic, capped and phone, the three seeds). Then add the worse phone link from round 5 as a third link for all four library and controller pairs.
4. Report per journey: every step met or not, with the first unmet step named. For the five that failed before: what happens now, step by step.
5. Collisions: look for interactions between the additions and the eight earlier fixes (for example: the scoped read on End against the page fence; the replacement timer against the address-change replacement; the reserve against the two-device allowance; restarting live text from a checked place against the three positions). For each you find: a failing control, the fix, and the rerun.
6. Controls: remove each of the four additions in turn and show which journeys regress.
7. What a person would have felt in the worst surviving journey, in plain steps and seconds.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-holdback/round6/FINDINGS.md: verdict on the bet first, then one table (link by library and controller: journeys meeting every target before and now), then collisions found, then what is still unmet and why. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for three journeys I can rerun in under a minute each.
