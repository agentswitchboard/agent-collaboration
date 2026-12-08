# D28 writer and live-release measurements — this Mac

OBSERVED — Times are milliseconds, p50 / p99 / maximum where shown. Read down the full event-release column for the 5 ms test. The measured path is offered fact to release by the dispatcher after writer reply. Deadline p99 also includes the source timer delay. Raw events are synthetic. Ordinary means WAL/FULL with fullfsync off, forced means fullfsync and checkpoint_fullfsync on. The action connection shares the file unless the mode says isolated.

## Main matrix

| Flush | Payload | Group ms | Runs × facts | Facts/tx | Event release | Deadline p99 | COMMIT | Action release | 1-min load |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| ordinary | markers | 0 | 2 × 912 | 1.00 | 0.33 / 10.43 / 41.82 | 13.66 | 0.072 / 2.35 / 19.58 | 0.24 / 10.68 / 32.14 | 24.18–39.99 |
| ordinary | markers | 1 | 2 × 912 | 1.95 | 1.58 / 16.35 / 47.65 | 20.75 | 0.12 / 3.46 / 46.07 | 0.31 / 16.88 / 85.62 | 23.05–40.02 |
| ordinary | markers | 5 | 2 × 912 | 2.38 | 5.78 / 25.95 / 33.24 | 29.09 | 0.14 / 6.86 / 27.03 | 0.45 / 12.43 / 25.30 | 26.02–40.72 |
| ordinary | markers | 20 | 2 × 912 | 3.11 | 20.88 / 138.12 / 270.07 | 139.36 | 0.13 / 13.89 / 46.92 | 0.33 / 20.33 / 197.60 | 33.58–42.24 |
| ordinary | whole | 0 | 2 × 912 | 1.00 | 0.34 / 8.02 / 33.34 | 12.51 | 0.070 / 2.55 / 22.15 | 0.23 / 11.79 / 40.76 | 34.96–40.08 |
| ordinary | whole | 1 | 2 × 912 | 1.93 | 1.56 / 13.02 / 29.79 | 17.15 | 0.094 / 3.87 / 21.64 | 0.22 / 6.36 / 25.26 | 29.18–39.94 |
| ordinary | whole | 5 | 2 × 912 | 2.34 | 5.36 / 18.13 / 51.57 | 22.27 | 0.11 / 4.79 / 24.19 | 0.22 / 15.39 / 83.33 | 23.03–35.81 |
| ordinary | whole | 20 | 2 × 912 | 3.08 | 20.61 / 29.49 / 88.32 | 32.49 | 0.12 / 4.03 / 16.75 | 0.24 / 8.87 / 32.69 | 20.42–35.74 |
| forced | markers | 0 | 2 × 912 | 1.00 | 11.57 / 90.29 / 150.00 | 93.06 | 4.82 / 17.80 / 66.05 | 6.09 / 138.07 / 313.49 | 20.42–26.82 |
| forced | markers | 1 | 2 × 912 | 2.04 | 7.18 / 42.21 / 121.62 | 43.88 | 4.61 / 19.55 / 47.07 | 5.11 / 36.23 / 103.92 | 16.91–30.51 |
| forced | markers | 5 | 2 × 912 | 2.40 | 10.18 / 37.30 / 76.31 | 40.75 | 4.73 / 25.41 / 49.57 | 5.16 / 40.16 / 130.21 | 16.90–29.69 |
| forced | markers | 20 | 2 × 912 | 3.15 | 25.50 / 56.15 / 119.86 | 61.66 | 4.72 / 24.61 / 29.53 | 5.14 / 30.25 / 74.82 | 13.96–33.38 |
| forced | whole | 0 | 2 × 912 | 1.00 | 9.45 / 40.32 / 72.69 | 41.75 | 4.51 / 10.92 / 26.70 | 5.24 / 57.08 / 138.99 | 12.10–28.20 |
| forced | whole | 1 | 2 × 912 | 2.01 | 6.88 / 52.37 / 96.72 | 52.74 | 4.65 / 23.97 / 95.30 | 5.09 / 44.99 / 164.40 | 14.52–26.37 |
| forced | whole | 5 | 2 × 912 | 2.39 | 10.34 / 52.91 / 126.52 | 53.46 | 4.64 / 20.81 / 116.41 | 5.00 / 30.58 / 128.45 | 16.22–31.21 |
| forced | whole | 20 | 2 × 912 | 3.32 | 27.73 / 314.32 / 506.59 | 315.54 | 6.03 / 47.01 / 158.68 | 7.98 / 132.10 / 320.82 | 19.87–35.10 |


