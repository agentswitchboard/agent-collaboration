# Tail recovery timing sweep

OBSERVED — Times are virtual milliseconds. A fresh result requires a validated scoped frame and, for confirmed actions, an applied original fact. Time pairs are median / observed maximum with delivered/selected counts. Unrecovered cases remain censored at 20 s. False launches are conditional on a same-seed wait-only End succeeding by that horizon. Costs count UDP payloads submitted in both directions on candidate associations before the winner or expiry, including retirement packets. [Definitions](FINDINGS.md)

## Trigger sweep, 3000 ms to one candidate

| Rule | Phone real p50/max | Worse real p50/max | Phone false/100 | Worse false/100 | False launches among eligible |
| --- | --- | --- | --- | --- | --- |
| wait | —/— (0/240) | —/— (0/240) | 0.0 | 0.0 | 0/480 · 0/456 |
| 250 | 876/2814 (236/240) | 1258/3195 (181/240) | 100.0 | 100.0 | 480/480 · 456/456 |
| 500 | 1132/2769 (236/240) | 1490/3423 (190/240) | 82.7 | 98.5 | 397/480 · 449/456 |
| 1000 | 1631/3609 (232/240) | 1985/3540 (180/240) | 71.3 | 85.7 | 342/480 · 391/456 |
| 2000 | 2630/4485 (232/240) | 2993/4987 (180/240) | 35.2 | 55.5 | 169/480 · 253/456 |
| 4000 | 4621/6441 (240/240) | 4991/6566 (179/240) | 6.3 | 25.7 | 30/480 · 117/456 |
| 8000 | 8638/10413 (228/240) | 8957/10563 (181/240) | 0.0 | 14.0 | 0/480 · 64/456 |
| rtt3 | 1524/3362 (225/240) | 2342/4132 (198/240) | 74.6 | 73.0 | 358/480 · 333/456 |
| gap4 | 999/4340 (226/240) | 2803/5677 (183/240) | 89.4 | 77.9 | 429/480 · 355/456 |
| race | 628/2878 (232/240) | 979/2944 (175/240) | 100.0 | 100.0 | 480/480 · 456/456 |

## Cost of false launches

| Rule | Link | False/eligible | Per 100 | New wins | Fresh censored | Candidate UDP B median/max | Slot occupied ms median/max | Fresh delta ms median/max | Faster/slower pairs | Follow-on p99 delta median/max (N) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| wait | phone | 0/480 | 0.0 | 0 | 0 | —/— | —/— | —/— | 0/0 | —/— (0) |
| wait | worse | 0/456 | 0.0 | 0 | 0 | —/— | —/— | —/— | 0/0 | —/— (0) |
| 250 | phone | 480/480 | 100.0 | 80 | 0 | 6000/15646 | 1259/3000 | 0/1638 | 96/36 | 0/814 (473) |
| 250 | worse | 456/456 | 100.0 | 97 | 4 | 7200/17646 | 1727/3000 | 0/14774 | 126/31 | 0/14615 (435) |
| 500 | phone | 397/480 | 82.7 | 91 | 0 | 7246/15646 | 1185/3000 | 0/1542 | 115/21 | 0/912 (391) |
| 500 | worse | 449/456 | 98.5 | 107 | 4 | 7200/16338 | 1381/3000 | 0/15825 | 139/28 | 0/15647 (428) |
| 1000 | phone | 342/480 | 71.3 | 133 | 0 | 7799/15646 | 652/3000 | 0/508 | 145/15 | 0/441 (336) |
| 1000 | worse | 391/456 | 85.7 | 140 | 1 | 8246/15311 | 992/3000 | 0/1092 | 162/22 | 0/853 (375) |
| 2000 | phone | 169/480 | 35.2 | 85 | 0 | 9923/15646 | 619/3000 | -34/367 | 93/19 | -536/104 (162) |
| 2000 | worse | 253/456 | 55.5 | 109 | 1 | 10221/16846 | 990/3000 | 0/2724 | 124/22 | 0/2614 (237) |
| 4000 | phone | 30/480 | 6.3 | 18 | 0 | 10072/13246 | 620/3000 | -515/2124 | 22/2 | -3782/1813 (29) |
| 4000 | worse | 117/456 | 25.7 | 67 | 1 | 10370/16846 | 980/3000 | -982/14822 | 76/13 | -4262/16212 (105) |
| 8000 | phone | 0/480 | 0.0 | 0 | 0 | —/— | —/— | —/— | 0/0 | —/— (0) |
| 8000 | worse | 64/456 | 14.0 | 43 | 1 | 10552/15182 | 1001/3000 | -3383/2698 | 47/8 | -11868/1271 (55) |
| rtt3 | phone | 358/480 | 74.6 | 117 | 0 | 7767/16846 | 698/3000 | 0/644 | 131/21 | 0/280 (352) |
| rtt3 | worse | 333/456 | 73.0 | 114 | 0 | 8400/16335 | 988/3000 | 0/3039 | 128/22 | 0/3281 (320) |
| gap4 | phone | 429/480 | 89.4 | 85 | 0 | 6315/15646 | 1091/3000 | 0/1672 | 108/37 | 0/624 (423) |
| gap4 | worse | 355/456 | 77.9 | 99 | 4 | 8004/19515 | 1108/3000 | 0/10670 | 127/27 | 0/11606 (337) |
| race | phone | 480/480 | 100.0 | 57 | 0 | 9563/20147 | 1544/3000 | 0/2165 | 94/51 | 0/2029 (472) |
| race | worse | 456/456 | 100.0 | 77 | 3 | 10661/20340 | 1989/3000 | 0/14837 | 112/44 | 0/16209 (437) |

## Library and controller sensitivity

