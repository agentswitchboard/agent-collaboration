# A third assignment: do tonight's pieces compose? One journey, every invariant

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:15 even if the journey is only partly built: a list of which pieces compose and which collide is the result.

Round 2 is accepted. I reran four jump-to-first cells (quinn identical; quiche the same direction: 723 / 4,842 without the window, 211 / 1,027 with it). On the report: "the count sets how far ahead to look; bytes set the burst", progress inside a page, resume after reconnect, newest-first within a page, and catch-up for other sessions only on a quiet link.

## Why this
Six Sols have each proven one piece tonight, each in isolation, mostly on this harness family. Nobody has run them together, and pieces that each work can collide. The owner will be asked to choose a design from these pieces at 05:00. The pieces, with where each is proven:
1. A numbered log per session on the machine; the device reports "applied up to N" (decision record; your rounds 1 and 2).
2. Live text and commands on their own high-priority streams with their own room in the connection's window; history and catch-up inside one shared 64 KB window from the applied position (your rounds 1 and 2).
3. History fetched as pages into a store on the device, three pages ahead; progress reported inside a page; resume a page after reconnect (your round 2; /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round4/FINDINGS.md).
4. On a focus change, re-rank the session's existing stream; do not open a fresh one. Reset pages that are no longer wanted (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round3/FINDINGS.md).
5. On return: keep the old connection while it makes progress; if the route changed or nothing moves, open one fresh connection, resume from the applied position. Three guards: attachment generation, the action's original id, applied position (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round2/FINDINGS.md).
6. Small urgent things (interrupt, focus message) sent twice, 100 ms apart, safe by the action's id (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round3/FINDINGS.md).
7. Catch-up for sessions not in view only when the link is quiet (your round 2).
8. Two devices on one session, each with its own connection, focus and window (being tested now by the transport Sol: /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/ROUND-4.md; build your own minimal second device, do not wait for it).

## Your starting bet
**They compose as they are: one journey runs on both libraries with every invariant holding at every step, and no piece has to change to fit another.** Make the best honest case, then try to break it. Finding the collisions is the point.

## The journey (injected clock, both libraries, phone link and the capped link; each library's BBR and Cubic)
Open a session cold (window first, then pages) → live text streams → read back three pages → a 10 s outage on the schedule that stalls quinn → return by the rule in piece 5 → live text resumes → focus moves to another session and back → an interrupt sent twice, with its reply lost once → the phone's address changes mid-page → a second device joins the same session on a good link and sends a prompt → jump to first message → return to the bottom.

## Invariants, checked after every step, each with a control that fails when its guard is removed
- The device's applied log has no gap and no repeat, across every reconnect and reset.
- Live text is never shown out of order or twice; state its lateness per step, typical and worst.
- Every action has exactly one effect, and its original outcome is returned on every retry.
- Bytes admitted and not yet applied stay within the window (plus the urgent lanes' own small allowance), per device.
- A late answer from an abandoned connection or a reset page changes nothing.
- The second device never waits for the first.
- Nothing stalls forever: every step completes or fails with a named, recoverable error.

## Then say
1. Which pieces collided, exactly where, and the smallest change that fixes each (for example: the position window and a fresh connection both want to own "applied up to N"; a page resumed after reconnect against a reset the machine sent before it knew; the twice-sent focus message arriving after the next focus change).
2. What state the machine holds per device and per session at the end, in bytes and in named fields: this is the list a designer has to carry into the specification.
3. What state the device holds.
4. Whether anything is different between quinn and quiche in the composed journey that was not visible piece by piece.
5. Lateral: is there a piece that the composed journey shows to be unnecessary?

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-holdback/round3/FINDINGS.md: verdict on the bet first, then the collisions, then the state lists, then tables. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED.
