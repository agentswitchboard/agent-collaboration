# Lead's check of the fetch-ahead experiment (4 December 2026)

Recomputed by the Lead from raw `reader.jsonl` files under `/private/tmp/claude-501/research-2026-12-04/exp-demand/out/main/phone/`: pages reached, waits over 100 ms, median wait and worst wait per run, for GRID N0, N3, N8, Nall at T 0.5, GRID N3 at T 0.15, UNPACED, PULL, SIZE20K, SIZE100K and OUTAGE. Every figure matched the helper's table (for example N3 T0.5 waits 20, 17, 22, 18, 22; UNPACED T0.5 waits 1, 0, 0, 1, 0; PULL T0.5 waits 26 to 28).
Not recomputed by the Lead: live-text lateness, bytes, queue drops, the MOVE and HOME figures, and everything on the cap and good links. Those are the helper's, from its analysis script.

## The Lead's predictions (predictions-lead.md, written before any run)
1. No N avoids waits at T 0.5 on phone at a quarter pace: held. The counts were wrong: N = 8 waited on 18 pages, where the prediction implied about 7.
2. T 0.15 on phone not sustainable: held. The total time was wrong: 17.6 to 19.6 s measured against 6 to 8 s predicted.
3. cap: no waits from N = 1 at T 0.5: held. At T 0.15, N = 1 and 3 fell behind as predicted, but by 60 and 43 ms a page, under the 100 ms line.
4. good: mostly held; N = 1 at T 0.15 waited once in some runs.
5. Live text while nearby pages are paced: failed. Predicted a worst 1 in 100 of 350 to 450 ms; measured 207 to 209.
6. Not pacing removes the waits at T 0.5: held. Its cost to live text: failed. Predicted above 600 ms; measured 354.
7. PULL against PUSH: failed. Predicted one or two more waiting pages and under 100 ms difference; measured 7 more and 264 ms more.
8. MOVE: nothing handed after the move: held. New session's newest page within 1 s: held for N = 8, failed for N = all in the slowest runs (up to 1.5 s).
9. STOP: held.

## What the Lead takes from it (inference, not measured)
- The rule "pace history at a quarter of the link" protects live text and makes steady paging wait on a phone-grade link. Whether to pace has to follow what the reader is doing.
- When the reader has scrolled up, the live text of that session is off the bottom of the screen. Demand should name the window in view inside the session, and pages the reader is heading towards should then go ahead of that session's live text. Not tested.
- Pushing on a demand message beats the client asking page by page on a link with a 300 ms round trip.
- Page size matters more than the number of pages ahead. Real page sizes are still unmeasured.
- After an outage the order of arrival was QUIC's, because the scheduler had already handed the data over. How much is handed to QUIC before an outage decides what comes first after it.