## Existing item text and the waiting Open

OBSERVED — These are waits added by the committed item Open, only after the ready-to-send D29 packet was offered. The first packet is offered on the first provider piece. Later packets are offered at 100 ms spacing. 47 and 363/s are the two virtual piece rates. A zero signifies that a text packet had no outstanding Open gate. The separate source-timer column counts when the host failed to offer the packet on time.

| Flush | Payload | Group ms | First at 47/s | First at 363/s | Later live | Packets gated | Source timer p99 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| ordinary | markers | 0 | 0.000 / 0.000 / 0.000 | 0.000 / 0.000 / 0.000 | 0.000 / 0.000 / 0.000 | 0 | 1.69 |
| ordinary | markers | 1 | 0.000 / 20.08 / 20.08 | 0.000 / 8.67 / 8.67 | 0.000 / 0.000 / 0.000 | 17 | 13.63 |
| ordinary | markers | 5 | 0.000 / 0.036 / 0.036 | 3.20 / 17.71 / 17.71 | 0.000 / 0.000 / 0.000 | 49 | 10.08 |
| ordinary | markers | 20 | 0.000 / 12.03 / 12.03 | 17.99 / 71.75 / 71.75 | 0.000 / 0.000 / 0.000 | 65 | 3.48 |
| ordinary | whole | 0 | 0.000 / 0.000 / 0.000 | 0.000 / 9.42 / 9.42 | 0.000 / 0.000 / 0.000 | 4 | 5.95 |
| ordinary | whole | 1 | 0.000 / 0.000 / 0.000 | 0.000 / 0.000 / 0.000 | 0.000 / 0.000 / 0.000 | 0 | 2.04 |
| ordinary | whole | 5 | 0.000 / 0.000 / 0.000 | 2.75 / 9.78 / 9.78 | 0.000 / 0.000 / 0.000 | 48 | 14.76 |
| ordinary | whole | 20 | 0.000 / 10.15 / 10.15 | 18.00 / 84.50 / 84.50 | 0.000 / 0.000 / 0.000 | 65 | 5.68 |
| forced | markers | 0 | 0.000 / 48.91 / 48.91 | 6.34 / 105.70 / 105.70 | 0.000 / 0.000 / 5.53 | 59 | 4.09 |
| forced | markers | 1 | 0.000 / 11.17 / 11.17 | 4.25 / 39.98 / 39.98 | 0.000 / 0.000 / 0.000 | 53 | 6.54 |
| forced | markers | 5 | 0.000 / 15.59 / 15.59 | 8.65 / 31.49 / 31.49 | 0.000 / 0.000 / 0.000 | 55 | 13.05 |
| forced | markers | 20 | 5.33 / 28.59 / 28.59 | 23.75 / 52.10 / 52.10 | 0.000 / 0.000 / 0.000 | 91 | 4.26 |
| forced | whole | 0 | 0.000 / 11.10 / 11.10 | 3.09 / 30.30 / 30.30 | 0.000 / 0.000 / 0.000 | 52 | 2.66 |
| forced | whole | 1 | 0.000 / 6.28 / 6.28 | 3.43 / 74.94 / 74.94 | 0.000 / 0.000 / 0.000 | 49 | 6.72 |
| forced | whole | 5 | 0.000 / 0.040 / 0.040 | 8.36 / 41.97 / 41.97 | 0.000 / 0.000 / 0.000 | 49 | 9.42 |
| forced | whole | 20 | 7.93 / 127.14 / 127.14 | 27.10 / 236.04 / 236.04 | 0.000 / 0.000 / 136.08 | 95 | 2.48 |


