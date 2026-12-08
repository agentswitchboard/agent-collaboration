
### reconnect, cap

Per-run values: median (min..max) over runs. F live pooled over runs. Times in ms from the link returning (T_r).

| treatment | runs ok | F catch-up done | F current | F live median / p99 / worst (pooled) | F live p99 per run | F stalled >250 ms, ms per run | background current, last of B1..B5 | background live median / p99 (pooled) | F history done | all history done | switch: new view current after | bytes after T_r (MB) | bytes in first 10 s after T_r (MB) | exactly once | load |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| SCHED+DG-bbr | 5/5 | 129 (128..139) | 129 (128..139) | 25 / 36 / 93 | 36 36 36 36 36 | 0 0 0 0 0 | 635 (632..645) | 25 / 36 | 2540 (2534..2545) | 3671 (3670..3688) | - | 4.28 (4.28..4.29) | 4.00 (3.99..4.00) | 5/5 | 8.0..11.0 |
| ALONE-S-bbr | 5/5 | - | - | 25 / 26 / 75 | 26 26 26 27 27 | 0 0 0 0 0 | - | 25 / 26 | - | - | - | 0.40 (0.39..0.40) | 0.20 (0.19..0.20) | 0/5 | 8.2..11.0 |
| ALONE-DG-bbr | 5/5 | - | - | 25 / 26 / 47 | 26 26 26 26 27 | 0 0 0 0 0 | - | 25 / 26 | - | - | - | 0.56 (0.56..0.56) | 0.28 (0.28..0.28) | 0/5 | 8.0..11.0 |

### reconnect, good

Per-run values: median (min..max) over runs. F live pooled over runs. Times in ms from the link returning (T_r).

| treatment | runs ok | F catch-up done | F current | F live median / p99 / worst (pooled) | F live p99 per run | F stalled >250 ms, ms per run | background current, last of B1..B5 | background live median / p99 (pooled) | F history done | all history done | switch: new view current after | bytes after T_r (MB) | bytes in first 10 s after T_r (MB) | exactly once | load |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| SCHED+DG-bbr | 5/5 | 167 (91..242) | 167 (91..242) | 25 / 44 / 72 | 44 43 44 44 43 | 0 0 0 0 0 | 559 (366..611) | 25 / 80 | 1360 (1055..1475) | 1360 (1055..1475) | - | 4.29 (4.28..4.30) | 4.00 (4.00..4.02) | 5/5 | 8.2..11.0 |
| ALONE-S-bbr | 5/5 | - | - | 25 / 82 / 140 | 83 82 81 81 81 | 0 0 0 0 0 | - | 25 / 63 | - | - | - | 0.40 (0.40..0.40) | 0.20 (0.20..0.20) | 0/5 | 8.2..11.0 |
| ALONE-DG-bbr | 5/5 | - | - | 25 / 44 / 64 | 44 44 43 43 44 | 0 0 0 0 0 | - | 25 / 77 | - | - | - | 0.57 (0.57..0.57) | 0.28 (0.28..0.28) | 0/5 | 8.2..11.0 |

### reconnect, phone

Per-run values: median (min..max) over runs. F live pooled over runs. Times in ms from the link returning (T_r).

| treatment | runs ok | F catch-up done | F current | F live median / p99 / worst (pooled) | F live p99 per run | F stalled >250 ms, ms per run | background current, last of B1..B5 | background live median / p99 (pooled) | F history done | all history done | switch: new view current after | bytes after T_r (MB) | bytes in first 10 s after T_r (MB) | exactly once | load |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| SCHED+DG-bbr | 5/5 | 886 (741..1195) | 886 (741..1195) | 199 / 409 / 460 | 414 408 407 406 404 | 3966 4127 4048 3890 3924 | 3938 (3768..5349) | 316 / 844 | 20136 (17807..21102) | 24012 (23089..25034) | - | 4.54 (4.46..4.60) | 1.98 (1.75..2.11) | 5/5 | 8.2..11.0 |
| ALONE-S-bbr | 5/5 | - | - | 341 / 825 / 1195 | 799 832 764 828 994 | 12201 12003 12434 13946 13427 | - | 180 / 803 | - | - | - | 0.41 (0.41..0.42) | 0.20 (0.20..0.21) | 0/5 | 7.5..13.2 |
| ALONE-DG-bbr | 5/5 | - | - | 176 / 208 / 512 | 204 204 204 207 311 | 0 0 0 0 262 | - | 198 / 746 | - | - | - | 0.58 (0.58..0.58) | 0.29 (0.28..0.29) | 0/5 | 7.5..11.3 |
| SCHED+DG-cubic | 5/5 | 6992 (2009..12160) | 6992 (2009..12160) | 223 / 3212 / 4204 | 4012 1356 609 721 1000 | 7560 7550 7976 7632 7569 | 16226 (13992..24939) | 299 / 4963 | 38065 (33615..50351) | 56339 (50476..76905) | - | 4.11 (4.11..4.13) | 0.47 (0.26..0.76) | 5/5 | 8.0..11.0 |
