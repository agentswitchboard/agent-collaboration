# A sixth assignment: when can the device honestly say "the link is down"?

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:00 even if partial.

Round 5 is accepted. I reran the 32 controls, the 18 race cells, rebuilt and ran the four tests, and reran two of twelve matrix seeds: every time field identical. I recomputed the steady table from your 540 raw rows with your lower-median rule: all 15 rows equal. It is on the report. One note for you: your short table left out the QUIC rows on the lossy links, where ranked TCP was not worse than quinn Cubic in this model; I put them in my check with your own caveat about the TCP model.

## Why this
The owner said: expect terrible connections, like on phones. His design shows a dropped link to the person through the client's plugins. The report says the display must tell apart: device cannot reach Central; a machine is not reachable; Central is down while a direct session still works. Nothing tonight measured how fast and how reliably the device can know any of that. Every idle timeout and keep-alive in the tests was a default. A label that says "offline" during a two-second fade the session would have survived is a lie the person learns to ignore; a label that takes 30 s to appear leaves them typing into nothing.

## Your starting bet
**On the phone link with fades, the device can show "link is slow" within about one second and "link is down" within about five, with fewer than one false "down" per hour of use, using only what QUIC already gives it (acknowledgements, its round-trip estimate, keep-alive, idle timeout) and without draining a phone's battery.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round6/).
2. Read in the pinned sources what each library actually exposes for this: quinn (keep_alive_interval, max_idle_timeout, path statistics, when it reports a lost connection) and quiche (the same), with file and line. Say what the application can observe and when.
3. On your injected clock, with the phone link, the worse phone link, a link whose speed falls tenfold, and real cuts of 1, 3, 10 and 60 s, plus a silent route change: measure for several detector rules (idle timeout alone; keep-alive at a few intervals; no acknowledgement for N round trips; no application progress while something is owed; a probe on a second path) the time to say "slow", the time to say "down", false "down" per hour while the link is only bad, and missed or late "down" on a real cut.
4. Cost: packets and bytes per hour for each rule when the session is idle and when it is busy. Translate to radio wake-ups per hour as a rough battery proxy and say plainly that it is a proxy.
5. The three states the display must tell apart. With a device holding one connection to Central and one to a machine: which combinations can it distinguish, how fast, and which look identical from the device (a machine asleep, a machine dead, a path blocked). What is the most it can truthfully say in each?
6. What the label should do to input: for each state, is it honest to let the person keep typing and queue the send, and what must be true for a queued send to be safe when the link returns (tie this to the action ids and guards from your earlier rounds).
7. Lateral: a signal we have not used. For example the machine telling the device "I am still producing but you are not acknowledging", or the operating system's own reachability notice (source only; you cannot test a phone).

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round6/FINDINGS.md: verdict on the bet first, then one table a person can read (rule, time to "slow", time to "down", false alarms per hour, packets per hour), then the truth table of what the device can and cannot tell apart, then a recommendation with its cost. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for three cells I can rerun in under a minute each.
