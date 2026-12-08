# A fifth assignment: what does "local" feel like in numbers, and where is the remote gap?

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:00 even if partial.

Round 4 is accepted (compaction: nothing deleted; a version number on every page for a replaced history). I reran four cells and read the reducer. It is on the report.

## Why this
The owner's standard, in his words: "We should feel like it is Claude Code with the local computer as much as possible." Tonight produced many remote numbers on simulated links (open about 0.9 s, back from a ten-second outage 2.3 s, a session switch 1.0 to 2.5 s, an interrupt 0.4 s, on a simulated phone link). Nobody measured the other side of the comparison: what the unchanged client does when everything is on the same computer. Without that, "0.9 s" has no meaning. The challenger named this gap: a like-for-like local-versus-remote journey a person can judge.

## Your starting bet
**For most steps of an ordinary journey the remote design on a good link is within what a person cannot tell from local (under about 100 ms extra), and on the phone link only three steps are noticeably worse: opening a session cold, a first scroll into history not yet on the device, and switching to a session not yet held.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return/round5/).
2. The journey, with made-up content only: start the client; open a session of about 400 messages; watch live text arrive for 20 s; type a prompt and send it; interrupt a running turn; scroll up three screens; press Home; press End; switch to a second session and back; answer a permission request; quit and reopen.
3. LOCAL: run the real unchanged client (the pinned vendor copy you have used all night) against a feed on the same computer with no added delay. For each step measure what the person would see: time from the key to the first change on screen and to the settled screen, from the client's own events or renderer where you can observe them (say exactly what you observed and what you inferred). Several runs; give typical and worst. Record machine load.
4. REMOTE: the same client and the same journey with the feed behind the shim and store as far as your earlier rounds built them, adding the delays the night measured for each step on the good link and on the phone link (use the composition and scroll numbers in the report's evidence folder: /Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/experiments/composition/TABLES.md and the scroll and reopen folders beside it). Where you can drive the real path, do; where you can only add the measured delay at the feed, say so for that row.
5. One table: step, local, remote on a good link, remote on the phone link, the difference, and whether a person would notice (state the threshold you use and its source, for example the common 100 ms and 1 s figures from the response-time literature; public sources only, fetched with curl, no MCP).
6. For the three worst rows: what in the design would close the gap, and what it would cost (for example holding more on the device, or showing the held view first).
7. Lateral: is any step faster remote than local, or does local have a wait we could also remove (the one-second theme wait was one)?

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return/round5/FINDINGS.md: verdict on the bet first, then the one table, then the three worst gaps with what would close each. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for three local cells I can rerun.