## Whole-item checkpoints, action isolation and FTS

OBSERVED — All rows use a 1 ms group window. The reader pins an SQLite snapshot, then reads a 50-record page after its hold. Explicit PASSIVE checkpoint samples apply to background and inline only. Their peak debt counts frames at a sampled checkpoint and may miss later peaks.

| Flush | Checkpoint mode | FTS | Runs | Event release | Action release | COMMIT | Lock p99 | Group wait p99 | Reader hold p50 | Explicit CP | Max CP debt frames | Peak event WAL MiB | 1-min load |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| ordinary | auto | no | 2 | 1.56 / 13.02 / 29.79 | 0.22 / 6.36 / 25.26 | 0.094 / 3.87 / 21.64 | 0.17 | 5.12 | 685.81 | — | — | 4.87 | 29.18–39.94 |
| ordinary | background | no | 2 | 1.62 / 21.91 / 56.57 | 0.29 / 13.91 / 35.00 | 0.12 / 7.76 / 44.59 | 0.15 | 4.72 | 685.74 | 0.053 / 5.68 / 10.25 | 250 | 1.29 | 22.15–40.39 |
| ordinary | background | yes | 2 | 1.61 / 9.07 / 269.62 | 0.24 / 29.25 / 156.97 | 0.11 / 3.01 / 111.89 | 0.12 | 2.60 | 683.87 | 0.049 / 10.42 / 76.41 | 534 | 2.56 | 28.23–37.44 |
| ordinary | inline | no | 2 | 1.71 / 16.63 / 50.73 | 0.31 / 18.40 / 27.54 | 0.13 / 3.89 / 17.53 | 1.44 | 6.17 | 685.31 | 0.59 / 14.32 / 14.32 | 215 | 12.70 | 20.48–42.23 |
| ordinary | isolated | no | 2 | 1.61 / 26.07 / 65.40 | 0.27 / 18.17 / 121.72 | 0.12 / 6.95 / 29.10 | 0.098 | 8.50 | 685.47 | — | — | 4.71 | 20.48–45.24 |
| forced | auto | no | 2 | 6.88 / 52.37 / 96.72 | 5.09 / 44.99 / 164.40 | 4.65 / 23.97 / 95.30 | 10.96 | 2.64 | 684.97 | — | — | 4.54 | 14.52–26.37 |
| forced | background | no | 2 | 7.27 / 664.14 / 896.72 | 5.44 / 88.77 / 158.62 | 4.67 / 20.66 / 71.75 | 12.50 | 4.12 | 686.68 | 0.066 / 19.18 / 109.40 | 318 | 2.94 | 22.57–47.30 |
| forced | background | yes | 2 | 7.75 / 136.84 / 489.09 | 5.49 / 159.50 / 284.19 | 4.75 / 31.27 / 134.09 | 21.96 | 3.58 | 686.01 | 0.042 / 59.26 / 96.93 | 477 | 6.57 | 26.57–41.85 |
| forced | inline | no | 2 | 7.02 / 69.27 / 98.09 | 5.57 / 51.11 / 171.49 | 4.75 / 22.89 / 56.44 | 12.33 | 3.99 | 685.54 | 5.24 / 18.64 / 18.64 | 248 | 9.41 | 19.23–44.23 |
| forced | isolated | no | 2 | 7.33 / 116.29 / 200.42 | 5.55 / 374.51 / 429.99 | 4.89 / 65.29 / 153.52 | 0.17 | 2.78 | 686.22 | — | — | 4.72 | 21.60–37.02 |


