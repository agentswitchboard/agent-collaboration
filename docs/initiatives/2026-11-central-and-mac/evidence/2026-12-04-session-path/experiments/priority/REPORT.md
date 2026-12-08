# Priority on reconnect: the helper's report

Run on 4 December by helper exp-priority (Opus). Saved by the Lead as received. The Lead's own recomputation from the raw logs is in LEAD-CHECK.md.

Priority-on-reconnect experiment is complete: every planned cell ran 5 of 5 times, all treatments plus the cold start, with nothing dropped from the brief. The full report follows; it is also my final message. Tables, per-run JSON and code are in /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/priority/ (NOTES-predictions.md was written before the first measured run; data/table-main.md, data/table-controls.md, data/f-live-by-phase.txt).

# What ran
Harness: a copy of carriage/code (quinn 0.11.12, userland relay) in /private/tmp/claude-501/research-2026-12-04/exp-priority/code. The new module is src/prio.rs (psend/precv). The relay gained a first-packet file and per-second byte counts.
- Build: `CC=/usr/bin/clang AR=/usr/bin/ar CARGO_TARGET_DIR=../target cargo build --release`
- Reconnect: `python3 run_prio.py main --reps 5 --conc 14 --scenario reconnect --port-base 47000` (155 runs, load 5.5..17.3)
- Controls in this harness (same live text and outage, no catch-up, no history): `python3 run_prio.py alone --reps 5 --conc 10 --scenario reconnect --treats ALONE-S,ALONE-DG,SCHED+DG --port-base 58000` (50 runs)
- Cold start: `python3 run_prio.py main --reps 5 --conc 10 --scenario cold --port-base 53000` (185 runs, load 7.7..32.7)
- Analysis: `python3 analyze_prio.py ../out/main` and `../out/alone`
- Each group is one link and one repeat, with every treatment launched together on the same relay seed. Load was recorded at the start and end of every run. Every relay, sender and receiver was stopped afterwards; I checked that none were left.
- A first cold-start batch was aborted and set aside. An outside build pushed load to 44, and the relay's own lateness reached a p99 of 55 ms and a worst of 435 ms. The queue waited for load below 12 before re-running.
- Relay lateness in the kept series: p99 median 7.5 ms on reconnect and 3.6 ms on cold, worst 55 ms in both. That jitter matters for the tens-of-ms tail figures on L-good and L-cap.

Setup choices I made (all written down before the runs):
- **Link return (T_r).** The sender learns T_r from the relay's first-packet time. This is an oracle; a real sender learns it from a resume request.
- **Live text across the outage.** Live text runs before the outage, pauses during the 5 s blackout and resumes at T_r. The packets lost at blackout start leave the real loss-recovery backoff in place for every treatment.
- **Current.** Catch-up fully arrived, and no live piece more than 250 ms late.
- **PRIO ranks.** F live and catch-up 2, background catch-up and background live 1, every history 0.
- **SCHED gate.**
  - A single writer task keeps quinn's buffer shallow with `set_send_window`: W = max(48 KB, k × R × min_rtt) + 16 KB. Live always keeps 8 KB of headroom.
  - R is the cap where there is one (k = 1). On L-good, R is the rate the receiver reports every 50 ms (k = 2).
  - A low-class write is cancelled when anything new arrives; quinn's `write` is cancel-safe (send_stream.rs:58).
  - A paced class with no tokens counts as "nothing waiting".
  - quinn priorities are all 0 under SCHED.
- **STATUS.** A history already started for a viewed session finishes in the background.

Early switch: in every run, at 3 s B3 had already caught up on L-good and L-cap, and on L-phone in 3 of 5. So I added SWITCHE, an early switch to B3 at 150 / 250 / 1200 ms (L-good / L-cap / L-phone), while background catch-up was still in progress.

# Control results
- EQUAL, BBR, reconnect, time for F to be current: L-good 194 ms, L-cap 1,227 ms, L-phone 15,348 ms.
- In-harness no-contention controls for F live (median / p99 / worst, ms):

| link | ALONE-S (stream) | ALONE-DG (datagrams) |
|---|---|---|
| L-phone | 341 / 825 / 1195 | 176 / 208 / 512 |
| L-cap | 25 / 26 / 75 | 25 / 26 / 47 |
| L-good | 25 / 82 / 140 | 25 / 44 / 64 |

ALONE-DG on L-phone matches the brief's 175 / 204.

# Results: reconnect, BBR unless marked
Times in ms from the link returning. Ranges are median (min..max) over 5 runs. F live is pooled over runs, for pieces produced in the first 20 s after the link returned; for STATUS, up to 1 s before the switch. Stalled = median per run of the time any piece was more than 250 ms late; when the median delay itself is above 250 ms, this is close to the whole 20 s.

