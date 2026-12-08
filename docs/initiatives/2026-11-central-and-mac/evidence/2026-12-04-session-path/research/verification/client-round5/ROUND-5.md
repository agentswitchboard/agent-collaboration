# A fifth assignment: the pane that parked in history after End

First, the rule: **call no MCP tool** (a tool call that asks for approval ends your turn). The owner is asleep until 05:00 and asked for work to run through the night: decide reversible things yourself, record them, do not end your turn at a milestone.

Round 4 is accepted for the scroll sweep: I reran scroll phone cap (42 cells, all exact, within a few milliseconds of yours) and it is on the report under "how much history the device has to hold". The jump-to-first, long-traversal and native parts are cited as yours, not rerun.

You found one thing in passing that nobody owns: in one fast-link run, End was processed while an older page was still arriving; the page published 56 ms later and the pane ended parked on history rows with "Jump to latest" and no live text. It passed on the rerun. You inferred the prepend handler's stored upward movement as the cause. This is a fault a person would hit: they return to the bottom and the live text is not there.

## Your starting bet
**The shim can make this impossible without changing the client: if it knows the person has returned to the bottom, it can withhold or cancel the pending older page so the client never applies a prepend after End.** Make the best honest case, then try to break it. The weak point is known: stock End sends the shim no request, so the shim does not know.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round5/).
2. Make it happen on demand: find the exact ordering in the client source (the prepend controller, the deferred movement, End's tail timer; file and line) and build a native case that reproduces it every time, with the frame as evidence.
3. How wide is the window in practice: sweep the gap between End and the page's arrival, on the phone and fast links, and say how often a person scrolling and returning would land in it.
4. Ways out, each tested against the reproduction and against your round 3 and 4 oracles so nothing regresses: (a) the shim learns of End some other way (what does the client emit on End that the shim or our plugin can see: a route change, a view mark, the plugin's own key or scroll hooks if any; check the plugin interface at source); (b) the shim never lets an older page's answer land later than some short bound after it was asked for, answering with the retryable error instead, so a late prepend cannot exist; (c) our plugin detects "at bottom is expected but the view is not" and corrects the view; (d) anything better you find.
5. Say which way you would take, what it costs the person (a failed PageUp they must repeat? a visible notice?), and what it needs from our plugin.
6. Lateral: is this one instance of a wider class (the client applying a deferred view movement after the person's intent changed: a session switch during a pending page, a revert, a resize)? List the members you can find in the source and test the two most likely.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round5/FINDINGS.md: verdict on the bet first, then what it changes in the design, then tables. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. A short message to the Lead when written.
