runs with problems: []
load avg over runs: min 6.2 median 9.9 max 55.3
phone cubic recv_to_send: packets 74635, random/burst lost 4227 (5.66%), queue drops 0 (0.00%), runs with queue drops 0 of 60
phone cubic send_to_recv: packets 187654, random/burst lost 9302 (4.96%), queue drops 0 (0.00%), runs with queue drops 0 of 60
phone bbr recv_to_send: packets 112783, random/burst lost 5825 (5.16%), queue drops 0 (0.00%), runs with queue drops 0 of 60
phone bbr send_to_recv: packets 306209, random/burst lost 15353 (5.01%), queue drops 710 (0.23%), runs with queue drops 20 of 60
rtt300clean cubic recv_to_send: packets 18749, random/burst lost 0 (0.00%), queue drops 0 (0.00%), runs with queue drops 0 of 30
rtt300clean cubic send_to_recv: packets 36976, random/burst lost 0 (0.00%), queue drops 0 (0.00%), runs with queue drops 0 of 30
rtt300clean bbr recv_to_send: packets 18510, random/burst lost 0 (0.00%), queue drops 0 (0.00%), runs with queue drops 0 of 30
rtt300clean bbr send_to_recv: packets 37001, random/burst lost 0 (0.00%), queue drops 0 (0.00%), runs with queue drops 0 of 30

## Time to have the page, ms: median [min-max; interquartile] n

| link | page | live rate | cc | after quiet | straight after | after second quiet | window before page 1 median | srtt median |
|---|---|---|---|---|---|---|---|---|
| phone | 20 KB | both | cubic | 1540 [519-3057; p25-p75 724-1994] n20 | 1058 [386-8637; p25-p75 994-1710] n20 | 1851 [737-8791; p25-p75 1599-2092] n20 | 6101 | 323 |
| phone | 20 KB | both | bbr | 400 [360-732; p25-p75 387-429] n20 | 421 [388-1828; p25-p75 410-689] n20 | 404 [379-967; p25-p75 392-622] n20 | 347078 | 331 |
| phone | 20 KB | r47 | cubic | 717 [519-1994; p25-p75 620-1460] n10 | 869 [386-8637; p25-p75 395-1056] n10 | 1546 [737-4533; p25-p75 1129-1782] n10 | 5880 | 324 |
| phone | 20 KB | r47 | bbr | 398 [360-732; p25-p75 390-556] n10 | 425 [399-1233; p25-p75 410-689] n10 | 417 [379-967; p25-p75 392-622] n10 | 280580 | 328 |
| phone | 20 KB | r363 | cubic | 1948 [1266-3057; p25-p75 1620-2345] n10 | 1378 [994-2471; p25-p75 1060-2089] n10 | 1917 [1805-8791; p25-p75 1865-2461] n10 | 6564 | 322 |
| phone | 20 KB | r363 | bbr | 400 [383-682; p25-p75 386-421] n10 | 421 [388-1828; p25-p75 408-429] n10 | 403 [382-720; p25-p75 391-412] n10 | 441892 | 333 |
| phone | 50 KB | both | cubic | 2827 [874-10189; p25-p75 2300-4724] n20 | 1548 [557-4338; p25-p75 1065-2257] n20 | 3188 [765-14476; p25-p75 2356-4733] n20 | 4458 | 317 |
| phone | 50 KB | both | bbr | 680 [491-1144; p25-p75 528-828] n20 | 543 [511-2050; p25-p75 533-711] n20 | 554 [495-1370; p25-p75 505-906] n20 | 348366 | 328 |
| phone | 50 KB | r47 | cubic | 2821 [874-5240; p25-p75 1302-4859] n10 | 1266 [557-2360; p25-p75 774-1710] n10 | 2333 [765-6055; p25-p75 1655-3045] n10 | 3582 | 314 |
| phone | 50 KB | r47 | bbr | 711 [491-1144; p25-p75 512-1104] n10 | 582 [511-2050; p25-p75 537-711] n10 | 581 [495-1370; p25-p75 498-997] n10 | 280686 | 326 |
| phone | 50 KB | r363 | cubic | 3219 [1459-10189; p25-p75 2521-4239] n10 | 1974 [739-4338; p25-p75 1210-2687] n10 | 4340 [3029-14476; p25-p75 3280-5830] n10 | 6479 | 324 |
| phone | 50 KB | r363 | bbr | 615 [498-1085; p25-p75 528-826] n10 | 542 [521-847; p25-p75 531-561] n10 | 553 [497-906; p25-p75 528-825] n10 | 442446 | 329 |
| phone | 100 KB | both | cubic | 4517 [1219-8245; p25-p75 3907-5384] n20 | 1893 [926-8978; p25-p75 1231-3276] n20 | 4689 [1117-8016; p25-p75 3599-5756] n20 | 5646 | 323 |
| phone | 100 KB | both | bbr | 1041 [741-1400; p25-p75 1013-1133] n20 | 1054 [962-1314; p25-p75 1038-1070] n20 | 1051 [994-1739; p25-p75 1032-1291] n20 | 348713 | 327 |
| phone | 100 KB | r47 | cubic | 4854 [1219-8245; p25-p75 3907-6297] n10 | 1935 [926-3345; p25-p75 1231-2356] n10 | 3149 [1117-8016; p25-p75 1776-4950] n10 | 4236 | 318 |
| phone | 100 KB | r47 | bbr | 1026 [741-1400; p25-p75 976-1294] n10 | 1059 [1038-1314; p25-p75 1054-1072] n10 | 1052 [994-1491; p25-p75 1026-1291] n10 | 280598 | 323 |
| phone | 100 KB | r363 | cubic | 4390 [2059-5725; p25-p75 3889-4769] n10 | 1716 [1073-8978; p25-p75 1221-4156] n10 | 5240 [4531-5846; p25-p75 4679-5756] n10 | 6464 | 326 |
| phone | 100 KB | r363 | bbr | 1053 [901-1323; p25-p75 1021-1094] n10 | 1028 [962-1088; p25-p75 996-1053] n10 | 1049 [1030-1739; p25-p75 1032-1212] n10 | 442892 | 336 |
| rtt300clean | 20 KB | r47 | cubic | 601 [601-618; p25-p75 601-602] n10 | 600 [301-618; p25-p75 465-601] n10 | 322 [301-543; p25-p75 301-338] n10 | 12000 | 305 |
| rtt300clean | 20 KB | r47 | bbr | 301 [301-311; p25-p75 301-301] n10 | 301 [301-324; p25-p75 301-301] n10 | 301 [300-315; p25-p75 301-303] n10 | 281018 | 306 |
| rtt300clean | 50 KB | r47 | cubic | 914 [912-963; p25-p75 913-915] n10 | 601 [601-616; p25-p75 601-601] n10 | 483 [419-602; p25-p75 443-601] n10 | 12000 | 307 |
| rtt300clean | 50 KB | r47 | bbr | 332 [330-615; p25-p75 331-343] n10 | 601 [326-614; p25-p75 335-601] n10 | 327 [323-601; p25-p75 325-341] n10 | 281015 | 306 |
| rtt300clean | 100 KB | r47 | cubic | 1255 [1247-1260; p25-p75 1254-1256] n10 | 660 [647-673; p25-p75 659-661] n10 | 601 [495-647; p25-p75 601-603] n10 | 12000 | 307 |
| rtt300clean | 100 KB | r47 | bbr | 605 [601-635; p25-p75 602-605] n10 | 373 [360-378; p25-p75 371-375] n10 | 342 [333-361; p25-p75 341-343] n10 | 281014 | 307 |

