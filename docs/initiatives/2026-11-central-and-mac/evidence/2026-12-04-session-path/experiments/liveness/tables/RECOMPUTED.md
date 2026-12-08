# Round 6 recomputed tables

**OBSERVED.** 6048 cut/control cells, 576 one-hour traffic and fade runs, and 384 simultaneous scope cells. Source rows retain the clock samples, actual local expiry and every state transition.
## Pooled deciding cells

| Plan / rule | Busy cut10 slow (ms) | Busy cut10 down (ms) | Busy cut60 down (ms) | On-time / late / unseen (10 s) | Down/h steady busy / fading busy | Down/h steady idle / fading idle | Packets/h idle / busy |
|---|---:|---:|---:|---:|---:|---:|---:|
| alternate / alternate | 950 [0–1000] (48/48) | 5080 [4370–5325] (48/48) | 5080 [4370–5325] (48/48) | 48 / 0 / 0 | 0.06 / 3.50 | — / — | — / 182823 |
| default / native | — (0/48) | — (0/48) | 30500 [30000–30500] (24/48) | 0 / 0 / 48 | 0.00 / 0.00 | 50.75 / 50.56 | 1524 / 181109 |
| fast5 / native | — (0/48) | 5445 [5000–5500] (48/48) | 5445 [5000–5500] (48/48) | 48 / 0 / 0 | 0.06 / 3.38 | 0.31 / 3.56 | 5469 / 181889 |
| ka1000 / ack3 | 1000 [500–1500] (48/48) | 1500 [1000–2410] (48/48) | 1500 [1000–2410] (48/48) | 48 / 0 / 0 | 7.62 / 13.94 | 43.50 / 54.12 | 5465 / 181894 |
| ka1000 / ack5 | 1000 [500–1500] (48/48) | 5000 [4500–5500] (48/48) | 5000 [4500–5500] (48/48) | 48 / 0 / 0 | 0.12 / 3.62 | 0.12 / 3.19 | 5465 / 181894 |
| ka1000 / native | — (0/48) | — (0/48) | 30445 [30000–30500] (48/48) | 0 / 0 / 48 | 0.00 / 0.00 | 0.00 / 0.00 | 5465 / 181894 |
| ka2000 / native | — (0/48) | — (0/48) | 30500 [30000–30500] (48/48) | 0 / 0 / 48 | 0.00 / 0.00 | 0.00 / 0.00 | 3344 / 181707 |
| ka500 / native | — (0/48) | — (0/48) | 30450 [30000–30500] (48/48) | 0 / 0 / 48 | 0.00 / 0.00 | 0.00 / 0.00 | 10049 / 180009 |
| ka5000 / native | — (0/48) | — (0/48) | 30500 [30000–30500] (48/48) | 0 / 0 / 48 | 0.00 / 0.00 | 0.00 / 0.00 | 1570 / 180406 |
| progress / progress | 1000 [0–1000] (48/48) | 5000 [3000–5000] (48/48) | 5000 [3000–5000] (48/48) | 48 / 0 / 0 | 3.00 / 6.00 | 0.00 / 0.00 | 578 / 181125 |
| scoped / scoped | 950 [0–1000] (48/48) | 5080 [4370–5325] (48/48) | 5080 [4370–5325] (48/48) | 48 / 0 / 0 | 0.06 / 3.56 | 0.00 / 0.00 | 578 / 182624 |
| scoped-idle15 / scoped-idle15 | — (0/0) | — (0/0) | — (0/0) | 0 / 0 / 0 | — / — | 0.00 / 0.50 | 951 / — |

## Scheduled cuts, fall in capacity, provider pause and silent route

Time is ms since scheduled onset. Each entry is lower median [minimum–maximum] among observed trials, with observed/total in parentheses. A status already shown at onset scores zero. The 5.5 s counts apply only to 10 s, 60 s and silent-route runs. For 1 s, 3 s and 6.2 s cuts the extra column counts Down by the physical return. A missing status stayed censored through the scenario horizon.

