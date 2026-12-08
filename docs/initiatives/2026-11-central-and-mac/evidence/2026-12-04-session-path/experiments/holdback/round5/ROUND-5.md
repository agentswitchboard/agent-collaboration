# A fifth assignment: how long must a person wait before the view repairs itself?

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:00 even if partial.

Round 4 is accepted. I reran four oversize-item cases and three recovery cases on quinn Cubic phone seed 29 (checked place, checked place plus the 1 KiB reserve, replay); all identical to your rows to the millisecond. It is on the report as "the way back to live text" with your three changes.

## Why this
Your recovery worked, but every number in it is made of waits you chose: 8 s after End before recovery starts, then 12 s per attempt. So the table says 9 to 24 s from End to fresh text. The owner's standard is that this should feel like the tool running on the local computer, on a phone link with fades. Nobody has measured how short those waits can be. Too short, and recovery fires on a link that was only slow: it spends a replacement connection and urgent room for nothing, and may make things worse. Too long, and the person stares at a stale view.

## Your starting bet
**A fixed short wait (about one second of no progress on live text after End or after a confirmed action) is safe on the phone link: it repairs real stalls quickly and needless repairs do no harm.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-holdback/round5/).
2. Define "no progress" precisely and say what the device can actually observe (bytes staged on the live stream, a position report, an acknowledgement of its own request). A trigger that needs knowledge the device does not have is not a trigger.
3. Sweep the wait before recovery starts and the per-attempt limit, on the phone link and the worse phone link, both libraries, BBR-family and Cubic: fixed values from 250 ms to 8 s; a wait derived from the link (a multiple of the smoothed round trip, or of the recent gap between live arrivals); and "start the replacement at once but keep the old path, first fresh text wins" (the race from the return work).
4. For each: time from End to fresh text when the stall is real (your held-stream and held-connection controls); how often recovery fires when the link is only slow or in a fade it would have survived (false repairs per 100 Ends); what a false repair costs (bytes, the replacement slot, live text delay afterwards, any wrong state); and the worst case when a repair fires during another repair.
5. The stale state: how soon may the view honestly say "stale", separately from when repair starts? Is there a cheap earlier signal ("catching up") that is true more often than not?
6. Lateral: anything that removes the wait instead of tuning it. For example the machine noticing the stall from its side (unacknowledged live bytes) and repairing without being asked.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-holdback/round5/FINDINGS.md: verdict on the bet first, then one table a person can read (wait rule, time to fresh text on a real stall typical and worst, false repairs per 100), then what you recommend and what it costs. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for three cells I can rerun in under a minute each.