| Stack | Link | Rule | Held stream p50/max | Held association p50/max | False launch |
| --- | --- | --- | --- | --- | --- |
| quinn-cubic | phone | wait | —/— (0/30) | —/— (0/30) | 0/120 |
| quinn-cubic | phone | 250 | 872/2496 (29/30) | 872/2496 (29/30) | 120/120 |
| quinn-cubic | phone | 500 | 1132/1553 (29/30) | 1124/1553 (29/30) | 99/120 |
| quinn-cubic | phone | 1000 | 1626/3609 (30/30) | 1626/3609 (30/30) | 81/120 |
| quinn-cubic | phone | 2000 | 2629/4485 (30/30) | 2629/4485 (30/30) | 28/120 |
| quinn-cubic | phone | 4000 | 4619/6431 (30/30) | 4611/6441 (30/30) | 2/120 |
| quinn-cubic | phone | 8000 | 8627/10203 (28/30) | 8627/10203 (28/30) | 0/120 |
| quinn-cubic | phone | rtt3 | 1520/2820 (29/30) | 1520/2820 (29/30) | 84/120 |
| quinn-cubic | phone | gap4 | 1213/4340 (29/30) | 1213/4306 (28/30) | 109/120 |
| quinn-cubic | phone | race | 649/2613 (29/30) | 649/2613 (29/30) | 120/120 |
| quinn-cubic | worse | wait | —/— (0/30) | —/— (0/30) | 0/120 |
| quinn-cubic | worse | 250 | 1249/2657 (22/30) | 1239/2657 (22/30) | 120/120 |
| quinn-cubic | worse | 500 | 1476/3304 (25/30) | 1476/3304 (25/30) | 120/120 |
| quinn-cubic | worse | 1000 | 1985/3495 (24/30) | 1988/3495 (24/30) | 97/120 |
| quinn-cubic | worse | 2000 | 2993/4987 (22/30) | 2993/3987 (22/30) | 65/120 |
| quinn-cubic | worse | 4000 | 5020/6440 (24/30) | 5007/6440 (24/30) | 21/120 |
| quinn-cubic | worse | 8000 | 8967/10331 (23/30) | 8968/10331 (23/30) | 3/120 |
| quinn-cubic | worse | rtt3 | 2377/4038 (25/30) | 2372/4038 (25/30) | 83/120 |
| quinn-cubic | worse | gap4 | 2936/5308 (23/30) | 2936/5308 (23/30) | 90/120 |
| quinn-cubic | worse | race | 968/2944 (23/30) | 968/2944 (24/30) | 120/120 |
| quinn-bbr | phone | wait | —/— (0/30) | —/— (0/30) | 0/120 |
| quinn-bbr | phone | 250 | 872/2496 (29/30) | 872/2496 (29/30) | 120/120 |
| quinn-bbr | phone | 500 | 1124/1534 (29/30) | 1124/1553 (29/30) | 85/120 |
| quinn-bbr | phone | 1000 | 1626/3609 (30/30) | 1626/3609 (30/30) | 64/120 |
| quinn-bbr | phone | 2000 | 2631/4485 (30/30) | 2629/4485 (30/30) | 17/120 |
| quinn-bbr | phone | 4000 | 4619/6431 (30/30) | 4611/6441 (30/30) | 0/120 |
| quinn-bbr | phone | 8000 | 8627/10203 (28/30) | 8627/10203 (28/30) | 0/120 |
| quinn-bbr | phone | rtt3 | 1520/2820 (29/30) | 1520/2820 (29/30) | 69/120 |
| quinn-bbr | phone | gap4 | 1213/4340 (28/30) | 1213/4306 (28/30) | 95/120 |
| quinn-bbr | phone | race | 649/2613 (29/30) | 649/2613 (29/30) | 120/120 |
| quinn-bbr | worse | wait | —/— (0/30) | —/— (0/30) | 0/120 |
| quinn-bbr | worse | 250 | 1250/3195 (23/30) | 1239/2657 (22/30) | 120/120 |
| quinn-bbr | worse | 500 | 1491/3393 (25/30) | 1476/3304 (25/30) | 113/120 |
| quinn-bbr | worse | 1000 | 1988/3540 (24/30) | 1988/3495 (24/30) | 93/120 |
| quinn-bbr | worse | 2000 | 2993/3987 (22/30) | 2993/3987 (22/30) | 39/120 |
| quinn-bbr | worse | 4000 | 5020/6440 (24/30) | 5007/6440 (24/30) | 4/120 |
| quinn-bbr | worse | 8000 | 8968/10331 (23/30) | 8968/10331 (23/30) | 0/120 |
| quinn-bbr | worse | rtt3 | 2372/4132 (25/30) | 2358/4038 (24/30) | 65/120 |
| quinn-bbr | worse | gap4 | 2831/5677 (26/30) | 2831/5308 (26/30) | 81/120 |
| quinn-bbr | worse | race | 969/2944 (24/30) | 968/2944 (24/30) | 120/120 |
| quiche-cubic | phone | wait | —/— (0/30) | —/— (0/30) | 0/120 |
| quiche-cubic | phone | 250 | 877/2814 (30/30) | 877/2814 (30/30) | 120/120 |
| quiche-cubic | phone | 500 | 1133/2769 (30/30) | 1133/2769 (30/30) | 93/120 |
| quiche-cubic | phone | 1000 | 1631/2835 (28/30) | 1631/2835 (28/30) | 77/120 |
| quiche-cubic | phone | 2000 | 2628/3939 (28/30) | 2628/3939 (28/30) | 26/120 |
| quiche-cubic | phone | 4000 | 4622/6242 (30/30) | 4622/6242 (30/30) | 3/120 |
| quiche-cubic | phone | 8000 | 8645/10413 (29/30) | 8645/10413 (29/30) | 0/120 |
| quiche-cubic | phone | rtt3 | 1570/3075 (27/30) | 1570/3075 (27/30) | 85/120 |
| quiche-cubic | phone | gap4 | 991/2506 (27/30) | 991/2506 (28/30) | 105/120 |
| quiche-cubic | phone | race | 628/2826 (29/30) | 628/2826 (29/30) | 120/120 |
| quiche-cubic | worse | wait | —/— (0/30) | —/— (0/30) | 0/120 |
| quiche-cubic | worse | 250 | 1258/2667 (23/30) | 1265/2667 (23/30) | 120/120 |
| quiche-cubic | worse | 500 | 1492/2925 (22/30) | 1484/3397 (22/30) | 120/120 |
| quiche-cubic | worse | 1000 | 1980/3352 (21/30) | 1980/3352 (21/30) | 107/120 |
| quiche-cubic | worse | 2000 | 2955/4271 (23/30) | 2955/4363 (23/30) | 57/120 |
| quiche-cubic | worse | 4000 | 4973/5599 (20/30) | 4973/5575 (20/30) | 17/120 |
| quiche-cubic | worse | 8000 | 8944/10468 (23/30) | 8939/10333 (22/30) | 5/120 |
| quiche-cubic | worse | rtt3 | 2335/3970 (22/30) | 2329/3970 (25/30) | 92/120 |
| quiche-cubic | worse | gap4 | 2585/5024 (20/30) | 2790/5024 (19/30) | 89/120 |
| quiche-cubic | worse | race | 999/2431 (20/30) | 979/2511 (20/30) | 120/120 |
| quiche-bbr2 | phone | wait | —/— (0/30) | —/— (0/30) | 0/120 |
| quiche-bbr2 | phone | 250 | 877/2814 (30/30) | 877/2814 (30/30) | 120/120 |
| quiche-bbr2 | phone | 500 | 1133/2769 (30/30) | 1133/2769 (30/30) | 120/120 |
| quiche-bbr2 | phone | 1000 | 1631/2856 (28/30) | 1631/2856 (28/30) | 120/120 |
| quiche-bbr2 | phone | 2000 | 2628/4045 (28/30) | 2628/4045 (28/30) | 98/120 |
| quiche-bbr2 | phone | 4000 | 4622/6173 (30/30) | 4622/6242 (30/30) | 25/120 |
| quiche-bbr2 | phone | 8000 | 8645/10413 (29/30) | 8645/10413 (29/30) | 0/120 |
| quiche-bbr2 | phone | rtt3 | 1542/3362 (27/30) | 1542/3362 (28/30) | 120/120 |
| quiche-bbr2 | phone | gap4 | 980/3562 (29/30) | 963/3562 (29/30) | 120/120 |
| quiche-bbr2 | phone | race | 628/2878 (29/30) | 628/2878 (29/30) | 120/120 |
| quiche-bbr2 | worse | wait | —/— (0/30) | —/— (0/30) | 0/96 |
| quiche-bbr2 | worse | 250 | 1265/2747 (23/30) | 1265/2747 (23/30) | 96/96 |
| quiche-bbr2 | worse | 500 | 1490/3423 (23/30) | 1490/3423 (23/30) | 96/96 |
| quiche-bbr2 | worse | 1000 | 1980/3486 (21/30) | 1980/3486 (21/30) | 94/96 |
| quiche-bbr2 | worse | 2000 | 2955/4379 (23/30) | 2955/4379 (23/30) | 92/96 |
| quiche-bbr2 | worse | 4000 | 4982/6566 (22/30) | 4981/6566 (21/30) | 75/96 |
| quiche-bbr2 | worse | 8000 | 8939/10563 (22/30) | 8939/10563 (22/30) | 56/96 |
| quiche-bbr2 | worse | rtt3 | 2330/4116 (26/30) | 2335/4116 (26/30) | 93/96 |
| quiche-bbr2 | worse | gap4 | 1657/3911 (22/30) | 1985/3958 (24/30) | 95/96 |
| quiche-bbr2 | worse | race | 979/2514 (20/30) | 979/2514 (20/30) | 96/96 |

