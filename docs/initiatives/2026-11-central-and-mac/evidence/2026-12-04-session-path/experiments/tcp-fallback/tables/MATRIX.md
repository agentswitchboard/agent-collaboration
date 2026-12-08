# TCP fallback transport receipts

## Steady workload, median of 12 runs per row

| Link | Arm | Live p50/p99 (ms) | Interrupt acted (ms) | Interrupt known (ms) | 3 MB history (ms) | Peak app window (B) |
| --- | --- | --- | --- | --- | --- | --- |
| phone | quic-lanes | 335/2685 | 160 | 480 | 76410 | 65185 |
| phone | tcp-fifo | 81160/89750 | 165 | 79935 | 79050 | 758466 |
| phone | tcp-window | 420/1305 | 170 | 510 | 31840 | 65536 |
| phone | tcp-lanes | 215/1315 | 165 | 355 | 51905 | 55312 |
| phone | quic-ordered | 40255/43570 | 160 | 43380 | 44170 | 1404725 |
| deep | quic-lanes | 1015/4080 | 335 | 1155 | censored (12) | 65536 |
| deep | tcp-fifo | censored (12)/censored (12) | 345 | censored (12) | censored (12) | 621920 |
| deep | tcp-window | 1310/3140 | 325 | 1350 | 95350 | 65536 |
| deep | tcp-lanes | 935/3205 | 360 | 960 | 127680 (1) | 57952 |
| deep | quic-ordered | 81800/88300 (1) | 330 | 78695 | 79590 | 1452875 |
| capped | quic-lanes | 30/45 | 30 | 60 | 9380 | 37836 |
| capped | tcp-fifo | 35/5885 | 35 | 4330 | 6295 | 305692 |
| capped | tcp-window | 35/155 | 35 | 75 | 7990 | 65536 |
| capped | tcp-lanes | 35/40 | 35 | 70 | 12770 | 37836 |
| capped | quic-ordered | 30/2765 | 30 | 1155 | 3190 | 1458356 |
| phone | quic-window | 915/2105 | 145 | 835 | 57375 | 65536 |
| deep | quic-window | 1790/5335 | 330 | 2300 | 120065 (1) | 65536 |
| capped | quic-window | 30/120 | 30 | 60 | 5765 | 65536 |

OBSERVED. Parentheses give the censored trials contributing to a metric. A censored live statistic can arise from a censored fraction of the per-revision observations in that trial.

## Return and address change, median of 12 runs per row

| Case | Link | Arm | Authenticated attachment since return (ms) | First useful restore cut (ms) | Required facts at restore cut (ms) | Urgent from original intent to known (ms) | 3 MB history from request (ms) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| outage | phone | quic-lanes | 610 | 1410 | 1390 | 10660 | 82960 |
| outage | phone | tcp-fifo | 970 | 1105 | 1105 | 11095 | 63535 |
| outage | phone | tcp-window | 965 | 1055 | 1055 | 11015 | 41785 |
| outage | phone | tcp-lanes | 935 | 1445 | 1395 | 10985 | 60295 |
| outage | phone | quic-ordered | 615 | 1050 | 1045 | 10720 | 45885 |
| address | phone | quic-lanes | 610 | 625 | 605 | 660 | 72130 |
| address | phone | tcp-fifo | 1025 | 1095 | 1075 | 58685 | 61835 |
| address | phone | tcp-window | 970 | 985 | 970 | 1020 | 32555 |
| address | phone | tcp-lanes | 950 | 1000 | 0 | 1000 | 51100 |
| address | phone | quic-ordered | 625 | 670 | 660 | 37530 | 40680 |
| outage | deep | quic-lanes | 1230 (1) | 5975 (1) | 4155 (1) | 11280 (1) | censored (12) |
| outage | deep | tcp-fifo | 1875 | 2165 | 2125 | censored (8) | censored (12) |
| outage | deep | tcp-window | 2740 | 3085 | 3035 | 12790 | 104720 |
| outage | deep | tcp-lanes | 2615 | 3620 | 3340 | 12665 | 139500 (5) |
| outage | deep | quic-ordered | 1305 | 2085 | 2080 | 82595 | 98630 |
| address | deep | quic-lanes | 1355 (1) | 1385 (1) | 1355 (1) | 1405 (1) | censored (12) |
| address | deep | tcp-fifo | 2030 | 2140 | 2065 | censored (12) | censored (12) |
| address | deep | tcp-window | 2135 | 2210 | 2175 | 2185 | 99835 |
| address | deep | tcp-lanes | 2570 | 2690 | 2570 | 2620 | 133680 (5) |
| address | deep | quic-ordered | 1360 | 1525 | 1455 | 93095 | 96245 |
| outage | capped | quic-lanes | 120 | 275 | 270 | 60 | 19565 |
| outage | capped | tcp-fifo | 195 | 260 | 255 | 10260 | 16520 |
| outage | capped | tcp-window | 195 | 245 | 240 | 10245 | 18030 |
| outage | capped | tcp-lanes | 195 | 375 | 375 | 70 | 22970 |
| outage | capped | quic-ordered | 120 | 190 | 190 | 135 | 3190 |
| address | capped | quic-lanes | 120 | 125 | 120 | 170 | 9560 |
| address | capped | tcp-fifo | 195 | 210 | 210 | 260 | 6515 |
| address | capped | tcp-window | 195 | 200 | 195 | 245 | 8015 |
| address | capped | tcp-lanes | 195 | 195 | 195 | 245 | 12975 |
| address | capped | quic-ordered | 145 | 150 | 150 | 200 | 3190 |
| address-migrate | phone | quic-lanes | existing TLS | 980 | 690 | 1030 | 75810 |
| address-migrate | deep | quic-lanes | existing TLS | 2655 | 2600 | 2820 | censored (11) |
| address-migrate | capped | quic-lanes | existing TLS | 120 | 125 | 175 | 9490 |

