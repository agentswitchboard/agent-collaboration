# Which controller brings live text back after an outage?

**INFERRED · Split verdict.** quiche BBR v2 has the lower median time to first fresh text at all four outage lengths. quiche Cubic reaches sustained live text sooner at the median after 2, 5 and 10 s, and BBR v2 leads after 30 s. The slow cases have several repeatable causes. For the ordinary-phone five-second case with history and device traffic, defer the old history transfer on return if sustained freshness comes first. That brought both quiche controllers to about 2.9 s in the controlled trial. [Predictions](predictions.md) · [Method](METHOD.md).

**OBSERVED.** All 51,200 stock trials completed, with 3,200 trials per row. Each metric shows median / p90 / slowest observed / number censored at 30 s after restoration. Times are milliseconds. A dash is a percentile beyond the observation cutoff. The worst column uses the slowest observed success. Each row pools both links, both history states, both reverse-traffic states, 20 cut phases and 20 seeds. Sustained means the first application in an 80-record streak with every record within its profile's latency bound.

| Controller | Outage | Trials | First fresh ms | Sustained ms |
| --- | ---: | ---: | ---: | ---: |
 | quinn-cubic | 2 s | 3200 | 866 / 1924 / 10304 / 0 | 5014 / 23184 / 28055 / 244 | 
 | quinn-cubic | 5 s | 3200 | 1204 / 5989 / 22539 / 0 | 6308 / 26383 / 28066 / 284 | 
 | quinn-cubic | 10 s | 3200 | 2049 / 10730 / 28095 / 12 | 8143 / — / 28166 / 390 | 
 | quinn-cubic | 30 s | 3200 | 13059 / 26435 / 29957 / 118 | — / — / 28142 / 1698 | 
 | quinn-bbr | 2 s | 3200 | 480 / 831 / 4337 / 0 | 10250 / — / 28186 / 712 | 
 | quinn-bbr | 5 s | 3200 | 639 / 1234 / 6912 / 0 | 11181 / — / 28263 / 589 | 
 | quinn-bbr | 10 s | 3200 | 748 / 9688 / 23275 / 6 | 11493 / — / 28256 / 601 | 
 | quinn-bbr | 30 s | 3200 | 1045 / — / 29989 / 644 | 14832 / — / 27708 / 1478 | 
 | quiche-cubic | 2 s | 3200 | 791 / 1594 / 6764 / 0 | 5498 / — / 28015 / 506 | 
 | quiche-cubic | 5 s | 3200 | 866 / 3042 / 16883 / 0 | 6100 / — / 28231 / 507 | 
 | quiche-cubic | 10 s | 3200 | 1037 / 4259 / 24709 / 4 | 7061 / — / 28264 / 535 | 
 | quiche-cubic | 30 s | 3200 | 3402 / 22735 / 29913 / 15 | 16026 / — / 28279 / 1078 | 
 | quiche-bbr2 | 2 s | 3200 | 741 / 1739 / 5922 / 0 | 7382 / — / 28118 / 366 | 
 | quiche-bbr2 | 5 s | 3200 | 766 / 2409 / 12299 / 0 | 7528 / — / 28172 / 365 | 
 | quiche-bbr2 | 10 s | 3200 | 937 / 3679 / 23974 / 0 | 8116 / — / 28240 / 369 | 
 | quiche-bbr2 | 30 s | 3200 | 1316 / 13515 / 29366 / 11 | 10508 / — / 28271 / 647 | 

**OBSERVED.** The ordinary-phone five-second capped-history run with device traffic captures the mixed result. BBR v2 applied fresh text at a 645 ms median, versus 1,600 ms for quiche Cubic, and entered a sustained streak at 14.22 s, versus 6.81 s. With device traffic off, BBR v2's medians were 2.15 s first and 12.46 s sustained, versus Cubic's 1.88 s and 5.75 s. The earlier whole-window live p99, the datagram probe and these two receiver metrics answer different questions. [Stratified receipts](tables/conditions.tsv).

**OBSERVED.** Across 12,800 matched quiche comparisons BBR v2 was faster first in 6,412 trials, slower in 5,381 and tied in 1,007. For sustained recovery, BBR v2 recovered in 1,653 cases where Cubic missed the cutoff, while Cubic did so in 774. Across all four controllers, Quinn Bbr led the first-text median at every length and missed first text in 644 of 3,200 trials after a 30 s blackout. The sustained median leaders were Quinn Cubic at 2 s, quiche Cubic at 5 and 10 s, and quiche BBR v2 at 30 s. [Aggregate](tables/aggregate.json).

## What the sender was waiting for

- **OBSERVED · Quinn Cubic.** In a 30 s phone cut with capped history and no device traffic, the full flight held new data until the next probe at 29.1 s and fresh text appeared at 29.96 s.
- **OBSERVED · Quinn Bbr.** On a 10 s worse-phone cut with capped history and device traffic, an ACK for a packet sent before the cut raised the RTT estimate from 0.50 to 1.77 s, and the full window waited until an 11.4 s probe.
- **OBSERVED · quiche Cubic.** In a 30 s phone cut with capped history and no device traffic, the window stayed occupied and the next timed probe left 29.4 s after return.
- **OBSERVED · quiche BBR v2.** After a 30 s worse-phone cut with capped history and no device traffic, a full window could wait 25.0 s for a probe, while in another cut an ACK for pre-cut data drove its RTT estimate from 0.50 to 4.63 s.

