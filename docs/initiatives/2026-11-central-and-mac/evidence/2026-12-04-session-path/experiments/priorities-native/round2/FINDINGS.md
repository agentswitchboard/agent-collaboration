# Does a window sized to the link replace the single writer?

**OBSERVED · The bet fails as a universal policy for the tested link profiles.** The complete 73-cell primary baseline rejects every primary window policy on the phone switch-to-current target across three seeds. A two-minimum-RTT window with a focused burst passes both capped seeds and passes only one phone switch seed, with no phone seed meeting the complete live/completion gate. At the 04:06 ET measurement cutoff, 232 primary and 20 supplemental cells have validated. All four primary fault categories are complete on both finite links, including three phone downshift and pause seeds. Two planned extra phone saturation seeds are unmeasured.

## Recommendation

- INFERRED · Retain A's priority-aware admission path as the reference for reconnect and switching.
- INFERRED · Use shared cumulative applied-position credit for background traffic, with separate and bounded focused catch-up headroom.
- INFERRED · Prefer a conservative measured-width rule to smoothed-RTT times recent applied bytes or raw BBR pacing-derived width.
- INFERRED · Evaluate delay-driven reduction of the background budget during a collapse, while preserving a priority-aware admission decision for the new view.
- INFERRED · Reuse cumulative progress on interest, fenced to the active device and attachment. The library still owns packet ordering, congestion control and retransmission.

## 1. The window arithmetic

SOURCE · The hold-back Sol's two reports show the shared 64 KiB window bounding admitted but unapplied payload on both stacks. Their injected-clock histories, traffic and report cadence differ from this async reconnect harness. They also show the important distinction that QUIC ACKs can return while the device has not applied bytes.

INFERRED · The proposed arithmetic is correct. If admitted prefix S minus reported applied prefix P is bounded by W, and the minimum return time for that feedback is R, steady admission cannot exceed W/R. At 300 ms RTT, 16 KiB gives at most 53.3 KiB/s and 64 KiB gives 213.3 KiB/s. A full 256 KiB/s pipe requires 76.8 KiB at that ideal feedback time. Serialization, report cadence, local application work and lost reliable prefixes lengthen it. A's policy still has a transport ACK-released window. Its admission gate avoids the extra application feedback cycle and the per-stream sharing problem.

## 2. Matched six-session baseline

OBSERVED · Selected cells below use Quinn BBR with the prior reconnect workload and a real focus control message at +250 ms. Switch and history are medians in seconds. Live p99 is pooled over pieces generated while the switched session is in view. Every baseline seed validated the data. [All primary rows](round2/tables/results.md) · [Per-seed success score](round2/tables/score.md)

| Link / policy | Seeds | One-minute load range | Switch current (s) | History (s) | Switched live p99 (s) |
|---|---:|---:|---:|---:|---:|
| Good · A | 2 | 8.4–13.6 | 0.086 | 1.32 | 0.083 |
| Good · E | 2 | 8.4–16.7 | 0.781 | 12.14 | 0.063 |
| Good · fixed64 + burst | 2 | 10.6–16.0 | 0.080 | 3.75 | 0.076 |
| Good · applied2 + burst | 2 | 10.8–16.0 | 0.052 | 0.90 | 0.066 |
| Cap · A | 2 | 10.6–15.0 | 0.154 | 3.88 | 0.042 |
| Cap · E | 2 | 7.6–13.2 | 0.602 | 11.69 | 0.048 |
| Cap · fixed64 + burst | 2 | 12.4–17.2 | 0.177 | 4.01 | 0.052 |
| Phone · A | 3 | 11.8–15.8 | 1.22 | 23.11 | 0.963 |
| Phone · E | 3 | 11.0–17.8 | 6.04 | 87.48 | 0.985 |
| Phone · fixed64 + burst | 3 | 12.0–15.9 | 1.98 | 31.39 | 0.793 |
| Phone · applied2 + burst | 3 | 11.5–15.7 | 2.52 | 25.21 | 1.175 |

OBSERVED · The strongest case for the original bet is Good. Applied2 + burst meets the 1.5× switch/history gates and the E live comparison on both seeds. The same rule misses the phone switch gate on all three seeds. Fixed64 + burst reaches 1.58–3.57× A on Phone with history at 1.24–1.43× A. It improves upon the original E catch-up but its early live tail exceeds the comparison allowance. The lower-delay policies improve some live tails while their shared-window catch-up remains slow.