## Benign strata

| Rule | Link | Stratum | False/eligible | Per 100 | Worst candidate UDP B | Worst paired fresh delta |
| --- | --- | --- | --- | --- | --- | --- |
| wait | phone | ordinary | 0/80 | 0.0 | — | — |
| wait | phone | short-fade | 0/80 | 0.0 | — | — |
| wait | phone | medium-fade | 0/80 | 0.0 | — | — |
| wait | phone | long-fade | 0/80 | 0.0 | — | — |
| wait | phone | queue | 0/80 | 0.0 | — | — |
| wait | phone | reverse-fade | 0/80 | 0.0 | — | — |
| wait | worse | ordinary | 0/78 | 0.0 | — | — |
| wait | worse | short-fade | 0/76 | 0.0 | — | — |
| wait | worse | medium-fade | 0/74 | 0.0 | — | — |
| wait | worse | long-fade | 0/76 | 0.0 | — | — |
| wait | worse | queue | 0/76 | 0.0 | — | — |
| wait | worse | reverse-fade | 0/76 | 0.0 | — | — |
| 250 | phone | ordinary | 80/80 | 100.0 | 13246 | 80 |
| 250 | phone | short-fade | 80/80 | 100.0 | 15646 | 873 |
| 250 | phone | medium-fade | 80/80 | 100.0 | 14908 | 137 |
| 250 | phone | long-fade | 80/80 | 100.0 | 7200 | 1638 |
| 250 | phone | queue | 80/80 | 100.0 | 15646 | 814 |
| 250 | phone | reverse-fade | 80/80 | 100.0 | 12505 | 46 |
| 250 | worse | ordinary | 78/78 | 100.0 | 15646 | 5228 |
| 250 | worse | short-fade | 76/76 | 100.0 | 14925 | 2121 |
| 250 | worse | medium-fade | 74/74 | 100.0 | 17586 | 6907 |
| 250 | worse | long-fade | 76/76 | 100.0 | 7200 | 14774 |
| 250 | worse | queue | 76/76 | 100.0 | 17646 | 1092 |
| 250 | worse | reverse-fade | 76/76 | 100.0 | 15074 | 543 |
| 500 | phone | ordinary | 37/80 | 46.3 | 11868 | 0 |
| 500 | phone | short-fade | 74/80 | 92.5 | 15646 | 72 |
| 500 | phone | medium-fade | 79/80 | 98.8 | 13672 | 37 |
| 500 | phone | long-fade | 79/80 | 98.8 | 13672 | 1542 |
| 500 | phone | queue | 80/80 | 100.0 | 15646 | 33 |
| 500 | phone | reverse-fade | 48/80 | 60.0 | 12654 | 46 |
| 500 | worse | ordinary | 74/78 | 94.9 | 12828 | 441 |
| 500 | worse | short-fade | 76/76 | 100.0 | 13471 | 1372 |
| 500 | worse | medium-fade | 74/74 | 100.0 | 16301 | 1 |
| 500 | worse | long-fade | 76/76 | 100.0 | 12983 | 15825 |
| 500 | worse | queue | 76/76 | 100.0 | 16338 | 284 |
| 500 | worse | reverse-fade | 73/76 | 96.1 | 14168 | 475 |
| 1000 | phone | ordinary | 23/80 | 28.8 | 11810 | 10 |
| 1000 | phone | short-fade | 54/80 | 67.5 | 11521 | 44 |
| 1000 | phone | medium-fade | 79/80 | 98.8 | 14421 | 50 |
| 1000 | phone | long-fade | 79/80 | 98.8 | 15646 | 508 |
| 1000 | phone | queue | 68/80 | 85.0 | 10357 | 48 |
| 1000 | phone | reverse-fade | 39/80 | 48.8 | 12685 | 39 |
| 1000 | worse | ordinary | 40/78 | 51.3 | 14239 | 608 |
| 1000 | worse | short-fade | 73/76 | 96.1 | 15311 | 81 |
| 1000 | worse | medium-fade | 73/74 | 98.6 | 14649 | 91 |
| 1000 | worse | long-fade | 76/76 | 100.0 | 14284 | 693 |
| 1000 | worse | queue | 74/76 | 97.4 | 12952 | 1092 |
| 1000 | worse | reverse-fade | 55/76 | 72.4 | 14620 | 162 |
| 2000 | phone | ordinary | 15/80 | 18.8 | 10105 | 41 |
| 2000 | phone | short-fade | 14/80 | 17.5 | 15646 | 178 |
| 2000 | phone | medium-fade | 30/80 | 37.5 | 12046 | 367 |
| 2000 | phone | long-fade | 73/80 | 91.3 | 12877 | 47 |
| 2000 | phone | queue | 19/80 | 23.8 | 10254 | 31 |
| 2000 | phone | reverse-fade | 18/80 | 22.5 | 10221 | 45 |
| 2000 | worse | ordinary | 24/78 | 30.8 | 16335 | 520 |
| 2000 | worse | short-fade | 31/76 | 40.8 | 16846 | 492 |
| 2000 | worse | medium-fade | 52/74 | 70.3 | 14065 | 2724 |
| 2000 | worse | long-fade | 76/76 | 100.0 | 15605 | 1237 |
| 2000 | worse | queue | 38/76 | 50.0 | 13246 | 988 |
| 2000 | worse | reverse-fade | 32/76 | 42.1 | 15137 | 542 |
| 4000 | phone | ordinary | 2/80 | 2.5 | 10074 | -434 |
| 4000 | phone | short-fade | 2/80 | 2.5 | 10072 | 0 |
| 4000 | phone | medium-fade | 5/80 | 6.3 | 13246 | 2124 |
| 4000 | phone | long-fade | 17/80 | 21.3 | 12337 | 0 |
| 4000 | phone | queue | 2/80 | 2.5 | 10072 | -149 |
| 4000 | phone | reverse-fade | 2/80 | 2.5 | 11913 | -5 |
| 4000 | worse | ordinary | 19/78 | 24.4 | 13165 | 231 |
| 4000 | worse | short-fade | 14/76 | 18.4 | 13980 | 1360 |
| 4000 | worse | medium-fade | 18/74 | 24.3 | 11994 | 0 |
| 4000 | worse | long-fade | 41/76 | 53.9 | 16846 | 14822 |
| 4000 | worse | queue | 10/76 | 13.2 | 14446 | 1 |
| 4000 | worse | reverse-fade | 15/76 | 19.7 | 14375 | 76 |
| 8000 | phone | ordinary | 0/80 | 0.0 | — | — |
| 8000 | phone | short-fade | 0/80 | 0.0 | — | — |
| 8000 | phone | medium-fade | 0/80 | 0.0 | — | — |
| 8000 | phone | long-fade | 0/80 | 0.0 | — | — |
| 8000 | phone | queue | 0/80 | 0.0 | — | — |
| 8000 | phone | reverse-fade | 0/80 | 0.0 | — | — |
| 8000 | worse | ordinary | 15/78 | 19.2 | 13357 | 211 |
| 8000 | worse | short-fade | 9/76 | 11.8 | 14446 | 0 |
| 8000 | worse | medium-fade | 9/74 | 12.2 | 15182 | 2698 |
| 8000 | worse | long-fade | 17/76 | 22.4 | 13344 | 724 |
| 8000 | worse | queue | 8/76 | 10.5 | 11846 | 0 |
| 8000 | worse | reverse-fade | 6/76 | 7.9 | 13246 | 1322 |
| rtt3 | phone | ordinary | 26/80 | 32.5 | 15646 | 644 |
| rtt3 | phone | short-fade | 61/80 | 76.3 | 14446 | 178 |
| rtt3 | phone | medium-fade | 79/80 | 98.8 | 14152 | 472 |
| rtt3 | phone | long-fade | 79/80 | 98.8 | 16846 | 35 |
| rtt3 | phone | queue | 72/80 | 90.0 | 12419 | 5 |
| rtt3 | phone | reverse-fade | 41/80 | 51.3 | 12685 | 46 |
| rtt3 | worse | ordinary | 29/78 | 37.2 | 14027 | 211 |
| rtt3 | worse | short-fade | 55/76 | 72.4 | 15646 | 3039 |
| rtt3 | worse | medium-fade | 70/74 | 94.6 | 16335 | 127 |
| rtt3 | worse | long-fade | 76/76 | 100.0 | 13294 | 323 |
| rtt3 | worse | queue | 63/76 | 82.9 | 15646 | 392 |
| rtt3 | worse | reverse-fade | 40/76 | 52.6 | 14298 | 72 |
| gap4 | phone | ordinary | 62/80 | 77.5 | 15646 | 41 |
| gap4 | phone | short-fade | 67/80 | 83.8 | 15646 | 942 |
| gap4 | phone | medium-fade | 76/80 | 95.0 | 14213 | 18 |
| gap4 | phone | long-fade | 79/80 | 98.8 | 13523 | 1672 |
| gap4 | phone | queue | 76/80 | 95.0 | 15646 | 44 |
| gap4 | phone | reverse-fade | 69/80 | 86.3 | 12685 | 334 |
| gap4 | worse | ordinary | 44/78 | 56.4 | 13246 | 411 |
| gap4 | worse | short-fade | 57/76 | 75.0 | 19515 | 592 |
| gap4 | worse | medium-fade | 63/74 | 85.1 | 16240 | 10670 |
| gap4 | worse | long-fade | 76/76 | 100.0 | 15942 | 2170 |
| gap4 | worse | queue | 61/76 | 80.3 | 15707 | 2000 |
| gap4 | worse | reverse-fade | 54/76 | 71.1 | 14269 | 5470 |
| race | phone | ordinary | 80/80 | 100.0 | 13705 | 39 |
| race | phone | short-fade | 80/80 | 100.0 | 20147 | 124 |
| race | phone | medium-fade | 80/80 | 100.0 | 18776 | 2165 |
| race | phone | long-fade | 80/80 | 100.0 | 13148 | 620 |
| race | phone | queue | 80/80 | 100.0 | 15847 | 2157 |
| race | phone | reverse-fade | 80/80 | 100.0 | 15682 | 46 |
| race | worse | ordinary | 78/78 | 100.0 | 17051 | 399 |
| race | worse | short-fade | 76/76 | 100.0 | 18948 | 1360 |
| race | worse | medium-fade | 74/74 | 100.0 | 17595 | 1697 |
| race | worse | long-fade | 76/76 | 100.0 | 11630 | 14837 |
| race | worse | queue | 76/76 | 100.0 | 20340 | 1092 |
| race | worse | reverse-fade | 76/76 | 100.0 | 17145 | 684 |