## L-good (RTT 50 ms, 1% loss, no cap)
| treatment | F catch-up | F current | F live med/p99/worst | stalled | last bg current | bg live med/p99 | F history | all history | switch→current | MB after T_r |
|---|---|---|---|---|---|---|---|---|---|---|
| EQUAL | 194 (104..407) | 194 | 25/81/140 | 0 | 211 | 25/78 | 260 | 260 | - | 4.15 |
| PRIO | 98 (43..106) | 98 | 25/81/150 | 0 | 182 | 25/78 | 234 | 258 | - | 4.16 |
| SCHED | 129 (86..180) | 129 | 25/82/140 | 0 | 427 | 25/79 | 1182 | 1182 | - | 4.12 |
| SCHED+DG | 145 (84..189) | 145 | 25/44/90 | 0 | 440 | 25/80 | 1175 | 1193 | - | 4.29 |
| STATUS | 131 (127..176) | 131 | 25/44/65 | 0 | - | - | 10315 | 12341 | B1: 78 (77..130) | 1.60 (first 10 s: 0.58 vs 4.00) |
| SWITCH 3 s, leave / reset | 95 / 103 | same | 25/80/139, 25/80/140 | 0 | 435 / 443 | | 1146 / 1193 | same | 0 / 0 (B3 already current) | 4.29 / 4.29 |
| SWITCHE 150 ms, leave / reset | 87 / 92 | same | 25/81/141, 25/82/158 | 0 | 454 / 432 | | 672 / 636 | 1155 / 1157 | 131 (77..193) / 89 (56..155) | 4.29 / 4.34 |

## L-cap (RTT 50 ms, 1 MiB/s, 250 ms queue)
| treatment | F catch-up | F current | F live med/p99/worst | stalled | last bg current | bg live med/p99 | F history | all history | switch→current | MB after T_r |
|---|---|---|---|---|---|---|---|---|---|---|
| EQUAL | 1227 (1127..3603) | 1227 (1127..3629) | 25/2543/3008 | 2017 (136..3070) | 1338 | 25/2266 | 3692 | 3704 | - | 5.32 (4.06..9.50) |
| PRIO | 126 (125..136) | 136 (126..336) | 25/965/1233 | 2708 (36..2981) | 763 | 25/808 | 3643 | 3643 | - | 7.54 (4.06..9.15) |
| SCHED | 127 (126..149) | 127 | 25/38/107 | 0 | 630 | 25/39 | 2530 | 3649 | - | 4.12 |
| SCHED+DG | 128 (126..154) | 128 | 25/37/98 | 0 | 634 | 25/38 | 2537 | 3681 | - | 4.28 |
| STATUS | 126 | 126 | 25/40/92 | 0 | - | - | 2018 | 12033 | B1: 140 (139..141) | 1.58 (first 10 s: 0.84 vs 4.00) |
| SWITCH 3 s, leave / reset | 127 / 127 | same | 25/36/92, 25/36/94 | 0 | 635 / 634 | | 2535 / 2534 | 3679 / 4046 | 0 / 0 (B3 already current) | 4.28 / 4.66 |
| SWITCHE 250 ms, leave / reset | 127 / 128 | same | 25/38/132, 25/42/138 | 0 | 633 / 759 | | 1324 / 1455 | 3675 / 3809 | 133 (132..133) / 194 (188..200) | 4.28 / 4.33 |

