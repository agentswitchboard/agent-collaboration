# A twelfth assignment: the joined run when the connection itself is lost

First, the rule: **call no MCP tool**. The owner is back at 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:10 even if partial, writing each result as it completes. Made-up content only.

Round 11 is accepted. I reran the joined journey twice on the phone link with seed 29, with and without your changes (open 1,704 to 749 ms; current after the cut 2,347 to 374 ms; interrupt 387 and 407 ms; both exact), and recomputed the ten-seed table from the 30 runs' own result files: equal to yours in every cell. It is on the report as its own section, with your limits.

## Why this
Both joined rounds kept one connection through a ten-second cut. Every other result tonight says a phone will also lose the connection itself: a cut longer than the idle limit, or the phone's address changing with no overlap. The separate tests have a way back for that (keep a connection that is making progress, otherwise open one replacement; restart from a checked place, not a replay; the labels; the draft). Nobody has seen that way back through the real client. It is the last join the report names as untested.

## Your starting bet
**When the connection is lost and a new one has to be made, the real client comes back by itself to the exact transcript with the draft kept and the right labels shown, in no more than the same-connection return plus one handshake, in at least 8 of 10 loss seeds.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round12/).
2. Three ways to lose the connection, on the phone link, with your round 11 changes in: a cut longer than the connection's idle limit (say 45 s against quinn's 30 s default; say what limit your endpoints actually use); the device's address changing with the old one gone at once (the transport Sols used quinn's rebind and a change of port: /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round7/src/ and /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-holdback/round6/code/src/quinn_engine.rs); and the machine's process restarting (its test session kept on disk or re-made with a new record identity: say which, and run both if cheap).
3. For each, ten loss seeds: what the person sees and when (labels in order, with times), whether Enter is held throughout, whether the draft survives, time from the link being usable again to a current view, whether the transcript's tail is exact, and whether anything untrue was shown as current at any sampled moment.
4. The device's own rule for when to give up on the old connection and dial: use the "something is owed, ask the machine directly" rule and the repair wait from the earlier rounds, state the numbers you used, and show one run where the old connection would have recovered and the rule dialled needlessly, if that happens.
5. Old replies arriving late on the old connection after the new one is in use: show they are refused (failing control: accept them and show what goes wrong).
6. A prompt typed during the outage and sent after: one effect at the machine, shown once.
7. The machine restart with a new record identity: the client must not carry on from its old place. Show what it does and what the person sees.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round12/FINDINGS.md: verdict on the bet first, then one table (way of losing the connection: labels seen in order, time to current, exact or not, draft kept or not, of ten), then each join that needed something new, then what is left. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for the shortest run of each of the three I can repeat.
