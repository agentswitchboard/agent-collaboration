# Reconnect results · Quinn BBR

OBSERVED · All delay and duration columns are ms. Live is pooled p50 / p95 / p99. Catch and focus metrics use median (min–max). History rate is total history payload divided by wall time from link return. Poll counters are per-run medians. Quinn BBR is common to all rows.

| Series / link / arm | Byte proof | Initial catch-up | Initial current | Initial live | Switched live | Behind >250 ms | Focus → fresh | Focus → current | Focus → daemon | All history | History KiB/s | Peak unacked KiB | Peak retained KiB | Conn. blocked polls | Rank ≥80 blocked polls | A urgent first polls pending | Histories with no payload at 5 / 20 s |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| saturation/cap/A | 1/1 | 1446.9 (1446.9–1446.9) | 1446.9 (1446.9–1446.9) | 40.6 / 81.0 / 89.8 | 40.6 / 50.6 / 50.6 | 123.7 (123.7–123.7) | 65.7 (65.7–65.7) | 1570.8 (1570.8–1570.8) | 25.1 (25.1–25.1) | 5193.5 | 564.1 | 67.3 | 67.3 | 3987.0 | 0.0 | 869.0 | 0.0 / 0.0 |
| saturation/cap/B | 1/1 | 3782.2 (3782.2–3782.2) | 4883.5 (4883.5–4883.5) | 118.8 / 201.1 / 209.4 | 91.3 / 262.2 / 262.2 | 4321.8 (4321.8–4321.8) | 71.9 (71.9–71.9) | 4428.4 (4428.4–4428.4) | 25.2 (25.2–25.2) | 4983.8 | 587.8 | 4412.5 | 4733.8 | 0.0 | 0.0 | — | 0.0 / 0.0 |
| saturation/cap/D | 1/1 | 4354.8 (4354.8–4354.8) | 4354.8 (4354.8–4354.8) | 124.8 / 188.7 / 190.4 | 55.6 / 67.4 / 67.4 | 51.9 (51.9–51.9) | 54.3 (54.3–54.3) | 3999.8 (3999.8–3999.8) | 30.6 (30.6–30.6) | 5028.7 | 582.6 | 281.9 | 282.1 | 0.0 | 0.0 | — | 0.0 / 0.0 |
| saturation/cap/E | 1/1 | 2590.8 (2590.8–2590.8) | 2590.8 (2590.8–2590.8) | 56.4 / 98.5 / 103.1 | 84.2 / 95.8 / 95.8 | 0.0 (0.0–0.0) | 81.9 (81.9–81.9) | 2276.9 (2276.9–2276.9) | 28.4 (28.4–28.4) | 12059.8 | 242.9 | 121.5 | 124.3 | 0.0 | 0.0 | — | 0.0 / 0.0 |
| saturation/phone/A | 1/1 | 7646.7 (7646.7–7646.7) | 7646.7 (7646.7–7646.7) | 361.7 / 474.7 / 482.7 | 4304.0 / 4367.0 / 4367.0 | 10804.7 (10804.7–10804.7) | 4383.6 (4383.6–4383.6) | 10951.2 (10951.2–10951.2) | 400.7 (400.7–400.7) | 32102.8 | 91.3 | 85.3 | 85.3 | 10639.0 | 0.0 | 2404.0 | 6.0 / 3.0 |
| saturation/phone/B | 1/1 | 10415.9 (10415.9–10415.9) | 20590.2 (20590.2–20590.2) | 4122.1 / 5273.2 / 5278.7 | 3923.2 / 3986.5 / 3986.5 | 19869.7 (19869.7–19869.7) | 4005.4 (4005.4–4005.4) | 20339.4 (20339.4–20339.4) | 1130.0 (1130.0–1130.0) | 20590.2 | 142.3 | 4592.0 | 4866.3 | 0.0 | 0.0 | — | 6.0 / 0.0 |
| saturation/phone/D | 1/1 | 21054.0 (21054.0–21054.0) | 21054.0 (21054.0–21054.0) | 2022.4 / 2273.6 / 2281.6 | 1861.6 / 1924.6 / 1924.6 | 16838.6 (16838.6–16838.6) | 1941.6 (1941.6–1941.6) | 21150.7 (21150.7–21150.7) | 708.2 (708.2–708.2) | 30545.9 | 95.9 | 455.4 | 648.7 | 0.0 | 0.0 | — | 0.0 / 0.0 |
| saturation/phone/E | 1/1 | 17850.7 (17850.7–17850.7) | 19792.8 (19792.8–19792.8) | 2053.0 / 2152.8 / 2157.0 | 1884.8 / 1948.8 / 1948.8 | 13687.8 (13687.8–13687.8) | 1963.9 (1963.9–1963.9) | 18570.1 (18570.1–18570.1) | 755.1 (755.1–755.1) | 91126.0 | 32.1 | 345.6 | 535.4 | 0.0 | 0.0 | — | 0.0 / 0.0 |

