# Reconnect results · Quinn BBR

OBSERVED · All delay and duration columns are ms. Live is pooled p50 / p95 / p99. Catch and focus metrics use median (min–max). History rate is total history payload divided by wall time from link return. Poll counters are per-run medians. Quinn BBR is common to all rows.

| Series / link / arm | Byte proof | Initial catch-up | Initial current | Initial live | Switched live | Behind >250 ms | Focus → fresh | Focus → current | Focus → daemon | All history | History KiB/s | Peak unacked KiB | Peak retained KiB | Conn. blocked polls | Rank ≥80 blocked polls | A urgent first polls pending | Histories with no payload at 5 / 20 s |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| baseline-phone/phone/A | 2/2 | 1085.7 (916.1–1255.3) | 1478.7 (1477.2–1480.1) | 666.2 / 877.9 / 886.0 | 302.5 / 660.9 / 827.7 | 11337.4 (10923.1–11751.7) | 486.2 (326.3–646.1) | 1230.0 (1229.0–1230.9) | 452.8 (397.3–508.2) | 23278.4 | 126.0 | 90.2 | 90.4 | 9977.5 | 0.0 | 493.0 | 4.0 / 0.5 |
| baseline-phone/phone/B | 2/2 | 3180.6 (2623.0–3738.2) | 13302.7 (11586.9–15018.6) | 1016.3 / 2905.0 / 2926.9 | 1070.1 / 2190.5 / 2977.4 | 17680.3 (17207.6–18152.9) | 912.0 (885.8–938.2) | 13035.3 (11334.9–14735.6) | 529.2 (518.5–539.8) | 15132.5 | 193.6 | 3517.7 | 3526.4 | 0.0 | 0.0 | — | 0.5 / 0.0 |
| baseline-phone/phone/C | 2/2 | 9455.9 (1055.5–17856.4) | 35854.3 (35776.4–35932.2) | 11584.7 / 18269.3 / 18290.2 | 13992.0 / 17760.4 / 18272.7 | 19744.1 (19488.3–20000.0) | 782.8 (491.6–1073.9) | 30953.5 (28943.0–32964.0) | 385.3 (358.3–412.3) | 35523.0 | 82.5 | 64.0 | 64.0 | 1558.0 | 176.0 | — | 1.0 / 0.0 |
| baseline-phone/phone/D | 2/2 | 6316.9 (6116.2–6517.6) | 7105.9 (6981.4–7230.4) | 837.8 / 974.8 / 993.7 | 432.3 / 904.7 / 1409.7 | 15628.6 (15427.9–15829.3) | 785.3 (770.5–800.2) | 6462.3 (6429.3–6495.2) | 737.3 (724.6–750.0) | 25443.4 | 115.2 | 194.8 | 209.3 | 0.0 | 0.0 | — | 0.0 / 0.0 |
| baseline-phone/phone/E | 2/2 | 6137.6 (6115.3–6159.8) | 6332.5 (6159.8–6505.2) | 632.7 / 750.4 / 768.7 | 207.7 / 509.9 / 614.3 | 8558.4 (8533.3–8583.4) | 257.5 (250.6–264.4) | 6014.4 (5131.7–6897.1) | 650.9 (629.3–672.5) | 87463.9 | 33.5 | 82.6 | 92.1 | 0.0 | 0.0 | — | 0.5 / 0.0 |
| baseline-phone/phone/F | 2/2 | 7380.8 (7225.7–7535.9) | 16347.5 (16278.1–16416.9) | 2126.9 / 5135.5 / 5323.6 | 782.2 / 2805.0 / 3527.9 | 18156.8 (17769.1–18544.4) | 2626.5 (2514.4–2738.6) | 15863.7 (15635.4–16092.0) | 1054.2 (830.8–1277.5) | 15922.3 | 184.0 | 3518.3 | 3522.7 | 0.0 | 0.0 | — | 1.5 / 0.0 |

## Per-run timing and load · Quinn BBR

Times below are ms. Ticker columns are worst one-second p99 / maximum over the run. >3 counts windows beyond the preflight p99 target. These receipts qualify close timing comparisons.

| Series / link / arm | Seed | Load start/end | Sender ticker p99/max (>3) | Receiver ticker p99/max (>3) | Relay ticker p99/max (>3) | Shaper forward p99/max | Shaper reverse p99 | Queue drops |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| baseline-phone/phone/A | 2002 | 89.9 / 92.4 | 4.8 / 16.0 (29) | 4.9 / 14.9 (30) | 4.8 / 14.5 (30) | 55.3 / 61.5 | 51.2 | 21 |
| baseline-phone/phone/A | 2012 | 98.6 / 106.4 | 5.1 / 16.7 (32) | 4.6 / 12.8 (32) | 4.6 / 16.9 (32) | 54.7 / 72.6 | 52.8 | 20 |
| baseline-phone/phone/B | 2002 | 92.4 / 91.5 | 5.0 / 12.6 (27) | 5.2 / 12.6 (26) | 5.2 / 10.8 (27) | 53.4 / 60.0 | 51.1 | 6451 |
| baseline-phone/phone/B | 2012 | 106.4 / 107.7 | 5.4 / 12.2 (26) | 5.0 / 11.8 (26) | 5.0 / 12.0 (28) | 53.4 / 60.7 | 49.1 | 6191 |
| baseline-phone/phone/C | 2002 | 68.0 / 80.9 | 5.1 / 19.5 (41) | 4.9 / 18.1 (40) | 5.1 / 18.9 (39) | 51.1 / 58.1 | 48.8 | 2 |
| baseline-phone/phone/C | 2012 | 106.4 / 110.3 | 5.4 / 11.4 (24) | 5.4 / 11.0 (25) | 5.6 / 11.9 (24) | 50.2 / 58.1 | 46.4 | 1 |
| baseline-phone/phone/D | 2002 | 68.0 / 78.3 | 5.0 / 14.7 (30) | 4.8 / 14.7 (29) | 5.1 / 14.9 (29) | 56.3 / 70.9 | 52.9 | 401 |
| baseline-phone/phone/D | 2012 | 91.3 / 93.5 | 4.8 / 14.3 (31) | 5.0 / 13.6 (33) | 4.9 / 12.1 (31) | 55.3 / 66.7 | 51.2 | 579 |
| baseline-phone/phone/E | 2002 | 78.3 / 91.3 | 5.0 / 16.5 (90) | 5.3 / 18.6 (87) | 5.1 / 18.3 (85) | 53.8 / 63.6 | 48.3 | 5 |
| baseline-phone/phone/E | 2012 | 91.5 / 106.4 | 5.9 / 19.7 (86) | 5.8 / 18.8 (87) | 5.8 / 15.0 (90) | 53.4 / 61.4 | 48.0 | 5 |
| baseline-phone/phone/F | 2002 | 80.9 / 89.9 | 5.0 / 19.0 (28) | 4.9 / 13.8 (29) | 5.0 / 14.9 (28) | 52.7 / 59.3 | 51.6 | 7315 |
| baseline-phone/phone/F | 2012 | 93.5 / 98.6 | 6.0 / 15.5 (25) | 5.4 / 12.5 (27) | 5.3 / 15.1 (28) | 53.4 / 61.1 | 50.0 | 6686 |
