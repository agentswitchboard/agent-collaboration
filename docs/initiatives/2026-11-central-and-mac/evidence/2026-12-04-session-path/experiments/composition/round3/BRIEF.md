# A seventh assignment: on a bad link, which misses are the link and which are ours?

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:00 even if partial.

Round 6 is accepted. I reran six journeys (the four quinn ones byte-identical to yours; the two quiche ones with the same first misses) and recomputed the scores from the 36 step files with your target list: 19 of 24 on capped and phone, 0 of 12 on the worse phone link; End fresh in all 24 in 67 to 3,016 ms. It is on the report with your sentence that meeting every target is not the same as feeling local.

## Why this
Your result moved the question. Recovery and correctness now hold; what fails is history arriving in time, with Cubic on the phone link and with everything on the worse phone link. The targets were set for the phone link. The owner said to expect terrible connections, so he will ask what "works" should mean on a link that bad. Nobody can answer until each miss is split into what no design could beat on that link and what ours leaves on the table.

## Your starting bet
**Most of the misses on the worse phone link are the link itself: a design that sent only what the step needs, with no waste, would still miss the same targets; our design is within about 1.5 times that floor on the steps it misses.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-holdback/round7/).
2. For each step that was a first miss (cold open, three pages ahead, finishing a part-fetched page, switching session) on the phone and worse phone links: work out the floor from the link alone. Bytes the step truly needs (state what you count), the link's rate, round trips for a handshake and a request, and the expected cost of the configured loss with an ideal sender. Show the arithmetic.
3. Measure an "oracle" in your fixture: one stream, nothing else on the link, the best controller, the bytes for that step only, on the same loss seeds. That is the floor as run, to set beside the arithmetic.
4. Set the composed journey's time for the same step beside both, per library and controller. Report the ratio. Where the ratio is large, name where the time went from the trace: waiting behind other traffic, the 64 KiB window, a retransmission timer, a request not sent until something else finished, the controller holding back.
5. Then try the cheapest fixes for the largest ratios, one at a time, in a copy of the round 6 journey: a smaller first window (20 rows by bytes, not count); sending the newest rows of a page first; giving the first window of a newly opened or focused session the whole window ahead of other history; a larger starting send allowance for the first flight; a held window so the step needs no bytes at all (what does the device show and how soon is it current).
6. Propose honest per-link targets from this: for each step, what a person could be promised on the phone link and on the worse phone link, and what should instead be shown as "loading" with progress. Say which of these need the owner's choice (they change what he said he wants) and which are just settings.
7. Controls: confirm that with the link's loss turned off and its rate unchanged, the composed journey meets the phone targets on the worse link's rate, or say which step still misses (that separates rate from loss).

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-holdback/round7/FINDINGS.md: verdict on the bet first, then one table (step by link: floor by arithmetic, floor as run, ours, ratio, where the time went), then the fixes tried with their effect, then the per-link targets you would propose. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for three cells I can rerun in under a minute each.
