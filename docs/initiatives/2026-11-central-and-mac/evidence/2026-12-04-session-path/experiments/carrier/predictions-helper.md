# Predictions (helper), written 2026-12-04 ~19:25 ET, before any measured run

Basis: the edge REPORT, the configuration, and smoke runs only (one seed per arm on phone/fg, one R and one D on deep fg/six; smoke data is not used in the results).
Metric: source write -> first gateway apply covering it (ms); "behind" = time >250 ms behind per 20 s window.
Format: link / cell / arm: p50, p99, behind ms per 20 s.

## phone (300 ms RTT, ~5% burst loss, 256 KiB/s)
- fg / R:          p50 172, p99 420, behind 1,200   (oversize after any loss -> no preview until a repair lands)
- fg / R-NEW:      p50 171, p99 260, behind 200
- fg / D:          p50 170, p99 330, behind 550
- fg / D-NEW:      p50 170, p99 270, behind 500
- fg / R-ordered:  p50 175, p99 650, behind 3,000
- fg / D-hist:     p50 175, p99 400, behind 800
- six: each arm's p99 +30 ms and behind +20% over fg; command p99 ~700 ms and page p99 ~900 ms in every arm (same within 100 ms)
- outage: link return -> focus received 300-900 ms, the same for every arm (the focus rides a reliable stream after PTO backoff);
  focus -> first useful apply 150-400 ms; return -> backlog covered 600-1,500 ms; R-ordered slowest; R within 200 ms of D.
- amendment 2 (no ack for 2 RTT): fires once per outage run; 0-3 times per non-outage phone run.
- Screen, phone: R vs D FAILS at p99 (median paired gap ~ +90 ms) and on behind (+0.6 s/20 s is inside, so p99 is the failing leg);
  R-NEW vs D-NEW PASSES (gap within +/-30 ms).

## clean (50 ms RTT, no loss)
- every arm, fg and six: p50 30, p99 55, behind 0; R vs D within 5 ms; R-ordered within 10 ms of R.
- outage: return -> focus 100-500 ms; focus -> useful 30-80 ms; all arms within 50 ms of each other.
- Screen, clean: R PASSES.

## deep (40 ms RTT, 2 MiB FIFO, 2,560 -> 256 KiB/s at 7.0-7.5 s)
- every arm, fg: p50 32, p99 55, behind 0. six: p99 80, behind 0. R vs D within 5 ms.
- The relay's FIFO stays below 32 KiB in every run: offered work is bounded by the background token bucket (64 KiB/s) and the
  96 KiB send-window ceilings, so the 2 MiB queue cannot fill; no overflow.
- Screen, deep: R PASSES.

## carrier accounting
- D sends ~20 KB/s of datagrams on phone fg; R hands about the same preview bytes to streams; R's outstanding preview
  streams peak near 20-30 on phone and never hit the 32 cap or Quinn's 48-stream credit (credit stalls = 0).
- D-hist keeps the old shape: about 6 KB/s of datagrams.