## Independent candidate duration sweep

| Rule | Link | Attempt ms | Real p50/max | False/eligible | False worst UDP B | Candidate expiry all |
| --- | --- | --- | --- | --- | --- | --- |
| 250 | phone | 750 | 856/919 (68/96) | 96/96 | 10105 | 99 |
| 250 | phone | 1500 | 863/1263 (76/96) | 96/96 | 13943 | 65 |
| 250 | phone | 3000 | 881/2814 (92/96) | 96/96 | 15646 | 18 |
| 250 | phone | 8000 | 881/3422 (96/96) | 96/96 | 22593 | 0 |
| 250 | phone | 12000 | 881/3422 (96/96) | 96/96 | 22593 | 0 |
| 250 | worse | 750 | —/— (0/96) | 92/92 | 9639 | 180 |
| 250 | worse | 1500 | 1205/1304 (68/96) | 92/92 | 12046 | 77 |
| 250 | worse | 3000 | 1205/1304 (68/96) | 92/92 | 16264 | 52 |
| 250 | worse | 8000 | 1254/7788 (93/96) | 92/92 | 20218 | 3 |
| 250 | worse | 12000 | 1254/8373 (94/96) | 92/92 | 20218 | 2 |
| 500 | phone | 750 | 1124/1206 (76/96) | 79/96 | 10719 | 76 |
| 500 | phone | 1500 | 1128/1553 (88/96) | 79/96 | 14485 | 37 |
| 500 | phone | 3000 | 1128/2769 (92/96) | 79/96 | 15646 | 14 |
| 500 | phone | 8000 | 1140/6936 (96/96) | 79/96 | 18046 | 0 |
| 500 | phone | 12000 | 1140/6936 (96/96) | 79/96 | 16105 | 0 |
| 500 | worse | 750 | —/— (0/96) | 91/92 | 9639 | 171 |
| 500 | worse | 1500 | 1484/1946 (56/96) | 91/92 | 12046 | 83 |
| 500 | worse | 3000 | 1494/3052 (76/96) | 91/92 | 16338 | 45 |
| 500 | worse | 8000 | 1558/7871 (92/96) | 91/92 | 21646 | 7 |
| 500 | worse | 12000 | 1558/7871 (92/96) | 91/92 | 18827 | 6 |
| 1000 | phone | 750 | 1619/1660 (76/96) | 75/96 | 10595 | 42 |
| 1000 | phone | 1500 | 1619/1877 (80/96) | 75/96 | 11810 | 32 |
| 1000 | phone | 3000 | 1629/2856 (92/96) | 75/96 | 12505 | 11 |
| 1000 | phone | 8000 | 1631/4917 (96/96) | 75/96 | 18990 | 0 |
| 1000 | phone | 12000 | 1631/4917 (96/96) | 75/96 | 18990 | 0 |
| 1000 | worse | 750 | —/— (0/96) | 79/92 | 9937 | 152 |
| 1000 | worse | 1500 | 1947/2327 (60/96) | 80/92 | 12046 | 64 |
| 1000 | worse | 3000 | 1953/3406 (68/96) | 81/92 | 14641 | 44 |
| 1000 | worse | 8000 | 1955/7907 (84/96) | 80/92 | 17345 | 14 |
| 1000 | worse | 12000 | 1991/9945 (92/96) | 81/92 | 20524 | 4 |
| 2000 | phone | 750 | 2594/2686 (80/96) | 37/96 | 10254 | 30 |
| 2000 | phone | 1500 | 2594/2686 (80/96) | 37/96 | 13246 | 24 |
| 2000 | phone | 3000 | 2614/4485 (96/96) | 38/96 | 12505 | 1 |
| 2000 | phone | 8000 | 2614/4485 (96/96) | 37/96 | 13242 | 0 |
| 2000 | phone | 12000 | 2614/4485 (96/96) | 37/96 | 13969 | 0 |
| 2000 | worse | 750 | —/— (0/96) | 44/92 | 9788 | 135 |
| 2000 | worse | 1500 | 3014/3080 (52/96) | 44/92 | 12917 | 61 |
| 2000 | worse | 3000 | 3016/3987 (60/96) | 45/92 | 15605 | 40 |
| 2000 | worse | 8000 | 3054/8689 (92/96) | 44/92 | 15605 | 4 |
| 2000 | worse | 12000 | 3054/11650 (96/96) | 45/92 | 15605 | 0 |
| 4000 | phone | 750 | 4611/4698 (92/96) | 12/96 | 10477 | 6 |
| 4000 | phone | 1500 | 4611/4698 (92/96) | 12/96 | 11752 | 5 |
| 4000 | phone | 3000 | 4611/6441 (96/96) | 12/96 | 12337 | 0 |
| 4000 | phone | 8000 | 4611/6441 (96/96) | 12/96 | 12337 | 0 |
| 4000 | phone | 12000 | 4611/6441 (96/96) | 12/96 | 12337 | 0 |
| 4000 | worse | 750 | —/— (0/96) | 24/92 | 9788 | 122 |
| 4000 | worse | 1500 | 4931/5498 (61/96) | 24/92 | 12205 | 47 |
| 4000 | worse | 3000 | 4964/6566 (75/96) | 24/92 | 12739 | 27 |
| 4000 | worse | 8000 | 4981/8219 (86/96) | 26/92 | 15684 | 12 |
| 4000 | worse | 12000 | 4990/13017 (90/96) | 23/92 | 18318 | 7 |
| 8000 | phone | 750 | 8629/8665 (72/96) | 1/96 | 9923 | 24 |
| 8000 | phone | 1500 | 8629/8665 (72/96) | 1/96 | 9923 | 24 |
| 8000 | phone | 3000 | 8645/10413 (84/96) | 0/96 | — | 12 |
| 8000 | phone | 8000 | 8647/11986 (96/96) | 1/96 | 9923 | 0 |
| 8000 | phone | 12000 | 8647/11986 (96/96) | 1/96 | 9923 | 0 |
| 8000 | worse | 750 | —/— (0/96) | 10/92 | 9788 | 110 |
| 8000 | worse | 1500 | 8948/9476 (64/96) | 9/92 | 11889 | 35 |
| 8000 | worse | 3000 | 8952/9759 (69/96) | 9/92 | 11846 | 29 |
| 8000 | worse | 8000 | 9012/15896 (92/96) | 10/92 | 11846 | 5 |
| 8000 | worse | 12000 | 9012/15896 (92/96) | 9/92 | 11846 | 4 |
| rtt3 | phone | 750 | 1514/1701 (77/96) | 76/96 | 10221 | 49 |
| rtt3 | phone | 1500 | 1514/1873 (77/96) | 76/96 | 13246 | 41 |
| rtt3 | phone | 3000 | 1522/3362 (87/96) | 76/96 | 14152 | 17 |
| rtt3 | phone | 8000 | 1524/7020 (96/96) | 76/96 | 16254 | 0 |
| rtt3 | phone | 12000 | 1524/7020 (96/96) | 76/96 | 16105 | 0 |
| rtt3 | worse | 750 | —/— (0/96) | 63/92 | 9788 | 143 |
| rtt3 | worse | 1500 | 2330/2819 (72/96) | 64/92 | 10772 | 47 |
| rtt3 | worse | 3000 | 2335/3806 (73/96) | 63/92 | 12828 | 34 |
| rtt3 | worse | 8000 | 2339/9117 (91/96) | 64/92 | 16221 | 5 |
| rtt3 | worse | 12000 | 2342/10521 (93/96) | 63/92 | 16221 | 3 |
| gap4 | phone | 750 | 911/2437 (65/96) | 79/96 | 10105 | 86 |
| gap4 | phone | 1500 | 913/2741 (74/96) | 79/96 | 13246 | 54 |
| gap4 | phone | 3000 | 932/2741 (87/96) | 79/96 | 15646 | 18 |
| gap4 | phone | 8000 | 951/4245 (96/96) | 79/96 | 24039 | 1 |
| gap4 | phone | 12000 | 951/4245 (96/96) | 79/96 | 24652 | 0 |
| gap4 | worse | 750 | —/— (0/96) | 70/92 | 9937 | 157 |
| gap4 | worse | 1500 | 1492/3783 (43/96) | 70/92 | 12046 | 81 |
| gap4 | worse | 3000 | 2790/5134 (69/96) | 70/92 | 15646 | 43 |
| gap4 | worse | 8000 | 3096/10010 (86/96) | 71/92 | 20398 | 10 |
| gap4 | worse | 12000 | 3280/12722 (93/96) | 71/92 | 20398 | 3 |
| race | phone | 750 | 611/699 (76/96) | 96/96 | 10221 | 93 |
| race | phone | 1500 | 611/906 (80/96) | 96/96 | 13246 | 73 |
| race | phone | 3000 | 617/2878 (92/96) | 96/96 | 15841 | 21 |
| race | phone | 8000 | 617/4856 (96/96) | 96/96 | 24503 | 0 |
| race | phone | 12000 | 617/4856 (96/96) | 96/96 | 28426 | 0 |
| race | worse | 750 | —/— (0/96) | 92/92 | 9788 | 186 |
| race | worse | 1500 | 937/1460 (29/96) | 92/92 | 12046 | 131 |
| race | worse | 3000 | 1535/2514 (60/96) | 92/92 | 18948 | 67 |
| race | worse | 8000 | 1930/5830 (84/96) | 92/92 | 26020 | 14 |
| race | worse | 12000 | 1940/9573 (92/96) | 92/92 | 26019 | 5 |

