# Lead check: hold-back Sol round 5 (how long to wait before repairing the view)

Written 2026-12-05 00:24 EST by the Lead. The Sol's report is [FINDINGS.md](FINDINGS.md); code, binaries and the 38,971-row matrix stay in `tmp/2026-12-04-experiments/sol-holdback/round5/`.

## What I did myself

1. Ran the three replay commands from the findings (`bin/repair-timing quinn bbr worse ...`); all exit 0 and match:
   - benign, queue, seed 40: wait-only fresh at 1,903 ms; with a replacement launched after 1 s, 1,925 ms, old path still won.
   - whole connection stuck: launch at 1 s with a 750 ms attempt ended stale; with a 3 s attempt, fresh at 2,012 ms on the new connection.
   - one stream stuck: wait-only still pending at the cutoff; a fresh request issued with End, fresh at 427 ms; the 1 s rule, 2,012 ms.
2. Recomputed the whole main table from `matrix.csv` with my own script (suites `primary-*`, 14,400 rows): every cell equals the Sol's (median and maximum time to fresh text, fresh count, and launches per 100 among benign Ends whose wait-only twin got fresh by itself).
3. Recomputed the recommended rule (`hybrid4`, 8 s attempt): one stream stuck 373 / 837 ms median on phone / worse phone, 120 of 120 each (the Sol writes 828 for the second; same within a row or two of the median); whole connection stuck 4,620 / 5,015 ms, 120 of 120 and 111 of 120; replacements launched on 7 of 240 benign phone Ends and 58 of 240 worse-phone ones (the Sol counts 45 of the 227 whose wait-only twin recovered).

## Not rerun

The other 38,965 cases as runs (I recomputed from their rows instead); the action-confirmation, idle, duplicate-trigger and blackout controls.

## What it means

- The Sol's bet (one second of quiet is a safe trigger) lost: on a link that was only slow, it opened a replacement on 71 of 100 Ends on the phone link and 86 of 100 on the worse one.
- No timer told a real stall from a slow link. Neither did a multiple of the round trip or of the recent gap between arrivals.
- What works without a timer: ask for the current view again in the same step as End. That alone fixed every "one stream stuck" case in about 0.4 s.
- A replacement connection is still needed when the whole connection is stuck, and there the wait is a plain trade: 2 s costs needless replacements on 30 to 50 of 100; 4 s on 3 to 20 of 100.
- A replacement given under about 1 s never finished in the tests; 3 s lost some on the worse link; 8 s got most.
- Not shown: the real client, a real radio, what a person tolerates.
