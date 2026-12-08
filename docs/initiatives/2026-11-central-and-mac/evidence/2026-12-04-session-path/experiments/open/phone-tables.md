runs with problems: []
load avg over runs: min 11.0 median 34.6 max 49.3
phone recv_to_send: packets 37041 lost 2045 (5.52%) bursts 368 (mean 5.6 pkts) queue drops 0
phone send_to_recv: packets 98464 lost 5050 (5.13%) bursts 918 (mean 5.5 pkts) queue drops 0

## Time to have the page, ms: median [min-max], p-ish = worst; n runs. quinn's smoothed RTT at the end of the page in brackets

| link | page | live rate | after quiet | straight after | after second quiet | window before page 1 (median) | srtt median ms |
|---|---|---|---|---|---|---|---|
| phone | 20 KB | r47 | 990 [527-7173] n5 | 556 [408-1029] n5 | 1381 [751-1874] n5 | 5880 | 326 |
| phone | 20 KB | r363 | 1656 [1182-33949] n5 | 2009 [1004-2635] n5 | 2237 [1714-2390] n5 | 6588 | 326 |
| phone | 20 KB | both | 1494 [527-33949] n10 | 1017 [408-2635] n10 | 1794 [751-2390] n10 | 6315.5 | 326 |
| phone | 30 KB | r47 | 2004 [1855-4301] n5 | 1304 [1224-1630] n5 | 1641 [889-5176] n5 | 3049 | 319 |
| phone | 30 KB | r363 | 3581 [1944-4782] n5 | 1253 [767-1693] n5 | 3013 [2102-7344] n5 | 6410 | 328 |
| phone | 30 KB | both | 2671 [1855-4782] n10 | 1261 [767-1693] n10 | 2471 [889-7344] n10 | 5762.0 | 323 |
| phone | 100 KB | r47 | 6314 [1156-13327] n5 | 2038 [924-5128] n5 | 1705 [1458-11277] n5 | 4116 | 311 |
| phone | 100 KB | r363 | 4984 [3559-7031] n5 | 2549 [1721-3885] n5 | 5221 [5124-10627] n5 | 7061 | 329 |
| phone | 100 KB | both | 5649 [1156-13327] n10 | 2428 [924-5128] n10 | 5132 [1458-11277] n10 | 5190.5 | 317 |
| rtt300clean | 20 KB | r47 | 602 [602-604] n5 | 601 [302-603] n5 | 302 [301-339] n5 | 12000 | 310 |
| rtt300clean | 30 KB | r47 | 754 [747-759] n5 | 603 [602-616] n5 | 390 [366-602] n5 | 12000 | 310 |
| rtt300clean | 100 KB | r47 | 1255 [1247-1256] n5 | 660 [658-660] n5 | 605 [602-688] n5 | 12000 | 310 |

## Share of page-1 requests that found the window at the floor (2 x MTU), phone link

20 KB after_quiet: n10, at floor (<=2904) 1, median 6315, max 8870
20 KB after_second_quiet: n10, at floor (<=2904) 1, median 5943, max 7867
30 KB after_quiet: n10, at floor (<=2904) 2, median 5762, max 8356
30 KB after_second_quiet: n10, at floor (<=2904) 0, median 5811, max 35624
100 KB after_quiet: n10, at floor (<=2904) 1, median 5190, max 7567
100 KB after_second_quiet: n10, at floor (<=2904) 1, median 8369, max 27416

## Live text during the page vs the 5 s before it, phone link (pooled frames, ms)

| page | live rate | before median / p99 / worst | during median / p99 / worst | frames during |
|---|---|---|---|---|
| phone 20 KB | r47 | 161 / 691 / 1004 | 358 / 4507 / 4721 | 1078 |
| phone 20 KB | r363 | 222 / 899 / 1138 | 8882 / 31419 / 31844 | 21793 |
| phone 30 KB | r47 | 165 / 4845 / 5335 | 304 / 1890 / 2189 | 1462 |
| phone 30 KB | r363 | 282 / 6741 / 7068 | 511 / 5628 / 5772 | 14870 |
| phone 100 KB | r47 | 158 / 657 / 1650 | 375 / 6518 / 7173 | 3127 |
| phone 100 KB | r363 | 230 / 691 / 820 | 296 / 6368 / 6751 | 26420 |
| rtt300clean 20 KB | r47 | 150 / 180 / 230 | 151 / 437 / 450 | 337 |
| rtt300clean 30 KB | r47 | 150 / 172 / 229 | 153 / 432 / 443 | 427 |
| rtt300clean 100 KB | r47 | 150 / 169 / 249 | 151 / 419 / 442 | 594 |

## Brand-new connection, from connect() to last byte of the first page, phone link, ms

| page | variant | n | median | p90 | worst | min | 0-RTT sent / accepted |
|---|---|---|---|---|---|---|---|
| 20 KB | full | 25 | 1088 | 4378 | 16033 | 934 | 0 / 0 |
| 20 KB | 0rtt | 25 | 754 | 4347 | 6184 | 655 | 25 / 25 |
| 100 KB | full | 25 | 2039 | 4142 | 5931 | 1677 | 0 / 0 |
| 100 KB | 0rtt | 25 | 1518 | 3192 | 3297 | 1346 | 25 / 25 |
