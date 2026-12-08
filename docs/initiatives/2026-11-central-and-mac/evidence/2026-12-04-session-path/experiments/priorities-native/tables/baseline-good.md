# Reconnect results · Quinn BBR

OBSERVED · All delay and duration columns are ms. Live is pooled p50 / p95 / p99. Catch and focus metrics use median (min–max). History rate is total history payload divided by wall time from link return. Poll counters are per-run medians. Quinn BBR is common to all rows.

| Series / link / arm | Byte proof | Initial catch-up | Initial current | Initial live | Switched live | Behind >250 ms | Focus → fresh | Focus → current | Focus → daemon | All history | History KiB/s | Peak unacked KiB | Peak retained KiB | Conn. blocked polls | Rank ≥80 blocked polls | A urgent first polls pending | Histories with no payload at 5 / 20 s |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| baseline-good-retry-mx9u6z2r/good/A | 2/2 | 130.2 (91.4–168.9) | 130.2 (91.4–168.9) | 29.6 / 70.6 / 81.7 | 25.6 / 30.2 / 68.9 | 0.0 (0.0–0.0) | 34.0 (34.0–34.1) | 95.6 (68.1–123.1) | 26.9 (25.1–28.7) | 1269.6 | 2314.4 | 364.8 | 457.4 | 748.0 | 0.0 | 68.0 | 0.0 / 0.0 |
| baseline-good-retry-mx9u6z2r/good/B | 2/2 | 110.6 (86.5–134.7) | 110.6 (86.5–134.7) | 25.9 / 85.2 / 105.9 | 25.6 / 30.9 / 78.5 | 0.0 (0.0–0.0) | 37.3 (33.4–41.1) | 0.0 (0.0–0.0) | 25.5 (25.3–25.6) | 196.7 | 14931.9 | 3516.0 | 3516.0 | 0.0 | 0.0 | — | 0.0 / 0.0 |
| baseline-good-retry-mx9u6z2r/good/C | 2/2 | 1864.2 (960.3–2768.0) | 4542.9 (4494.0–4591.9) | 2340.8 / 3331.5 / 3349.6 | 26.0 / 1238.5 / 2001.4 | 3418.8 (3390.0–3447.7) | 1589.6 (1057.0–2122.3) | 1812.0 (1214.8–2409.2) | 26.8 (26.8–26.9) | 4542.9 | 645.0 | 64.0 | 64.0 | 981.0 | 124.0 | — | 0.0 / 0.0 |
| baseline-good-retry-mx9u6z2r/good/D | 2/2 | 601.8 (407.8–795.8) | 601.8 (407.8–795.8) | 27.4 / 98.4 / 118.1 | 25.5 / 29.7 / 61.2 | 0.0 (0.0–0.0) | 35.8 (35.6–35.9) | 376.8 (208.8–544.7) | 122.3 (27.4–217.2) | 2362.3 | 1252.4 | 192.4 | 199.7 | 0.0 | 0.0 | — | 0.0 / 0.0 |
| baseline-good-retry-mx9u6z2r/good/E | 2/2 | 704.0 (678.3–729.8) | 704.0 (678.3–729.8) | 26.1 / 67.6 / 77.3 | 25.4 / 28.9 / 62.5 | 40.8 (0.0–81.5) | 36.4 (36.2–36.5) | 499.0 (436.7–561.2) | 26.5 (26.3–26.7) | 11737.3 | 249.7 | 80.3 | 85.8 | 0.0 | 0.0 | — | 0.0 / 0.0 |
| baseline-good-retry-mx9u6z2r/good/F | 2/2 | 91.1 (90.6–91.6) | 91.1 (90.6–91.6) | 36.8 / 82.2 / 89.7 | 25.5 / 33.5 / 96.8 | 83.4 (79.7–87.0) | 62.0 (46.0–78.0) | 0.0 (0.0–0.0) | 26.3 (26.2–26.4) | 195.7 | 15239.6 | 3516.0 | 3516.1 | 0.0 | 0.0 | — | 0.0 / 0.0 |

