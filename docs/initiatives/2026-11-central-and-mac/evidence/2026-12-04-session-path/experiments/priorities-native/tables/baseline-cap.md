# Reconnect results · Quinn BBR

OBSERVED · All delay and duration columns are ms. Live is pooled p50 / p95 / p99. Catch and focus metrics use median (min–max). History rate is total history payload divided by wall time from link return. Poll counters are per-run medians. Quinn BBR is common to all rows.

| Series / link / arm | Byte proof | Initial catch-up | Initial current | Initial live | Switched live | Behind >250 ms | Focus → fresh | Focus → current | Focus → daemon | All history | History KiB/s | Peak unacked KiB | Peak retained KiB | Conn. blocked polls | Rank ≥80 blocked polls | A urgent first polls pending | Histories with no payload at 5 / 20 s |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| baseline-cap/cap/A | 2/2 | 130.0 (128.1–131.8) | 130.0 (128.1–131.8) | 34.2 / 77.3 / 90.2 | 26.6 / 38.1 / 44.9 | 48.5 (0.0–97.0) | 53.0 (50.7–55.4) | 157.6 (157.2–157.9) | 25.9 (25.1–26.6) | 3947.9 | 742.1 | 67.3 | 67.3 | 2703.0 | 0.0 | 113.0 | 0.0 / 0.0 |
| baseline-cap/cap/B | 2/2 | 115.0 (74.0–156.0) | 115.0 (74.0–156.0) | 217.8 / 370.7 / 386.7 | 26.6 / 621.2 / 840.1 | 2908.4 (2881.5–2935.2) | 118.2 (62.4–174.1) | 213.4 (196.2–230.6) | 72.6 (33.4–111.8) | 3615.9 | 810.5 | 3499.4 | 3516.4 | 0.0 | 0.0 | — | 0.0 / 0.0 |
| baseline-cap/cap/C | 2/2 | 1434.5 (649.1–2220.0) | 4799.1 (4715.0–4883.1) | 789.8 / 1191.1 / 1208.1 | 26.7 / 1150.2 / 1826.0 | 3272.0 (2974.4–3569.6) | 607.9 (185.7–1030.0) | 2892.7 (2424.5–3360.9) | 25.3 (25.1–25.4) | 4789.3 | 611.9 | 64.0 | 64.0 | 2030.0 | 292.5 | — | 0.0 / 0.0 |
| baseline-cap/cap/D | 2/2 | 1272.3 (1259.1–1285.6) | 1272.3 (1259.1–1285.6) | 102.5 / 204.9 / 214.2 | 26.7 / 74.2 / 166.6 | 220.7 (219.0–222.3) | 58.2 (53.5–63.0) | 1045.7 (1038.8–1052.5) | 30.7 (30.5–30.8) | 3697.0 | 792.5 | 193.0 | 200.9 | 0.0 | 0.0 | — | 0.0 / 0.0 |
| baseline-cap/cap/E | 2/2 | 838.1 (789.4–886.7) | 838.1 (789.4–886.7) | 29.6 / 85.8 / 91.4 | 26.5 / 34.2 / 50.9 | 0.0 (0.0–0.0) | 42.8 (31.2–54.4) | 733.6 (721.8–745.4) | 40.2 (32.0–48.4) | 11723.0 | 249.9 | 80.4 | 83.2 | 0.0 | 0.0 | — | 0.0 / 0.0 |
| baseline-cap/cap/F | 2/2 | 205.8 (199.7–211.9) | 469.5 (199.7–739.3) | 528.1 / 652.9 / 671.9 | 26.6 / 1102.7 / 1505.8 | 3420.0 (3258.2–3581.9) | 458.8 (440.9–476.7) | 3167.7 (3012.4–3323.0) | 135.3 (132.8–137.7) | 3697.8 | 792.4 | 3516.2 | 3516.7 | 0.0 | 0.0 | — | 0.0 / 0.0 |

## Per-run timing and load · Quinn BBR

Times below are ms. Ticker columns are worst one-second p99 / maximum over the run. >3 counts windows beyond the preflight p99 target. These receipts qualify close timing comparisons.

| Series / link / arm | Seed | Load start/end | Sender ticker p99/max (>3) | Receiver ticker p99/max (>3) | Relay ticker p99/max (>3) | Shaper forward p99/max | Shaper reverse p99 | Queue drops |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| baseline-cap/cap/A | 2001 | 127.2 / 123.8 | 9.9 / 20.8 (28) | 6.8 / 12.4 (26) | 6.6 / 13.5 (27) | 6.7 / 17.8 | 6.6 | 0 |
| baseline-cap/cap/A | 2011 | 91.1 / 107.1 | 10.0 / 19.7 (27) | 6.3 / 15.5 (28) | 6.3 / 15.7 (28) | 7.2 / 26.6 | 6.9 | 0 |
| baseline-cap/cap/B | 2001 | 102.7 / 121.2 | 8.4 / 28.4 (26) | 7.1 / 30.0 (25) | 6.8 / 27.8 (26) | 6.5 / 27.1 | 6.9 | 4972 |
| baseline-cap/cap/B | 2011 | 91.1 / 107.1 | 9.8 / 17.2 (27) | 6.3 / 16.1 (28) | 6.0 / 17.1 (26) | 6.6 / 28.3 | 6.9 | 2466 |
| baseline-cap/cap/C | 2001 | 102.7 / 121.2 | 7.7 / 27.9 (28) | 7.4 / 28.5 (27) | 6.4 / 27.9 (27) | 7.6 / 56.4 | 6.8 | 0 |
| baseline-cap/cap/C | 2011 | 123.8 / 117.2 | 8.2 / 41.3 (26) | 5.3 / 49.5 (28) | 5.0 / 40.9 (27) | 6.0 / 38.2 | 7.2 | 0 |
| baseline-cap/cap/D | 2001 | 121.2 / 127.2 | 6.6 / 13.4 (27) | 5.8 / 10.9 (27) | 5.2 / 10.6 (27) | 6.0 / 11.9 | 6.6 | 0 |
| baseline-cap/cap/D | 2011 | 123.8 / 117.2 | 8.5 / 40.7 (27) | 5.6 / 40.9 (27) | 5.6 / 41.2 (28) | 6.5 / 41.0 | 6.5 | 0 |
| baseline-cap/cap/E | 2001 | 121.2 / 127.2 | 6.0 / 13.5 (28) | 5.4 / 11.5 (28) | 5.5 / 10.7 (27) | 6.4 / 36.9 | 6.8 | 0 |
| baseline-cap/cap/E | 2011 | 117.2 / 91.1 | 7.3 / 24.3 (23) | 7.2 / 23.9 (22) | 7.1 / 23.9 (24) | 6.3 / 25.2 | 7.7 | 0 |
| baseline-cap/cap/F | 2001 | 127.2 / 123.8 | 8.1 / 13.1 (26) | 6.3 / 13.3 (26) | 7.4 / 14.5 (28) | 6.4 / 19.1 | 6.4 | 5547 |
| baseline-cap/cap/F | 2011 | 117.2 / 91.1 | 6.7 / 24.0 (23) | 6.4 / 36.8 (23) | 6.3 / 23.8 (24) | 6.6 / 23.9 | 7.8 | 5109 |

OBSERVED · baseline-cap/cap/B/0 had 29 nonphysical timing samples wholly before link return. These samples are excluded from time metrics. Byte checks still covered them.

OBSERVED · baseline-cap/cap/C/0 had 30 nonphysical timing samples wholly before link return. These samples are excluded from time metrics. Byte checks still covered them.
