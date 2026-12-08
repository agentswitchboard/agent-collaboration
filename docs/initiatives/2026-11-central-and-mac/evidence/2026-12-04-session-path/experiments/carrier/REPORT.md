# Live text: a short reliable stream per update against a datagram per update (4 December 2026, first pass)

Written by the Lead at 20:22 ET from the helper's four report messages. The helper ran everything: 1,040 measured runs, no hard failures, no revisions left uncovered. The Lead recomputed the phone-link headline cells from the raw logs (LEAD-CHECK.md). Made-up text. This pass ran on the busy Mac (1-minute load 25 to 128): on the phone-grade link, the same configuration and seeds gave 495, 532 and 749 ms at the worst 1 in 100 in three batches, so differences under about 150 ms there are noise. A second pass on the quiet spare Mac is commissioned.

The measure: from the moment the source writes a piece of text to the first moment the gateway has applied a state that covers it. Not paint.

## Arms
- R: each update on its own short reliable stream. D: the same update as a datagram. R-ORDERED: the same updates on one ordered stream.
- In R, D and R-ORDERED an update is "everything since what the gateway last applied", up to 960 bytes. If that does not fit, no update is sent and one repair is scheduled (the challenger's round 2 specification).
- R-NEW, D-NEW: when it does not fit, alternate the oldest and the newest bytes that fit (the Lead's amendment).
- D-HIST: the scheme used all week: a datagram repeating the last 128 bytes, beside a continuous reliable stream carrying every piece. It needs no confirmations.
- Every arm stops making updates after two round trips with no confirmation (the Lead's amendment).

## Phone-grade link (300 ms round trip, about 5% loss in bursts, 256 KiB/s): typical / worst 1 in 100, ms
| | R | D | R-NEW | D-NEW | D-HIST | R-ORDERED |
|---|---|---|---|---|---|---|
| One session | 173 / 571 | 172 / 549 | 170 / 250 | 170 / 259 | 175 / 217 | 183 / 664 |
| Six sessions | 184 / 759 | 183 / 711 | 181 / 240 | 181 / 246 | 181 / 243 | 250 / 866 |
| Last update before a pause lost: time to fix | 745 | 818 | 750 | 818 | 196 | 616 |

## What it shows
- The carrier makes little difference. R against D, paired per seed, median gap at the worst 1 in 100: +12 ms with one session (interval -148 to +70), -40 ms with six, -10 ms after an outage. R-NEW against D-NEW: -8, -1, +25 ms. Every phone interval is roughly plus or minus 100 ms or wider.
- The form of the update makes a large difference. Newest-first against the specified form, same carrier: 310 ms better with one session, 476 ms with six, in 20 of 20 pairs. "Send nothing and wait for a repair" is where the lateness comes from; it happened on about 110 of 726 ticks.
- The oldest scheme is as good or better. D-HIST was best or tied on every phone cell, and it fixes a lost last update in 196 ms because the continuous stream carries every piece anyway. It was 130 to 180 ms worse at recovery after an outage on the clean and deep links.
- One ordered stream is the worst, by 137 to 273 ms at the worst 1 in 100 and by seconds of time spent behind.
- Clean link (50 ms) and the deep link with no loss: all arms within a few milliseconds. With its own traffic a session cannot fill the deep queue (peak 18 KB with six sessions).
- Another app filling the queue (an unresponsive 384 KiB/s flow, queue 1.4 to 1.6 MiB): every arm ran 4 to 6 s behind at the worst 1 in 100. R and D did not differ. R-NEW was 252 ms worse than D-NEW in 10 of 10 runs, because each stream stays open until acknowledged through the queue and it hit its cap of 32 open streams.
- The stop-on-silence rule fired in ordinary runs: 51 of 120 with one session on the phone link, 84 of 120 with six.
- After a 5 s outage on the phone link, the device's new focus reached the machine about 0.9 s after the link returned, in every arm. That bounds recovery.

## Not covered
Paint. A real phone. A path where UDP is blocked. The stand-alone repeat on short streams (R-HIST), which would isolate the carrier for the form that won. The original pair without the stop-on-silence rule.