## Isolated chosen loss and same-byte-stream repeat

| Arm | Fault | Second action copy | Acted/known (ms) | Live p99 (ms) | 3 MB history (ms) | Lost TCP port | Repair physically arrives (virtual ms) | Later TCP segments received before repair | Action effects |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quic-lanes | chosen-loss | false | 30/125 | 50 | 9560 | — | — | 0 | 1 |
| quic-lanes | chosen-loss | true | 30/125 | 50 | 9560 | — | — | 0 | 1 |
| quic-lanes | no-chosen-loss | false | 30/60 | 45 | 9380 | — | — | 0 | 1 |
| quic-lanes | no-chosen-loss | true | 30/60 | 45 | 9380 | — | — | 0 | 1 |
| tcp-fifo | chosen-loss | false | 35/4500 | 6055 | 6465 | 44000 | 7302 | 105 | 1 |
| tcp-fifo | chosen-loss | true | 35/4500 | 6055 | 6465 | 44000 | 7302 | 105 | 1 |
| tcp-fifo | no-chosen-loss | false | 35/4330 | 5885 | 6295 | — | — | 0 | 1 |
| tcp-fifo | no-chosen-loss | true | 35/4330 | 5885 | 6295 | — | — | 0 | 1 |
| tcp-window | chosen-loss | false | 35/295 | 175 | 7975 | 44000 | 7187 | 54 | 1 |
| tcp-window | chosen-loss | true | 35/295 | 175 | 7975 | 44000 | 7187 | 54 | 1 |
| tcp-window | no-chosen-loss | false | 35/75 | 155 | 7990 | — | — | 0 | 1 |
| tcp-window | no-chosen-loss | true | 35/75 | 155 | 7990 | — | — | 0 | 1 |
| tcp-lanes | chosen-loss | false | 35/70 | 40 | 12810 | 44002 | 7027 | 14 | 1 |
| tcp-lanes | chosen-loss | true | 35/70 | 40 | 12810 | 44002 | 7027 | 14 | 1 |
| tcp-lanes | no-chosen-loss | false | 35/70 | 40 | 12770 | — | — | 0 | 1 |
| tcp-lanes | no-chosen-loss | true | 35/70 | 40 | 12770 | — | — | 0 | 1 |
| quic-ordered | chosen-loss | false | 30/1155 | 2765 | 3190 | — | — | 0 | 1 |
| quic-ordered | chosen-loss | true | 30/1155 | 2765 | 3190 | — | — | 0 | 1 |
| quic-ordered | no-chosen-loss | false | 30/1155 | 2765 | 3190 | — | — | 0 | 1 |
| quic-ordered | no-chosen-loss | true | 30/1155 | 2765 | 3190 | — | — | 0 | 1 |
| tcp-fifo64 | chosen-loss | false | 35/5840 | 7360 | 7775 | 44000 | 7187 | 55 | 1 |
| tcp-fifo64 | chosen-loss | true | 35/5840 | 7360 | 7775 | 44000 | 7187 | 55 | 1 |
| tcp-fifo64 | no-chosen-loss | false | 35/5675 | 7195 | 7610 | — | — | 0 | 1 |
| tcp-fifo64 | no-chosen-loss | true | 35/5675 | 7195 | 7610 | — | — | 0 | 1 |
| tcp-window-reno | chosen-loss | false | 35/295 | 175 | 7975 | 44000 | 7187 | 54 | 1 |
| tcp-window-reno | chosen-loss | true | 35/295 | 175 | 7975 | 44000 | 7187 | 54 | 1 |
| tcp-window-reno | no-chosen-loss | false | 35/75 | 155 | 7990 | — | — | 0 | 1 |
| tcp-window-reno | no-chosen-loss | true | 35/75 | 155 | 7990 | — | — | 0 | 1 |
| tcp-lanes-facts-on-bulk | chosen-loss | false | 35/70 | 70 | 12820 | 44002 | 7027 | 14 | 1 |
| tcp-lanes-facts-on-bulk | chosen-loss | true | 35/70 | 70 | 12820 | 44002 | 7027 | 14 | 1 |
| tcp-lanes-facts-on-bulk | no-chosen-loss | false | 35/70 | 70 | 12770 | — | — | 0 | 1 |
| tcp-lanes-facts-on-bulk | no-chosen-loss | true | 35/70 | 70 | 12770 | — | — | 0 | 1 |
| quic-window | no-chosen-loss | false | 30/60 | 120 | 5765 | — | — | 0 | 1 |
| quic-window | chosen-loss | false | 30/125 | 120 | 5810 | — | — | 0 | 1 |

