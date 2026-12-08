# Congestion control and what the phone feels

**Verdict · INFERRED.** The controller can dominate stream order when bulk saturates a bad link. quiche BBR v2 earns the next phone integration test. Its history throughput and recovery after a rate cut are strong. Recovery varied across blackouts and reverse-traffic patterns, which keeps the release choice open.

**OBSERVED.** In the first phone series, Quinn Bbr with no cap gave 2.50 s live p99 and strict live priority gave 2.54 s. A bulk cap brought it to 521 ms. The size of the ordering effect depended on the controller. Within quiche that seed, moving uncapped BBR v2's live stream to strict priority changed p99 by 127 ms, versus the 100 ms gap between uncapped equal-rank Cubic and BBR v2. With the corrected release clock and a bulk cap, quiche BBR v2 finished 3 MB in 19.0 s versus quiche Cubic's 36.4 s, with 596 versus 527 ms live p99. [First batch and corrected rerun](tables/phone-corrected-receipt.json) · [Pacing controls](tables/pacing-receipt.json) · [Predictions](predictions.md).

## What it changes in the design

**INFERRED.** Use quiche BBR v2 for the next phone integration test. Set the ten-packet initial window, use the before-build pacing decision, and leave the maximum pacing rate unset. Use quiche Cubic with ten packets and HyStart++ as the recovery comparison, and Quinn Cubic as the library comparison. quiche's immediate reprioritization of pending streams is a second reason to test that library. Keep a daemon-controlled foreground reserve and connection-wide bulk budget with native stream priorities. A fixed 65% cap helped the phone tail and prevented the worse-phone BBR v2 run from finishing history by the cutoff. Keep that share tunable while evaluating stale delivery estimates, path changes and multiple machines. [Controller and setting source](tables/controllers.md).

**INFERRED.** A measured-rate cap and a congestion controller serve complementary roles. The cap decides how much bulk work enters QUIC. The controller selects how much enters the path and updates it after feedback. Even a well-paced sender can use the room needed for a live write if the app has already admitted a deep bulk backlog. Connection-wide budget and native ordering address that problem together.

**SOURCE.** Both libraries expose stream priorities for the send scheduler. Their built-in controllers consume connection-level ACK, delay, and loss observations. A stream's demand lane and the person's return are invisible to those controllers. Apply the hint at the application's admission boundary. On a confirmed path change, compare the libraries' supported path probes with ordinary recovery. A foreground transition alone is weak evidence that an existing connection's window should be reset.

