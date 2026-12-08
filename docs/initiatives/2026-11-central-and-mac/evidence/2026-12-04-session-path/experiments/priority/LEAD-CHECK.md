# Priority on reconnect: the Lead's check of the helper's report

Checked on 4 December against the raw run logs (sender, receiver and relay records for every run), not against the helper's tables.

## What was recomputed, and the result

| Measure | How it was recomputed | Result |
|---|---|---|
| When the viewed session's missed text had all arrived | Receiver's record of that transfer completing, minus the relay's record of the link returning, per run | Matches the report on the capped and phone-grade links for every treatment checked (all-at-once, QUIC priorities, scheduler, scheduler with datagrams, status only; Cubic all-at-once and scheduler with datagrams) |
| Packets dropped at the link's queue, and bytes sent into the link | Relay's own counters, per run | Matches. All-at-once under BBR on the phone-grade link: 5,700 to 6,871 queue drops and 13.0 to 14.3 MB sent. Scheduler: 7 to 57 drops and 4.3 to 4.4 MB |
| How far behind the viewed session's live text ran in the first 20 s | Each piece's send record matched to the first receiver record covering it | Matches to within 1 ms on typical, worst 1 in 100 and worst, for eleven cells including both no-contention controls |
| Time for a newly viewed session after an early view change | Receiver's record of that session's transfer completing, minus the sender's recorded switch time | Matches: 131 / 133 / 896 ms left alone, 89 / 194 / 907 ms reset (good / capped / phone-grade) |

## Where this check differs from the report

- **Queue drops on the capped link.** The report says 862 to 2,388. Per run they were 0 to 3,731 for all-at-once and 0 to 3,491 for QUIC priorities; in each, some runs overflowed and some did not.
- **Cubic after the outage.** The report infers a collapse caused by the outage. The sender's own records show Cubic's sending allowance was already 5 to 7 KB before the outage (live text on a link losing 5%), 3 to 7 KB one second after the link returned, and 4 to 14 KB two seconds after. A fresh connection had 11 to 58 KB one second in. So a returning connection starts from a small allowance; the records do not show that the outage itself caused it.
- **"Current".** The report's "current" means caught up and, at that instant, no live piece more than 250 ms late. Where typical live delay is above 250 ms that instant can be brief. The page reports "what it missed has all arrived" and the live-text delay separately.
- **QUIC priorities on the phone-grade link.** By the report's "current" measure it was about 15 s in three runs of five and about 1 s in two.

## Added after the independent check of the page section

- **Status-only window.** The analysis script measures the viewed session's live text only up to 9 s for status only, because the test moves the view at 10 s (`analyze_prio.py`, `f_until`). The helper's table sets that beside 20 s figures for the other arrangements. Recomputed on matched windows, phone-grade link, BBR, typical / worst 1 in 100 / share of pieces more than 250 ms late:

| Window after the link returned | Scheduler with datagrams, others catching up | Status only | Nothing else on the link, datagrams |
|---|---|---|---|
| 0 to 1.5 s | 209 / 611 ms / 30.6% | 181 / 496 ms / 19.8% | 177 / 207 ms / 0% |
| 1.5 to 9 s | 198 / 415 ms / 18.3% | 177 / 206 ms / 0% | 177 / 215 ms / 0.7% |
| 9 to 20 s | 199 / 411 ms / 19.8% | not measured (view moved) | 176 / 205 ms / 0% |
| 0 to 9 s, time more than 250 ms behind per run | 1.87 s (1.54 to 2.16) | 0.24 s (0.20 to 0.56) | 0 s (0.26 in one run) |

- **What that shows.** With status only, the viewed session's live text matches the no-contention figure once its own missed text has crossed, although its own older history is crossing, paced, during that time. With the others catching up, the extra delay continues after their catch-up has finished (about 3.8 s) while their older history, which is not paced, is still crossing.
- **QUIC priorities on the capped link.** Time more than 250 ms behind per run was 2.7, 3.0, 0.04, 0.08 and 2.9 s; queue drops in the same runs were 2,388, 3,491, 0, 0 and 2,864.
- **Cubic's sending allowance, scheduler with datagrams, phone-grade link.** 5.6 to 8.2 KB when the outage began, 2.9 to 11.6 KB one second after the link returned, 10.7 to 65.1 KB one second into a fresh connection. For the plain scheduler: 4.4 to 7.4, 2.9 to 6.5 and 10.7 to 58.4 KB.
- **Cold start, Cubic, scheduler with datagrams, phone-grade link.** Recomputed from the raw logs: the viewed session's catch-up took 1.39, 1.49, 1.60, 4.64 and 8.86 s. Under BBR: 0.86 to 1.29 s, typical 0.92.

## Not checked

- The cold-start series, apart from the two cells above, was recomputed only from the helper's per-run file, not from raw logs.
- The byte-for-byte check of what arrived was not repeated; the per-run file records every run as complete.
