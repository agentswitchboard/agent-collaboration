# How long before the view repairs itself?

**OBSERVED — The bet failed.** With a three-second candidate limit, one second without scoped live progress launched a replacement on **71.3 per 100 phone Ends** and **85.7 per 100 worse-phone Ends** whose old path eventually recovered. The timer was useful on real stalls, but optional launches consumed the shared link and sometimes delayed fresh text. A scoped read issued with End recovered a held stream without waiting for the watchdog. The whole-association failure still needed a candidate. [Data and per-stack comparisons](TABLES.md)

## The timing table

**OBSERVED —** Each real-stall cell shows **median / maximum observed time to fresh text, in seconds**, then **fresh / total**. The cases split evenly between a held session stream and a held old association, equally across both libraries and each controller. Candidates shared the same access queue with the incumbent, which stayed eligible until a validated winner or candidate expiry. The common attempt limit here is **3 s**. Missing runs are censored at 20 s. Observed maxima apply to delivered runs. False rates count launches among the paired benign Ends whose wait-only run eventually got fresh. [Stack splits and censoring](TABLES.md#library-and-controller-sensitivity)

| When to start one replacement | Phone real stall | Worse phone real stall | Phone false / 100 | Worse phone false / 100 |
| --- | ---: | ---: | ---: | ---: |
| Wait-only control | — (0/240) | — (0/240) | 0.0 | 0.0 |
| 250 ms quiet | 0.876 / 2.814 (236/240) | 1.258 / 3.195 (181/240) | 100.0 | 100.0 |
| 500 ms quiet | 1.132 / 2.769 (236/240) | 1.490 / 3.423 (190/240) | 82.7 | 98.5 |
| **1 s quiet** | **1.631 / 3.609 (232/240)** | **1.985 / 3.540 (180/240)** | **71.3** | **85.7** |
| 2 s quiet | 2.630 / 4.485 (232/240) | 2.993 / 4.987 (180/240) | 35.2 | 55.5 |
| 4 s quiet | 4.621 / 6.441 (240/240) | 4.991 / 6.566 (179/240) | 6.3 | 25.7 |
| 8 s quiet | 8.638 / 10.413 (228/240) | 8.957 / 10.563 (181/240) | 0.0 | 14.0 |
| 3 × smoothed RTT | 1.524 / 3.362 (225/240) | 2.342 / 4.132 (198/240) | 74.6 | 73.0 |
| 4 × recent arrival gap p90 | 0.999 / 4.340 (226/240) | 2.803 / 5.677 (183/240) | 89.4 | 77.9 |
| Start at once, first fresh wins | 0.628 / 2.878 (232/240) | 0.979 / 2.944 (175/240) | 100.0 | 100.0 |

## What I would try next

**INFERRED —** Make the scoped read part of End on a responsive association. If the active view still makes no validated progress, open **one** replacement after the largest of **4 s, four smoothed RTTs, and four times the recent p90 arrival gap**, capped at 8 s. Keep the incumbent eligible during the candidate's attempt. Start with an **8 s candidate limit** for the next integration test, and distinguish known route loss from the ambiguous silence tested here. Coalesce repeat triggers in the same recovery incident.

**OBSERVED —** The combined policy with that floor delivered the held-stream view in **373 ms median on phone and 828 ms on worse phone**, with **120/120** fresh on each. The held-association cases took **4,620 / 5,015 ms median**, with **120/120 / 111/120** fresh. Optional candidates fell to **7/240 (2.9 per 100)** on phone and **45/227 (19.8 per 100)** on worse phone. A 2 s floor preserved approximately the same fast held-stream medians, shortened held-association medians to **2,630 / 3,403 ms**, and launched on **30.0 / 49.8 per 100** eligible benign cases. That is the trade. [Scoped-first comparison](TABLES.md#scoped-first-with-delayed-fallback)

**OBSERVED —** Candidate lifetime is a separate choice. The **250 ms and 500 ms** controls completed **zero** forced-stall replacements under every sampled trigger. At a fixed 1 s launch, the paired phone subset completed **92/96** real stalls with a 3 s attempt and **96/96** with 8 s. Worse phone completed **68/96**, **84/96**, and **92/96** with 3, 8 and 12 s attempts. A longer attempt leaves the slot occupied longer. It cannot turn an unreachable path into a current view. [Very short controls](TABLES.md#very-short-attempt-limit-controls) · [Attempt sweep](TABLES.md#independent-candidate-duration-sweep)

### What the phone can observe

- **SOURCE —** The quiet clock starts at local End, or on decoding the original action confirmation in the action sensitivity cases. It resets only when a complete, verified, in-order live record advances the requested session scope on the incumbent. An ACK, packet arrival, background byte count, and a partial live record leave the clock alone. A fresh result needs the scoped receipt and a text record at or beyond its named cut. The confirmed-action run additionally needs the original durable effect in the applied live-scope stream. The device uses its local monotonic clock, local staging state and the scope/cut sent by the Router. [Watcher and winner](code/src/repair_timing.rs) · [Wire cut and reader](code/src/timing_peer.rs)
- **SOURCE —** At the signal, the RTT rule takes the incumbent QUIC stack's smoothed RTT. The gap rule uses the p90 of up to 16 actual pre-signal gaps between local complete live arrivals. In the absence of samples, the fixture uses 300 ms RTT and an 80 ms gap. The primary adaptive rules clamp their quiet threshold to 250 ms–8 s. Non-race watchdogs also launch by 8 s if the view remains incomplete under small advances. The candidate deadline starts at dial. [Rules](code/src/timing_link.rs)
- **OBSERVED —** The 3 × RTT rule set a median of **915 ms** on phone and **1,401 ms** on worse phone, lifting the latter's false-launch result relative to a fixed second while raising the former's. The 4 × gap rule used **320 ms / 1,116 ms** at the median. Neither multiplier was a reliable way to recognize a real failure. [Measured inputs](TABLES.md#measured-timer-inputs)

### What an optional repair costs

**OBSERVED —** The fixed 1 s rule charged a median **7,799 B** of candidate UDP on phone and **8,246 B** on worse phone, and held its slot for **652 / 992 ms** at the median. The immediate race paid candidate bytes on every eligible End, at a median **9,563 / 10,661 B**, with slots occupied **1,544 / 1,989 ms**. Those byte totals include both directions and retirement packets. The candidate may help a path that would have survived on its own. With the 1 s rule, first fresh was earlier in **145 phone** and **162 worse-phone** paired launches, and later in **15 / 22**. Median paired deltas were zero. [Costs and matched deltas](TABLES.md#cost-of-false-launches)

**SOURCE —** A standby candidate can send up to 1 KiB of new live frames before selection, plus the small control exchange. It carries no history in this fixture. Follow-on p99 measures original creation-to-append ages during the first two seconds after freshness. The cost table compares pairs with at least ten follow-on records in each run.

**OBSERVED —** The deterministic Quinn BBR worse-phone queue cell, seed 40, stayed with the old path in both arms. The one-second launch moved fresh from **1,903 to 1,925 ms**, moved follow-on p99 from **1,634 to 1,656 ms**, and spent **7,853 B** and **925 ms** of candidate occupancy. The largest observed fixed-one-second delay in the larger worse-phone sample was **1,092 ms**, with quiche jitter and replay variability in that sample. The repeat-control maximum absolute difference was **6,822 ms** in the full wait-repeat set. Treat those unpinned differences as sensitivity, not a causal size estimate. [Deterministic pair](results/replays/benign.csv) · [Cost table](TABLES.md#cost-of-false-launches)

**OBSERVED —** Repeating the repair trigger 250 ms into the same incident kept at most one candidate on both profiles when coalescing was enabled. In the worse-phone RTT arm, admitting the duplicate raised the worst candidate cost from **12,952 to 31,016 B** and the peak occupied candidate slots from **one to two**. Extra candidates did find a usable route on some of those fades, at that cost. The presentation guard kept one winner, required a contiguous selected append and rejected late decoded records from abandoned scope. No wrong-state check failed in the scored cells. **UNRESOLVED —** A distinct newer user target superseding an in-flight incident was outside this repeated-trigger control. [Reentrant rows](TABLES.md#reentrant-repair-and-full-outage)

### What a person can be told while waiting

**OBSERVED —** At **500 ms**, wait-only controls still lacked fresh text in **398/480 phone** cases and **476/480 worse-phone** cases. At **1 s**, **343/480** and **414/480** still lacked it. All 343 of those phone cases and 390 of 414 worse-phone cases recovered by 20 s. An explicitly idle scope exposed a harder boundary: the immediate race opened a candidate in all **96/96** idle rows before learning that no text was expected. The 1 s rule opened one in **37/96**. [Local status observations](TABLES.md#local-status-signal-in-wait-only-controls) · [Idle cases](TABLES.md#explicitly-idle-scope)

**INFERRED —** Show **catching up** once End or a known action asks for a current cut and that cut is pending. Keep the last verified view and a confirmed action's known outcome. Say **stale, retry available** when the bounded attempt expires without satisfying the target, or when an independently known path failure rules out current data. This is a claim about freshness, not a diagnosis of the radio. Clear the state on a verified current view, or on an authoritative idle result when no new text is expected. On the full-blackhole control, a fixed 1 s trigger with a 3 s attempt produced explicit expiry at **4 s** and never showed fresh text. Native wording and usability thresholds remain open. [Outage controls](TABLES.md#reentrant-repair-and-full-outage)

**OBSERVED —** The post-confirmation sensitivity used the same original action ID and a separate log-frame check. On the phone held-stream arm the 1 s rule recovered **70/72**; the scoped read issued with the action recovered **72/72**. Five worse-phone command attempts never confirmed and never entered the post-confirmation timer. A ready scope frame already on the wire can land at confirmation even if the path then fails. The first-witness times in that control do not establish a continuing live stream. [Action comparison](TABLES.md#confirmed-action-sensitivity) · [Missing preconditions](TABLES.md#confirmation-precondition-absent)

### Removing a wait

**OBSERVED —** Issuing the new scoped stream with the original End request, without an extra watchdog, delivered **120/120 held-stream controls** on phone, with **373 ms median**. It delivered **118/120** on worse phone, with **775 ms median**. It delivered **0/120 held-association cases** on each profile. In all **240 held-stream wait-only controls**, sender-side live transport ACKs advanced while the app staged none of the wanted text. Their latest bytes could reach the QUIC receiver while the presentation prefix remained held. [Scoped stream and ACK controls](TABLES.md#proactive-scoped-stream)

**INFERRED —** Use the device's verified-prefix reports for application freshness. A sender's missing ACK can help diagnose a broken route. An advancing ACK alone cannot retire the UI repair. Piggyback a small scoped offer or current-cut witness on the interaction that already changes the view when the protocol permits it. This can remove the extra request-wait for a known invalidation. Building a native view after loss of the whole route still needs transport recovery.

## Evidence boundary and quick replays

**OBSERVED —** **38,971** cases validated, with **five** separate missing action preconditions. The primary table uses **14,400** cases. The phone and worse-phone paths use **256/128 KiB/s**, **150/230 ms one way**, and **5%/14% target burst loss** on time-keyed fade blocks. The benign strata give equal trial weight to ordinary traffic, short/medium/long fades, existing FIFO debt and a reverse-only fade. They are a designed mix. The old and candidate associations use real encrypted packets through one access queue. The fixture uses Quinn 0.11.12/proto 0.11.19 and clock-injected raw quiche 0.30.1. Host load, exit status and cell inputs are recorded. This is a compact post-End timing fixture separate from the earlier full journey. [Validation](validation.log) · [Trace](TRACE.md) · [Raw matrix](matrix.csv)

**OBSERVED —** Run from the repository root. Each command includes its paired control. All three completed in about **0.04 s** wall time on the signed fixture binary, and their fields matched the matrix rows.

```sh
timing=tmp/2026-12-04-experiments/sol-holdback/round5/bin/repair-timing
"$timing" quinn bbr worse benign wait,1000 3000 40
"$timing" quinn bbr worse path 1000 750,3000 1
"$timing" quinn bbr worse stream wait,push,1000 3000 1
```

**UNRESOLVED —** Native End/paint latency, real radio fade frequencies, changed-intent races, user notice thresholds, and physical retirement of an old connection's debt remain separate integration questions. The observed timer tradeoffs apply to this packet and view fixture.