**SOURCE.** quiche is one way to get BBR v2. The inspected s2n-quic tree exposes BBR v2 as a public controller provider, and the inspected TQUIC tree exposes BBR v3 and Copa. Comparing those candidates would require the same workload and an implementation on the intended device. [Pinned implementation sources](tables/controllers.md#other-rust-implementations).

**INFERRED.** Use quiche's default ten-packet initial window for the next comparison. For BBR v2, use the before-build release decision and leave the max pacing rate at its default. Check that the application actually drives that decision on both endpoints. Test a smaller cold/return burst and ACK cadence as independent changes. A new window setting applies at configuration or handshake in the pinned APIs. Quinn exposes negotiated ACK Frequency and quiche exposes its local advertised ACK delay. More frequent ACKs can improve tail recovery and consume reverse-path bandwidth and radio work. The pacing controls establish a large effect here. The window and ACK sweeps remain device tests. [Settings and source anchors](tables/controllers.md#settings-and-what-they-can-affect).

**UNRESOLVED.** Before choosing BBR v2 or shipping either settings profile, measure actual iOS and Android time to **paint** the first fresh text and continuous live p99, with a 3 MB history request, a focus switch, a screen-wake return, a 5 s interruption, a Wi-Fi → LTE/5G → Wi-Fi change, a separate competing upload/download, and two machines on one device. Record the first fresh update, sustained recovery, history completion, battery/radio bytes, and both competitors' useful rate. Include an idle restart trace, a controlled ACK-frequency sweep and the actual Android/iOS pacing path. Compare quiche Cubic and BBR v2 within one integration, with both admission settings, against Quinn Cubic. Treat mobile background scheduling and radio data costs as observations on those devices.

## First phone batch

**OBSERVED.** Values are p50 / p99 milliseconds from scheduled live generation to ordered receiver apply, followed by history completion in seconds from offer and sampled peak own downlink serialization delay. A history dash denotes a transfer still incomplete at the run cutoff. The BBR v2 row uses the corrected release clock. The initial driver remains visible in the pacing control below.

| Controller | Live alone p50 / p99 | Uncapped bulk p50 / p99 · history · queue | Native live priority, uncapped p99 | Capped bulk p50 / p99 · history · queue |
| --- | ---: | ---: | ---: | ---: |
| Quinn Cubic | 155 / 575 | 214 / 736 · 29.74 s · 217 ms | 682 | 222 / 627 · 31.93 s · 173 ms |
| Quinn NewReno | 160 / 643 | 256 / 831 · 49.41 s · 217 ms | 854 | 251 / 691 · 49.75 s · 172 ms |
| Quinn Bbr | 155 / 613 | 473 / 2,496 · 12.69 s · 250 ms | 2,543 | 171 / 521 · 17.94 s · 16 ms |
| quiche Cubic | 156 / 601 | 215 / 738 · 23.27 s · 242 ms | 713 | 205 / 527 · 36.40 s · 83 ms |
| quiche Reno | 158 / 612 | 231 / 710 · — · 74 ms | 847 | 262 / 793 · — · 45 ms |
| quiche BBR v2 | 160 / 601 | 204 / 838 · 13.55 s · 248 ms | 711 | 176 / 596 · 19.05 s · 130 ms |

**OBSERVED.** The uncapped Quinn Bbr example trades a 12.69 s history finish for 2.50 s live p99 and 7.30 MB offered to the downstream shaper, including 3.96 MB of repeated STREAM payload. The cap gives a 17.94 s history finish, 521 ms live p99, 3.43 MB offered and 0.128 MB of repeated payload. Strict priority alone had little effect in that cell. The 250 ms emulator queue peak also leaves most of the 2.50 s p99 to transport admission, recovery, and earlier missing bytes on the ordered live stream. The exact share of each is unresolved. [Per-run counters and queue samples](tables/phone-first-receipt.json).

**OBSERVED.** Seed 4105 produced 571 ms capped live p99 and a 20.55 s history finish for quiche BBR v2. quiche Cubic gave 603 ms and 2.74 of 3.00 MB by the 52 s history cutoff. The first seed's small capped-tail ranking reversed, while BBR v2's history advantage grew. Quinn Bbr also benefited from the cap in both seeds. Its live p99 went from 1,993 to 832 ms in the second seed, and strict priority alone gave 1,765 ms. [Phone repeat](tables/phone-repeat-receipt.json).

## The capped link without random loss

**OBSERVED.** With 1 MiB/s and a 256 KiB queue, all valid bulk cells had 25 ms live p50. Uncapped quiche BBR v2 held live p99 to 76 ms, with 64 ms peak sampled queue and a 3.80 s history finish. Uncapped quiche Cubic gave 276 ms p99, 250 ms peak queue and a 3.28 s history finish. Capping Cubic brought its p99 to 25 ms with a 4.56 s history finish. Capping BBR v2 moved those to 74 ms and 4.45 s. In this cell, a paced controller reduced the cost of uncapped bulk and a simple cap made loss-based controllers competitive on live latency. [Capped-link receipts](tables/cap-receipt.json).

**OBSERVED.** With 25 ms each way, 1% independent loss and no rate cap, all six controllers had 25 ms live-alone p50 and 100–102 ms p99. With uncapped history, Quinn Bbr finished in 0.91 s, quiche BBR v2 in 2.75 s, quiche Cubic in 4.77 s and Quinn Cubic in 10.30 s. Across all six, live p99 stayed between 81 and 101 ms. The clear difference here was history completion. [Good-link receipts](tables/good-receipt.json).

## Worse phone

**OBSERVED.** At 230 ms each way, 14% target burst loss and 128 KiB/s, the best case for quiche BBR v2 was uncapped history. It finished in 33.52 s with 605 ms live p50 and 1.368 s p99. quiche Cubic delivered 1.84 of 3.00 MB by the cutoff with 401 ms p50 and 2.675 s p99. quiche Reno had a similar live tail to BBR v2 and delivered 1.01 MB. Capping BBR v2 reduced sampled peak queue delay from 373 to 120 ms, while p99 moved from 1.368 to 1.410 s and history reached 2.62 MB by the cutoff.

| Worse phone · controller | Uncapped live p99 | Uncapped history | Capped live p99 | Capped history |
| --- | ---: | ---: | ---: | ---: |
| Quinn Cubic | 1,277 ms | 1.95 MB by cutoff | 2,484 ms | 1.53 MB by cutoff |
| Quinn NewReno | 2,430 ms | 1.10 MB by cutoff | 1,844 ms | 1.01 MB by cutoff |
| Quinn Bbr | 4,523 ms | 25.81 s | 1,766 ms | 35.88 s |
| quiche Cubic | 2,675 ms | 1.84 MB by cutoff | 1,471 ms | 1.45 MB by cutoff |
| quiche Reno | 1,301 ms | 1.01 MB by cutoff | 1,736 ms | 0.84 MB by cutoff |
| quiche BBR v2 | 1,368 ms | 33.52 s | 1,410 ms | 2.62 MB by cutoff |

**OBSERVED.** Both Bbr flavors finished the uncapped 3 MB transfer on this worse link. Quinn Bbr offered 7.14 MB of encrypted UDP and repeated 3.82 MB of STREAM payload. quiche BBR v2 offered 3.65 MB and repeated 0.39 MB. Quinn's history arrived 7.71 s sooner, with over three times the live p99. [Worse-phone receipts](tables/worse-receipt.json).

**OBSERVED.** The same worse link's five-second outage put quiche Cubic's first fresh application at 831 ms after link return and quiche BBR v2 at 1,946 ms. Their respective live p99 over the full production window were 1.60 s and 4.33 s. This reverses the uncapped bulk ranking and is why I would test a real return before selecting BBR v2. [Worse-phone receipts](tables/worse-receipt.json).

**OBSERVED.** Seed 4105 reduced the worse-link tail difference. With uncapped history, quiche BBR v2 delivered 2.84 of 3.00 MB by cutoff with 1.414 s live p99. Cubic delivered 1.40 MB with 1.438 s. After the five-second outage, the first fresh applications came at 2.62 and 2.68 s respectively, and both p99s were about 7.9 s. The BBR v2 history advantage persisted, while the outage ordering was sensitive to the run. [Worse-phone repeat](tables/worse-repeat-receipt.json).

## When the downlink rate drops tenfold

**OBSERVED.** On phone seed 4104, no controller held every live update within 350 ms for two seconds during the nine seconds at reduced rate. The queue's 64 KiB capacity can hold 2.5 s of traffic at the lower rate. quiche BBR v2 reached the two-second good-latency streak 1.58 s after normal bandwidth returned. Cubic reached it at 11.35 s while finishing the history 14.15 s sooner. The first fresh application after the bandwidth returned took 294 and 378 ms respectively, so a single fresh update would have understated the difference in sustained recovery.

| Phone rate step · controller | Live p99 during low rate | First post-restore application | Start of 2 s within 350 ms after restore |
| --- | ---: | ---: | ---: |
| Quinn Cubic | 8,179 ms | 766 ms | 10,126 ms |
| Quinn NewReno | 6,486 ms | 365 ms | 10,194 ms |
| Quinn Bbr | 9,798 ms | 1,313 ms | Censored |
| quiche Cubic | 4,745 ms | 378 ms | 11,353 ms |
| quiche Reno | 2,918 ms | 292 ms | Censored |
| quiche BBR v2 | 3,775 ms | 294 ms | 1,580 ms |

**OBSERVED.** With the capped link's 1 MiB/s → 0.1 MiB/s step and no random loss, quiche BBR v2 had 833 ms live p99 during the dip. quiche Cubic had 4,655 ms. The start of sustained recovery after restore was 38 ms with BBR v2 and 1,522 ms with Cubic, using the capped link's 150 ms bound. The three quiche step and live controls all passed their serial retries after clock-invalid first attempts. [Capped-link receipts](tables/cap-receipt.json) · [Serial retries](tables/cap-retry-receipt.json).

## The quiche send loop changes the answer

**OBSERVED.** I first scheduled quiche packets using its public `SendInfo.at` hint after construction. The official Tokio worker consults `get_next_release_time()` before it builds a gcongestion batch. Holding everything else fixed made this the largest measured effect on quiche BBR v2 in the phone cells. I changed subsequent comparisons to the before-build clock. The older rows remain in the receipts for reproduction. [Worker source](https://github.com/cloudflare/quiche/blob/499e8a28828880b43b9c1b4d4a8f9a85c5a98e39/tokio-quiche/src/quic/io/worker.rs#L609) · [Pacing series](tables/pacing-receipt.json).

**SOURCE.** In this pin gcongestion BBR v2 records the current time when the packet is built, then updates the pacer. The send call obtains its returned send hint after that update. Waiting after construction can include local pacing residence in the elapsed time used for the subsequent ACK sample. [Send hint](https://github.com/cloudflare/quiche/blob/499e8a28828880b43b9c1b4d4a8f9a85c5a98e39/quiche/src/lib.rs#L4136) · [Packet send and ACK timestamps](https://github.com/cloudflare/quiche/blob/499e8a28828880b43b9c1b4d4a8f9a85c5a98e39/quiche/src/recovery/gcongestion/recovery.rs#L735).

| quiche BBR v2, seed 4104 | Send hint after build | Release before build | Pacing off |
| --- | ---: | ---: | ---: |
| Phone live alone p99 | 1,595 ms | 622 ms | 604 ms |
| Phone live with uncapped history p99 | 4,211 ms | 799 ms | 861 ms |
| Phone history finish | 32.69 s | 13.78 s | 13.00 s |
| Worse-phone live alone p99 | 424/1,000 updates censored | 1,014 ms | 954 ms |
| Worse-phone live with uncapped history p99 | timer rejected | 1,391 ms | 1,328 ms |
| Worse-phone history finish | timer rejected | 37.18 s | 28.28 s |

**OBSERVED.** Changing only Quinn Bbr's initial window from 240,000 to 12,000 B lowered repeat STREAM payload from 3.74 to 3.40 MB on the phone link and from 3.70 to 3.28 MB on the worse link. Phone live p99 stayed near 2.4 s (2,420 → 2,462 ms) and worse-phone p99 rose (4,637 → 5,408 ms). Both queue peaks stayed at their profile's FIFO ceiling. The ten-second blackout control returned at 9.15 s with the small window versus 9.88 s with the default. Both smoothed RTTs rose to 1.299 s. A smaller startup flight lowered bytes offered and left the late-ACK recovery behavior present. [Hypothesis](tables/initial-window-plan.md) · [Timer-valid window controls](tables/window-receipt.json) · [Injected-clock window controls](tables/virtual-window-control.jsonl).

## Why the outage stalled

**OBSERVED.** With the transport Sol's exact 1 ms Quinn protocol-clock schedule, the late-ACK Bbr case returns after 9,847 ms following the **10 s** blackout. The reverse-off control returns after 953 ms and the 138-byte datagram control after 25 ms. Smoothed RTT rises from 50 to 1,296 ms only in the long late-ACK Bbr case among those three. Changing the blackout to 5 s returns in 25 ms with Bbr in this exact timing phase. Cubic and NewReno also can stall, and their tested phase and RTT signature differ.

| Injected protocol clock · ms from return to first datagram | Large, reverse traffic | Large, reverse off | Small, reverse traffic | 5 s blackout, large |
| --- | ---: | ---: | ---: | ---: |
| Quinn Cubic | 15,260 | 9,542 | 157 | 5,820 |
| Quinn NewReno | 15,260 | 9,542 | 157 | 5,820 |
| Quinn Bbr | 9,847 | 953 | 25 | 25 |

**SOURCE.** Quinn feeds a newly acknowledged largest packet's elapsed time into the path RTT estimate, clamps the encoded ACK delay, resets PTO backoff after qualifying ACKs and rearms the loss timer. The PTO base includes smoothed RTT and RTT variance. A late ACK can therefore push the next probe out even with PTO backoff reset. The selected controller changes bytes in flight and whether a normal data packet can get through before that probe. Both quiche recovery engines also use a new largest acknowledged ack-eliciting packet for an RTT sample, with a similar PTO base. quiche BBR v2 switches to a different recovery engine from the quiche loss-based controllers. [Original trace and controls](../sol-transport/FINDINGS.md) · [Quinn injected-clock receipts](tables/quinn-virtual-probe.jsonl) · [Recovery source](tables/controllers.md).

**OBSERVED.** The spare Mac reproduced Quinn Bbr's long delay. Smoothed RTT reached 1,304 ms just after return in the large-datagram ten-second case with reverse traffic. Each quiche rerun stayed around 50 ms in that half-second window. quiche BBR v2 returned in 42 ms when reverse traffic was enabled and 9.55 s when it was disabled. That is a different failure mode from Quinn Bbr's late-ACK inflation. quiche Cubic and Reno both returned in 32 ms after the five-second schedule. They still stalled for seconds with the ten-second schedule. The earlier six quiche large-datagram ten-second runs exceeded the 20 ms ticker-max gate and are excluded. The corrected reruns passed. [All spare-Mac probe receipts](tables/outage-all-receipt.json).

| Spare-Mac clock · ms from link return to first datagram | 10 s, large, reverse on | 10 s, large, reverse off | 10 s, small, reverse on | 5 s, large, reverse on |
| --- | ---: | ---: | ---: | ---: |
| Quinn Cubic | 15,335 | 9,554 | 165 | 5,849 |
| Quinn NewReno | 15,318 | 9,554 | 165 | 5,873 |
| Quinn Bbr | 9,912 | 960 | 26 | 26 |
| quiche Cubic | 3,920 | 9,481 | 158 | 32 |
| quiche Reno | 3,870 | 9,431 | 158 | 32 |
| quiche BBR v2 | 42 | 9,549 | 684 | 102 |

**INFERRED.** The original long Quinn Bbr stall is a loss-recovery-timer effect triggered by the delayed ACK in a filled flight. Changing congestion controllers changes the flight and the phase at which a probe is possible. Changing libraries also changes ACK and recovery behavior. The paired quiche controls establish that the reported late-ACK signature did not recur on this schedule. They leave a production phone's exact ACK history and behavior after radio sleep open.

**OBSERVED.** The ordinary-phone five-second outage exposed a different tradeoff in seed 4105. BBR v2 applied its first fresh text 1.33 s after return compared with 2.33 s for Cubic. Its sustained ≤350 ms streak began later, at 10.62 s versus 9.77 s, and full-window live p99 was 6.48 s versus 2.15 s. BBR v2 finished history in 19.17 s. Cubic delivered 2.85 MB by cutoff. A first-fresh metric alone favours a different arm than sustained live latency in this cell. [Phone repeat](tables/phone-repeat-receipt.json) · [Serial BBR v2 redo](tables/summaries.json).

## What a controller cannot fix

**OBSERVED.** In deep-X our connection carries live text alone. With a competing Cubic sender, all six valid repeat runs had about 8 s of FIFO debt, 5.32–5.99 s median live delay and 8.02–9.60 s p99. Changing our controller did not clear that queue. The other flow took 254–255 KiB/s of the 256 KiB/s delivered wire rate during the floor interval. Our low-demand foreground received 1.3–2.0 KiB/s. [Deep queue and wire-throughput receipts](tables/deep-wire-receipt.json).

| Deep-X competitor | Foreground p99 across six controllers, repeat | Peak FIFO delay | Competitor delivered wire rate |
| --- | ---: | ---: | ---: |
| Quinn Cubic | 8.02–9.60 s | 7.99–8.00 s | 254–255 KiB/s |
| Quinn Bbr | 803–808 ms | 783–788 ms | 250–251 KiB/s |

**OBSERVED.** The Bbr competitor also produced the full-queue regime in the first batch. Four valid Bbr-competitor rows had 8.02–10.23 s live p99, and the repeat's six rows had 803–808 ms with the same relay seed. The matching quiche BBR v2 foreground moved from 9.25 s to 807 ms while the queue moved from 8.00 to 0.78 s. The two batches had different host loads and Bbr's ProbeBW initial phase can vary. This comparison does not isolate why the competing sender occupied a different amount of the queue. Five earlier clock-invalid rows are retained and excluded from timing. [Deep-X repeat and rejection receipts](tables/deep-wire-receipt.json).

**INFERRED.** A packet waits behind bytes the phone's bottleneck already queued for someone else. At 256 KiB/s, 2 MiB of FIFO capacity is eight seconds. A better controller can spend fewer bytes on our side and may get a different share over time. The existing queue requires the bottleneck to drain, drop, or classify those bytes. A device-wide bulk budget can coordinate two of our machines. It cannot schedule another app's queue.

## Two connections on the phone link

**OBSERVED.** With two equally backlogged connections through the 64 KiB phone FIFO, quiche BBR v2 delivered both histories in 28.1–32.0 s and both live p99s below 900 ms. Quinn Bbr finished the histories faster, in 21.7–25.0 s, with live p99 of 6.07 and 14.12 s. Both controllers had an early-window useful-throughput Jain index close to 1. Fair shares alone leave the person's live latency unanswered. [Phone event receipts](tables/phone-events-receipt.json).

| Two phone connections · controller | Live p99 A / B | History finish A / B | Early useful traffic A / B |
| --- | ---: | ---: | ---: |
| Quinn Cubic | 852 / 740 ms | 40.22 / 46.29 s | 80 / 87 KiB/s |
| Quinn NewReno | 753 / 1,385 ms | both censored | 78 / 48 KiB/s |
| Quinn Bbr | 6,068 / 14,118 ms | 21.75 / 24.96 s | 26 / 28 KiB/s |
| quiche Cubic | 1,020 / 670 ms | censored / 25.69 s | 83 / 113 KiB/s |
| quiche Reno | 1,039 / 876 ms | both censored | 93 / 56 KiB/s |
| quiche BBR v2 | 824 / 884 ms | 31.95 / 28.05 s | 105 / 95 KiB/s |

**OBSERVED.** On the same phone FIFO with external Quinn Bbr bulk, the foreground p99 cohort during interference was 1.68 s for quiche BBR v2, 31.41 s for quiche Cubic and 36.50 s for quiche Reno, all on the same relay seed. The wire-count retest gave 2.17, 31.13 and 32.60 s respectively. The foreground wire rates were 5.08, 2.52 and 1.73 KiB/s. The competitor received around 250–253 KiB/s in each case. All three used a roughly 250 ms peak FIFO. Ordered-stream recovery after drops contributes to the much longer application tails. [Phone event receipts](tables/phone-events-receipt.json) · [Wire-count retest](tables/phone-wire-receipt.json).

**OBSERVED.** In the early shared window of the two-machine phone wire retest, quiche BBR v2 delivered 111 and 107 KiB/s of encrypted UDP while useful history progressed at 102 and 99 KiB/s. Quinn Bbr delivered 138 and 99 KiB/s of encrypted UDP while useful history progressed at 29 and 28 KiB/s. Similar useful shares can hide a large difference in useful delivery and tail delay. [Wire-count retest](tables/phone-wire-receipt.json).

**OBSERVED.** On the worse phone profile, quiche BBR v2 produced two live p99s of 1.50 and 1.93 s, with wire Jain 1.000 to three decimals and both histories still incomplete at the cutoff. Quinn Bbr completed both histories in 49.7–49.8 s with wire Jain 0.999 and live p99s of 11.27 and 17.67 s. With a rate cut on the worse profile, BBR v2 lowered low-rate live p99 versus quiche Cubic (5.19 versus 6.82 s) and the receiver applied its first fresh post-restore update later (984 versus 545 ms). Neither reached the two-second 510 ms streak on that worse run. [Worse phone wire and event receipts](tables/worse-events-receipt.json).

## Scope and receipts

**OBSERVED.** The measured phone batch completed all 30 cells. Its three timer preflights had p99 74–127 µs and maxima 653–672 µs. The worst measured run had 576 µs ticker p99 and 727 µs relay p99 across the series. One-minute load started at 113.92 and ended at 69.66, so the host was busy despite the tight measured wakeups.

**OBSERVED.** The primary grid is complete at 192 timer-valid cells across six controllers, four links and eight workloads. Across 21 measured series, 346 of 376 attempts passed the timer gate, including the repeat, outage, pacing, window and wire-count controls. The primary CSV favours measured wire counters where valid rows are duplicated. The full CSV and per-run JSON keep the earlier pacing variant, repeats, per-flow queue series and excluded timing rows. Raw runs are on the spare Mac at `/private/tmp/claude-experiments-2026-12-04/sol-congestion/out/`, with exact series names in the clock receipts. [Primary grid](tables/matrix-primary.csv) · [Coverage](tables/coverage.json) · [All runs](tables/matrix.csv) · [Per-run evidence](tables/summaries.json) · [Preflight and run clock receipts](tables/timing.md).

**OBSERVED.** The Rust shaper checks passed 2/2, covering a packet already in service across the rate cut and two flows sharing one tail-drop budget. The scratch crate's formatting check and Clippy passed, along with the receipt tools' TypeScript, lint and format checks. The protocol measurements apply to the named synthetic harness and the documented censor time. [Shaper tests](tables/relay-tests-final.log) · [Rust lint](tables/clippy-all-targets.log) · [Methods and cutoff rules](tables/method.md) · [Driver and build pin](code/README.md).

**OBSERVED.** The 🦁 Lead's handback was delivered. The local scratch crate's rebuildable target directory was cleaned after checking for consumers. Cargo reported 838.7 MiB of removed build output. The signed benchmark executables and raw run files remain on the spare Mac. [Delivery receipt](tables/lead-handback-status.json) · [Local cleanup receipt](tables/cleanup-result.log).
