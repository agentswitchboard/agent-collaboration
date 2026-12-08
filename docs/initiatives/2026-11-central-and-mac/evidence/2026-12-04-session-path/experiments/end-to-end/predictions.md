# Predictions before running Round 10

INFERRED — These are provisional budgets, with task times measured from the local intent or far send as appropriate. Baselines are the earlier 50/300 ms fixtures, 10 ms client batch, 11–19 ms resident fence, and roughly 25–60 ms native notice paint. I will freeze the exact transport profiles and refine the arithmetic before the first full run.

| Step | No added delay | Capped fast link | Phone link |
| --- | --- | --- | --- |
| Open newest view | 50–120 ms app-ready to paint | 100–220 ms | 480–800 ms for 37 KiB newest cut |
| Live text | 15–60 ms far-send to paint | 40–100 ms | 160–300 ms at light load. Prior contention ceiling 0.5–0.9 s |
| Prompt | Optimistic under 60 ms, settled 40–120 ms | Optimistic under 60 ms, settled 80–190 ms | Optimistic under 60 ms, settled 330–500 ms |
| Interrupt | 25–100 ms after second Escape | 75–180 ms | 325–500 ms |
| Scroll three screens and End | Resident history and End each 30–100 ms | First missing page about 160–350 ms if needed. End local | First missing page about 500–850 ms if needed. End local |
| Ten-second cut and return | Missed direct probe should mark stale within about 2 s. Fresh view within 0.25–1 s after return | Within 0.3–1 s after return | Within 0.6–1.5 s after return |
| Held A→B→A | 45–140 ms per switch | Same resident prediction | Same resident prediction |

INFERRED — The first likely join failures are publishing a reset before its cut, treating a locally healthy SSE connection as proof of far authority, or placing a page on the action lane. Foreground recovery should leave the stale draft in the composer and clear the label only after the reconciled transcript is visible. The provisional comparison is conditional on getting the same payload sizes and timer policy as the separate fixtures.

## Frozen comparison before the first native run

SOURCE — The capped and phone profiles use the holdback link's 50/300 ms RTT and 1 MiB/s / 256 KiB/s. The phone adds 30 ms jitter and roughly 5% seeded three-to-five-packet bursts from the real-clock relay. The 64 KiB FIFO counts UDP payload; no extra two-thirds history rate is imposed in this slice. A full 20-row page has roughly 38 KiB on the wire. It contains fixture padding that is removed before the client reads it. The latest view uses a real remote request and the held second session uses local resident data.

INFERRED — Point predictions in milliseconds, used for percentage comparison. Open is from first page-request submission to first useful frame, with handshake reported separately. Live is the median time from the machine emit to first pane observation. Prompt starts at Return and interrupts start at the second Escape. Scroll means first changed viewport, then the network-backed prepend if one occurs. Here settled prompt/interrupt means visible optimistic text plus authoritative outcome, and visible interrupt indication plus authoritative idle. Recovery starts when the relay ends the cut and ends when the pane is current with a fresh cut.

| Step | None | Capped | Phone |
| --- | ---: | ---: | ---: |
| Open | 70 | 140 | 520 |
| Live median | 45 | 75 | 220 |
| Prompt first / settled | 40 / 80 | 40 / 130 | 40 / 380 |
| Interrupt first / settled | 40 / 90 | 40 / 140 | 40 / 395 |
| Each PageUp first change | 45 | 45 | 45 |
| First remote prepend if needed | 70 | 140 | 520 |
| End settles | 55 | 55 | 55 |
| Cut waiting / no response after cut begins | 1,080 / 5,150 | 1,080 / 5,150 | 1,120 / 5,350 |
| Cut recovery after return | 450 | 600 | 1,100 |
| Held B / return A | 95 / 95 | 95 / 95 | 95 / 95 |

SOURCE — Round 6 puts waiting after about one second of owed progress and no-response at about five seconds, with a fresh scoped challenge. This replaces the preliminary two-second outage guess. The slow/dark label is about missing evidence from this device. The experiment does not promise instant paint or classify why a path is silent.