## Second focus switch · Quinn BBR

| Link / arm | Seed | 3 still catching up when daemon got switch to 1 | 3 catch-up FIN after daemon switch | 3 queued key / unsent B at demotion | 1 queued key / unsent B at promotion | 3 first fresh while still viewed | Switch 3→1 fresh | Switch 3→1 current | 1 live p50/p95/p99 |
|---|---:|---|---:|---|---|---|---:|---:|---:|
| cap/A | 2001 | true | 1393.7 | — | — | true | 66.9 | 462.9 | 25.3 / 39.2 / 46.5 |
| cap/B | 2001 | true | 3355.1 | 80 / 6981 | 20 / 398579 | true | 613.0 | 4278.6 | 26.2 / 607.1 / 855.5 |
| cap/D | 2001 | true | 3825.0 | idle / 0 | idle / 0 | true | 203.1 | 3944.8 | 26.3 / 202.5 / 252.2 |
| cap/E | 2001 | true | 2102.9 | idle / 0 | idle / 0 | true | 98.8 | 2051.3 | 26.3 / 59.9 / 89.6 |
| phone/A | 2002 | true | 10532.6 | — | — | false | 424.2 | 2241.4 | 284.6 / 732.2 / 1004.9 |
| phone/B | 2002 | true | 8773.5 | — | 20 / 0 | false | 2904.3 | 11238.9 | 1326.3 / 2111.9 / 2696.3 |
| phone/D | 2002 | true | 20442.5 | — | idle / 0 | false | 2084.3 | 19950.7 | 548.6 / 1260.4 / 1877.4 |
| phone/E | 2002 | true | 17235.9 | — | idle / 0 | false | 1261.5 | 17789.9 | 363.8 / 934.6 / 1274.6 |

## Per-run timing and load · Quinn BBR

Times below are ms. Ticker columns are worst one-second p99 / maximum over the run. >3 counts windows beyond the preflight p99 target. These receipts qualify close timing comparisons.

| Series / link / arm | Seed | Load start/end | Sender ticker p99/max (>3) | Receiver ticker p99/max (>3) | Relay ticker p99/max (>3) | Shaper forward p99/max | Shaper reverse p99 | Queue drops |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| saturation/cap/A | 2001 | 78.7 / 81.4 | 6.2 / 14.1 (14) | 5.9 / 11.4 (14) | 6.1 / 12.8 (14) | 5.0 / 43.5 | 4.0 | 0 |
| saturation/cap/B | 2001 | 44.8 / 71.8 | 6.2 / 14.3 (27) | 6.0 / 16.7 (27) | 6.1 / 12.8 (27) | 5.3 / 47.1 | 4.6 | 4877 |
| saturation/cap/D | 2001 | 61.0 / 78.7 | 6.4 / 15.9 (26) | 6.0 / 21.4 (26) | 6.9 / 17.1 (27) | 8.9 / 41.6 | 4.4 | 0 |
| saturation/cap/E | 2001 | 71.8 / 84.7 | 6.9 / 16.3 (26) | 7.0 / 15.5 (27) | 6.4 / 16.2 (26) | 4.7 / 20.1 | 4.8 | 0 |
| saturation/phone/A | 2002 | 9.1 / 22.3 | 6.4 / 49.7 (15) | 6.1 / 49.4 (17) | 6.3 / 49.5 (16) | 54.6 / 59.5 | 51.1 | 25 |
| saturation/phone/B | 2002 | 22.3 / 61.0 | 6.5 / 41.5 (27) | 6.0 / 17.4 (30) | 5.5 / 14.4 (31) | 52.3 / 58.6 | 49.1 | 11410 |
| saturation/phone/D | 2002 | 6.4 / 9.1 | 3.5 / 10.5 (4) | 3.4 / 9.6 (3) | 3.5 / 9.7 (3) | 55.0 / 60.8 | 51.0 | 1110 |
| saturation/phone/E | 2002 | 6.4 / 44.8 | 5.6 / 46.6 (36) | 6.2 / 47.6 (35) | 5.9 / 48.4 (34) | 54.3 / 62.2 | 47.7 | 287 |