## Measured timer inputs

| Rule | Link | Quiet threshold p50/p99 | Measured smoothed RTT p50/p99 | Arrival gap p50/p99 |
| --- | --- | --- | --- | --- |
| 1000 | phone | 1000/1000 | 304/341 | 80/470 |
| 1000 | worse | 1000/1000 | 468/527 | 280/717 |
| rtt3 | phone | 915/1023 | 305/341 | 80/470 |
| rtt3 | worse | 1401/1566 | 467/522 | 280/765 |
| gap4 | phone | 320/1880 | 304/341 | 80/470 |
| gap4 | worse | 1116/2868 | 467/527 | 279/717 |

## Very short attempt limit controls

| Rule | Link | Attempt ms | Real p50/max | False/eligible | Candidate expiry all |
| --- | --- | --- | --- | --- | --- |
| 1000 | phone | 250 | —/— (0/96) | 37/48 | 127 |
| 1000 | phone | 500 | —/— (0/96) | 37/48 | 124 |
| 1000 | worse | 250 | —/— (0/96) | 41/47 | 134 |
| 1000 | worse | 500 | —/— (0/96) | 41/47 | 129 |
| rtt3 | phone | 250 | —/— (0/96) | 37/48 | 132 |
| rtt3 | phone | 500 | —/— (0/96) | 37/48 | 123 |
| rtt3 | worse | 250 | —/— (0/96) | 33/47 | 127 |
| rtt3 | worse | 500 | —/— (0/96) | 33/47 | 121 |
| race | phone | 250 | —/— (0/96) | 48/48 | 144 |
| race | phone | 500 | —/— (0/96) | 48/48 | 134 |
| race | worse | 250 | —/— (0/96) | 47/47 | 144 |
| race | worse | 500 | —/— (0/96) | 47/47 | 144 |

