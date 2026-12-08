# Lead's check of the composition journey, 4 Dec 2026 23:16 ET

Injected clock, both libraries in one process. I ran the Sol's signed binary (bin/compose-report) myself; outputs in lead-rerun/.

- Guard controls (compose-report guards): the guarded model passes; each of the ten removals fails at its named check (log, live, action, attachment, page, focus, window, device, deadline, projection). Same as the Sol's.
- quinn BBR, capped link, seed 29, race-retry: 22 steps, every step identical to the Sol's saved run in times, result, lateness, bytes outstanding and positions. All steps ok. Most outstanding on the phone 65,536 B.
- quinn BBR, phone link, seed 29: 22 steps, every step identical. All ok. Back after the 10 s outage in 2,299 ms; switch session 2,510 ms; interrupt confirmed in 402 ms; the page in flight at the address change finished 2,302 ms later; whole history for jump-to-first in 34,666 ms with live text 361 / 865 ms meanwhile; back at the bottom in 608 ms. Most outstanding 65,536 B.
- quiche BBR v2, phone link, seed 29: the same 24 steps with the same results as the Sol's run, including the one named failure (the page in flight at the address change needed a retry, 18,000 ms deadline) followed by a fresh connection (926 ms) and the page (2,730 ms). Times differ from the Sol's by run, as quiche has all night (back after the outage 5,320 ms mine, 2,999 the Sol's; whole history 43.4 s mine, 38.0 s the Sol's). Most outstanding 65,536 B.

Not rerun by me: the other 29 of the 32 matrix runs, the 24 packet-path guard removals, the tail diagnostics.
What I accept: the pieces run as one journey on both libraries with exact logs, single effects and bounded bytes, but only after the eight changes the Sol lists; and the journey can still end a step with a named error on the phone link.
