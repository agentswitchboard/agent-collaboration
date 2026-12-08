# Are Quinn's priorities enough?

**Verdict · Keep the single-writer scheduler as the reconnect reference.** Native priorities plus bounded admission can protect live text and keep buffering flat as session count grows. The settings tested here still give up too much foreground catch-up and switch-to-current time on the phone link. Quiche earns a matched workload comparison for two concrete reasons. It re-keys streams that already have queued data, and it exposes priority-ordered writable streams.

## Six sessions, one link return and one focus change

OBSERVED · Phone medians across two runs, with pooled switched-live piece p99. All values are seconds. Quinn 0.11.12 and quinn-proto 0.11.19 use the earlier experiment's BBR config.

| Arm | Initial catch-up | Switched live p50 / p99 | Time over 250 ms behind | Switch → fresh | Switch → current |
|---|---:|---:|---:|---:|---:|
| A · Single writer | 1.09 | 0.30 / 0.83 | 11.34 | 0.49 | 1.23 |
| B · Unbounded native | 3.18 | 1.07 / 2.98 | 17.68 | 0.91 | 13.04 |
| C · 64 KiB connection window | 9.46 | 13.99 / 18.27 | 19.74 | 0.78 | 30.95 |
| D · 16 KiB per bulk stream | 6.32 | 0.43 / 1.41 | 15.63 | 0.79 | 6.46 |
| E · D plus class ceilings | 6.14 | 0.21 / 0.61 | 8.56 | 0.26 | 6.01 |
| F · Two connections on the same physical link | 7.38 | 0.78 / 3.53 | 18.16 | 2.63 | 15.86 |

- OBSERVED · E is the strongest case for native ordering. It kept switched live text responsive and delivered fresh text early. Session 3 was already streaming in the background, and in these E runs its first fresh text arrived before the daemon received the focus update. Full catch-up remained slow. E also took 87.5 s to finish all history, versus A's 23.3 s. [Phone results](tables/baseline-phone.md)
- OBSERVED · B put about 3.4 MiB of unacknowledged stream payload into Quinn and recorded zero connection admission blocks at six sessions. Its capped and phone tails rose substantially. C held 64 KiB and had rank ≥80 blocked polls on every link. On Cap, B caught up initially in 115 ms versus 130 ms for A, while switched live p99 was 840 ms versus 45 ms. F shared the same bottleneck and added a replay handoff when focus moved. [Capped results](tables/baseline-cap.md)
- OBSERVED · On Good, B finished all history at 197 ms versus 1,270 ms for A. Both recorded zero time over 250 ms behind. The uncapped case makes the strongest case for avoiding a restrictive blanket gate when capacity is available. [Uncapped results](tables/baseline-good.md)

## Where the mechanism matters

SOURCE · In Quinn, a write to a newly pending stream inserts the current rank. Changing the rank of an already pending stream leaves its heap entry in place. With fairness on, selection of that stream's next frame refreshes the key for the remainder. Higher-ranked traffic can keep the old key from receiving that turn. With fairness off, a partially served stream can also retain the next slot ahead of a newly pending higher-ranked stream. A separate queue puts Quinn DATAGRAM frames ahead of STREAM frames when they fit. [Source audit](tables/source-audit.md)

OBSERVED · On the shaped Quinn probe, 1,297 old-rank bytes preceded the promoted stream. With a third stream at an intermediate rank, all 6,000 of its bytes preceded the promotion too. In the 8 KiB admission probe, reversing blocked-writer registration reversed the first wake. When the bulk future was allowed to consume the newly available capacity first, urgent admitted after about 124 ms instead of 62 ms on the 50 ms RTT test link. These are controlled wake and repoll sequences. [Probe receipts](tables/probes.md)

OBSERVED · Quiche emitted the promoted stream in its first packet, including with the intermediate-rank guard. A full connection still returned `Done` for the urgent write. When feedback returned, the writable iterator offered urgent first. The 50 ms controlled feedback hold produced 50.08 ms to admission in the direct packet pump. This measures the hold and capacity transition. Quiche's live workload result is a separate experiment. [Probe receipts](tables/probes.md)

OBSERVED · In capped double-switch arm B, session 3 still had 6,981 new unsent bytes under key 80 at demotion. Session 1 had 398,579 under key 20 at promotion. Switch-to-current took 4.28 s for B, 2.05 s for E and 0.46 s for A. The catch-up snapshots for D and E showed idle entries with zero unsent bytes at this switch. Those writers admitted new data using application credit. Queue drops and the rank-40 stress stream also differed in their effects, so the multi-second gap cannot be assigned entirely to re-keying. On Phone, the two device actions arrived at the daemon together and the intermediate promotion was coalesced. The capped run is the direct stale-key witness. [Saturation results](tables/saturation.md)

## Scale and credit tuning

