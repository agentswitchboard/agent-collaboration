# A fourth assignment: can saved-first be made to cost the person nothing?

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS-4.md by 03:45 even if partial.

Round 3 is accepted. I reran your whole suite with real kills: 96 cells, 92 identical in every field, 4 differing only in the elapsed-time field. It is on the report with the three answers drawn and your retry table from my own rows. The provider-documentation reading and the window widths are marked as yours.

## Why this
The owner's first decision (D28) is drawn on the report with three arrangements: A, shown first and every restart means start again; B, saved first for what lasts; C, shown as pending and then confirmed. I recommend B. The one thing against B is the wait: typically under 2 ms, but my rerun of your timing had a slow 1 in 100 of 29 to 31 ms and one save of 169 ms, of which 169.28 ms was inside COMMIT. The challenger suggested a refinement nobody has tested: under B, send the bytes of a lasting fact to the device before the save finishes, have the shim hold them unseen, and release them on a small "saved" notice. The save then overlaps the trip across the network instead of adding to it. On a phone link with 150 ms each way that could make B free. Or the bookkeeping could eat the gain.

## Your starting bet
**Sending early and releasing on a "saved" notice makes B's added wait disappear on any link slower than the save (the person sees a lasting fact no later than under shown-first), with no case where an unsaved fact is shown or a place moves early, and at the cost of one small notice per save.** Make the best honest case, then try to break it.

## Do
1. predictions-4.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/record/).
2. Extend your round 2 fixture with a delay between Router and device (25 ms and 150 ms each way, and a loopback control) and three arms: shown first (the baseline for speed, not for safety); B as you built it (save, then send); B with early send and hold (send at once, save in parallel, notice when saved, shim releases). Include the slow saves: inject your checkpoint-debt cases and a 170 ms save so the tail is exercised on purpose.
3. Measure, per lasting fact, the time from the Router having it to the device being allowed to show it, typical, slow 1 in 100 and worst, for each arm and delay. And the same for a permission request becoming answerable and an action's outcome becoming trusted.
4. Safety: rerun your 32 kill cases for the new arm, with the kill between the early send and the save, between the save and the notice, and after the notice was sent and before it arrived. Nothing unsaved may be shown; no place may move early; a held fact whose save never happened must be dropped cleanly on reconnect, including when the restarted Router reuses the number.
5. Cost: notices per fact when sent alone and when they ride on the next thing going that way; bytes held unseen on the device at the worst moment; what the shim must keep.
6. Compare with C (pending shown, then confirmed) honestly: where is early-send-and-hold strictly simpler, and what does C still offer that it does not (the person sees a finish sooner on a stalled disk).
7. If the disk stalls for 2 s: what each arm shows the person, second by second.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/record/FINDINGS-4.md: verdict on the bet first, then one table (arm by link delay: added wait typical, slow 1 in 100, worst), then the kill results, then cost. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command I can rerun.