OBSERVED · The two minimum-RTT variants use a separately compiled binary with only the controller source changed. The control arms A and E are rerun under the same build. The supplemental Good pass was held back after the phone failure to prioritize the required third phone downshift seed and remaining primary faults. [Supplemental rows](round2/min-rtt/tables/results.md) · [Supplemental score](round2/min-rtt/tables/score.md)

| Link / policy | Seeds | One-minute load range | Switch current (s) | History (s) | Switched live p99 (s) |
|---|---:|---:|---:|---:|---:|
| Cap · A | 2 | 12.6–16.6 | 0.159 | 3.80 | 0.041 |
| Cap · E | 2 | 9.6–16.6 | 0.680 | 11.78 | 0.052 |
| Cap · min2 + burst | 2 | 12.6–16.6 | 0.134 | 3.74 | 0.075 |
| Phone · A | 3 | 13.7–16.2 | 1.08 | 22.92 | 0.912 |
| Phone · E | 3 | 12.5–16.2 | 6.41 | 88.10 | 0.747 |
| Phone · min2 + burst | 3 | 11.5–16.2 | 2.28 | 28.60 | 0.969 |

OBSERVED · Minimum RTT removes the smoothed-RTT queue feedback. The cap min-burst variant passes both seeds under the stated live-p99 comparison margin. The phone min-burst switch ratios are 1.26–3.01, and history ratios 1.25–1.44. One switch passes and all history passes. No phone seed passes both live tails within the comparison margin. The smaller width also increases history feedback cost on Phone.

## 3. What A does that sizing a window cannot

OBSERVED · Fixed64 gives the newly focused catch-up at most 0, 2.8 and 0 KiB of admitted debt during the first second after daemon focus receipt across three phone seeds. Numerous samples show ≤4 KiB shared room and less than 4 KiB assigned to the new focus. Both burst policies reach 97.7 KiB of focused debt. Old foreground debt moves into background accounting at demotion and consumes existing capacity. [Receipt-time focus admission](round2/tables/focus-debt.md)