## Visible transitions by kind, whole-item 1 ms

| Flush | Checkpoint mode | FTS | Open | Finish | Tool result | Permission open | Action-outcome event |
| --- | --- | --- | --- | --- | --- | --- | --- |
| ordinary | auto | no | 1.49 / 3.85 / 3.85 | 1.49 / 13.02 / 13.02 | 1.62 / 14.18 / 18.31 | 1.49 / 2.78 / 2.78 | 0.29 / 2.15 / 2.15 |
| ordinary | background | no | 1.58 / 22.81 / 22.81 | 1.68 / 56.57 / 56.57 | 1.70 / 17.65 / 46.19 | 1.64 / 14.06 / 14.06 | 1.65 / 20.34 / 20.34 |
| ordinary | background | yes | 1.51 / 9.82 / 9.82 | 1.58 / 269.62 / 269.62 | 1.79 / 5.22 / 11.81 | 1.50 / 2.52 / 2.52 | 1.39 / 5.97 / 5.97 |
| ordinary | inline | no | 1.58 / 6.69 / 6.69 | 1.58 / 10.49 / 10.49 | 1.76 / 16.62 / 17.74 | 1.57 / 8.02 / 8.02 | 1.50 / 10.15 / 10.15 |
| ordinary | isolated | no | 1.53 / 27.64 / 27.64 | 1.53 / 7.06 / 7.06 | 1.69 / 28.02 / 65.40 | 1.57 / 8.00 / 8.00 | 0.41 / 29.29 / 29.29 |
| forced | auto | no | 6.11 / 77.45 / 77.45 | 6.71 / 27.15 / 27.15 | 6.68 / 35.08 / 96.72 | 6.21 / 50.48 / 50.48 | 6.29 / 83.60 / 83.60 |
| forced | background | no | 7.55 / 894.42 / 894.42 | 8.24 / 837.82 / 837.82 | 7.12 / 766.51 / 896.72 | 6.66 / 787.74 / 787.74 | 9.79 / 594.24 / 594.24 |
| forced | background | yes | 7.34 / 92.03 / 92.03 | 6.93 / 181.46 / 181.46 | 7.60 / 90.71 / 257.19 | 6.67 / 27.04 / 27.04 | 9.17 / 98.19 / 98.19 |
| forced | inline | no | 6.85 / 66.03 / 66.03 | 7.73 / 48.33 / 48.33 | 6.73 / 83.80 / 83.81 | 6.94 / 27.12 / 27.12 | 6.99 / 42.02 / 42.02 |
| forced | isolated | no | 7.14 / 139.45 / 139.45 | 7.47 / 133.95 / 133.95 | 7.00 / 116.96 / 116.98 | 7.06 / 139.19 / 139.19 | 7.98 / 108.54 / 108.54 |


## Attribution for each whole-item 1 ms worst event

OBSERVED — Phase times add to the measured release, to rounding. Inline covers the explicit post-commit checkpoint in diagnostic mode. COMMIT in automatic mode can include a WAL sync and the auto-checkpoint. Queue-to-worker can include earlier writer work and OS scheduling. The pinned-reader flag means one snapshot was open when this transaction began; it does not establish causality.

