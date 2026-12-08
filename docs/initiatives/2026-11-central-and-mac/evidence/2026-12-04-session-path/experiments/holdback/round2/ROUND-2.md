# A second assignment: if history is fetched as pages on demand, is any hold-back needed at all?

First, the rule: **call no MCP tool**. The owner is asleep until 05:00 and asked for work to run through the night: decide reversible things yourself, record them, do not end your turn at a milestone. Aim to have FINDINGS.md written by 04:15. Your handback message bounced (unknownSession); do not spend time on it: write the file, I watch for it. I mark a findings file I have read by creating FINDINGS.md.seen beside it; you do not need to wait for that.

Round 1 is accepted. I reran your probes (identical) and the quinn BBR phone rows (identical: nothing held back 1,068 / 2,217 and 17 s; measured rate 1,240 / 4,054; position 64 KiB 172 / 982 and 34 s; one history lane 182 / 867 and 30 s) and three quiche rows (same order, different numbers, as you warned). It is on the report as "Three ways to hold history back, tried", with way 2 as the one that held, and my own wrong guess recorded. The owner asked for exactly this test; thank you.

## What changed since your brief
Your round 1 workload was a 3 MB block of history. Two results from tonight say the real demand does not look like that:
- The client Sol showed that every read the unchanged client makes must be answered from a store on the device, with the machine filling that store outside the read. /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round3/FINDINGS.md.
- It then showed what fills it: pages of 20 messages (made-up sizes 18 / 34 / 137 KB minimum, median, maximum), fetched on the person's demand plus a few pages ahead. Three pages ahead removed the wait at reading pace; a held PageUp outruns it; "jump to first message" asks for the whole session, 200 messages at a time. /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round4/FINDINGS.md (its model of the link was a rate and a delay, no QUIC, no loss).
You named demand-driven paging as an untested fourth way. It is now the likely shape of the product, so it should be tested on real QUIC packets.

## Your starting bet
**With history requested as pages by the device, at most three in flight, no separate hold-back is needed for the session in view: the page count is the bound. A window from the applied position is needed only for the sessions not in view, if at all.** Make the best honest case, then try to break it.

## Do (your injected-clock harness, both libraries, each library's BBR and Cubic)
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-holdback/round2/).
2. Workload: live text on the session in view; the device requests pages of the client Sol's sizes; scripts: reading back (a page every 500 ms), held PageUp (every 42 ms), a fling, jump to first (the whole 3.8 MB session, 200 messages per request), each with a return to the bottom in the middle. Plus five other sessions each owing 100 KB of catch-up.
3. Arms: (a) pages on demand, K in flight for K in 1, 3, 10, nothing else; (b) a, plus the shared 64 KiB applied-position window over everything that is not live or control; (c) pages as one-stream-per-page with reset on abandon, against pages on one ordered history lane; (d) background catch-up for the five other sessions: unbounded, under the window, or only when the link is idle.
4. Measure: wait at the edge per gesture (typical and worst), live text typical and worst 1 in 100 throughout, bytes fetched and never used, bytes outstanding over time, and what a page's reset saves when the person returns to the bottom or changes session mid-fetch.
5. Break it: the 137 KB page on the worse phone link; jump to first with K pages in flight (does the session's live text survive 3.8 MB of demanded history?); a tenfold rate drop mid-page; a 5 s outage mid-page (does the page resume or restart, and from where?); 32 sessions each with one page in flight.
6. Moving parts for each arm, as in round 1.
7. Lateral: page size is a knob we own on the wire even though the client asks for 20 messages (the store can be filled in other units). Is there a unit of fill that is better for the link than the client's page: fixed byte chunks, one message at a time, newest-first within a page?

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-holdback/round2/FINDINGS.md: verdict on the bet first, then the recommendation in five lines, then tables. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED.
