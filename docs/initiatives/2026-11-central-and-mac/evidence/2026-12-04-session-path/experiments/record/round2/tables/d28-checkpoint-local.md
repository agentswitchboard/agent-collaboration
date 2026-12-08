# Deterministic checkpoint control — this Mac

OBSERVED — A WAL already over the automatic threshold starts with zero backfill. Only the following tiny commit's auto-checkpoint setting differs. NOOP checks the resulting counts without doing work. A pinned snapshot sits at the earlier 64-page payload. Explicit PASSIVE runs on a second connection after that reader releases. Time cells are median / maximum in ms across three repetitions. All cases check the before/after counts.

| Flush | Reader | Preloaded MB | Auto | N | Pre-commit frames | Backfill at commit return | Tiny COMMIT ms | Next PASSIVE ms | 1-min load |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| ordinary | none | 4.3 | off | 3 | 1120–1120 | 0–0 | 0.13 / 0.15 | 11.73 / 16.52 | 58.71–58.71 |
| ordinary | none | 4.3 | on | 3 | 1120–1120 | 1122–1122 | 10.34 / 14.32 | 0.008 / 0.019 | 58.71–58.71 |
| ordinary | none | 32.0 | off | 3 | 7890–7890 | 0–0 | 0.13 / 0.17 | 65.49 / 69.22 | 58.71–58.71 |
| ordinary | none | 32.0 | on | 3 | 7890–7890 | 7892–7892 | 90.12 / 104.85 | 0.008 / 0.015 | 58.71–58.71 |
| ordinary | pinned | 4.3 | off | 3 | 1120–1120 | 0–0 | 0.11 / 0.16 | 6.03 / 10.15 | 58.71–58.71 |
| ordinary | pinned | 4.3 | on | 3 | 1120–1120 | 67–67 | 0.44 / 0.55 | 6.52 / 6.72 | 58.71–58.71 |
| ordinary | pinned | 32.0 | off | 3 | 7890–7890 | 0–0 | 0.13 / 0.15 | 73.40 / 76.66 | 58.71–60.42 |
| ordinary | pinned | 32.0 | on | 3 | 7890–7890 | 67–67 | 0.68 / 0.70 | 58.73 / 62.53 | 58.71–60.42 |
| forced | none | 4.3 | off | 3 | 1120–1120 | 0–0 | 4.46 / 5.43 | 18.48 / 19.11 | 58.71–60.42 |
| forced | none | 4.3 | on | 3 | 1120–1120 | 1122–1122 | 22.04 / 24.64 | 0.011 / 0.022 | 58.71–60.42 |
| forced | none | 32.0 | off | 3 | 7890–7890 | 0–0 | 5.93 / 6.91 | 65.91 / 92.00 | 58.71–60.42 |
| forced | none | 32.0 | on | 3 | 7890–7890 | 7892–7892 | 71.07 / 84.50 | 0.009 / 0.023 | 58.71–60.42 |
| forced | pinned | 4.3 | off | 3 | 1120–1120 | 0–0 | 5.82 / 6.76 | 19.58 / 24.41 | 58.71–60.42 |
| forced | pinned | 4.3 | on | 3 | 1120–1120 | 67–67 | 12.22 / 34.67 | 24.18 / 33.33 | 58.71–60.42 |
| forced | pinned | 32.0 | off | 3 | 7890–7890 | 0–0 | 6.69 / 7.30 | 85.62 / 106.24 | 58.71–60.42 |
| forced | pinned | 32.0 | on | 3 | 7890–7890 | 67–67 | 6.09 / 21.63 | 77.42 / 89.81 | 58.71–60.42 |