## L-phone (RTT 300 ±30 ms, ~5% bursty loss, 256 KiB/s, 64 KB queue)
| treatment | F catch-up | F current | F live med/p99/worst | stalled | last bg current | bg live med/p99 | F history | all history | switch→current | MB after T_r |
|---|---|---|---|---|---|---|---|---|---|---|
| EQUAL | 7321 (6876..9935) | 15348 (14786..16013) | 2091/6508/7014 | 19085 | 15186 | 2133/5863 | 15061 | 15095 | - | 13.53 (12.87..14.19) |
| PRIO | 989 (975..1251) | 15217 (1028..15551) | 1424/3079/3312 | 18279 | 15302 | 1006/3425 | 15227 | 15227 | - | 11.49 (9.51..14.20) |
| SCHED | 871 (837..915) | 915 (837..1138) | 443/964/1184 | 16297 | 4082 | 321/878 | 19058 | 23435 | - | 4.30 |
| SCHED+DG | 867 (731..1196) | 867 | 199/418/686 | 3860 | 3818 | 323/906 | 19887 | 24746 | - | 4.53 |
| STATUS | 843 (749..1184) | 843 | 178/379/571 | 239 | - | - | 8457 | 18459 | B1: 976 (855..1139) | 1.67 (first 10 s: 0.88 vs 1.96) |
| SWITCH 3 s, leave / reset | 840 / 845 | same | 434/1012/1285, 435/984/1330 | 15236 / 15109 | 3979 / 4360 | | 8238 / 9066 | 24244 / 24515 | 33 (0..466) / 460 (0..711) | 4.51 / 4.52 |
| SWITCHE 1.2 s, leave / reset | 883 / 839 | same | 455/980/1187, 457/1063/1323 | 16377 / 16520 | 4082 / 4463 | | 8425 / 8306 | 24851 / 23713 | 896 (602..1197) / 908 (709..1457) | 4.51 / 4.50 |
| EQUAL, Cubic | 26045 (10397..28795) | 26045 | 482/5877/6258 | 17418 | 26051 | 423/2760 | 56262 | 56262 | - | 3.96 |
| SCHED, Cubic | 5818 (4969..11476) | 5818 | 296/2658/3380 | 12842 | 15074 | 301/4576 | 35480 | 55504 | - | 3.98 |
| SCHED+DG, Cubic | 5523 (5191..7895) | 5523 | 224/980/1376 | 7592 | 18291 | | 38272 | 60097 | - | 4.12 |
| STATUS, Cubic | 6094 (4323..9247) | 6094 | 241/892/1231 | 4464 | - | | 21039 | 25924 | B1: 6189 (3696..6317) | 1.49 |

- SCHED+DG, Cubic, re-run in the control series: 223/3212/4204.
- After a switch, F's live text is background and travels on a stream. That is why SWITCH's F live figures look like SCHED's.

Background catch-up phase on L-phone: F live delay while the background catch-up was still arriving, and after it, median / p99 in ms:

| treatment | while background catch-up arriving | after |
|---|---|---|
| SCHED+DG | 200 / 487 | 199 / 414 |
| SCHED | 419 / 975 | 450 / 960 |
| PRIO | 1850 / 3213 | 1033 / 2579 |
| EQUAL | 3125 / 6683 | 667 / 3406 |

## Cold start (BBR), same measures (full table: data/table-main.md)
| treatment | F current, L-cap | F current, L-phone | F live med/p99, L-phone |
|---|---|---|---|
| EQUAL | 3574 (1035..3581) | 15417 | 1994/5129 |
| PRIO | 125 | 15023 | 1440/2849 |
| SCHED | 127 | 1518 | 467/1009 |
| SCHED+DG | 128 | 920 | 202/417 |
| STATUS | 126 | 878 | 179/417 |

Other cold-start results:
- On L-good, F was current between 99 and 138 ms in every treatment.
- Switching to B1 in STATUS took 131 ms on L-good, 137 ms on L-cap and 856 ms on L-phone.
- SWITCHE on L-cap: leave 136 ms, reset 136 ms. On L-phone: leave 891 ms, reset 938 ms.
- Cubic on L-phone: F current in 1.6 s for SCHED, SCHED+DG and STATUS, against 5.5 to 6.1 s on reconnect.

## Byte check
Every byte arrived exactly once where it was meant to in 5 of 5 runs of every cell, reconnect and cold. Each catch-up and history arrived exactly once at the right length, with every byte checked against its session, kind and offset. Live text was compared against its hash.
- The reset variants were the planned exceptions. The reset stream's partial bytes arrived and were discarded, and a full new copy completed once. The partial bytes are counted in MB after T_r: +0.38 MB on L-cap at 3 s, where a 365 KB history was reset.
- ALONE cells show 0 of 5 by construction, because they have no bulk data.

# Predictions
1. **Held on L-cap; inside the spread on L-good.** On L-cap, EQUAL made F current at 1,227 ms against SCHED's 127 ms (cold: 3,574 against 127). On L-good the gap was 194 against 129 ms, with overlapping ranges (104..407 and 86..180).
2. **Half failed.** PRIO matched SCHED for F's catch-up on L-cap (126 against 127 ms), so "little benefit when the cap is the limit" failed. On L-phone PRIO got most of the catch-up benefit (989 against SCHED 871 and EQUAL 7,321 ms). But PRIO did not make F current on L-phone: 15,217 against 915 ms, because F's live text ran 1.4 s late at the median.
3. **Failed on p99; held on the median.** SCHED+DG on L-phone gave F live 199 / 418 ms. The in-harness alone figure is 176 / 208, so the p99 is about 210 ms higher, with about 3.9 s stalled per run. The rise lasts through the history phase, not only the catch-up.
4. **Partly held.**
   - "No sooner" held: STATUS 843 against SCHED+DG 867 ms on L-phone, 126 against 128 on L-cap, 131 against 145 on L-good.
   - "Cuts bytes by more than three quarters" failed over the whole run (63% on all links). It held in the first 10 s before the switch (79% on L-cap, 86% on L-good) but not on L-phone (55%).
   - The switch to B1 took 78 ms on L-good (fewer than two round trips) and 140 ms on L-cap (about three round trips).