## Scoped first with delayed fallback

| Rule | Link | Attempt ms | Held stream p50/max | Held path p50/max | False/eligible | False/100 | Worst false candidate B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| bounded4 | phone | 3000 | 2630/4485 (117/120) | 2630/4485 (117/120) | 84/240 | 35.0 | 12505 |
| bounded4 | phone | 8000 | 2631/8698 (120/120) | 2630/8698 (120/120) | 84/240 | 35.0 | 13381 |
| bounded4 | worse | 3000 | 3125/5677 (89/120) | 3109/5308 (89/120) | 115/227 | 50.7 | 16336 |
| bounded4 | worse | 8000 | 3405/10010 (113/120) | 3403/10010 (113/120) | 115/227 | 50.7 | 26011 |
| hybrid | phone | 3000 | 373/2815 (120/120) | 2630/4485 (117/120) | 75/240 | 31.3 | 12472 |
| hybrid | phone | 8000 | 373/2889 (120/120) | 2630/8698 (120/120) | 72/240 | 30.0 | 12472 |
| hybrid | worse | 3000 | 808/16349 (119/120) | 3096/5308 (89/120) | 110/227 | 48.5 | 16336 |
| hybrid | worse | 8000 | 808/8895 (120/120) | 3403/10010 (113/120) | 113/227 | 49.8 | 25070 |
| hybrid4 | phone | 8000 | 373/3293 (120/120) | 4620/6441 (120/120) | 7/240 | 2.9 | 12337 |
| hybrid4 | worse | 8000 | 828/10565 (120/120) | 5015/9605 (111/120) | 45/227 | 19.8 | 24770 |