## Live text during each page vs the 5 s before it (pooled frames; ms). Also per-page 'extra' = during-median minus before-median, median [max] over pages

| link | page | live rate | cc | before median / p99 / worst | during median / p99 / worst | per-page extra at median: median [max] | frames during |
|---|---|---|---|---|---|---|---|
| phone | 20 KB | r47 | cubic | 160 / 1002 / 2385 | 308 / 7046 / 7472 | 63 [3456] | 2032 |
| phone | 20 KB | r47 | bbr | 160 / 635 / 974 | 167 / 558 / 640 | 4 [153] | 739 |
| phone | 20 KB | r363 | cubic | 229 / 877 / 1114 | 341 / 6986 / 7599 | 59 [3416] | 22859 |
| phone | 20 KB | r363 | bbr | 298 / 754 / 882 | 350 / 742 / 842 | 48 [349] | 5347 |
| phone | 50 KB | r47 | cubic | 159 / 773 / 1282 | 270 / 1956 / 2219 | 80 [353] | 3129 |
| phone | 50 KB | r47 | bbr | 158 / 621 / 940 | 231 / 860 / 951 | 35 [292] | 1067 |
| phone | 50 KB | r363 | cubic | 313 / 4843 / 5279 | 546 / 11850 / 12994 | 76 [6962] | 42246 |
| phone | 50 KB | r363 | bbr | 312 / 807 / 1460 | 392 / 861 / 966 | 60 [343] | 6914 |
| phone | 100 KB | r47 | cubic | 159 / 654 / 1185 | 279 / 1890 / 2230 | 94 [407] | 4878 |
| phone | 100 KB | r47 | bbr | 158 / 624 / 902 | 251 / 973 / 1293 | 115 [442] | 1560 |
| phone | 100 KB | r363 | cubic | 265 / 5150 / 5830 | 285 / 3852 / 4366 | 42 [2336] | 44482 |
| phone | 100 KB | r363 | bbr | 326 / 817 / 1155 | 489 / 1084 / 1399 | 176 [491] | 11801 |
| rtt300clean | 20 KB | r47 | cubic | 150 / 177 / 243 | 153 / 436 / 448 | 3 [30] | 692 |
| rtt300clean | 20 KB | r47 | bbr | 150 / 164 / 229 | 150 / 159 / 201 | -0 [3] | 425 |
| rtt300clean | 50 KB | r47 | cubic | 150 / 166 / 219 | 151 / 432 / 462 | 0 [51] | 955 |
| rtt300clean | 50 KB | r47 | bbr | 150 / 173 / 236 | 150 / 412 / 425 | 0 [8] | 580 |
| rtt300clean | 100 KB | r47 | cubic | 150 / 168 / 223 | 151 / 419 / 443 | 0 [30] | 1179 |
| rtt300clean | 100 KB | r47 | bbr | 150 / 167 / 235 | 150 / 391 / 455 | 0 [14] | 621 |

## Server window before each page, phone link (median [min-max])

cubic after_quiet: 5839 [2904-23972] n60
cubic straight_after: 13917 [8421-69633] n60
cubic after_second_quiet: 5825 [2904-36590] n60
bbr after_quiet: 347667 [279458-455875] n60
bbr straight_after: 387725 [71352-1510541] n60
bbr after_second_quiet: 575131 [342317-877036] n60
