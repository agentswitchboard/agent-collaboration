# A second assignment: size the window to the link

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS-2.md by 04:15 even if partial.

Your findings are accepted and on the report as "Your first note, tested". I recomputed your phone table from the per-run data (it matches) and noted that the spare Mac was at load 68 to 110 during those runs, so only the seconds-scale differences are used. Your verdict is quoted: keep the single writer as the reference for return; native priorities with bounded admission are a real candidate; quiche earns a matched comparison.

## What two results now say together
- Yours: credit plus class ceilings (E) had the best live text and first fresh text, and was slow to finish: caught up after a switch in 6.0 s against A's 1.2 s, history 87 s against 23 s. Growing per-stream credit from 4 to 64 KiB cut switch-to-current from 13.3 to 2.0 s.
- The hold-back Sol's, on an injected clock in both libraries (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-holdback/FINDINGS.md and round2/FINDINGS.md): a single shared 64 KiB window from the device's applied position held live text under a second and bounded bytes everywhere, and roughly doubled the time for history. A cap from a measured acknowledgement rate was the worst of three ways; QUIC's own receive windows failed as a general policy.
My arithmetic for why (check it): a window that reopens only on the device's report passes at most its size per round trip. Phone link, about 300 ms round trip: 16 KiB gives about 53 KiB/s of a 256 KiB/s link; 64 KiB about 213. A's rate gate has no such ceiling. So the mechanism question is mostly settled and the open point is how the window is sized. A fixed size cannot suit both the good link and the phone.

## Your starting bet
**A window that sizes itself to the link closes the gap to the single writer: live text as good as E, caught up after a switch within 1.5 times A, history within 1.5 times A, on all three links, with no rate estimate from acknowledgements and no more state than the applied positions.** Make the best honest case, then try to break it.

## Do (your A to F harness on the spare Mac under its rules; keep the lock to short series; say the load beside every table)
1. predictions-2.md first.
2. Candidates for sizing, each a few lines in the admission code: (a) fixed 64 KiB shared (the hold-back Sol's choice, as the control); (b) the bytes the device applied during the last round trip or two, with a floor and a ceiling; (c) grow the window additively while the session in view's live text stays within a lateness target, halve it when it does not (the target is the knob: try 250 and 400 ms on the phone link); (d) the focused session's catch-up exempt from the shared window up to a burst (your own suggestion), everything else under (a); (e) b and d together. Use native priorities for ordering in all of them. Keep A as the reference and E as the baseline.
3. The same six-session return and focus switch on good, capped and phone; then the saturation double switch; then 32 sessions on capped. At least three seeds for the phone cells that decide it.
4. Break each: the link's rate drops tenfold for 5 s (a self-sizing window must shrink in time: how late does live text get, and how fast does it recover?); the device stops applying for 2 s; a report is lost; two devices' worth of reports arrive out of order.
5. Count the moving parts for each candidate beside A: state, messages, things that can stall.
6. Say plainly whether the single writer still earns its code after this. If a self-sizing window gets within your stated bounds, the daemon needs no scheduler of ours. If it does not, say what A does that a window cannot.
7. Lateral: QUIC's congestion controller already knows the link's delivery rate and round trip. Is there a supported way in quinn to read them (connection statistics) and size the window from them, and is that better or worse than sizing from applied positions?

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-priorities/FINDINGS-2.md: verdict on the bet first, then the recommendation in five lines, then tables. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED.