| Scenario | Library | Link | Work owed | Plan / rule | Slow | Down | By 5.5 s / later / unseen | Down by return | Scoped proof on alternate |
|---|---|---|---|---|---:|---:|---:|---:|---:|
| cut1 | quiche | deep | idle | default / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | idle | fast5 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | idle | ka1000 / ack3 | 1490 [0–31800] (12/12) | 2590 [550–35180] (7/12) | — | 1/12 | — (0/12) |
| cut1 | quiche | deep | idle | ka1000 / ack5 | 1490 [0–31800] (12/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | idle | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | idle | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | idle | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | idle | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | idle | progress / progress | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | idle | scoped / scoped | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | idle | scoped-idle15 / scoped-idle15 | 13480 [1500–32870] (6/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | busy | alternate / alternate | 500 [0–1000] (12/12) | — (0/12) | — | 0/12 | 3280 [2325–34740] (9/12) |
| cut1 | quiche | deep | busy | default / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | busy | fast5 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | busy | ka1000 / ack3 | 1500 [1500–1500] (12/12) | 30320 [30320–30320] (1/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | busy | ka1000 / ack5 | 1500 [1500–1500] (12/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | busy | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | busy | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | busy | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | busy | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | busy | progress / progress | 500 [0–1000] (12/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | deep | busy | scoped / scoped | 500 [0–1000] (12/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | idle | default / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | idle | fast5 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | idle | ka1000 / ack3 | 950 [530–30500] (9/12) | 1450 [0–31000] (9/12) | — | 1/12 | — (0/12) |
| cut1 | quiche | phone | idle | ka1000 / ack5 | 950 [0–30500] (9/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | idle | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | idle | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | idle | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | idle | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | idle | progress / progress | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | idle | scoped / scoped | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | idle | scoped-idle15 / scoped-idle15 | 1500 [1500–30120] (2/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | busy | alternate / alternate | 1000 [500–1000] (12/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | busy | default / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | busy | fast5 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | busy | ka1000 / ack3 | 1000 [500–1000] (12/12) | 1500 [1000–1500] (3/12) | — | 1/12 | — (0/12) |
| cut1 | quiche | phone | busy | ka1000 / ack5 | 1000 [500–1000] (12/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | busy | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | busy | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | busy | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | busy | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | busy | progress / progress | 1000 [500–1000] (12/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quiche | phone | busy | scoped / scoped | 1000 [500–1000] (12/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | idle | default / native | — (0/12) | 23140 [23140–23140] (12/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | idle | fast5 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | idle | ka1000 / ack3 | 1680 [80–3660] (12/12) | 1910 [0–26810] (10/12) | — | 2/12 | — (0/12) |
| cut1 | quinn | deep | idle | ka1000 / ack5 | 1670 [0–1860] (12/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | idle | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | idle | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | idle | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | idle | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | idle | progress / progress | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | idle | scoped / scoped | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | idle | scoped-idle15 / scoped-idle15 | 12380 [1500–32870] (5/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | busy | alternate / alternate | 500 [0–1000] (12/12) | — (0/12) | — | 0/12 | 6505 [2745–27655] (6/12) |
| cut1 | quinn | deep | busy | default / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | busy | fast5 / native | — (0/12) | 24660 [24660–24660] (1/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | busy | ka1000 / ack3 | 1000 [500–1500] (12/12) | 1845 [1375–25915] (5/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | busy | ka1000 / ack5 | 1000 [500–1500] (12/12) | 25000 [25000–25000] (1/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | busy | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | busy | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | busy | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | busy | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | busy | progress / progress | 500 [0–1000] (12/12) | 4500 [4500–23500] (2/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | deep | busy | scoped / scoped | 500 [0–1000] (12/12) | 24660 [24660–24660] (1/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | idle | default / native | — (0/12) | 21600 [21600–21600] (12/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | idle | fast5 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | idle | ka1000 / ack3 | 1560 [730–19320] (4/12) | 2060 [1230–19820] (4/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | idle | ka1000 / ack5 | 1560 [730–19320] (4/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | idle | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | idle | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | idle | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | idle | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | idle | progress / progress | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | idle | scoped / scoped | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | idle | scoped-idle15 / scoped-idle15 | 1500 [1500–30120] (2/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | busy | alternate / alternate | 1000 [500–1000] (12/12) | — (0/12) | — | 0/12 | 2570 [2065–2605] (3/12) |
| cut1 | quinn | phone | busy | default / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | busy | fast5 / native | — (0/12) | 5445 [5445–5445] (1/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | busy | ka1000 / ack3 | 1000 [1000–1000] (12/12) | 1500 [1500–1500] (4/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | busy | ka1000 / ack5 | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (1/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | busy | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | busy | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | busy | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | busy | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | busy | progress / progress | 1000 [500–1000] (12/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut1 | quinn | phone | busy | scoped / scoped | 1000 [500–1000] (12/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut10 | quiche | deep | idle | default / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | deep | idle | fast5 / native | — (0/12) | 5740 [3700–6300] (12/12) | 5 / 7 / 0 | — | — (0/12) |
| cut10 | quiche | deep | idle | ka1000 / ack3 | 1490 [0–2300] (12/12) | 2590 [550–3140] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quiche | deep | idle | ka1000 / ack5 | 1490 [0–2300] (12/12) | 5740 [3700–6300] (12/12) | 5 / 7 / 0 | — | — (0/12) |
| cut10 | quiche | deep | idle | ka1000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | deep | idle | ka2000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | deep | idle | ka500 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | deep | idle | ka5000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | deep | idle | progress / progress | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | deep | idle | scoped / scoped | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | deep | idle | scoped-idle15 / scoped-idle15 | 6990 [1500–13480] (9/12) | 8240 [5500–10990] (5/12) | 1 / 4 / 7 | — | — (0/12) |
| cut10 | quiche | deep | busy | alternate / alternate | 500 [0–1000] (12/12) | 5215 [4370–5325] (12/12) | 12 / 0 / 0 | — | 22280 [22280–34395] (2/12) |
| cut10 | quiche | deep | busy | default / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | deep | busy | fast5 / native | — (0/12) | 5500 [5500–5500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quiche | deep | busy | ka1000 / ack3 | 1500 [1500–1500] (12/12) | 2310 [2270–2395] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quiche | deep | busy | ka1000 / ack5 | 1500 [1500–1500] (12/12) | 5500 [5500–5500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quiche | deep | busy | ka1000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | deep | busy | ka2000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | deep | busy | ka500 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | deep | busy | ka5000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | deep | busy | progress / progress | 500 [0–1000] (12/12) | 4500 [3500–5000] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quiche | deep | busy | scoped / scoped | 500 [0–1000] (12/12) | 5215 [4370–5325] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quiche | phone | idle | default / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | phone | idle | fast5 / native | — (0/12) | 4950 [3200–5840] (12/12) | 7 / 5 / 0 | — | — (0/12) |
| cut10 | quiche | phone | idle | ka1000 / ack3 | 1020 [530–1840] (11/12) | 1450 [0–2340] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quiche | phone | idle | ka1000 / ack5 | 950 [0–1840] (12/12) | 4950 [3200–5840] (12/12) | 7 / 5 / 0 | — | — (0/12) |
| cut10 | quiche | phone | idle | ka1000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | phone | idle | ka2000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | phone | idle | ka500 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | phone | idle | ka5000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | phone | idle | progress / progress | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | phone | idle | scoped / scoped | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | phone | idle | scoped-idle15 / scoped-idle15 | 5620 [1500–30120] (8/12) | 8240 [5500–10990] (5/12) | 1 / 4 / 7 | — | — (0/12) |
| cut10 | quiche | phone | busy | alternate / alternate | 1000 [500–1000] (12/12) | 5085 [4795–5175] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quiche | phone | busy | default / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | phone | busy | fast5 / native | — (0/12) | 5380 [5000–5500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quiche | phone | busy | ka1000 / ack3 | 1000 [500–1000] (12/12) | 1500 [1000–1500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quiche | phone | busy | ka1000 / ack5 | 1000 [500–1000] (12/12) | 5000 [4500–5000] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quiche | phone | busy | ka1000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | phone | busy | ka2000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | phone | busy | ka500 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | phone | busy | ka5000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quiche | phone | busy | progress / progress | 1000 [500–1000] (12/12) | 5000 [4500–5000] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quiche | phone | busy | scoped / scoped | 1000 [500–1000] (12/12) | 5085 [4795–5175] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quinn | deep | idle | default / native | — (0/12) | 23140 [23140–23140] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut10 | quinn | deep | idle | fast5 / native | — (0/12) | 5680 [4080–6020] (12/12) | 4 / 8 / 0 | — | — (0/12) |
| cut10 | quinn | deep | idle | ka1000 / ack3 | 1680 [80–2020] (12/12) | 2500 [0–2780] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quinn | deep | idle | ka1000 / ack5 | 1670 [0–1860] (12/12) | 5680 [4080–6020] (12/12) | 4 / 8 / 0 | — | — (0/12) |
| cut10 | quinn | deep | idle | ka1000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | deep | idle | ka2000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | deep | idle | ka500 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | deep | idle | ka5000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | deep | idle | progress / progress | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | deep | idle | scoped / scoped | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | deep | idle | scoped-idle15 / scoped-idle15 | 5620 [1500–12380] (8/12) | 8240 [5500–10990] (5/12) | 1 / 4 / 7 | — | — (0/12) |
| cut10 | quinn | deep | busy | alternate / alternate | 500 [0–1000] (12/12) | 5075 [4620–5290] (12/12) | 12 / 0 / 0 | — | 31880 [21720–37830] (5/12) |
| cut10 | quinn | deep | busy | default / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | deep | busy | fast5 / native | — (0/12) | 5500 [5000–5500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quinn | deep | busy | ka1000 / ack3 | 1000 [500–1500] (12/12) | 1885 [1375–2410] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quinn | deep | busy | ka1000 / ack5 | 1000 [500–1500] (12/12) | 5000 [4500–5500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quinn | deep | busy | ka1000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | deep | busy | ka2000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | deep | busy | ka500 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | deep | busy | ka5000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | deep | busy | progress / progress | 500 [0–1000] (12/12) | 4500 [3000–5000] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quinn | deep | busy | scoped / scoped | 500 [0–1000] (12/12) | 5075 [4620–5290] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quinn | phone | idle | default / native | — (0/12) | 21600 [21600–21600] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut10 | quinn | phone | idle | fast5 / native | — (0/12) | 5700 [4730–6090] (12/12) | 1 / 11 / 0 | — | — (0/12) |
| cut10 | quinn | phone | idle | ka1000 / ack3 | 1700 [730–2090] (12/12) | 2200 [1230–2590] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quinn | phone | idle | ka1000 / ack5 | 1700 [730–2090] (12/12) | 5700 [4730–6090] (12/12) | 1 / 11 / 0 | — | — (0/12) |
| cut10 | quinn | phone | idle | ka1000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | phone | idle | ka2000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | phone | idle | ka500 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | phone | idle | ka5000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | phone | idle | progress / progress | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | phone | idle | scoped / scoped | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | phone | idle | scoped-idle15 / scoped-idle15 | 5620 [1500–30120] (8/12) | 8240 [5500–10990] (5/12) | 1 / 4 / 7 | — | — (0/12) |
| cut10 | quinn | phone | busy | alternate / alternate | 1000 [500–1000] (12/12) | 5050 [4775–5155] (12/12) | 12 / 0 / 0 | — | 32485 [32485–32485] (1/12) |
| cut10 | quinn | phone | busy | default / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | phone | busy | fast5 / native | — (0/12) | 5405 [5000–5445] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quinn | phone | busy | ka1000 / ack3 | 1000 [1000–1000] (12/12) | 1500 [1500–1500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quinn | phone | busy | ka1000 / ack5 | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quinn | phone | busy | ka1000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | phone | busy | ka2000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | phone | busy | ka500 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | phone | busy | ka5000 / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut10 | quinn | phone | busy | progress / progress | 1000 [500–1000] (12/12) | 5000 [4500–5000] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut10 | quinn | phone | busy | scoped / scoped | 1000 [500–1000] (12/12) | 5050 [4775–5155] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut3 | quiche | deep | idle | default / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | deep | idle | fast5 / native | — (0/12) | 3700 [3700–3700] (1/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | deep | idle | ka1000 / ack3 | 1490 [0–2300] (12/12) | 2590 [550–3140] (12/12) | — | 6/12 | — (0/12) |
| cut3 | quiche | deep | idle | ka1000 / ack5 | 1490 [0–2300] (12/12) | 3700 [3700–3700] (1/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | deep | idle | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | deep | idle | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | deep | idle | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | deep | idle | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | deep | idle | progress / progress | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | deep | idle | scoped / scoped | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | deep | idle | scoped-idle15 / scoped-idle15 | 12380 [1500–23360] (6/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | deep | busy | alternate / alternate | 500 [0–1000] (12/12) | 4370 [4370–4860] (2/12) | — | 0/12 | 5720 [4825–22280] (7/12) |
| cut3 | quiche | deep | busy | default / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | deep | busy | fast5 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | deep | busy | ka1000 / ack3 | 1500 [1500–1500] (12/12) | 2310 [2270–2395] (12/12) | — | 12/12 | — (0/12) |
| cut3 | quiche | deep | busy | ka1000 / ack5 | 1500 [1500–1500] (12/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | deep | busy | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | deep | busy | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | deep | busy | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | deep | busy | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | deep | busy | progress / progress | 500 [0–1000] (12/12) | 4500 [3500–5500] (5/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | deep | busy | scoped / scoped | 500 [0–1000] (12/12) | 4370 [4370–4860] (2/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | idle | default / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | idle | fast5 / native | — (0/12) | 3200 [3200–4530] (2/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | idle | ka1000 / ack3 | 1020 [530–1840] (11/12) | 1450 [0–2340] (12/12) | — | 12/12 | — (0/12) |
| cut3 | quiche | phone | idle | ka1000 / ack5 | 950 [0–1840] (12/12) | 3200 [3200–4530] (2/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | idle | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | idle | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | idle | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | idle | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | idle | progress / progress | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | idle | scoped / scoped | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | idle | scoped-idle15 / scoped-idle15 | 2870 [1500–30120] (3/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | busy | alternate / alternate | 1000 [500–1000] (12/12) | — (0/12) | — | 0/12 | 3950 [3950–3990] (2/12) |
| cut3 | quiche | phone | busy | default / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | busy | fast5 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | busy | ka1000 / ack3 | 1000 [500–1000] (12/12) | 1500 [1000–1500] (12/12) | — | 12/12 | — (0/12) |
| cut3 | quiche | phone | busy | ka1000 / ack5 | 1000 [500–1000] (12/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | busy | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | busy | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | busy | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | busy | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | busy | progress / progress | 1000 [500–1000] (12/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quiche | phone | busy | scoped / scoped | 1000 [500–1000] (12/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | deep | idle | default / native | — (0/12) | 23140 [23140–23140] (12/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | deep | idle | fast5 / native | — (0/12) | 4080 [4080–4080] (1/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | deep | idle | ka1000 / ack3 | 1680 [80–2020] (12/12) | 2500 [0–2780] (12/12) | — | 12/12 | — (0/12) |
| cut3 | quinn | deep | idle | ka1000 / ack5 | 1670 [0–1860] (12/12) | 4080 [4080–4080] (1/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | deep | idle | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | deep | idle | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | deep | idle | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | deep | idle | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | deep | idle | progress / progress | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | deep | idle | scoped / scoped | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | deep | idle | scoped-idle15 / scoped-idle15 | 9730 [1500–20620] (5/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | deep | busy | alternate / alternate | 500 [0–1000] (12/12) | 4855 [4855–5040] (2/12) | — | 0/12 | 4335 [4185–16220] (8/12) |
| cut3 | quinn | deep | busy | default / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | deep | busy | fast5 / native | — (0/12) | 5500 [5000–5500] (3/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | deep | busy | ka1000 / ack3 | 1000 [500–1500] (12/12) | 1885 [1375–2410] (12/12) | — | 12/12 | — (0/12) |
| cut3 | quinn | deep | busy | ka1000 / ack5 | 1000 [500–1500] (12/12) | 5000 [5000–5500] (3/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | deep | busy | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | deep | busy | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | deep | busy | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | deep | busy | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | deep | busy | progress / progress | 500 [0–1000] (12/12) | 4500 [3000–5500] (7/12) | — | 1/12 | — (0/12) |
| cut3 | quinn | deep | busy | scoped / scoped | 500 [0–1000] (12/12) | 5040 [4855–5145] (3/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | idle | default / native | — (0/12) | 21600 [21600–21600] (12/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | idle | fast5 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | idle | ka1000 / ack3 | 1700 [730–2090] (12/12) | 2200 [1230–2590] (12/12) | — | 12/12 | — (0/12) |
| cut3 | quinn | phone | idle | ka1000 / ack5 | 1700 [730–2090] (12/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | idle | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | idle | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | idle | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | idle | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | idle | progress / progress | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | idle | scoped / scoped | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | idle | scoped-idle15 / scoped-idle15 | 2870 [1500–30120] (3/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | busy | alternate / alternate | 1000 [500–1000] (12/12) | 4815 [4815–4960] (2/12) | — | 0/12 | 3630 [3600–5655] (6/12) |
| cut3 | quinn | phone | busy | default / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | busy | fast5 / native | — (0/12) | 5400 [5390–5445] (4/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | busy | ka1000 / ack3 | 1000 [1000–1000] (12/12) | 1500 [1500–1500] (12/12) | — | 12/12 | — (0/12) |
| cut3 | quinn | phone | busy | ka1000 / ack5 | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (4/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | busy | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | busy | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | busy | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | busy | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | busy | progress / progress | 1000 [500–1000] (12/12) | 4815 [4815–4960] (2/12) | — | 0/12 | — (0/12) |
| cut3 | quinn | phone | busy | scoped / scoped | 1000 [500–1000] (12/12) | 4815 [4815–4960] (2/12) | — | 0/12 | — (0/12) |
| cut60 | quiche | deep | idle | default / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut60 | quiche | deep | idle | fast5 / native | — (0/12) | 5740 [3700–6300] (12/12) | 5 / 7 / 0 | — | — (0/12) |
| cut60 | quiche | deep | idle | ka1000 / ack3 | 1490 [0–2300] (12/12) | 2590 [550–3140] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quiche | deep | idle | ka1000 / ack5 | 1490 [0–2300] (12/12) | 5740 [3700–6300] (12/12) | 5 / 7 / 0 | — | — (0/12) |
| cut60 | quiche | deep | idle | ka1000 / native | — (0/12) | 30740 [28700–31300] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quiche | deep | idle | ka2000 / native | — (0/12) | 31050 [29620–32270] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quiche | deep | idle | ka500 / native | — (0/12) | 30320 [29740–30720] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quiche | deep | idle | ka5000 / native | — (0/12) | 31840 [31790–33200] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quiche | deep | idle | progress / progress | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut60 | quiche | deep | idle | scoped / scoped | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut60 | quiche | deep | idle | scoped-idle15 / scoped-idle15 | 8360 [1500–15120] (12/12) | 12360 [5500–19120] (12/12) | 1 / 11 / 0 | — | — (0/12) |
| cut60 | quiche | deep | busy | alternate / alternate | 500 [0–1000] (12/12) | 5215 [4370–5325] (12/12) | 12 / 0 / 0 | — | 61775 [61240–87780] (8/12) |
| cut60 | quiche | deep | busy | default / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut60 | quiche | deep | busy | fast5 / native | — (0/12) | 5500 [5500–5500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quiche | deep | busy | ka1000 / ack3 | 1500 [1500–1500] (12/12) | 2310 [2270–2395] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quiche | deep | busy | ka1000 / ack5 | 1500 [1500–1500] (12/12) | 5500 [5500–5500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quiche | deep | busy | ka1000 / native | — (0/12) | 30500 [30500–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quiche | deep | busy | ka2000 / native | — (0/12) | 30500 [30500–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quiche | deep | busy | ka500 / native | — (0/12) | 30500 [30500–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quiche | deep | busy | ka5000 / native | — (0/12) | 30500 [30500–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quiche | deep | busy | progress / progress | 500 [0–1000] (12/12) | 4500 [3500–5000] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quiche | deep | busy | scoped / scoped | 500 [0–1000] (12/12) | 5215 [4370–5325] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quiche | phone | idle | default / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut60 | quiche | phone | idle | fast5 / native | — (0/12) | 4950 [3200–5840] (12/12) | 7 / 5 / 0 | — | — (0/12) |
| cut60 | quiche | phone | idle | ka1000 / ack3 | 1020 [530–71530] (12/12) | 1450 [0–2340] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quiche | phone | idle | ka1000 / ack5 | 950 [0–1840] (12/12) | 4950 [3200–5840] (12/12) | 7 / 5 / 0 | — | — (0/12) |
| cut60 | quiche | phone | idle | ka1000 / native | — (0/12) | 29950 [28200–30840] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quiche | phone | idle | ka2000 / native | — (0/12) | 31850 [29580–31940] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quiche | phone | idle | ka500 / native | — (0/12) | 30140 [30040–30550] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quiche | phone | idle | ka5000 / native | — (0/12) | 30950 [30900–33740] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quiche | phone | idle | progress / progress | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut60 | quiche | phone | idle | scoped / scoped | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut60 | quiche | phone | idle | scoped-idle15 / scoped-idle15 | 8360 [1500–15120] (12/12) | 12360 [5500–19120] (12/12) | 1 / 11 / 0 | — | — (0/12) |
| cut60 | quiche | phone | busy | alternate / alternate | 1000 [500–1000] (12/12) | 5085 [4795–5175] (12/12) | 12 / 0 / 0 | — | 61160 [61160–61175] (2/12) |
| cut60 | quiche | phone | busy | default / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut60 | quiche | phone | busy | fast5 / native | — (0/12) | 5380 [5000–5500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quiche | phone | busy | ka1000 / ack3 | 1000 [500–1000] (12/12) | 1500 [1000–1500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quiche | phone | busy | ka1000 / ack5 | 1000 [500–1000] (12/12) | 5000 [4500–5000] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quiche | phone | busy | ka1000 / native | — (0/12) | 30375 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quiche | phone | busy | ka2000 / native | — (0/12) | 30380 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quiche | phone | busy | ka500 / native | — (0/12) | 30385 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quiche | phone | busy | ka5000 / native | — (0/12) | 30380 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quiche | phone | busy | progress / progress | 1000 [500–1000] (12/12) | 5000 [4500–5000] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quiche | phone | busy | scoped / scoped | 1000 [500–1000] (12/12) | 5085 [4795–5175] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quinn | deep | idle | default / native | — (0/12) | 23140 [23140–23140] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | deep | idle | fast5 / native | — (0/12) | 5680 [4080–6020] (12/12) | 4 / 8 / 0 | — | — (0/12) |
| cut60 | quinn | deep | idle | ka1000 / ack3 | 1680 [80–2020] (12/12) | 2500 [0–2780] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quinn | deep | idle | ka1000 / ack5 | 1670 [0–1860] (12/12) | 5680 [4080–6020] (12/12) | 4 / 8 / 0 | — | — (0/12) |
| cut60 | quinn | deep | idle | ka1000 / native | — (0/12) | 30680 [29080–31020] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | deep | idle | ka2000 / native | — (0/12) | 30370 [27750–32170] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | deep | idle | ka500 / native | — (0/12) | 30300 [29700–30830] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | deep | idle | ka5000 / native | — (0/12) | 33810 [28140–34670] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | deep | idle | progress / progress | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut60 | quinn | deep | idle | scoped / scoped | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut60 | quinn | deep | idle | scoped-idle15 / scoped-idle15 | 8360 [1500–15120] (12/12) | 12360 [5500–19120] (12/12) | 1 / 11 / 0 | — | — (0/12) |
| cut60 | quinn | deep | busy | alternate / alternate | 500 [0–1000] (12/12) | 5075 [4620–5290] (12/12) | 12 / 0 / 0 | — | 61825 [61645–89145] (12/12) |
| cut60 | quinn | deep | busy | default / native | — (0/12) | 30500 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | deep | busy | fast5 / native | — (0/12) | 5500 [5000–5500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quinn | deep | busy | ka1000 / ack3 | 1000 [500–1500] (12/12) | 1885 [1375–2410] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quinn | deep | busy | ka1000 / ack5 | 1000 [500–1500] (12/12) | 5000 [4500–5500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quinn | deep | busy | ka1000 / native | — (0/12) | 30500 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | deep | busy | ka2000 / native | — (0/12) | 30500 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | deep | busy | ka500 / native | — (0/12) | 30500 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | deep | busy | ka5000 / native | — (0/12) | 30500 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | deep | busy | progress / progress | 500 [0–1000] (12/12) | 4500 [3000–5000] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quinn | deep | busy | scoped / scoped | 500 [0–1000] (12/12) | 5075 [4620–5290] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quinn | phone | idle | default / native | — (0/12) | 21600 [21600–21600] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | phone | idle | fast5 / native | — (0/12) | 5700 [4730–6090] (12/12) | 1 / 11 / 0 | — | — (0/12) |
| cut60 | quinn | phone | idle | ka1000 / ack3 | 1700 [730–2090] (12/12) | 2200 [1230–2590] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quinn | phone | idle | ka1000 / ack5 | 1700 [730–2090] (12/12) | 5700 [4730–6090] (12/12) | 1 / 11 / 0 | — | — (0/12) |
| cut60 | quinn | phone | idle | ka1000 / native | — (0/12) | 30700 [29730–31090] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | phone | idle | ka2000 / native | — (0/12) | 30650 [30590–32060] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | phone | idle | ka500 / native | — (0/12) | 30150 [29880–30600] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | phone | idle | ka5000 / native | — (0/12) | 31950 [31900–32400] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | phone | idle | progress / progress | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut60 | quinn | phone | idle | scoped / scoped | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| cut60 | quinn | phone | idle | scoped-idle15 / scoped-idle15 | 8360 [1500–15120] (12/12) | 12360 [5500–19120] (12/12) | 1 / 11 / 0 | — | — (0/12) |
| cut60 | quinn | phone | busy | alternate / alternate | 1000 [500–1000] (12/12) | 5050 [4775–5155] (12/12) | 12 / 0 / 0 | — | 61640 [61075–65640] (12/12) |
| cut60 | quinn | phone | busy | default / native | — (0/12) | 30405 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | phone | busy | fast5 / native | — (0/12) | 5405 [5000–5445] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quinn | phone | busy | ka1000 / ack3 | 1000 [1000–1000] (12/12) | 1500 [1500–1500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quinn | phone | busy | ka1000 / ack5 | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quinn | phone | busy | ka1000 / native | — (0/12) | 30405 [30000–30445] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | phone | busy | ka2000 / native | — (0/12) | 30405 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | phone | busy | ka500 / native | — (0/12) | 30425 [30000–30450] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | phone | busy | ka5000 / native | — (0/12) | 30405 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| cut60 | quinn | phone | busy | progress / progress | 1000 [500–1000] (12/12) | 5000 [4500–5000] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| cut60 | quinn | phone | busy | scoped / scoped | 1000 [500–1000] (12/12) | 5050 [4775–5155] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| provider-pause | quiche | deep | busy | alternate / alternate | 500 [0–1000] (12/12) | — (0/12) | — | — | 5005 [3255–9360] (11/12) |
| provider-pause | quiche | deep | busy | default / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quiche | deep | busy | fast5 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quiche | deep | busy | ka1000 / ack3 | 7500 [1500–12500] (9/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quiche | deep | busy | ka1000 / ack5 | 7500 [1500–12500] (9/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quiche | deep | busy | ka1000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quiche | deep | busy | ka2000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quiche | deep | busy | ka500 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quiche | deep | busy | ka5000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quiche | deep | busy | progress / progress | 500 [0–1000] (12/12) | 5000 [4000–5000] (12/12) | — | — | — (0/12) |
| provider-pause | quiche | deep | busy | scoped / scoped | 500 [0–1000] (12/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quiche | phone | busy | alternate / alternate | 1000 [500–1000] (12/12) | — (0/12) | — | — | 3540 [2650–10005] (7/12) |
| provider-pause | quiche | phone | busy | default / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quiche | phone | busy | fast5 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quiche | phone | busy | ka1000 / ack3 | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quiche | phone | busy | ka1000 / ack5 | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quiche | phone | busy | ka1000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quiche | phone | busy | ka2000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quiche | phone | busy | ka500 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quiche | phone | busy | ka5000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quiche | phone | busy | progress / progress | 1000 [500–1000] (12/12) | 5000 [5000–5000] (12/12) | — | — | — (0/12) |
| provider-pause | quiche | phone | busy | scoped / scoped | 1000 [500–1000] (12/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quinn | deep | busy | alternate / alternate | 500 [0–1000] (12/12) | — (0/12) | — | — | 4865 [1155–10090] (8/12) |
| provider-pause | quinn | deep | busy | default / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quinn | deep | busy | fast5 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quinn | deep | busy | ka1000 / ack3 | 3500 [500–14000] (10/12) | 14405 [14405–14405] (1/12) | — | — | — (0/12) |
| provider-pause | quinn | deep | busy | ka1000 / ack5 | 3500 [500–14000] (10/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quinn | deep | busy | ka1000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quinn | deep | busy | ka2000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quinn | deep | busy | ka500 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quinn | deep | busy | ka5000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quinn | deep | busy | progress / progress | 500 [0–1000] (12/12) | 5000 [3000–5000] (12/12) | — | — | — (0/12) |
| provider-pause | quinn | deep | busy | scoped / scoped | 500 [0–1000] (12/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quinn | phone | busy | alternate / alternate | 1000 [500–1000] (12/12) | — (0/12) | — | — | 5740 [2570–10015] (7/12) |
| provider-pause | quinn | phone | busy | default / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quinn | phone | busy | fast5 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quinn | phone | busy | ka1000 / ack3 | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quinn | phone | busy | ka1000 / ack5 | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quinn | phone | busy | ka1000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quinn | phone | busy | ka2000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quinn | phone | busy | ka500 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quinn | phone | busy | ka5000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| provider-pause | quinn | phone | busy | progress / progress | 1000 [500–1000] (12/12) | 5000 [5000–5000] (12/12) | — | — | — (0/12) |
| provider-pause | quinn | phone | busy | scoped / scoped | 1000 [500–1000] (12/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quiche | deep | busy | alternate / alternate | 500 [0–1500] (12/12) | — (0/12) | — | — | 8070 [4280–15060] (5/12) |
| rate-fall | quiche | deep | busy | default / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quiche | deep | busy | fast5 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quiche | deep | busy | ka1000 / ack3 | 3500 [1500–19500] (11/12) | 2270 [2270–2270] (1/12) | — | — | — (0/12) |
| rate-fall | quiche | deep | busy | ka1000 / ack5 | 3500 [1500–19500] (11/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quiche | deep | busy | ka1000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quiche | deep | busy | ka2000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quiche | deep | busy | ka500 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quiche | deep | busy | ka5000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quiche | deep | busy | progress / progress | 500 [0–1500] (12/12) | 6500 [5500–15000] (5/12) | — | — | — (0/12) |
| rate-fall | quiche | deep | busy | scoped / scoped | 500 [0–1500] (12/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quiche | phone | busy | alternate / alternate | 2500 [500–9500] (12/12) | — (0/12) | — | — | 13705 [9895–18175] (3/12) |
| rate-fall | quiche | phone | busy | default / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quiche | phone | busy | fast5 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quiche | phone | busy | ka1000 / ack3 | 11000 [2500–18000] (7/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quiche | phone | busy | ka1000 / ack5 | 11000 [2500–18000] (7/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quiche | phone | busy | ka1000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quiche | phone | busy | ka2000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quiche | phone | busy | ka500 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quiche | phone | busy | ka5000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quiche | phone | busy | progress / progress | 2500 [500–13500] (12/12) | 16500 [16500–18000] (2/12) | — | — | — (0/12) |
| rate-fall | quiche | phone | busy | scoped / scoped | 4000 [500–9500] (12/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quinn | deep | busy | alternate / alternate | 500 [0–1500] (12/12) | — (0/12) | — | — | 6985 [4455–13105] (5/12) |
| rate-fall | quinn | deep | busy | default / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quinn | deep | busy | fast5 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quinn | deep | busy | ka1000 / ack3 | 2500 [500–8500] (11/12) | 3435 [3435–3435] (1/12) | — | — | — (0/12) |
| rate-fall | quinn | deep | busy | ka1000 / ack5 | 2500 [500–8500] (11/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quinn | deep | busy | ka1000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quinn | deep | busy | ka2000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quinn | deep | busy | ka500 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quinn | deep | busy | ka5000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quinn | deep | busy | progress / progress | 500 [0–1500] (12/12) | 7000 [4500–18000] (6/12) | — | — | — (0/12) |
| rate-fall | quinn | deep | busy | scoped / scoped | 500 [0–1500] (12/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quinn | phone | busy | alternate / alternate | 2500 [500–15000] (12/12) | — (0/12) | — | — | 12210 [12210–12210] (1/12) |
| rate-fall | quinn | phone | busy | default / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quinn | phone | busy | fast5 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quinn | phone | busy | ka1000 / ack3 | 10000 [3500–16000] (5/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quinn | phone | busy | ka1000 / ack5 | 10000 [3500–16000] (5/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quinn | phone | busy | ka1000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quinn | phone | busy | ka2000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quinn | phone | busy | ka500 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quinn | phone | busy | ka5000 / native | — (0/12) | — (0/12) | — | — | — (0/12) |
| rate-fall | quinn | phone | busy | progress / progress | 2500 [500–15000] (12/12) | 15000 [15000–15000] (1/12) | — | — | — (0/12) |
| rate-fall | quinn | phone | busy | scoped / scoped | 2500 [500–15000] (12/12) | — (0/12) | — | — | — (0/12) |
| recover6 | quiche | deep | idle | default / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | deep | idle | fast5 / native | — (0/12) | 5740 [3700–6300] (12/12) | — | 7/12 | — (0/12) |
| recover6 | quiche | deep | idle | ka1000 / ack3 | 1490 [0–2300] (12/12) | 2590 [550–3140] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quiche | deep | idle | ka1000 / ack5 | 1490 [0–2300] (12/12) | 5740 [3700–6300] (12/12) | — | 7/12 | — (0/12) |
| recover6 | quiche | deep | idle | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | deep | idle | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | deep | idle | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | deep | idle | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | deep | idle | progress / progress | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | deep | idle | scoped / scoped | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | deep | idle | scoped-idle15 / scoped-idle15 | 5620 [1500–23360] (8/12) | 5500 [5500–6870] (2/12) | — | 1/12 | — (0/12) |
| recover6 | quiche | deep | busy | alternate / alternate | 500 [0–1000] (12/12) | 5215 [4370–5325] (12/12) | — | 12/12 | 27255 [20390–29760] (3/12) |
| recover6 | quiche | deep | busy | default / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | deep | busy | fast5 / native | — (0/12) | 5500 [5500–5500] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quiche | deep | busy | ka1000 / ack3 | 1500 [1500–1500] (12/12) | 2310 [2270–2395] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quiche | deep | busy | ka1000 / ack5 | 1500 [1500–1500] (12/12) | 5500 [5500–5500] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quiche | deep | busy | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | deep | busy | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | deep | busy | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | deep | busy | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | deep | busy | progress / progress | 500 [0–1000] (12/12) | 4500 [3500–5000] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quiche | deep | busy | scoped / scoped | 500 [0–1000] (12/12) | 5215 [4370–5325] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quiche | phone | idle | default / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | phone | idle | fast5 / native | — (0/12) | 4950 [3200–5840] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quiche | phone | idle | ka1000 / ack3 | 1020 [530–1840] (11/12) | 1450 [0–2340] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quiche | phone | idle | ka1000 / ack5 | 950 [0–1840] (12/12) | 4950 [3200–5840] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quiche | phone | idle | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | phone | idle | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | phone | idle | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | phone | idle | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | phone | idle | progress / progress | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | phone | idle | scoped / scoped | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | phone | idle | scoped-idle15 / scoped-idle15 | 4240 [1500–30120] (6/12) | 5500 [5500–6870] (2/12) | — | 1/12 | — (0/12) |
| recover6 | quiche | phone | busy | alternate / alternate | 1000 [500–1000] (12/12) | 5085 [4795–5175] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quiche | phone | busy | default / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | phone | busy | fast5 / native | — (0/12) | 5375 [5000–5500] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quiche | phone | busy | ka1000 / ack3 | 1000 [500–1000] (12/12) | 1500 [1000–1500] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quiche | phone | busy | ka1000 / ack5 | 1000 [500–1000] (12/12) | 5000 [4500–5000] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quiche | phone | busy | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | phone | busy | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | phone | busy | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | phone | busy | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quiche | phone | busy | progress / progress | 1000 [500–1000] (12/12) | 5000 [4500–5000] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quiche | phone | busy | scoped / scoped | 1000 [500–1000] (12/12) | 5085 [4795–5165] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quinn | deep | idle | default / native | — (0/12) | 23140 [23140–23140] (12/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | deep | idle | fast5 / native | — (0/12) | 5680 [4080–6020] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quinn | deep | idle | ka1000 / ack3 | 1680 [80–2020] (12/12) | 2500 [0–2780] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quinn | deep | idle | ka1000 / ack5 | 1670 [0–1860] (12/12) | 5680 [4080–6020] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quinn | deep | idle | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | deep | idle | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | deep | idle | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | deep | idle | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | deep | idle | progress / progress | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | deep | idle | scoped / scoped | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | deep | idle | scoped-idle15 / scoped-idle15 | 5620 [1500–12380] (7/12) | 5500 [5500–6870] (2/12) | — | 1/12 | — (0/12) |
| recover6 | quinn | deep | busy | alternate / alternate | 500 [0–1000] (12/12) | 5075 [4620–5290] (12/12) | — | 12/12 | 26705 [16270–37720] (5/12) |
| recover6 | quinn | deep | busy | default / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | deep | busy | fast5 / native | — (0/12) | 5500 [5000–5500] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quinn | deep | busy | ka1000 / ack3 | 1000 [500–1500] (12/12) | 1885 [1375–2410] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quinn | deep | busy | ka1000 / ack5 | 1000 [500–1500] (12/12) | 5000 [4500–5500] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quinn | deep | busy | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | deep | busy | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | deep | busy | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | deep | busy | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | deep | busy | progress / progress | 500 [0–1000] (12/12) | 4500 [3000–5000] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quinn | deep | busy | scoped / scoped | 500 [0–1000] (12/12) | 5075 [4620–5290] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quinn | phone | idle | default / native | — (0/12) | 21600 [21600–21600] (12/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | phone | idle | fast5 / native | — (0/12) | 5700 [4730–6090] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quinn | phone | idle | ka1000 / ack3 | 1700 [730–2090] (12/12) | 2200 [1230–2590] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quinn | phone | idle | ka1000 / ack5 | 1700 [730–2090] (12/12) | 5700 [4730–6090] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quinn | phone | idle | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | phone | idle | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | phone | idle | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | phone | idle | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | phone | idle | progress / progress | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | phone | idle | scoped / scoped | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | phone | idle | scoped-idle15 / scoped-idle15 | 4240 [1500–30120] (6/12) | 5500 [5500–6870] (2/12) | — | 1/12 | — (0/12) |
| recover6 | quinn | phone | busy | alternate / alternate | 1000 [500–1000] (12/12) | 5050 [4775–5155] (12/12) | — | 12/12 | 9445 [9170–9600] (3/12) |
| recover6 | quinn | phone | busy | default / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | phone | busy | fast5 / native | — (0/12) | 5405 [5000–5445] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quinn | phone | busy | ka1000 / ack3 | 1000 [1000–1000] (12/12) | 1500 [1500–1500] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quinn | phone | busy | ka1000 / ack5 | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quinn | phone | busy | ka1000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | phone | busy | ka2000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | phone | busy | ka500 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | phone | busy | ka5000 / native | — (0/12) | — (0/12) | — | 0/12 | — (0/12) |
| recover6 | quinn | phone | busy | progress / progress | 1000 [500–1000] (12/12) | 5000 [4500–5000] (12/12) | — | 12/12 | — (0/12) |
| recover6 | quinn | phone | busy | scoped / scoped | 1000 [500–1000] (12/12) | 5050 [4775–5155] (12/12) | — | 12/12 | — (0/12) |
| silent-route | quiche | deep | idle | default / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| silent-route | quiche | deep | idle | fast5 / native | — (0/12) | 5740 [3700–6300] (12/12) | 5 / 7 / 0 | — | — (0/12) |
| silent-route | quiche | deep | idle | ka1000 / ack3 | 1490 [0–2300] (12/12) | 2590 [550–3140] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quiche | deep | idle | ka1000 / ack5 | 1490 [0–2300] (12/12) | 5740 [3700–6300] (12/12) | 5 / 7 / 0 | — | — (0/12) |
| silent-route | quiche | deep | idle | ka1000 / native | — (0/12) | 30740 [28700–31300] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quiche | deep | idle | ka2000 / native | — (0/12) | 31050 [29620–32270] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quiche | deep | idle | ka500 / native | — (0/12) | 30320 [29740–30720] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quiche | deep | idle | ka5000 / native | — (0/12) | 31840 [31790–33200] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quiche | deep | idle | progress / progress | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| silent-route | quiche | deep | idle | scoped / scoped | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| silent-route | quiche | deep | idle | scoped-idle15 / scoped-idle15 | 8360 [1500–15120] (12/12) | 12360 [5500–19120] (12/12) | 1 / 11 / 0 | — | — (0/12) |
| silent-route | quiche | deep | busy | alternate / alternate | 500 [0–1000] (12/12) | 7910 [5295–10250] (12/12) | 1 / 11 / 0 | — | 3050 [2325–6260] (12/12) |
| silent-route | quiche | deep | busy | default / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| silent-route | quiche | deep | busy | fast5 / native | — (0/12) | 5500 [5500–5500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quiche | deep | busy | ka1000 / ack3 | 1500 [1500–1500] (12/12) | 2310 [2270–2395] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quiche | deep | busy | ka1000 / ack5 | 1500 [1500–1500] (12/12) | 5500 [5500–5500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quiche | deep | busy | ka1000 / native | — (0/12) | 30500 [30500–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quiche | deep | busy | ka2000 / native | — (0/12) | 30500 [30500–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quiche | deep | busy | ka500 / native | — (0/12) | 30500 [30500–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quiche | deep | busy | ka5000 / native | — (0/12) | 30500 [30500–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quiche | deep | busy | progress / progress | 500 [0–1000] (12/12) | 5000 [3500–5000] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quiche | deep | busy | scoped / scoped | 500 [0–1000] (12/12) | 5215 [4370–5325] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quiche | phone | idle | default / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| silent-route | quiche | phone | idle | fast5 / native | — (0/12) | 4950 [3200–5840] (12/12) | 7 / 5 / 0 | — | — (0/12) |
| silent-route | quiche | phone | idle | ka1000 / ack3 | 1020 [530–1840] (11/12) | 1450 [0–2340] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quiche | phone | idle | ka1000 / ack5 | 950 [0–1840] (12/12) | 4950 [3200–5840] (12/12) | 7 / 5 / 0 | — | — (0/12) |
| silent-route | quiche | phone | idle | ka1000 / native | — (0/12) | 29950 [28200–30840] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quiche | phone | idle | ka2000 / native | — (0/12) | 31850 [29580–31940] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quiche | phone | idle | ka500 / native | — (0/12) | 30140 [30040–30550] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quiche | phone | idle | ka5000 / native | — (0/12) | 30950 [30900–33740] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quiche | phone | idle | progress / progress | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| silent-route | quiche | phone | idle | scoped / scoped | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| silent-route | quiche | phone | idle | scoped-idle15 / scoped-idle15 | 8360 [1500–15120] (12/12) | 12360 [5500–19120] (12/12) | 1 / 11 / 0 | — | — (0/12) |
| silent-route | quiche | phone | busy | alternate / alternate | 1000 [500–1000] (12/12) | 7620 [7140–7730] (12/12) | 0 / 12 / 0 | — | 2620 [2140–2730] (12/12) |
| silent-route | quiche | phone | busy | default / native | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| silent-route | quiche | phone | busy | fast5 / native | — (0/12) | 5380 [5360–5500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quiche | phone | busy | ka1000 / ack3 | 1000 [500–1000] (12/12) | 1500 [1000–1500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quiche | phone | busy | ka1000 / ack5 | 1000 [500–1000] (12/12) | 5000 [4500–5000] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quiche | phone | busy | ka1000 / native | — (0/12) | 30380 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quiche | phone | busy | ka2000 / native | — (0/12) | 30380 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quiche | phone | busy | ka500 / native | — (0/12) | 30385 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quiche | phone | busy | ka5000 / native | — (0/12) | 30380 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quiche | phone | busy | progress / progress | 1000 [500–1000] (12/12) | 5000 [4500–5000] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quiche | phone | busy | scoped / scoped | 1000 [500–1000] (12/12) | 5085 [4520–5165] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quinn | deep | idle | default / native | — (0/12) | 23140 [23140–23140] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | deep | idle | fast5 / native | — (0/12) | 5680 [4080–6020] (12/12) | 4 / 8 / 0 | — | — (0/12) |
| silent-route | quinn | deep | idle | ka1000 / ack3 | 1680 [80–2020] (12/12) | 2500 [0–2780] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quinn | deep | idle | ka1000 / ack5 | 1670 [0–1860] (12/12) | 5680 [4080–6020] (12/12) | 4 / 8 / 0 | — | — (0/12) |
| silent-route | quinn | deep | idle | ka1000 / native | — (0/12) | 30680 [29080–31020] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | deep | idle | ka2000 / native | — (0/12) | 30370 [27750–32170] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | deep | idle | ka500 / native | — (0/12) | 30300 [29700–30830] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | deep | idle | ka5000 / native | — (0/12) | 33810 [28140–34670] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | deep | idle | progress / progress | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| silent-route | quinn | deep | idle | scoped / scoped | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| silent-route | quinn | deep | idle | scoped-idle15 / scoped-idle15 | 8360 [1500–15120] (12/12) | 12360 [5500–19120] (12/12) | 1 / 11 / 0 | — | — (0/12) |
| silent-route | quinn | deep | busy | alternate / alternate | 500 [0–1000] (12/12) | 7745 [5040–9150] (12/12) | 3 / 9 / 0 | — | 2870 [1155–36140] (12/12) |
| silent-route | quinn | deep | busy | default / native | — (0/12) | 30500 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | deep | busy | fast5 / native | — (0/12) | 5500 [5000–5500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quinn | deep | busy | ka1000 / ack3 | 1000 [500–1500] (12/12) | 1885 [1375–2410] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quinn | deep | busy | ka1000 / ack5 | 1000 [500–1500] (12/12) | 5000 [4500–5500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quinn | deep | busy | ka1000 / native | — (0/12) | 30500 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | deep | busy | ka2000 / native | — (0/12) | 30500 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | deep | busy | ka500 / native | — (0/12) | 30500 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | deep | busy | ka5000 / native | — (0/12) | 30500 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | deep | busy | progress / progress | 500 [0–1000] (12/12) | 4500 [3000–5000] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quinn | deep | busy | scoped / scoped | 500 [0–1000] (12/12) | 5075 [4620–5290] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quinn | phone | idle | default / native | — (0/12) | 21600 [21600–21600] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | phone | idle | fast5 / native | — (0/12) | 5700 [4730–6090] (12/12) | 1 / 11 / 0 | — | — (0/12) |
| silent-route | quinn | phone | idle | ka1000 / ack3 | 1700 [730–2090] (12/12) | 2200 [1230–2590] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quinn | phone | idle | ka1000 / ack5 | 1700 [730–2090] (12/12) | 5700 [4730–6090] (12/12) | 1 / 11 / 0 | — | — (0/12) |
| silent-route | quinn | phone | idle | ka1000 / native | — (0/12) | 30700 [29730–31090] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | phone | idle | ka2000 / native | — (0/12) | 30650 [30590–32060] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | phone | idle | ka500 / native | — (0/12) | 30150 [29880–30600] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | phone | idle | ka5000 / native | — (0/12) | 31950 [31900–32400] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | phone | idle | progress / progress | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| silent-route | quinn | phone | idle | scoped / scoped | — (0/12) | — (0/12) | 0 / 0 / 12 | — | — (0/12) |
| silent-route | quinn | phone | idle | scoped-idle15 / scoped-idle15 | 8360 [1500–15120] (12/12) | 12360 [5500–19120] (12/12) | 1 / 11 / 0 | — | — (0/12) |
| silent-route | quinn | phone | busy | alternate / alternate | 1000 [500–1000] (12/12) | 7605 [7065–8665] (12/12) | 0 / 12 / 0 | — | 2605 [2065–3665] (12/12) |
| silent-route | quinn | phone | busy | default / native | — (0/12) | 30405 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | phone | busy | fast5 / native | — (0/12) | 5405 [5000–5445] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quinn | phone | busy | ka1000 / ack3 | 1000 [1000–1000] (12/12) | 1500 [1500–1500] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quinn | phone | busy | ka1000 / ack5 | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quinn | phone | busy | ka1000 / native | — (0/12) | 30405 [30000–30445] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | phone | busy | ka2000 / native | — (0/12) | 30405 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | phone | busy | ka500 / native | — (0/12) | 30425 [30000–30450] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | phone | busy | ka5000 / native | — (0/12) | 30405 [30000–30500] (12/12) | 0 / 12 / 0 | — | — (0/12) |
| silent-route | quinn | phone | busy | progress / progress | 1000 [500–1000] (12/12) | 5000 [4500–5000] (12/12) | 12 / 0 / 0 | — | — (0/12) |
| silent-route | quinn | phone | busy | scoped / scoped | 1000 [500–1000] (12/12) | 5050 [4775–5155] (12/12) | 12 / 0 / 0 | — | — (0/12) |

## Hourly false alarms and cost

Traffic includes both senders' attempted IPv4/UDP wire bytes (28 bytes over QUIC payload per packet). Device packets are sent, rather than received. Wake clusters use the phone's sent and received packets. With two routes, summing their clusters gives an upper bound because clusters can overlap. Busy and idle rows are separate, and every group is averaged over four seeded hours.

| Hour | Library | Link | Work owed | Plan / rule | Down transitions | Down/h | Slow seconds/h | Down seconds/h | Packets/h | Phone sent/h | KiB/h | Wake clusters/h (100 ms / 1 s) |
|---|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| clean | quiche | deep | idle | default / native | 0 | 0.00 | 0.0 | 0.0 | 0 | 0 | 0.0 | 0 / 0 |
| clean | quiche | deep | idle | fast5 / native | 4 | 1.00 | 0.0 | 3.1 | 4852 | 2579 | 291.7 | 4466 / 1699 |
| clean | quiche | deep | idle | ka1000 / ack3 | 273 | 68.25 | 183.6 | 53.9 | 4838 | 2565 | 281.4 | 4464 / 1708 |
| clean | quiche | deep | idle | ka1000 / ack5 | 1 | 0.25 | 237.1 | 0.4 | 4838 | 2565 | 281.4 | 4464 / 1708 |
| clean | quiche | deep | idle | ka1000 / native | 0 | 0.00 | 0.0 | 0.0 | 4838 | 2565 | 281.4 | 4464 / 1708 |
| clean | quiche | deep | idle | ka2000 / native | 0 | 0.00 | 0.0 | 0.0 | 3136 | 1682 | 182.4 | 2857 / 1317 |
| clean | quiche | deep | idle | ka500 / native | 0 | 0.00 | 0.0 | 0.0 | 10914 | 5743 | 647.9 | 8064 / 0 |
| clean | quiche | deep | idle | ka5000 / native | 0 | 0.00 | 0.0 | 0.0 | 1551 | 830 | 90.2 | 1393 / 644 |
| clean | quiche | deep | idle | progress / progress | 0 | 0.00 | 0.0 | 0.0 | 318 | 172 | 277.9 | 134 / 47 |
| clean | quiche | deep | idle | scoped / scoped | 0 | 0.00 | 0.0 | 0.0 | 318 | 172 | 277.9 | 134 / 47 |
| clean | quiche | deep | idle | scoped-idle15 / scoped-idle15 | 0 | 0.00 | 35.3 | 0.0 | 972 | 606 | 61.9 | 624 / 243 |
| clean | quiche | deep | busy | alternate / alternate | 0 | 0.00 | 1105.0 | 0.0 | 183973 | 59686 | 116935.6 | 9348 / 123 |
| clean | quiche | deep | busy | default / native | 0 | 0.00 | 0.0 | 0.0 | 176850 | 56237 | 115583.4 | 9251 / 0 |
| clean | quiche | deep | busy | fast5 / native | 0 | 0.00 | 0.0 | 0.0 | 179627 | 57295 | 116422.5 | 9097 / 0 |
| clean | quiche | deep | busy | ka1000 / ack3 | 8 | 2.00 | 26.2 | 0.6 | 179348 | 57080 | 117148.6 | 9222 / 0 |
| clean | quiche | deep | busy | ka1000 / ack5 | 0 | 0.00 | 26.8 | 0.0 | 179348 | 57080 | 117148.6 | 9222 / 0 |
| clean | quiche | deep | busy | ka1000 / native | 0 | 0.00 | 0.0 | 0.0 | 179348 | 57080 | 117148.6 | 9222 / 0 |
| clean | quiche | deep | busy | ka2000 / native | 0 | 0.00 | 0.0 | 0.0 | 179759 | 57266 | 117204.7 | 9173 / 0 |
| clean | quiche | deep | busy | ka500 / native | 0 | 0.00 | 0.0 | 0.0 | 176900 | 56408 | 115137.6 | 9246 / 0 |
| clean | quiche | deep | busy | ka5000 / native | 0 | 0.00 | 0.0 | 0.0 | 175595 | 56012 | 113835.7 | 9288 / 0 |
| clean | quiche | deep | busy | progress / progress | 13 | 3.25 | 1123.3 | 4.2 | 177238 | 56476 | 115110.3 | 9198 / 0 |
| clean | quiche | deep | busy | scoped / scoped | 0 | 0.00 | 1116.3 | 0.0 | 185556 | 59870 | 117583.9 | 9068 / 0 |
| clean | quiche | phone | idle | default / native | 0 | 0.00 | 0.0 | 0.0 | 0 | 0 | 0.0 | 0 / 0 |
| clean | quiche | phone | idle | fast5 / native | 0 | 0.00 | 0.0 | 0.0 | 5919 | 3073 | 344.0 | 5606 / 2295 |
| clean | quiche | phone | idle | ka1000 / ack3 | 80 | 20.00 | 12.9 | 4.1 | 5924 | 3076 | 344.2 | 5606 / 2297 |
| clean | quiche | phone | idle | ka1000 / ack5 | 0 | 0.00 | 17.0 | 0.0 | 5924 | 3076 | 344.2 | 5606 / 2297 |
| clean | quiche | phone | idle | ka1000 / native | 0 | 0.00 | 0.0 | 0.0 | 5924 | 3076 | 344.2 | 5606 / 2297 |
| clean | quiche | phone | idle | ka2000 / native | 0 | 0.00 | 0.0 | 0.0 | 3437 | 1783 | 199.6 | 3244 / 1519 |
| clean | quiche | phone | idle | ka500 / native | 0 | 0.00 | 0.0 | 0.0 | 9325 | 4822 | 541.7 | 8868 / 0 |
| clean | quiche | phone | idle | ka5000 / native | 0 | 0.00 | 0.0 | 0.0 | 1513 | 787 | 87.8 | 1430 / 672 |
| clean | quiche | phone | idle | progress / progress | 0 | 0.00 | 0.0 | 0.0 | 286 | 157 | 269.4 | 117 / 32 |
| clean | quiche | phone | idle | scoped / scoped | 0 | 0.00 | 0.0 | 0.0 | 286 | 157 | 269.4 | 117 / 32 |
| clean | quiche | phone | idle | scoped-idle15 / scoped-idle15 | 0 | 0.00 | 9.5 | 0.0 | 866 | 552 | 55.2 | 564 / 240 |
| clean | quiche | phone | busy | alternate / alternate | 0 | 0.00 | 13.6 | 0.0 | 245203 | 92701 | 132782.9 | 6491 / 0 |
| clean | quiche | phone | busy | default / native | 0 | 0.00 | 0.0 | 0.0 | 245280 | 92724 | 132778.0 | 6499 / 0 |
| clean | quiche | phone | busy | fast5 / native | 0 | 0.00 | 0.0 | 0.0 | 244206 | 92179 | 132804.2 | 6645 / 0 |
| clean | quiche | phone | busy | ka1000 / ack3 | 0 | 0.00 | 0.5 | 0.0 | 243917 | 92066 | 132845.0 | 6646 / 0 |
| clean | quiche | phone | busy | ka1000 / ack5 | 0 | 0.00 | 0.5 | 0.0 | 243917 | 92066 | 132845.0 | 6646 / 0 |
| clean | quiche | phone | busy | ka1000 / native | 0 | 0.00 | 0.0 | 0.0 | 243917 | 92066 | 132845.0 | 6646 / 0 |
| clean | quiche | phone | busy | ka2000 / native | 0 | 0.00 | 0.0 | 0.0 | 244761 | 92552 | 132826.8 | 6533 / 0 |
| clean | quiche | phone | busy | ka500 / native | 0 | 0.00 | 0.0 | 0.0 | 244349 | 92303 | 132744.2 | 6566 / 0 |
| clean | quiche | phone | busy | ka5000 / native | 0 | 0.00 | 0.0 | 0.0 | 243722 | 91905 | 132954.8 | 6652 / 0 |
| clean | quiche | phone | busy | progress / progress | 0 | 0.00 | 15.9 | 0.0 | 244955 | 92582 | 132847.5 | 6515 / 0 |
| clean | quiche | phone | busy | scoped / scoped | 0 | 0.00 | 15.9 | 0.0 | 243891 | 92087 | 132756.3 | 6621 / 0 |
| clean | quinn | deep | idle | default / native | 383 | 95.75 | 0.0 | 191.3 | 3066 | 1604 | 1800.8 | 940 / 186 |
| clean | quinn | deep | idle | fast5 / native | 1 | 0.25 | 0.0 | 0.4 | 5108 | 2782 | 318.0 | 4402 / 1765 |
| clean | quinn | deep | idle | ka1000 / ack3 | 244 | 61.00 | 178.7 | 50.0 | 5101 | 2774 | 309.3 | 4401 / 1766 |
| clean | quinn | deep | idle | ka1000 / ack5 | 1 | 0.25 | 228.6 | 0.1 | 5101 | 2774 | 309.3 | 4401 / 1766 |
| clean | quinn | deep | idle | ka1000 / native | 0 | 0.00 | 0.0 | 0.0 | 5101 | 2774 | 309.3 | 4401 / 1766 |
| clean | quinn | deep | idle | ka2000 / native | 0 | 0.00 | 0.0 | 0.0 | 3335 | 1821 | 202.0 | 2824 / 1309 |
| clean | quinn | deep | idle | ka500 / native | 0 | 0.00 | 0.0 | 0.0 | 10618 | 5590 | 634.0 | 8251 / 0 |
| clean | quinn | deep | idle | ka5000 / native | 0 | 0.00 | 0.0 | 0.0 | 1647 | 904 | 99.6 | 1380 / 641 |
| clean | quinn | deep | idle | progress / progress | 0 | 0.00 | 0.0 | 0.0 | 908 | 478 | 530.3 | 289 / 55 |
| clean | quinn | deep | idle | scoped / scoped | 0 | 0.00 | 0.0 | 0.0 | 908 | 478 | 530.3 | 289 / 55 |
| clean | quinn | deep | idle | scoped-idle15 / scoped-idle15 | 0 | 0.00 | 38.2 | 0.0 | 1039 | 650 | 67.8 | 603 / 242 |
| clean | quinn | deep | busy | alternate / alternate | 1 | 0.25 | 1159.8 | 0.2 | 129915 | 41572 | 125001.7 | 9132 / 165 |
| clean | quinn | deep | busy | default / native | 0 | 0.00 | 0.0 | 0.0 | 131441 | 41666 | 125850.0 | 8750 / 0 |
| clean | quinn | deep | busy | fast5 / native | 1 | 0.25 | 0.0 | 0.4 | 130854 | 41522 | 125526.0 | 8762 / 0 |
| clean | quinn | deep | busy | ka1000 / ack3 | 97 | 24.25 | 94.2 | 15.5 | 131441 | 41666 | 125850.0 | 8750 / 0 |
| clean | quinn | deep | busy | ka1000 / ack5 | 2 | 0.50 | 109.1 | 0.7 | 131441 | 41666 | 125850.0 | 8750 / 0 |
| clean | quinn | deep | busy | ka1000 / native | 0 | 0.00 | 0.0 | 0.0 | 131441 | 41666 | 125850.0 | 8750 / 0 |
| clean | quinn | deep | busy | ka2000 / native | 0 | 0.00 | 0.0 | 0.0 | 131441 | 41666 | 125850.0 | 8750 / 0 |
| clean | quinn | deep | busy | ka500 / native | 0 | 0.00 | 0.0 | 0.0 | 127614 | 40716 | 123019.9 | 8837 / 0 |
| clean | quinn | deep | busy | ka5000 / native | 0 | 0.00 | 0.0 | 0.0 | 131441 | 41666 | 125850.0 | 8750 / 0 |
| clean | quinn | deep | busy | progress / progress | 35 | 8.75 | 1201.1 | 8.2 | 131441 | 41666 | 125850.0 | 8750 / 0 |
| clean | quinn | deep | busy | scoped / scoped | 1 | 0.25 | 1195.2 | 0.5 | 128864 | 40992 | 124185.3 | 8810 / 0 |
| clean | quinn | phone | idle | default / native | 429 | 107.25 | 0.0 | 159.8 | 3030 | 1575 | 1886.9 | 853 / 118 |
| clean | quinn | phone | idle | fast5 / native | 0 | 0.00 | 0.0 | 0.0 | 5998 | 3155 | 364.5 | 5460 / 2319 |
| clean | quinn | phone | idle | ka1000 / ack3 | 99 | 24.75 | 14.3 | 5.3 | 5998 | 3155 | 364.5 | 5460 / 2319 |
| clean | quinn | phone | idle | ka1000 / ack5 | 0 | 0.00 | 19.6 | 0.0 | 5998 | 3155 | 364.5 | 5460 / 2319 |
| clean | quinn | phone | idle | ka1000 / native | 0 | 0.00 | 0.0 | 0.0 | 5998 | 3155 | 364.5 | 5460 / 2319 |
| clean | quinn | phone | idle | ka2000 / native | 0 | 0.00 | 0.0 | 0.0 | 3470 | 1821 | 210.8 | 3172 / 1508 |
| clean | quinn | phone | idle | ka500 / native | 0 | 0.00 | 0.0 | 0.0 | 9339 | 4894 | 567.7 | 8568 / 0 |
| clean | quinn | phone | idle | ka5000 / native | 0 | 0.00 | 0.0 | 0.0 | 1568 | 828 | 95.2 | 1415 / 668 |
| clean | quinn | phone | idle | progress / progress | 0 | 0.00 | 0.0 | 0.0 | 801 | 419 | 498.4 | 221 / 31 |
| clean | quinn | phone | idle | scoped / scoped | 0 | 0.00 | 0.0 | 0.0 | 801 | 419 | 498.4 | 221 / 31 |
| clean | quinn | phone | idle | scoped-idle15 / scoped-idle15 | 0 | 0.00 | 10.6 | 0.0 | 929 | 588 | 60.9 | 564 / 239 |
| clean | quinn | phone | busy | alternate / alternate | 0 | 0.00 | 59.6 | 0.0 | 172202 | 62872 | 128848.5 | 7701 / 3 |
| clean | quinn | phone | busy | default / native | 0 | 0.00 | 0.0 | 0.0 | 170867 | 62372 | 129039.6 | 7788 / 0 |
| clean | quinn | phone | busy | fast5 / native | 0 | 0.00 | 0.0 | 0.0 | 172870 | 63047 | 128921.9 | 7677 / 0 |
| clean | quinn | phone | busy | ka1000 / ack3 | 17 | 4.25 | 4.3 | 1.0 | 172870 | 63047 | 128921.9 | 7677 / 0 |
| clean | quinn | phone | busy | ka1000 / ack5 | 0 | 0.00 | 5.3 | 0.0 | 172870 | 63047 | 128921.9 | 7677 / 0 |
| clean | quinn | phone | busy | ka1000 / native | 0 | 0.00 | 0.0 | 0.0 | 172870 | 63047 | 128921.9 | 7677 / 0 |
| clean | quinn | phone | busy | ka2000 / native | 0 | 0.00 | 0.0 | 0.0 | 170867 | 62372 | 129039.6 | 7788 / 0 |
| clean | quinn | phone | busy | ka500 / native | 0 | 0.00 | 0.0 | 0.0 | 171171 | 62468 | 128967.1 | 7746 / 0 |
| clean | quinn | phone | busy | ka5000 / native | 0 | 0.00 | 0.0 | 0.0 | 170867 | 62372 | 129039.6 | 7788 / 0 |
| clean | quinn | phone | busy | progress / progress | 0 | 0.00 | 60.3 | 0.0 | 170867 | 62372 | 129039.6 | 7788 / 0 |
| clean | quinn | phone | busy | scoped / scoped | 0 | 0.00 | 59.8 | 0.0 | 172184 | 62862 | 128835.3 | 7696 / 0 |
| fade-hour | quiche | deep | idle | default / native | 0 | 0.00 | 0.0 | 0.0 | 0 | 0 | 0.0 | 0 / 0 |
| fade-hour | quiche | deep | idle | fast5 / native | 18 | 4.50 | 0.0 | 12.5 | 4857 | 2595 | 324.6 | 4456 / 1680 |
| fade-hour | quiche | deep | idle | ka1000 / ack3 | 316 | 79.00 | 187.6 | 80.2 | 4846 | 2580 | 281.9 | 4461 / 1690 |
| fade-hour | quiche | deep | idle | ka1000 / ack5 | 17 | 4.25 | 261.7 | 6.1 | 4846 | 2580 | 281.9 | 4461 / 1690 |
| fade-hour | quiche | deep | idle | ka1000 / native | 0 | 0.00 | 0.0 | 0.0 | 4846 | 2580 | 281.9 | 4461 / 1690 |
| fade-hour | quiche | deep | idle | ka2000 / native | 0 | 0.00 | 0.0 | 0.0 | 3180 | 1716 | 185.1 | 2848 / 1324 |
| fade-hour | quiche | deep | idle | ka500 / native | 0 | 0.00 | 0.0 | 0.0 | 10908 | 5752 | 647.1 | 8044 / 0 |
| fade-hour | quiche | deep | idle | ka5000 / native | 0 | 0.00 | 0.0 | 0.0 | 1547 | 837 | 90.1 | 1389 / 646 |
| fade-hour | quiche | deep | idle | progress / progress | 0 | 0.00 | 0.0 | 0.0 | 319 | 173 | 274.8 | 135 / 48 |
| fade-hour | quiche | deep | idle | scoped / scoped | 0 | 0.00 | 0.0 | 0.0 | 319 | 173 | 274.8 | 135 / 48 |
| fade-hour | quiche | deep | idle | scoped-idle15 / scoped-idle15 | 1 | 0.25 | 44.3 | 0.7 | 999 | 623 | 63.6 | 646 / 242 |
| fade-hour | quiche | deep | busy | alternate / alternate | 15 | 3.75 | 1119.6 | 7.1 | 182076 | 59116 | 115575.0 | 9378 / 136 |
| fade-hour | quiche | deep | busy | default / native | 0 | 0.00 | 0.0 | 0.0 | 176431 | 56057 | 115739.0 | 9277 / 0 |
| fade-hour | quiche | deep | busy | fast5 / native | 12 | 3.00 | 0.0 | 6.2 | 174994 | 55719 | 113683.8 | 9246 / 3 |
| fade-hour | quiche | deep | busy | ka1000 / ack3 | 35 | 8.75 | 31.9 | 18.1 | 178048 | 56629 | 116727.6 | 9181 / 0 |
| fade-hour | quiche | deep | busy | ka1000 / ack5 | 12 | 3.00 | 45.9 | 4.1 | 178048 | 56629 | 116727.6 | 9181 / 0 |
| fade-hour | quiche | deep | busy | ka1000 / native | 0 | 0.00 | 0.0 | 0.0 | 178048 | 56629 | 116727.6 | 9181 / 0 |
| fade-hour | quiche | deep | busy | ka2000 / native | 0 | 0.00 | 0.0 | 0.0 | 176465 | 56194 | 116039.4 | 9285 / 0 |
| fade-hour | quiche | deep | busy | ka500 / native | 0 | 0.00 | 0.0 | 0.0 | 177042 | 56446 | 115199.3 | 9146 / 0 |
| fade-hour | quiche | deep | busy | ka5000 / native | 0 | 0.00 | 0.0 | 0.0 | 177406 | 56598 | 115162.8 | 9146 / 0 |
| fade-hour | quiche | deep | busy | progress / progress | 23 | 5.75 | 1139.3 | 13.8 | 176171 | 56055 | 114587.6 | 9206 / 0 |
| fade-hour | quiche | deep | busy | scoped / scoped | 14 | 3.50 | 1130.7 | 17.5 | 180193 | 58256 | 114844.6 | 9218 / 0 |
| fade-hour | quiche | phone | idle | default / native | 0 | 0.00 | 0.0 | 0.0 | 0 | 0 | 0.0 | 0 / 0 |
| fade-hour | quiche | phone | idle | fast5 / native | 12 | 3.00 | 0.0 | 5.0 | 5921 | 3094 | 367.6 | 5588 / 2272 |
| fade-hour | quiche | phone | idle | ka1000 / ack3 | 113 | 28.25 | 15.4 | 22.7 | 5922 | 3094 | 344.2 | 5594 / 2272 |
| fade-hour | quiche | phone | idle | ka1000 / ack5 | 10 | 2.50 | 34.9 | 3.2 | 5922 | 3094 | 344.2 | 5594 / 2272 |
| fade-hour | quiche | phone | idle | ka1000 / native | 0 | 0.00 | 0.0 | 0.0 | 5922 | 3094 | 344.2 | 5594 / 2272 |
| fade-hour | quiche | phone | idle | ka2000 / native | 0 | 0.00 | 0.0 | 0.0 | 3450 | 1812 | 200.6 | 3241 / 1518 |
| fade-hour | quiche | phone | idle | ka500 / native | 0 | 0.00 | 0.0 | 0.0 | 9320 | 4849 | 541.4 | 8858 / 0 |
| fade-hour | quiche | phone | idle | ka5000 / native | 0 | 0.00 | 0.0 | 0.0 | 1559 | 826 | 90.6 | 1446 / 673 |
| fade-hour | quiche | phone | idle | progress / progress | 0 | 0.00 | 0.0 | 0.0 | 281 | 155 | 264.7 | 114 / 32 |
| fade-hour | quiche | phone | idle | scoped / scoped | 0 | 0.00 | 0.0 | 0.0 | 281 | 155 | 264.7 | 114 / 32 |
| fade-hour | quiche | phone | idle | scoped-idle15 / scoped-idle15 | 4 | 1.00 | 14.1 | 0.8 | 862 | 557 | 55.1 | 566 / 239 |
| fade-hour | quiche | phone | busy | alternate / alternate | 12 | 3.00 | 37.7 | 5.1 | 243347 | 91821 | 132299.3 | 6586 / 10 |
| fade-hour | quiche | phone | busy | default / native | 0 | 0.00 | 0.0 | 0.0 | 243293 | 91837 | 131999.5 | 6541 / 0 |
| fade-hour | quiche | phone | busy | fast5 / native | 12 | 3.00 | 0.0 | 4.3 | 241618 | 91268 | 131632.6 | 6628 / 3 |
| fade-hour | quiche | phone | busy | ka1000 / ack3 | 29 | 7.25 | 4.2 | 20.2 | 242103 | 91266 | 132096.5 | 6648 / 0 |
| fade-hour | quiche | phone | busy | ka1000 / ack5 | 12 | 3.00 | 20.5 | 3.9 | 242103 | 91266 | 132096.5 | 6648 / 0 |
| fade-hour | quiche | phone | busy | ka1000 / native | 0 | 0.00 | 0.0 | 0.0 | 242103 | 91266 | 132096.5 | 6648 / 0 |
| fade-hour | quiche | phone | busy | ka2000 / native | 0 | 0.00 | 0.0 | 0.0 | 241884 | 91184 | 132182.1 | 6686 / 0 |
| fade-hour | quiche | phone | busy | ka500 / native | 0 | 0.00 | 0.0 | 0.0 | 241951 | 91210 | 132076.5 | 6677 / 0 |
| fade-hour | quiche | phone | busy | ka5000 / native | 0 | 0.00 | 0.0 | 0.0 | 242718 | 91582 | 132111.6 | 6561 / 0 |
| fade-hour | quiche | phone | busy | progress / progress | 12 | 3.00 | 37.1 | 6.9 | 242164 | 91330 | 132072.2 | 6647 / 0 |
| fade-hour | quiche | phone | busy | scoped / scoped | 12 | 3.00 | 39.8 | 5.0 | 241788 | 91078 | 132235.0 | 6730 / 0 |
| fade-hour | quinn | deep | idle | default / native | 379 | 94.75 | 0.0 | 198.5 | 3134 | 1635 | 1820.8 | 950 / 196 |
| fade-hour | quinn | deep | idle | fast5 / native | 18 | 4.50 | 0.0 | 8.3 | 5221 | 2852 | 397.4 | 4409 / 1734 |
| fade-hour | quinn | deep | idle | ka1000 / ack3 | 306 | 76.50 | 189.3 | 75.8 | 5106 | 2800 | 309.6 | 4392 / 1744 |
| fade-hour | quinn | deep | idle | ka1000 / ack5 | 15 | 3.75 | 259.3 | 5.8 | 5106 | 2800 | 309.6 | 4392 / 1744 |
| fade-hour | quinn | deep | idle | ka1000 / native | 0 | 0.00 | 0.0 | 0.0 | 5106 | 2800 | 309.6 | 4392 / 1744 |
| fade-hour | quinn | deep | idle | ka2000 / native | 0 | 0.00 | 0.0 | 0.0 | 3362 | 1857 | 203.5 | 2823 / 1310 |
| fade-hour | quinn | deep | idle | ka500 / native | 0 | 0.00 | 0.0 | 0.0 | 10617 | 5614 | 633.9 | 8237 / 0 |
| fade-hour | quinn | deep | idle | ka5000 / native | 0 | 0.00 | 0.0 | 0.0 | 1633 | 906 | 98.8 | 1376 / 641 |
| fade-hour | quinn | deep | idle | progress / progress | 0 | 0.00 | 0.0 | 0.0 | 952 | 499 | 546.2 | 293 / 61 |
| fade-hour | quinn | deep | idle | scoped / scoped | 0 | 0.00 | 0.0 | 0.0 | 952 | 499 | 546.2 | 293 / 61 |
| fade-hour | quinn | deep | idle | scoped-idle15 / scoped-idle15 | 1 | 0.25 | 49.2 | 0.4 | 1068 | 667 | 69.7 | 620 / 240 |
| fade-hour | quinn | deep | busy | alternate / alternate | 17 | 4.25 | 1164.8 | 16.6 | 129733 | 41488 | 124856.0 | 9102 / 166 |
| fade-hour | quinn | deep | busy | default / native | 0 | 0.00 | 0.0 | 0.0 | 128726 | 40868 | 124341.6 | 8734 / 0 |
| fade-hour | quinn | deep | busy | fast5 / native | 19 | 4.75 | 0.0 | 11.1 | 130096 | 41308 | 123387.5 | 8614 / 5 |
| fade-hour | quinn | deep | busy | ka1000 / ack3 | 118 | 29.50 | 95.1 | 43.4 | 128726 | 40868 | 124341.6 | 8734 / 0 |
| fade-hour | quinn | deep | busy | ka1000 / ack5 | 19 | 4.75 | 126.8 | 11.8 | 128726 | 40868 | 124341.6 | 8734 / 0 |
| fade-hour | quinn | deep | busy | ka1000 / native | 0 | 0.00 | 0.0 | 0.0 | 128726 | 40868 | 124341.6 | 8734 / 0 |
| fade-hour | quinn | deep | busy | ka2000 / native | 0 | 0.00 | 0.0 | 0.0 | 128726 | 40868 | 124341.6 | 8734 / 0 |
| fade-hour | quinn | deep | busy | ka500 / native | 0 | 0.00 | 0.0 | 0.0 | 129601 | 41030 | 125247.4 | 8766 / 0 |
| fade-hour | quinn | deep | busy | ka5000 / native | 0 | 0.00 | 0.0 | 0.0 | 128726 | 40868 | 124341.6 | 8734 / 0 |
| fade-hour | quinn | deep | busy | progress / progress | 46 | 11.50 | 1181.7 | 27.7 | 128726 | 40868 | 124341.6 | 8734 / 0 |
| fade-hour | quinn | deep | busy | scoped / scoped | 18 | 4.50 | 1204.7 | 18.6 | 128621 | 40872 | 123991.2 | 8764 / 0 |
| fade-hour | quinn | phone | idle | default / native | 430 | 107.50 | 0.0 | 156.8 | 2993 | 1563 | 1878.1 | 838 / 117 |
| fade-hour | quinn | phone | idle | fast5 / native | 9 | 2.25 | 0.0 | 3.5 | 6056 | 3211 | 414.8 | 5456 / 2298 |
| fade-hour | quinn | phone | idle | ka1000 / ack3 | 131 | 32.75 | 17.6 | 28.9 | 5986 | 3169 | 363.7 | 5447 / 2298 |
| fade-hour | quinn | phone | idle | ka1000 / ack5 | 9 | 2.25 | 42.8 | 3.7 | 5986 | 3169 | 363.7 | 5447 / 2298 |
| fade-hour | quinn | phone | idle | ka1000 / native | 0 | 0.00 | 0.0 | 0.0 | 5986 | 3169 | 363.7 | 5447 / 2298 |
| fade-hour | quinn | phone | idle | ka2000 / native | 0 | 0.00 | 0.0 | 0.0 | 3470 | 1836 | 210.8 | 3167 / 1509 |
| fade-hour | quinn | phone | idle | ka500 / native | 0 | 0.00 | 0.0 | 0.0 | 9299 | 4916 | 565.4 | 8555 / 0 |
| fade-hour | quinn | phone | idle | ka5000 / native | 0 | 0.00 | 0.0 | 0.0 | 1572 | 842 | 95.4 | 1418 / 671 |
| fade-hour | quinn | phone | idle | progress / progress | 0 | 0.00 | 0.0 | 0.0 | 810 | 421 | 504.0 | 223 / 32 |
| fade-hour | quinn | phone | idle | scoped / scoped | 0 | 0.00 | 0.0 | 0.0 | 810 | 421 | 504.0 | 223 / 32 |
| fade-hour | quinn | phone | idle | scoped-idle15 / scoped-idle15 | 2 | 0.50 | 14.8 | 0.4 | 934 | 598 | 61.2 | 570 / 239 |
| fade-hour | quinn | phone | busy | alternate / alternate | 12 | 3.00 | 86.9 | 7.2 | 170466 | 62098 | 128966.5 | 7738 / 14 |
| fade-hour | quinn | phone | busy | default / native | 0 | 0.00 | 0.0 | 0.0 | 169747 | 61851 | 128995.6 | 7794 / 1 |
| fade-hour | quinn | phone | busy | fast5 / native | 11 | 2.75 | 0.0 | 7.0 | 169450 | 61866 | 127860.6 | 7823 / 4 |
| fade-hour | quinn | phone | busy | ka1000 / ack3 | 41 | 10.25 | 8.1 | 29.1 | 169837 | 61850 | 129030.3 | 7856 / 0 |
| fade-hour | quinn | phone | busy | ka1000 / ack5 | 15 | 3.75 | 28.3 | 8.9 | 169837 | 61850 | 129030.3 | 7856 / 0 |
| fade-hour | quinn | phone | busy | ka1000 / native | 0 | 0.00 | 0.0 | 0.0 | 169837 | 61850 | 129030.3 | 7856 / 0 |
| fade-hour | quinn | phone | busy | ka2000 / native | 0 | 0.00 | 0.0 | 0.0 | 169747 | 61851 | 128995.6 | 7794 / 1 |
| fade-hour | quinn | phone | busy | ka500 / native | 0 | 0.00 | 0.0 | 0.0 | 169523 | 61852 | 128956.8 | 7858 / 0 |
| fade-hour | quinn | phone | busy | ka5000 / native | 0 | 0.00 | 0.0 | 0.0 | 169747 | 61851 | 128995.6 | 7794 / 1 |
| fade-hour | quinn | phone | busy | progress / progress | 15 | 3.75 | 92.3 | 17.0 | 169747 | 61851 | 128995.6 | 7794 / 1 |
| fade-hour | quinn | phone | busy | scoped / scoped | 13 | 3.25 | 90.1 | 10.8 | 170381 | 62044 | 128895.3 | 7707 / 1 |

## Simultaneous Central and direct machine challenges

Challenge begins at scheduled onset and repeats at 1 s intervals for this control. Values are ms with lower median [min–max] and observed/total.

| Library | Link | Scenario | Central fresh echo | Central slow | Central no response | Router fresh echo | Router slow | Router no response |
|---|---|---|---:|---:|---:|---:|---:|---:|
| quiche | deep | both-answer | 610 [545–1605] (12/12) | 2000 [1000–8000] (10/12) | — (0/12) | 805 [645–5925] (12/12) | 2000 [1000–8000] (12/12) | 5000 [5000–5000] (1/12) |
| quiche | deep | both-silent | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quiche | deep | central-silent | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) | 805 [645–5925] (12/12) | 2000 [1000–8000] (12/12) | 5000 [5000–5000] (1/12) |
| quiche | deep | machine-path-blocked | 610 [545–1605] (12/12) | 2000 [1000–8000] (10/12) | — (0/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quiche | deep | machine-router-asleep | 610 [545–1605] (12/12) | 2000 [1000–8000] (10/12) | — (0/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quiche | deep | machine-router-dead | 610 [545–1605] (12/12) | 2000 [1000–8000] (10/12) | — (0/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quiche | deep | machine-short-fade | 610 [545–1605] (12/12) | 2000 [1000–8000] (10/12) | — (0/12) | 4235 [4030–6505] (12/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (2/12) |
| quiche | deep | machine-silent | 610 [545–1605] (12/12) | 2000 [1000–8000] (10/12) | — (0/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quiche | phone | both-answer | 320 [295–1300] (12/12) | 2000 [1000–8000] (7/12) | — (0/12) | 355 [310–1385] (12/12) | 2000 [1000–9000] (6/12) | — (0/12) |
| quiche | phone | both-silent | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quiche | phone | central-silent | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) | 375 [310–1385] (12/12) | 2000 [1000–9000] (6/12) | — (0/12) |
| quiche | phone | machine-path-blocked | 320 [295–1300] (12/12) | 2000 [1000–8000] (7/12) | — (0/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quiche | phone | machine-router-asleep | 320 [295–1300] (12/12) | 2000 [1000–8000] (7/12) | — (0/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quiche | phone | machine-router-dead | 320 [295–1300] (12/12) | 2000 [1000–8000] (7/12) | — (0/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quiche | phone | machine-short-fade | 320 [295–1300] (12/12) | 2000 [1000–8000] (7/12) | — (0/12) | 3505 [3315–3640] (12/12) | 1000 [1000–1000] (12/12) | — (0/12) |
| quiche | phone | machine-silent | 320 [295–1300] (12/12) | 2000 [1000–8000] (7/12) | — (0/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quinn | deep | both-answer | 645 [550–1700] (12/12) | 2000 [1000–8000] (10/12) | — (0/12) | 920 [565–2095] (12/12) | 2000 [1000–8000] (12/12) | — (0/12) |
| quinn | deep | both-silent | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quinn | deep | central-silent | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) | 920 [565–2095] (12/12) | 2000 [1000–8000] (12/12) | — (0/12) |
| quinn | deep | machine-path-blocked | 645 [550–1700] (12/12) | 2000 [1000–8000] (10/12) | — (0/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quinn | deep | machine-router-asleep | 645 [550–1700] (12/12) | 2000 [1000–8000] (10/12) | — (0/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quinn | deep | machine-router-dead | 645 [550–1700] (12/12) | 2000 [1000–8000] (10/12) | — (0/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quinn | deep | machine-short-fade | 645 [550–1700] (12/12) | 2000 [1000–8000] (10/12) | — (0/12) | 5700 [3560–6795] (12/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (7/12) |
| quinn | deep | machine-silent | 645 [550–1700] (12/12) | 2000 [1000–8000] (10/12) | — (0/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quinn | phone | both-answer | 305 [250–335] (12/12) | 2000 [2000–8000] (7/12) | — (0/12) | 430 [300–1430] (12/12) | 3000 [1000–9000] (9/12) | — (0/12) |
| quinn | phone | both-silent | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quinn | phone | central-silent | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) | 355 [300–1430] (12/12) | 3000 [1000–9000] (9/12) | — (0/12) |
| quinn | phone | machine-path-blocked | 305 [250–335] (12/12) | 2000 [2000–8000] (7/12) | — (0/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quinn | phone | machine-router-asleep | 305 [250–335] (12/12) | 2000 [2000–8000] (7/12) | — (0/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quinn | phone | machine-router-dead | 305 [250–335] (12/12) | 2000 [2000–8000] (7/12) | — (0/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |
| quinn | phone | machine-short-fade | 305 [250–335] (12/12) | 2000 [2000–8000] (7/12) | — (0/12) | 3320 [3270–6730] (12/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (3/12) |
| quinn | phone | machine-silent | 305 [250–335] (12/12) | 2000 [2000–8000] (7/12) | — (0/12) | — (0/12) | 1000 [1000–1000] (12/12) | 5000 [5000–5000] (12/12) |

## Scoped absence threshold sensitivity

Each row compares thresholds on the same packet trace. Cut times are lower median [min–max] in ms with observed/total. Every hour column averages four seeded hours.

| Library | Link | Silence threshold | Alarm/h ordinary | Alarm/h fades | 10 s cut | 60 s cut | Silent route |
|---|---|---:|---:|---:|---:|---:|---:|
| quinn | phone | 5 s | 0.00 | 3.25 | 5050 [4775–5155] (12/12) | 5050 [4775–5155] (12/12) | 5050 [4775–5155] (12/12) |
| quinn | phone | 8 s | 0.00 | 1.00 | 8050 [7775–8155] (12/12) | 8050 [7775–8155] (12/12) | 8050 [7775–8155] (12/12) |
| quinn | phone | 12 s | 0.00 | 0.50 | 11950 [11775–12080] (6/12) | 12050 [11775–12155] (12/12) | 12050 [11775–12155] (12/12) |
| quinn | deep | 5 s | 0.25 | 4.50 | 5075 [4620–5290] (12/12) | 5075 [4620–5290] (12/12) | 5075 [4620–5290] (12/12) |
| quinn | deep | 8 s | 0.00 | 2.00 | 8075 [7620–8290] (12/12) | 8075 [7620–8290] (12/12) | 8075 [7620–8290] (12/12) |
| quinn | deep | 12 s | 0.00 | 1.25 | 12040 [11855–12040] (3/12) | 12075 [11620–12290] (12/12) | 12075 [11620–12290] (12/12) |
| quiche | phone | 5 s | 0.00 | 3.00 | 5085 [4795–5175] (12/12) | 5085 [4795–5175] (12/12) | 5075 [4795–5175] (12/12) |
| quiche | phone | 8 s | 0.00 | 0.00 | 8085 [7795–8175] (12/12) | 8085 [7795–8175] (12/12) | 8075 [7795–8175] (12/12) |
| quiche | phone | 12 s | 0.00 | 0.00 | — (0/12) | 12085 [11795–12175] (12/12) | 12075 [11795–12175] (12/12) |
| quiche | deep | 5 s | 0.25 | 4.00 | 5215 [4370–5325] (12/12) | 5215 [4370–5325] (12/12) | 5215 [4370–5325] (12/12) |
| quiche | deep | 8 s | 0.00 | 0.50 | 8215 [7370–8325] (12/12) | 8215 [7370–8325] (12/12) | 8215 [7370–8325] (12/12) |
| quiche | deep | 12 s | 0.00 | 0.00 | 11370 [11370–11860] (2/12) | 12215 [11370–12325] (12/12) | 12215 [11370–12325] (12/12) |
