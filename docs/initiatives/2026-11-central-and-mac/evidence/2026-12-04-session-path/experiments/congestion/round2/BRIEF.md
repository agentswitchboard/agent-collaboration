# A second assignment: after an outage, which controller comes back first? Settle the mixed result

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:00 even if partial, writing rows as they complete.

Your matrix is accepted. I read every run in four receipt files and your tables agree with them. It is on the report with the two things your tables left out: one run per cell with the first phone batch at load 75 to 115, and that after a 5 s outage BBR v2 was the slowest of the three that matter on the phone link in your rows (5.9 s against 2.0 quinn Cubic and 3.2 quiche Cubic), while your separate ten-second probe had it fastest.

## Why this
The owner asked for the BBR v2 test and will read your result first. Its one unsettled part is recovery after an outage, and outages are what he said to expect. One run per cell on a real clock cannot settle it: you showed yourself that the answer changes with the phase of the cut. This needs many seeds on a clock that does not depend on how busy the machine is.

## Your starting bet
**Across many seeds and cut phases, quiche BBR v2 returns to useful live text after an outage no later than Cubic in the typical case, and its bad cases are a specific, nameable phase (not noise).** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-congestion/round2/).
2. Use an injected clock so load cannot matter. The hold-back and transport Sols have clock-injected adapters for quinn 0.11.12 and raw quiche 0.30.1 (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-holdback/round6/code/src/, /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round2/); copy what you need. Drive quiche the right way (release time asked before build), as you established.
3. Phone and worse phone links; outages of 2, 5, 10 and 30 s; the cut placed at 20 phases spread over one round trip and one loss burst; with and without history flowing under the 65% cap; with and without traffic from the device. quinn Cubic and BBR, quiche Cubic and BBR v2. At least 20 seeds per cell.
4. For each: time from the link's return to the first fresh live text, and to two seconds of live text all within the link's unloaded bound; typical, slow one in ten, and worst; and how many never recovered by the cutoff.
5. Find the bad phase for each controller: what the sender was waiting for (its timers, its round-trip estimate, its window) in the slow cases, from its own state. One sentence per controller a non-specialist can read.
6. One cheap fix per bad phase if there is one within the libraries' public settings or the application's control (a probe on return, a smaller idle restart, telling the library the path changed), tested on the same seeds.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-congestion/round2/FINDINGS.md: verdict on the bet first, then one table (controller by outage length: typical, slow one in ten, worst, never), then each controller's bad phase in a sentence, then any fix and its effect. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for three cells I can rerun in under a minute each.