| Flush | Checkpoint | FTS | Run | Worst event | Release | To worker | Group wait | BEGIN | SQL | COMMIT | After commit | Notify | Pinned |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| ordinary | auto | no | local-first | tool-result | 5.76 | 0.024 | 1.24 | 0.016 | 0.027 | 4.40 | 0.004 | 0.052 | yes |
| ordinary | auto | no | local-repeat | tool-open | 29.79 | 1.03 | 3.39 | 0.008 | 0.030 | 21.64 | 0.009 | 3.68 | no |
| ordinary | background | no | local-first | assistant-end | 56.57 | 0.52 | 4.74 | 0.027 | 48.77 | 2.02 | 0.003 | 0.49 | no |
| ordinary | background | no | local-controls | tool-result | 46.19 | 0.18 | 1.10 | 0.023 | 0.057 | 44.59 | 0.008 | 0.22 | no |
| ordinary | background | yes | local-first | assistant-end | 269.62 | 155.80 | 1.76 | 0.008 | 0.045 | 111.89 | 0.006 | 0.11 | yes |
| ordinary | background | yes | local-controls | turn-dispatch | 17.72 | 10.52 | 1.27 | 0.033 | 0.058 | 5.78 | 0.003 | 0.052 | no |
| ordinary | inline | no | local-first | turn-admitted | 50.73 | 6.57 | 28.14 | 0.027 | 0.058 | 2.51 | 0.012 | 13.42 | yes |
| ordinary | inline | no | local-controls | tool-result | 16.64 | 0.046 | 1.29 | 11.31 | 0.076 | 3.84 | 0.004 | 0.078 | no |
| ordinary | isolated | no | local-first | tool-result | 65.40 | 5.46 | 51.91 | 0.029 | 0.059 | 0.15 | 0.003 | 7.78 | yes |
| ordinary | isolated | no | local-controls | permission-settled | 30.59 | 0.045 | 1.28 | 0.019 | 0.028 | 29.10 | 0.005 | 0.11 | no |
| forced | auto | no | local-first | turn-end | 25.77 | 14.60 | 1.28 | 0.010 | 0.019 | 9.81 | 0.002 | 0.049 | no |
| forced | auto | no | local-repeat | tool-result | 96.72 | 0.034 | 1.24 | 0.020 | 0.059 | 95.30 | 0.003 | 0.060 | yes |
| forced | background | no | local-first | tool-result | 896.72 | 0.057 | 1.06 | 884.51 | 0.082 | 10.93 | 0.003 | 0.081 | yes |
| forced | background | no | local-controls | assistant-end | 31.98 | 8.72 | 1.33 | 0.016 | 0.056 | 21.76 | 0.006 | 0.092 | yes |
| forced | background | yes | local-first | turn-dispatch | 489.09 | 479.02 | 1.34 | 0.014 | 0.14 | 8.46 | 0.005 | 0.12 | no |
| forced | background | yes | local-controls | action-outcome | 81.85 | 5.92 | 1.89 | 0.019 | 0.048 | 62.67 | 0.008 | 11.29 | yes |
| forced | inline | no | local-first | turn-dispatch | 98.09 | 85.65 | 1.31 | 0.016 | 0.099 | 10.90 | 0.005 | 0.11 | yes |
| forced | inline | no | local-controls | tool-result | 83.81 | 0.057 | 1.31 | 57.70 | 0.083 | 24.58 | 0.006 | 0.073 | yes |
| forced | isolated | no | local-first | turn-end | 200.42 | 110.26 | 1.30 | 0.019 | 0.028 | 88.71 | 0.006 | 0.086 | no |
| forced | isolated | no | local-controls | turn-dispatch | 67.71 | 19.60 | 1.28 | 0.006 | 0.023 | 46.73 | 0.004 | 0.066 | no |


## Clock service

OBSERVED — Probe intervals are measured actual sleeps for a requested 1 ms before the suite. The busiest measured scheduler p99 across all cells in that suite is also shown. A late sleep is not excluded from an observed offer-to-release delay when it occurred on that path.

| Suite | nice | Probe p50/p99/max | Busiest measured tick p99 | Probe load |
| --- | --- | --- | --- | --- |
| local-first | 0 | 1.31 / 4.68 / 6.96 | 6.35 | 28.5/38.27/43.99 |
| local-repeat | 0 | 1.27 / 1.34 / 1.38 | 4.51 | 26.57/32.86/38.51 |
| local-controls | 0 | 1.27 / 1.33 / 1.39 | 3.72 | 37.75/32.78/36.12 |