OBSERVED · At 32 and 64 sessions on Cap, B hit Quinn's 10,000,000 B retained window and recorded 101 and 241 rank ≥80 blocked polls. D peaked at 1,025 and 2,049 KiB of unacknowledged stream payload. E stayed at about 81 KiB with zero rank ≥80 blocked polls in both runs. At 64 sessions, E and A both recorded zero time more than 250 ms behind, while E's switch-to-current was 4.87 s versus A's 164 ms. A left 39 of 64 history streams without payload at 20 s and completed all history in 41 s. E had started all histories by 20 s and finished them in 121 s. The gates distribute delay differently. A's urgent pending polls are counted at its application class boundary, separately from Quinn's native rank counter. [32/64-session results](tables/scale.md)

OBSERVED · The 64 KiB per-stream / 32 KiB shared-background setting produced the fastest switch-to-current in both sweeps. On Cap it reached current in 197 ms versus A's 158 ms, with initial catch-up at 265 ms versus 130 ms. On Phone it reached current after the switch in 1.82 s versus A's 1.23 s, with initial catch-up at 8.01 s versus 1.09 s. Holding the shared budget at 64 KiB and growing the per-stream credit from 4 to 64 KiB cut switch-to-current from 13.29 to 2.00 s on Phone and from 1.59 s to 233 ms on Cap. Phone history throughput in that pair rose from 48 to 92 KiB/s. Wider background ceilings eventually hurt focus latency and live tails. Each sweep cell has one seed. [Capped sweep](tables/sweep-cap.md) · [Phone sweep](tables/sweep-phone.md)

OBSERVED · D came within 50 ms of A's switched live p99 on Good, inside that link's timing noise. D's gap was 122 ms on Cap and 582 ms on Phone. Its switch-to-current missed the Lead's one-RTT prediction on all three links. I opened the Lead's reading after the matrix was tabled and checked.

## What the daemon needs

- INFERRED · Keep native ordering for independent streams. Keep admission rules for a focused catch-up burst, genuinely reserved urgent headroom and a shared background ceiling. The shared limit should cover any background producer that can saturate the link, including a large visible-live burst. D and E bounded bulk only, so their aggregate unacknowledged bytes rose during the saturation burst.
- INFERRED · The interest manager should hold the device and connection epoch, latest view revision, focused and visible session IDs, active subscriptions, and each subscription's live, catch-up and history cursors and stream bindings. An admission ledger owned by the daemon should hold submitted and reported-applied offsets, per-stream credit, shared debt, and wake/cancellation state. Transport ACKs separately account for Quinn's retained window. A cursor report updates application debt and does not directly free Quinn's storage. The storage design can supply the eventual resume cursor independently of this policy.
- INFERRED · Give tokio-quiche a matched test using the same credit contract and a busy focus transition. Its official connection worker supplies Tokio I/O and callbacks around quiche's admission and scheduling APIs. Its immediate re-keying and priority-ordered writable API address the two transport limitations exposed by the probes. The application still decides what to subscribe to, how much to submit and what a finished catch-up means. Keep Quinn and A as the comparison targets while that work and the congestion-controller comparison finish.

INFERRED · A third arrangement is a fresh high-rank stream for each focus epoch, with its priority set before the first write. The isolated Quinn probe delivered that stream ahead of an already pending rank-40 stream. The device would bind the new stream to the session and revision, merge at a known applied cursor and drain or cancel an old lane. That avoids dependence on re-keying an already pending stream and still needs admission headroom. One long stream per priority class would bind unrelated sessions together in ordered delivery. Priorities per write would require a separate stream to get a separate native scheduling key. [Fresh-lane probe](tables/probes.md)

## Receipts and limits

OBSERVED · **76/76 cells passed** the synthetic live hash checks and exact logical bulk count and content checks. Sender, receiver and relay exited zero for every measured cell. All measured cells used one observation-binary digest. Two Cubic probe programs and their reruns exited zero. The instrumentation captured 91,702 observations of unacknowledged and retained stream bytes about 25 ms apart. Buffers in the scope of these observations include accepted unsent bytes. Packet headers, queued UDP packets and selectively ACKed payload are outside the unacknowledged-byte column. [Outstanding-byte timeline](tables/outstanding.csv) · [Method, arm code counts and build receipts](tables/method.md) · [Build hashes](tables/build.sha256)

OBSERVED · Each series passed spare-Mac timer preflight before workload launch. The per-run receipts show load from 6.4 to 127.2, worst one-second async p99 near 10 ms and a maximum near 51 ms. The copied Phone relay's ingress FIFO plus jitter produced 50–56 ms forward relay p99 lateness. Close live p99 differences and small switch-time differences are inconclusive. The seconds-scale catch-up differences are much larger than those timings. Two capped cells had 59 impossible wall-clock samples wholly before link return. Those samples are explicitly counted and excluded from timing, with full byte checks retained. [Timing receipts](tables/preflight/) · [Method](tables/method.md)

UNRESOLVED · Real reconnect detection, a browser or TUI showing verified state, durable cursor recovery, the other congestion controller, and the matched quiche workload are outside these measurements. Scale used Cap. The saturation and sweep cells have one seed each. Raw runs remain in the experiment's designated spare-Mac directory.