## Reentrant repair and full outage

| Link | Case | Rule | Fresh p50/max | Expired | Candidate UDP median/max | Occupied median/max | Peak slots | Repeated trigger |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| phone | nested | 1000 | 1629/2856 (46/48) | 2 | 10072/16024 | 631/3000 | 1 | 48 |
| phone | nested | rtt3 | 1522/3362 (44/48) | 4 | 10072/19636 | 611/3000 | 1 | 48 |
| phone | nested | race | 617/2878 (46/48) | 2 | 10072/13705 | 617/3000 | 1 | 48 |
| phone | duplicate | 1000 | 1631/3161 (48/48) | 0 | 14752/26154 | 631/2161 | 2 | 48 |
| phone | duplicate | rtt3 | 1524/3362 (48/48) | 0 | 16118/23213 | 614/2465 | 2 | 48 |
| phone | duplicate | race | 617/1252 (48/48) | 0 | 16118/22181 | 617/1252 | 2 | 48 |
| phone | dark | 1000 | —/— (0/48) | 48 | 6000/7200 | 3000/3000 | 1 | 0 |
| phone | dark | rtt3 | —/— (0/48) | 48 | 6000/7200 | 3000/3000 | 1 | 0 |
| phone | dark | race | —/— (0/48) | 48 | 6000/7200 | 3000/3000 | 1 | 0 |
| worse | nested | 1000 | 1947/3406 (34/48) | 14 | 10221/15994 | 991/3000 | 1 | 48 |
| worse | nested | rtt3 | 2335/3806 (37/48) | 11 | 10370/12952 | 986/3000 | 1 | 48 |
| worse | nested | race | 1460/2514 (30/48) | 18 | 10910/17714 | 1940/3000 | 1 | 48 |
| worse | duplicate | 1000 | 1953/3306 (40/48) | 8 | 17769/27622 | 991/3000 | 2 | 48 |
| worse | duplicate | rtt3 | 2340/4138 (45/48) | 3 | 16267/31016 | 986/3000 | 2 | 48 |
| worse | duplicate | race | 1189/1930 (46/48) | 2 | 17616/21990 | 1194/3000 | 2 | 48 |
| worse | dark | 1000 | —/— (0/48) | 48 | 6000/7200 | 3000/3000 | 1 | 0 |
| worse | dark | rtt3 | —/— (0/48) | 48 | 6000/7200 | 3000/3000 | 1 | 0 |
| worse | dark | race | —/— (0/48) | 48 | 6000/7200 | 3000/3000 | 1 | 0 |