SOURCE · The new ordinary shared reservation uses total room and independent per-stream writers. It does not select which waiter receives the next grant according to focus. Quinn's native packet priority applies only after data enters its send buffers. A's class scan chooses live before focused catch-up and both before lower classes. It cancels a blocked low-priority write when urgent work arrives, and reserves room for that work in the transport send window. [Admission code](round2/code/src/window_policy.rs#L250) · [Arbiter](round2/code/src/prio.rs#L750)

INFERRED · A smaller admission arbiter may be enough in the product if it preserves these effects. A shared width alone cannot express that selection or the live-before-catch rule. A new rank also cannot recall previously emitted packets. Simply allowing a fresh 100 KiB exemption on each focus change without accounting for old debt would accumulate unbounded focus generations. The tested burst enforces W plus one aggregate reserve.

OBSERVED · Capped saturation seed 2001, load 8.4–24.9, fixed burst second-switch current is 1.03 s vs A 0.486 s, and final live p99 210 vs E 88 ms. Phone saturation seed 2002, load 10.2–13.6, fixed burst 6.60 s vs A 3.05 s and applied-burst 8.60 s. Some phone focus actions arrive together and the intermediate promotion is coalesced. Actual daemon receipt gaps are recorded. At 32 sessions on Cap, load 9.9–23.7, fixed burst switches in 376 ms, history 20.81 s and final live p99 55 ms. A reaches 159 ms, 19.31 s and 36 ms. Applied-burst switches in 351 ms with an 885 ms live p99. [Saturation and scale tables](round2/tables/results.md)

## 4. Attempts to break the window

OBSERVED · Across three phone downshift seeds, both delay-controller targets reduce p99 during the cut relative to A on every seed. Each was at its 16 KiB floor during the cut. Delay250 first shrank 272 and 544 ms after onset in two seeds, Delay400 297 and 411 ms. Both were already at their floor in the third. Applied-burst first shrank only after restoration on two of three seeds (5.51 and 5.92 s after onset). It shrank in 210 ms on the third, yet still had a >5 s live p99. The public-CC windows retained several hundred KiB during the cut. Shrinking a width leaves already admitted data on the shared path.

OBSERVED · Rate-drop live p99 and stable 400 ms recovery ranges across three paired Phone seeds, in seconds. One-minute load is per policy across the measured cells. Recovery is the first continuous second free of already overdue live pieces after restoration, with censors retained in the per-run table.

| Policy | Load range | Live p99 during 5 s cut | Recovery to 400 ms | Censored recovery seeds |
|---|---:|---:|---:|---:|
| A | 11.6–17.7 | 4.75–5.54 | 0.87–10.21 | 0/3 |
| E | 12.8–16.0 | 3.80–4.96 | 2.13–7.92 | 0/3 |
| fixed64 | 13.0–17.4 | 4.07–4.82 | 1.57–2.56 | 0/3 |
| applied1 | 13.3–16.8 | 3.30–3.67 | 2.51–10.07 | 0/3 |
| applied2 | 15.2–17.4 | 4.02–4.78 | 6.52 | 2/3 |
| delay250 | 7.9–29.7 | 2.30–3.93 | 1.68–3.97 | 0/3 |
| delay400 | 7.9–35.0 | 2.68–4.22 | 1.55–3.96 | 0/3 |
| burst | 11.8–52.4 | 4.45–6.03 | 1.26–7.43 | 0/3 |
| applied-burst | 7.2–16.0 | 5.27–6.08 | 1.90–6.89 | 1/3 |
| cc-window | 7.2–15.7 | 5.40–5.85 | — | 3/3 |
| cc-burst | 10.3–16.0 | 5.19–5.91 | — | 3/3 |

OBSERVED · Capped downshift seed 2001 (load 8.2–17.2) gives the other side of the tradeoff. Delay250 shrank from 280 KiB to 16 KiB after 617 ms, with 549 KiB peak existing debt and 2.48 s fault live p99. A was 728 ms and E 175 ms. E's active history ceiling was 16 KiB by this point in the workload. A rate-drop window floor of 16 KiB also exceeds the ideal 7.68 KiB BDP of the degraded 25.6 KiB/s phone path. The lower floors help when the cut is severe, while tightening them further could starve normal progress. [Per-run recovery and width table](round2/tables/results.md#fault-exposure-and-recovery--quinn-bbr)

OBSERVED · On the first phone receiver-pause pass (load 13.9–20.6), each credit arm produced 200 unchanged bulk/live position samples and A produced 40 through the two-second pause. New grants can consume free room or earlier reports that arrive during the pause. Fixed64 holds at 64 KiB. The public-CC window reaches 1 MiB, so an independent application debt bound remains necessary.

OBSERVED · All 33 phone apply-pause cells across three seeds validated the zero-advance pause and subsequent payload integrity. Received reports during the pause numbered 199–200 for the credit variants and 40 for A. The table separates first fresh after application resumes from sustained recovery and peak debt during the pause. Times are ranges in milliseconds over three seeds, with censored recoveries listed explicitly. Full rows cover all variants.

| Policy | One-minute load range | First fresh after resume (ms) | Stable 400 ms recovery (ms) | Censored recovery seeds | Peak debt during hold (KiB) |
|---|---:|---:|---:|---:|---:|
| A | 12.3–20.3 | 205–426 | 2236–13587 | 0/3 | — |
| E | 12.4–19.3 | 258–325 | 1419–4995 | 0/3 | 80 |
| fixed64 | 12.3–19.8 | 161–249 | 1514–4882 | 0/3 | 64 |
| delay250 | 12.6–18.4 | 210–529 | 1393–2549 | 0/3 | 32–48 |
| delay400 | 13.0–18.0 | 171–411 | 1–5233 | 0/3 | 48–80 |
| cc-window | 5.6–20.6 | 996–2072 | 15099 | 2/3 | 894–1024 |
| cc-burst | 12.2–20.6 | 1492–1677 | 14853 | 2/3 | 1006–1122 |

OBSERVED · All 11 phone omitted-report cells resumed accepted progress in 144–954 ms after the omitted sample, with complete bulk and live hashes. All 11 reorder cells rejected five injected foreign, old-attachment and stale/duplicate reports and accepted subsequent valid progress within 161–781 ms. Load ranges were 8.3–18.0 and 7.0–13.7 respectively. The direct probe interleaved two independent actual admission ledgers. The network cells exercise foreign-frame misrouting within the one active attachment. Independent two-device network workloads remain unmeasured. [Complete fault tables](round2/tables/results.md#fault-exposure-and-recovery--quinn-bbr)

OBSERVED · All 10 capped pause, 10 capped omitted-report and 10 capped reorder rows validate too. The pause holds applied prefixes constant through 197–200 credit reports and 40 A reports. The next cumulative accepted report arrives 31–77 ms after omission. Every capped reorder case rejects five reports and accepts subsequent progress after 34–81 ms. One-minute load ranges were 9.5–18.6 for pause, 6.9–17.8 for omission and 14.6–17.5 for reorder.

## 5. Supported congestion measurements

SOURCE · Quinn exposes public RTT, minimum RTT and cwnd through `Connection::stats().path`. `congestion_state().metrics()` returns optional controller-specific pacing rate in bits/s and clones the controller state for debugging. BBR's private delivery-rate estimate is used with gains to derive pacing and cwnd. Its public pacing value cannot be treated as raw delivery bandwidth. [Quinn source and method](round2/tables/method.md#source-of-the-congestion-measurements)

OBSERVED · The CC-derived window is fast on Good with the burst. On Cap/Phone it reaches about 1 MiB and has poor tail latency. The phone pause shows that transport credit and actual receiver application are separate. The chosen public estimator uses min(cwnd, pacing × minimum RTT / 8), clamped to a floor/ceiling and gated by applied positions. It has no independent application rate ring. This estimator is insufficient evidence for a supported, universally safe BDP window.

OBSERVED · The capped applied2 traces reproduce every one of 5,786 width samples from the recorded reports. On the unchanged traces, substituting minimum RTT reduces peak W from 887/935 KiB to 518/394 KiB. The remaining width spikes come from application-prefix advances of 531/404 kB over about 100/90 ms, faster than that 1 MiB/s physical link can serialize fresh data in the interval. Application progress therefore includes burst delivery of already buffered data. Queue-free RTT removes one feedback problem but cannot turn a delivered-prefix delta into a guaranteed line-rate measurement. The actual minimum-RTT experiment is separate. [Replay](round2/tables/horizon-replay/summary.jsonl)

## Receipts and unfinished work

SOURCE · The moving parts, source-line counts and message bytes for every variant are in [moving parts](round2/tables/moving-parts.md). The applied estimators add a timestamped sample deque, and the latency controllers add width, timer and live-age state. The application's existing applied positions alone are insufficient for either estimator as implemented. Fixed plus burst and the public CC variant derive their budgets without adding such history.

OBSERVED · Primary 232/254 valid, supplemental 20/76 valid (20/28 selected baseline), zero failed completed cells. Every measured sender, receiver and shaper exited zero. The primary count includes 73 baseline, 128 fault, 21 saturation and 10 scale cells. The remaining 22 primary cells are the additional phone saturation seeds. All supplemental Good/stress cells remain unmeasured. Baseline one-minute load ranged 7.2–18.0 and whole-run load 5.6–52.4. The largest one-second async ticker p99 was 23.3 ms and maximum 77.1 ms. The phone FIFO relay reports 53–59 ms forward p99 lateness, including configured jitter-induced FIFO delay. Close timing differences are treated as unresolved. The seconds-scale failures on all three phone baseline seeds survive this limitation.

OBSERVED · The primary coordinator reached its 04:05 new-slot cutoff, finished the active phone-pause series at 04:06 and exited after releasing its lock. All 23 primary and two supplemental timer preflight slots passed. The final evidence includes 1,030,548 primary and 92,734 supplemental transport/application/scheduler timeline samples. Both exact build digests are retained separately. No MCP tools were called and no product code was changed.

[Method and raw paths](round2/tables/method.md) · [Primary per-run evidence](round2/tables/per-run.json) · [Primary timeline](round2/tables/timeline.csv) · [Supplement per-run evidence](round2/min-rtt/tables/per-run.json) · [Supplemental timeline](round2/min-rtt/tables/timeline.csv) · [Primary build hashes](round2/tables/build.sha256) · [Supplement build hashes](round2/min-rtt/tables/build.sha256) · [Trace](round2/TRACE.md)