## Fresh authenticated attachment and first view, standalone path

| Link | Arm | UDP block | Attach (ms) | First view (ms) |
| --- | --- | --- | --- | --- |
| phone | quic-lanes | false | 620 | 630 |
| phone | quic-lanes | true | — | — |
| phone | tcp-window | false | 945 | 950 |
| phone | tcp-window | true | 945 | 950 |
| phone | tcp-lanes | false | 945 | 950 |
| phone | tcp-lanes | true | 945 | 950 |
| deep | quic-lanes | false | 1240 | 1270 |
| deep | quic-lanes | true | — | — |
| deep | tcp-window | false | 1855 | 1880 |
| deep | tcp-window | true | 1855 | 1880 |
| deep | tcp-lanes | false | 1855 | 1880 |
| deep | tcp-lanes | true | 1855 | 1880 |
| capped | quic-lanes | false | 120 | 125 |
| capped | quic-lanes | true | — | — |
| capped | tcp-window | false | 195 | 195 |
| capped | tcp-window | true | 195 | 195 |
| capped | tcp-lanes | false | 195 | 195 |
| capped | tcp-lanes | true | 195 | 195 |

## Read-only reachability race, shared bottleneck

| Link | Silenced path | TCP start after (ms) | Winner | First authenticated app echo (ms) | TCP started | Total IP bytes attempted |
| --- | --- | --- | --- | --- | --- | --- |
| phone | none | 0 | quic | 620 | true | 8585 |
| phone | none | 200 | quic | 620 | true | 7696 |
| phone | udp | 0 | tcp | 945 | true | 2880 |
| phone | udp | 200 | tcp | 1145 | true | 5336 |
| phone | both | 0 | — | — | true | 6504 |
| phone | both | 200 | — | — | true | 6504 |
| deep | none | 0 | quic | 1235 | true | 8586 |
| deep | none | 200 | quic | 1235 | true | 8585 |
| deep | udp | 0 | tcp | 1850 | true | 5337 |
| deep | udp | 200 | tcp | 2050 | true | 5336 |
| deep | both | 0 | — | — | true | 6504 |
| deep | both | 200 | — | — | true | 6504 |
| capped | none | 0 | quic | 120 | true | 8527 |
| capped | none | 200 | quic | 120 | false | 7143 |
| capped | udp | 0 | tcp | 195 | true | 2880 |
| capped | udp | 200 | tcp | 395 | true | 2880 |
| capped | both | 0 | — | — | true | 6504 |
| capped | both | 200 | — | — | true | 6504 |