## Per-run timing and load · Quinn BBR

Times below are ms. Ticker columns are worst one-second p99 / maximum over the run. >3 counts windows beyond the preflight p99 target. These receipts qualify close timing comparisons.

| Series / link / arm | Seed | Load start/end | Sender ticker p99/max (>3) | Receiver ticker p99/max (>3) | Relay ticker p99/max (>3) | Shaper forward p99/max | Shaper reverse p99 | Queue drops |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| baseline-good-retry-mx9u6z2r/good/A | 2000 | 49.0 / 59.6 | 4.9 / 23.7 (27) | 5.0 / 24.5 (26) | 5.1 / 14.3 (25) | 4.8 / 20.7 | 3.4 | 0 |
| baseline-good-retry-mx9u6z2r/good/A | 2010 | 37.8 / 30.9 | 4.7 / 12.5 (17) | 4.7 / 12.7 (19) | 4.8 / 12.4 (19) | 2.4 / 7.5 | 2.6 | 0 |
| baseline-good-retry-mx9u6z2r/good/B | 2000 | 49.0 / 59.6 | 5.4 / 23.6 (27) | 5.3 / 24.0 (26) | 5.4 / 23.7 (25) | 30.4 / 30.5 | 3.8 | 0 |
| baseline-good-retry-mx9u6z2r/good/B | 2010 | 64.7 / 49.1 | 3.8 / 11.1 (17) | 3.7 / 9.5 (16) | 3.7 / 11.0 (14) | 2.5 / 8.5 | 3.3 | 0 |
| baseline-good-retry-mx9u6z2r/good/C | 2000 | 59.6 / 70.1 | 5.5 / 18.3 (27) | 5.1 / 18.2 (26) | 5.7 / 18.2 (26) | 4.5 / 16.2 | 4.2 | 0 |
| baseline-good-retry-mx9u6z2r/good/C | 2010 | 64.7 / 49.1 | 3.7 / 9.7 (15) | 3.7 / 11.0 (12) | 3.7 / 10.9 (16) | 3.3 / 8.0 | 2.5 | 0 |
| baseline-good-retry-mx9u6z2r/good/D | 2000 | 59.6 / 70.1 | 5.3 / 19.9 (28) | 5.2 / 18.7 (27) | 5.4 / 16.7 (27) | 3.9 / 25.0 | 3.7 | 0 |
| baseline-good-retry-mx9u6z2r/good/D | 2010 | 49.1 / 37.8 | 3.8 / 11.5 (21) | 3.6 / 12.0 (19) | 3.7 / 10.0 (19) | 3.1 / 6.1 | 2.5 | 0 |
| baseline-good-retry-mx9u6z2r/good/E | 2000 | 70.1 / 64.7 | 5.4 / 11.8 (22) | 5.3 / 20.4 (24) | 5.5 / 11.7 (23) | 3.2 / 13.5 | 3.3 | 0 |
| baseline-good-retry-mx9u6z2r/good/E | 2010 | 49.1 / 37.8 | 3.9 / 11.4 (22) | 3.4 / 10.3 (16) | 3.8 / 10.5 (20) | 2.5 / 11.5 | 2.6 | 0 |
| baseline-good-retry-mx9u6z2r/good/F | 2000 | 70.1 / 64.7 | 5.3 / 14.8 (23) | 5.9 / 14.1 (25) | 4.8 / 11.1 (26) | 3.3 / 13.0 | 5.1 | 0 |
| baseline-good-retry-mx9u6z2r/good/F | 2010 | 37.8 / 30.9 | 4.8 / 18.9 (19) | 4.7 / 12.0 (15) | 4.8 / 12.9 (14) | 5.1 / 6.9 | 3.2 | 0 |