5. **Held on L-good; failed on L-phone.** On L-good: early switch 131 ms; at 3 s, 0 ms. On L-phone the early leave took 896 ms (602..1197), with only 1 of 5 runs above a second. At 3 s it was 33 ms, because B3 had usually caught up already.
6. **Failed, narrowly and not reliably.**
   - Reconnect: pooled F live p99 was 892 ms for STATUS on Cubic and 980 for SCHED+DG on Cubic. The same SCHED+DG cell gave 3,212 when run again in the control series.
   - Cold: SCHED+DG on Cubic 705, STATUS on Cubic 704.

My own predictions:
7. **Held.** PRIO matched SCHED on catch-up; its cost showed in F's live text (L-cap p99 965 against 38 ms).
8. **Held.** EQUAL on L-cap made F current at 1,227 ms; SCHED at 127.
9. **Held.** On L-good every treatment made F current within 98..194 ms.
10. **Held on L-phone, failed on L-cap.** On L-phone, SCHED's F live p99 was 964 against ALONE-S 825, and SCHED+DG's was 418 against 208. On L-cap, SCHED's p99 was 38 against 26.
11. **Failed on L-cap.** With the early switch, RESET was about 60 ms slower than LEAVE (194 against 133 ms, outside the spread). On L-good and L-phone the difference was inside the spread.

# Surprises
- **BBR overfills the bottleneck when everything is handed to quinn at once (EQUAL and PRIO).** On L-phone there were a median 6,336 queue drops and 13.5 MB on the wire for about 3.7 MB of data. On L-cap there were 862 to 2,388 queue drops and up to 9.5 MB. SCHED's send-window gate kept queue drops at 0 to 42 and the total at 4.1 to 4.5 MB. Cubic had no queue drops.
- **Cubic after the 5 s outage.** The congestion window fell to 2,904 bytes and was still about 11 KB two seconds later (SCHED on Cubic, run 0, rate log). F's catch-up took 5.5 to 6 s, against 1.6 s on a cold start. Persistent-congestion collapse is my inference.
- **Reset made the new view slower on L-cap.**
  - Timeline from run 0 of the early switch: after the reset, B4's first byte arrived at 397 ms, before B3's catch-up finished at 444 ms. With LEAVE, B3's catch-up finished at 383 ms.
  - My explanation, not measured directly: the reset freed send-window credit for bytes still in the network. The gate then let B4's catch-up into quinn while B3's was still unsent, and with equal quinn priorities quinn alternated between them packet by packet.
- **SCHED slows history on an uncapped link.** All history finished in 1.18 s against 0.26 s for EQUAL on L-good, because the gate ramps up from the measured rate.

# What each treatment needs the sender to know
- EQUAL: nothing beyond the data.
- PRIO: which session is in view when it opens streams. A changed priority applies only after that stream's pending data has gone (send_stream.rs:213-220).
- SCHED:
  - which session is in view, and a queue per class
  - the delivery rate: the cap, or the receiver's rate reports, which need a feedback channel
  - min RTT from quinn's stats, to size the send window
  - a token bucket for F's history
  - how far each stream has been written
- SCHED+DG: all of SCHED, plus the in-view session's text tail and datagram support with repeat timers.
- STATUS: all of SCHED+DG, plus each background session's state changes, which sessions have been viewed, and the held text and catch-up to send on a switch.
- SWITCH-reset: which stream is mid-write, and the ability to re-send it in full (or the receiver's received offset, not tried).
- Every treatment in this harness: the moment the link returned (the oracle).

# Could not establish
- How long a real sender takes to detect that the link is back. I used an oracle; a resume request would add at least half a round trip, possibly more under loss-recovery backoff.
- Deprioritise as a SWITCH option: not run. I expect it to behave like LEAVE, from quinn's priority semantics and the shallow buffer.
- How SCHED depends on its gate settings (W, the 16 KB margin, the 8 KB reserve, k). Only one setting was tried.
- PRIO with background live text ranked differently. I placed it with background catch-up.
- STATUS record delays: logged but not analysed.
- The rate-measurement path only ran on L-good; the capped links used the known cap.
- Variance under Cubic on L-phone is large between series (SCHED+DG p99 980 against 3,212).
- Results on the busy machine: loads up to 17 on reconnect and up to 33 on cold.
