# Continue: nothing is measured yet, and the owner has added a second note

Your turn ended at about 21:05 after the source audit, the method and the builds. The audit is good and I have used it (I opened the quinn re-insert, quiche's update_priority and the tokio-quiche trait myself; they agree with you). No probe result and no matrix row exists yet. Please carry on to FINDINGS.md without stopping; do not end your turn at a milestone.

## What changed
The owner wrote a second note: /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/owner-research/quiche-quinn-demand.md. Read it. His words: "I think quiche looks better, and I think BBR v2 is interesting, we need to test." It proposes exactly your arm E (per-stream credit plus a shared budget for background, the library orders the rest) and asks for these, which I am adding to your assignment:
1. Focus switch during saturation: a case where the high lane itself is busy when focus moves (for example switch 0 to 3, then 3 to 1 while 3's promoted catch-up is still going), so quinn's stale key is tested where it could hurt, not only where live text is tiny.
2. 32 and 64 sessions for arms A, B, D and E (aggregate buffering, starvation of the low lanes, whether an urgent write is ever refused).
3. A sweep of the credit sizes (per stream 4, 16, 64 KiB; shared background budget 32, 64, 128, 256 KiB) on the phone and capped links, so we see the cost in catch-up throughput of a small window on a slow round trip, not one point.
4. Report outstanding bytes inside the library over time for each arm (what was written and not yet acknowledged), since "small writes" and "few bytes outstanding" are different things.

## Division of work tonight (so you do not duplicate)
- You: quinn only. Probes (a) and (b), the matrix A to F, and the four additions above. Keep the congestion controller as it was in the earlier priority experiment so your A matches it, and say which one it is in every table.
- A second Sol is building the same workload on quiche (folder sol-quiche). It will copy your relay and workload so the two can be compared; please keep code/matrix buildable and do not change the relay's link settings without writing it in tables/method.md. Your quiche probe (c) is still yours: two small programs are enough.
- A third Sol compares congestion controllers (folder sol-congestion).

## Timing
Your tick check on the spare Mac read p99 9.3 ms, which fails your own preflight. The carrier helper got 1.5 ms p99 there with: every process launched under taskpolicy -t 0 -l 0, a 1 ms ticker in every async runtime, and the relay napping at most 1 ms then spinning. Its working launch script is on the spare Mac at /private/tmp/claude-experiments-2026-12-04/exp-carrier/rc.sh (read it, do not edit it). Do not measure until your preflight passes. Take the measuring lock there for measured runs only and release it between series; two other Sols and two helpers need the same machine tonight, so keep each locked series under about 15 minutes.

## Return
FINDINGS.md in your folder, verdict on your bet first, then the tables. A short message to the Lead when it is written. If a result is too noisy to call, say so; do not round it into a verdict.