## Confirmed action sensitivity

| Link | Case | Rule | Fresh p50/max | Launches | Both action and fresh target read |
| --- | --- | --- | --- | --- | --- |
| phone | action | wait | 30/5261 (72/72) | 0 | 72/72 |
| phone | action | 1000 | 29/3040 (72/72) | 14 | 72/72 |
| phone | action | rtt3 | 27/3040 (72/72) | 11 | 72/72 |
| phone | action | race | 27/3174 (72/72) | 53 | 72/72 |
| phone | action | push | 5/2423 (72/72) | 0 | 72/72 |
| phone | action-stream | wait | —/— (0/72) | 0 | 0/72 |
| phone | action-stream | 1000 | 1632/3252 (70/72) | 72 | 70/72 |
| phone | action-stream | rtt3 | 1636/4131 (67/72) | 72 | 67/72 |
| phone | action-stream | race | 643/2967 (67/72) | 72 | 67/72 |
| phone | action-stream | push | 5/1492 (72/72) | 0 | 72/72 |
| phone | action-path | wait | —/— (0/72) | 0 | 0/72 |
| phone | action-path | 1000 | 1632/3252 (70/72) | 72 | 70/72 |
| phone | action-path | rtt3 | 1616/4344 (67/72) | 72 | 67/72 |
| phone | action-path | race | 644/2967 (68/72) | 72 | 68/72 |
| phone | action-path | push | 4/154 (63/72) | 0 | 63/72 |
| worse | action | wait | 160/10934 (70/72) | 0 | 70/72 |
| worse | action | 1000 | 276/11510 (70/72) | 26 | 70/72 |
| worse | action | rtt3 | 160/10547 (68/71) | 19 | 68/71 |
| worse | action | race | 234/12487 (69/71) | 57 | 69/71 |
| worse | action | push | 2/8247 (72/72) | 0 | 72/72 |
| worse | action-stream | wait | —/— (0/72) | 0 | 0/72 |
| worse | action-stream | 1000 | 1996/3542 (50/72) | 72 | 50/72 |
| worse | action-stream | rtt3 | 2492/4680 (50/71) | 70 | 50/71 |
| worse | action-stream | race | 1008/2975 (47/71) | 71 | 47/71 |
| worse | action-stream | push | 8/7886 (72/72) | 0 | 72/72 |
| worse | action-path | wait | —/— (0/72) | 0 | 0/72 |
| worse | action-path | 1000 | 2013/3542 (55/71) | 71 | 55/71 |
| worse | action-path | rtt3 | 2524/6068 (52/72) | 70 | 52/72 |
| worse | action-path | race | 1010/2973 (45/72) | 72 | 45/72 |
| worse | action-path | push | 1/237 (66/72) | 0 | 66/72 |

## Proactive scoped stream

| Link | Case | Push p50/max | Stock p50/max on matched seeds | Stock observed ACK advance without app progress |
| --- | --- | --- | --- | --- |
| phone | benign | 1633/6769 (120/120) | 1709/6985 (120/120) | 0/120 |
| phone | stream | 373/3293 (120/120) | —/— (0/120) | 120/120 |
| phone | path | —/— (0/120) | —/— (0/120) | 0/120 |
| worse | benign | 2030/18206 (119/120) | 2019/19424 (116/120) | 0/120 |
| worse | stream | 775/17808 (118/120) | —/— (0/120) | 120/120 |
| worse | path | —/— (0/120) | —/— (0/120) | 0/120 |

## Local status signal in wait-only controls

| Link | After End ms | Still missing fresh, n | Later recovered, n | No scoped apply at 1000 ms |
| --- | --- | --- | --- | --- |
| phone | 250 | 480/480 | 480/480 | — |
| phone | 500 | 398/480 | 398/398 | — |
| phone | 1000 | 343/480 | 343/343 | 342/343 |
| phone | 2000 | 171/480 | 171/171 | — |
| phone | 4000 | 36/480 | 36/36 | — |
| phone | 8000 | 0/480 | 0/0 | — |
| worse | 250 | 480/480 | 456/480 | — |
| worse | 500 | 476/480 | 452/476 | — |
| worse | 1000 | 414/480 | 390/414 | 414/414 |
| worse | 2000 | 281/480 | 257/281 | — |
| worse | 4000 | 148/480 | 124/148 | — |
| worse | 8000 | 88/480 | 64/88 | — |

## Explicitly idle scope

| Link | Rule | Unnecessary launches | Confirmed idle |
| --- | --- | --- | --- |
| phone | wait | 0/48 | 48/48 |
| phone | 1000 | 16/48 | 48/48 |
| phone | race | 48/48 | 48/48 |
| worse | wait | 0/48 | 48/48 |
| worse | 1000 | 21/48 | 48/48 |
| worse | race | 48/48 | 48/48 |

## Confirmation precondition absent

OBSERVED — These inputs reached the fixture cutoff before the phone got an action confirmation. They provide no post-confirmation latency sample.
- quiche,bbr2,worse,action,rtt3 3000 seed=1: action confirmation never reached the fixture
- quiche,bbr2,worse,action,race 3000 seed=17: action confirmation never reached the fixture
- quiche,bbr2,worse,action-stream,rtt3 3000 seed=1: action confirmation never reached the fixture
- quiche,bbr2,worse,action-stream,race 3000 seed=1: action confirmation never reached the fixture
- quiche,bbr2,worse,action-path,1000 3000 seed=17: action confirmation never reached the fixture

OBSERVED — Repeat waits agreed on readiness status in 190/192. Among 185 jointly delivered repeats, 33 varied in latency, with a median absolute difference of 0 ms and maximum 6822 ms. A seed pins the timed fade schedule. Packetization and TLS startup can still vary.
