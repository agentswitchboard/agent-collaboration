# A fourth assignment: the ninth requirement, and items bigger than the budget

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:15 even if partial.

Round 3 is accepted and is the centre of the report: "Do the pieces fit together". I reran your guard controls (ten of ten removals fail as named) and three journeys (both quinn ones identical step for step; the quiche one the same outcomes, different times). The challenger then audited my summary of it (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/practices-research/2026-12-04-breadth/challenger/ROUND-8.md, section "Composition · The ninth requirement"). It recomputed your counts (19 of 24 complete, 10 of 24 with every phase ok, all five unfinished on the phone link with Cubic) and named what the unfinished runs have in common:

**After an action is confirmed and a history fetch has finished or been abandoned, the session in view still needs a bounded way back to current live text and to the log cut that contains the action. A timeout is an honest stop; it does not recover the view.** It also noticed your tail repair only opens a fresh connection when the slot used by the earlier migration fallback is empty, so one combination has never run.

## Your starting bet
**One more bounded recovery step closes it: with stale demand cancelled, a small reserved allowance for one scoped read or one replacement connection (charging the old connection's debt), the view gets back to fresh live text and the action's cut in every one of the previously unfinished cases, on both libraries, or ends in a view explicitly marked stale with a retry that works.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-holdback/round4/).
2. Reproduce the five unfinished journeys exactly (same seeds), and the untested combination: jump-to-first in flight, a replacement connection already used for a page, then End with the old live lane stalled.
3. Add the recovery step and nothing else. Do not change library, deadlines and policy together: one change at a time, each with its control. Report for each case: fresh text at the bottom (time), the action's cut observed on both devices (time), or the named stale state and whether its retry then succeeded.
4. A lossy control in which the retry itself can fail: what is the person left with, and is it bounded?
5. Items bigger than the budget. Your round 2 found a page released only when whole stops forever at 64 KiB. The same can happen to a single item: one tool result of 2 MB, one message of 300 KB, text in multi-byte characters cut mid-character at a staging boundary. Show each failing under whole-item release, then passing under staged-prefix release, with the device able to resume inside the item after a reconnect. Say what the device must be able to do to stage part of an item (validate a prefix? hold undecoded bytes?) and what the unchanged client can be shown meanwhile.
6. Say what this adds to the state lists you gave (machine per device, device per page), in named fields and bytes.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-holdback/round4/FINDINGS.md: verdict on the bet first, then the cases table, then the oversize-item results. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED.
