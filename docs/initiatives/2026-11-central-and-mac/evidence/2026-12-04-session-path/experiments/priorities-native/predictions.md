# Predictions before source inspection or measured runs

INFERRED · The prior priority report informs the benchmark. A replacement has to match the scheduler on the capped links while still sending the requested replay and history.

1. INFERRED · Quinn will keep a cached priority for a pending stream. After both backlogs are queued, I expect at least one packet and possibly the entire old preferred backlog to go first. Quiche will select the newly preferred stream during the first fresh packet construction.
2. INFERRED · Full connection admission will block urgent writes. Quinn will wake blocked writers without regard to priority, and admission will depend on poll order. Quiche will expose writability by polling and face the same connection-level resource constraint.
3. INFERRED · B will catch up quickly and lose to A on p99 and stalled time on capped links. C should recover much of A's tail on L-cap, but a window small enough to keep queues shallow may waste capacity on L-phone and cost throughput on L-good.
4. INFERRED · D at 16 KiB per bulk stream can leave 192 KiB across 12 streams. E should help with the phone's 64 KB queue and finish a switch within A's range if focused catch-up has enough credit. Fresh content can arrive before missed records finish.
5. INFERRED · F isolates admission but shares the bottleneck. In-flight background packets and loss recovery will still affect p99. Moving focus between connections requires a replay or cursor handoff, so I expect no consistent switch win.
6. INFERRED · Compare A–F by link and seed. A replacement needs comparable current and switch times, comparable p99 and stall, and less daemon policy once we count the feedback and credit lifecycle. Differences below replicate spread or timing noise are inconclusive.
7. INFERRED · A class stream makes priority immutable but orders later records behind earlier ones in that class. Separate bounded streams for catch-up, live and history can avoid needing an immediate priority flip on a deep queue.

## Added before probing or measuring the extended workloads

8. INFERRED · During a second switch, a queued catch-up promoted from 20 can wait behind eligible rank-40 work even after the old rank-80 stream has been demoted. This will be easier to trigger with a saturated rank-40 stream than with the original live cadence alone.
9. INFERRED · At 32 and 64 sessions B will approach Quinn's 10 MB retained send limit and at least one urgent poll can block. D alone will grow with the number of streams. E should flatten that growth and delay the first history byte for some sessions. A's send-window peak should stay roughly fixed for capped links.
10. INFERRED · At 300 ms RTT, 4 KiB credit will cost foreground catch-up time and 64 KiB will reduce that RTT cost. At 50 ms RTT the gap will be smaller. Wide shared background budgets will increase throughput until the cap, then add waiting, especially on the phone. Observed transport unacknowledged bytes and receiver-reported credit debt will differ because their feedback arrives at different times and has different meaning.