**OBSERVED.** For quiche BBR v2, 759 slow-decile trials came from the fade half and 525 from the RTT half, out of equal numbers exposed. The two families use different warm cut windows. In its within-cell slow decile, 304 cases matched the return loss deadline plus an occupied window, 174 had a pre-cut ACK plus an RTT rise, and 540 sent a packet at least two nominal RTTs before the first fresh text. Phase 18 held the largest count, 89 out of 640 trials at that phase, and accounted for 89 of 1,284 slow cases. The sender state and the controls give more information about the wait than a phase ordinal alone. [Sender states and phase counts](tables/aggregate.json) · [Classifier](analyze.mts).

## Fixes

- **OBSERVED · A backed-off probe on a silent device.** Three device-side PING requests at return and at the next two nominal RTTs reduced first-fresh p90 for quiche BBR v2 from 5.72 to 1.05 s and for quiche Cubic from 9.21 to 1.04 s. Quinn Cubic moved from 14.64 to 4.44 s, with first-update misses rising from 32 to 86. Quinn Bbr moved in the other direction, from 14.86 to 29.41 s and from 26 to 579 misses. This supports a quiche return probe when the device has no ordinary traffic. [Probe trials](tables/phone-probe/cells.tsv) · [Paired effects](tables/aggregate.json).
- **OBSERVED · A long wait after a packet already left.** In the stock slow-after-wire cohort, a new live stream for post-return text moved first-fresh median from 2.09 s to 182 ms for Quinn Cubic, 1.32 s to 187 ms for Quinn Bbr, 1.36 s to 238 ms for quiche Cubic and 1.33 s to 258 ms for quiche BBR v2. Sustained medians changed much less. Use this as a current-state or preview mechanism with an independent history reconciliation path. [Fresh-stream trials](tables/fresh-stream/cells.tsv) · [Paired effects](tables/aggregate.json).
- **OBSERVED · Live stays slow after fresh text appears.** Holding only new bulk for two seconds moved BBR v2's sustained median from 14.22 to 15.25 s in the five-second capped phone cell. Resetting the old history stream at return and deferring history for the observation instead moved BBR v2 from 14.22 to 2.87 s and Cubic from 6.81 to 2.83 s. First-fresh medians changed by 13 and 9 ms. The application gives up that in-progress history transfer in this control. Resuming it from a durable cursor is the follow-up. [Hold-new-bulk trials](tables/hold-bulk/cells.tsv) · [Defer-history trials](tables/defer-history/cells.tsv).
- **OBSERVED · An ACK from before the cut.** The four late-ACK cells were rerun with Quinn requesting immediate ACK cadence and quiche advertising a 1 ms maximum ACK delay. In the stock-defined late-ACK cohorts, median first fresh moved from 6.26 to 5.22 s for Quinn Cubic, 21.94 to 18.96 s for quiche Cubic, and 3.51 to 2.99 s for quiche BBR v2. Quinn Bbr moved from 11.38 to 11.82 s in that cohort. Across its full cell, Quinn Bbr's median moved from 1.65 to 11.84 s, and RTT-inflation cases rose from 286 to 345 of 400. Older ACKs still inflated RTT under both libraries' settings. The settings apply from connection setup, with the address unchanged. [ACK-setting trials](tables/quick-ack/cells.tsv) · [Paired effects](tables/aggregate.json).

## Clock and coverage receipts

**OBSERVED.** All 181,600 accepted trials completed with zero fixture errors, including 51,200 stock trials and 1,600 matched ACK-setting trials. The borrowed quiche clock still had one wall-clock ACK-delay call, which changed a BBR v2 long-outage receipt by about a second under a host scheduler yield. I corrected that call, used fixed-size synthetic RSA handshakes, and disabled Quinn TLS resumption after a batch-versus-single check exposed ticket state leaking from one trial to the next. The correction passed eight clock/yield pairs, three full 400-trial replays and 128,800 application-intervention pairs with identical sender states at cut and at return before treatment. The earlier batch is in a separate pilot folder. [Clock receipt](tables/determinism.log) · [Batch isolation](tables/isolation.log) · [Paired recovery boundary](tables/paired-boundary-check.log) · [Completed baseline cells](tables/stock/cells.tsv).

## Rerun three cells

**OBSERVED.** From the repository root, each of these final signed-binary commands reran 400 trials and matched the corresponding stock batch byte-for-byte. The wall runtimes were 4.58 s, 1.73 s and 7.87 s respectively. [Rerun receipt](tables/rerun-check.log).

```sh
sweep=tmp/2026-12-04-experiments/sol-congestion/round2/code/target/release/outage-recovery-sweep
"$sweep" quiche-bbr2 phone 5000 capped on stock
"$sweep" quiche-cubic phone 5000 capped on stock
"$sweep" quinn-bbr worse 10000 capped on stock
```
