# One history stream with a 256 KiB connection window

OBSERVED — Both layouts use a 64 KiB history window and application-coupled reads. The comparable prior cell uses 128 KiB at the connection level. A dash indicates a cell the primary matrix did not run. Each cell gives **live p99 ms / control write-refused ticks / all history seconds**. A dash within a cell marks unfinished history at 120 s. † means some live records were still unread at the limit.

| Engine/CC | Link | Fault | 128 KiB | 256 KiB |
| --- | --- | --- | ---: | ---: |
| quinn/cubic | capped | steady | 46 / 0 / 3.81 | 46 / 0 / 3.81 |
| quinn/cubic | phone | steady | 1039 / 0 / 88.98 | 2606 / 0 / 89.97 |
| quinn/cubic | worse | steady | 11178 / 0 / — | 7011 / 0 / — |
| quinn/cubic | capped | rate-drop | 854 / 0 / 8.38 | 819 / 0 / 8.39 |
| quinn/cubic | phone | rate-drop | 2081 / 0 / 90.86 | 2112 / 0 / 92.39 |
| quinn/cubic | worse | rate-drop | 3094 / 0 / — | 10605 / 0 / — |
| quinn/cubic | capped | outage | — | 6455 / 0 / 10.46 |
| quinn/cubic | phone | outage | 6106 / 0 / 97.97 | 6189 / 0 / 100.51 |
| quinn/cubic | worse | outage | 18465 † / 7128 / — | 10243 † / 0 / — |
| quinn/cubic | capped | busy | — | 45 / 0 / 5.80 |
| quinn/cubic | phone | busy | 1255 / 0 / 90.23 | 2597 / 0 / 92.44 |
| quinn/cubic | worse | busy | 11109 / 0 / — | 11238 / 0 / — |
| quinn/cubic | capped | focus | — | 48 / 0 / 2.08 |
| quinn/cubic | phone | focus | 737 / 33 / 12.55 | 742 / 0 / 12.56 |
| quinn/cubic | worse | focus | 1707 / 323 / 32.89 | 1464 / 0 / 30.96 |
| quinn/cubic | capped | fanout-busy | 41 / 0 / 8.50 | 41 / 0 / 8.50 |
| quinn/cubic | phone | fanout-busy | 1129 / 0 / — | 2404 / 0 / — |
| quinn/cubic | worse | fanout-busy | 11109 / 0 / — | 11238 / 0 / — |
| quiche/cubic | capped | steady | 57 / 4 / 5.87 | 57 / 4 / 5.87 |
| quiche/cubic | phone | steady | 1098 / 50769 / — | 856 / 54678 / — |
| quiche/cubic | worse | steady | 3854 / 72558 / — | 3933 / 75891 / — |
| quiche/cubic | capped | rate-drop | 629 / 106 / 10.16 | 728 / 123 / 10.17 |
| quiche/cubic | phone | rate-drop | 1395 / 47274 / — | 1045 / 47700 / — |
| quiche/cubic | worse | rate-drop | 8945 / 77399 / — | 5154 / 75597 / — |
| quiche/cubic | capped | outage | — | 5004 / 4 / 10.96 |
| quiche/cubic | phone | outage | 7602 / 50963 / — | 6921 / 58032 / — |
| quiche/cubic | worse | outage | 9601 / 78705 / — | 9601 / 83925 / — |
| quiche/cubic | capped | busy | — | 57 / 4 / 7.85 |
| quiche/cubic | phone | busy | 852 / 51411 / — | 715 / 50051 / — |
| quiche/cubic | worse | busy | 4872 / 72424 / — | 6865 / 76103 / — |
| quiche/cubic | capped | focus | — | 57 / 4 / 2.36 |
| quiche/cubic | phone | focus | 619 / 9512 / 21.73 | 694 / 8381 / 19.28 |
| quiche/cubic | worse | focus | 2990 / 70760 / 106.73 | 9049 / 81312 / — |
| quiche/cubic | capped | fanout-busy | 57 / 4 / 12.09 | 57 / 4 / 12.09 |
| quiche/cubic | phone | fanout-busy | 804 / 44419 / — | 738 / 50001 / — |
| quiche/cubic | worse | fanout-busy | 6752 † / 80821 / — | 7712 / 69565 / — |
| quinn/bbr | capped | steady | 41 / 0 / 3.73 | 41 / 0 / 3.73 |
| quinn/bbr | phone | steady | 867 / 0 / 29.69 | 857 / 0 / 29.96 |
| quinn/bbr | worse | steady | 1774 / 0 / 70.33 | 1595 / 0 / 65.47 |
| quinn/bbr | capped | rate-drop | 898 / 0 / 8.26 | 1081 / 0 / 8.29 |
| quinn/bbr | phone | rate-drop | 1657 / 0 / 34.51 | 1734 / 0 / 34.55 |
| quinn/bbr | worse | rate-drop | 17439 / 3095 / 84.36 | 2092 / 0 / 72.57 |
| quinn/bbr | capped | outage | — | 5029 / 0 / 8.85 |
| quinn/bbr | phone | outage | 5558 / 0 / 35.31 | 5533 / 0 / 35.79 |
| quinn/bbr | worse | outage | 5791 / 0 / 74.70 | 5791 / 0 / 74.50 |
| quinn/bbr | capped | busy | — | 39 / 0 / 5.72 |
| quinn/bbr | phone | busy | 1283 / 0 / 32.09 | 970 / 0 / 31.82 |
| quinn/bbr | worse | busy | 1916 / 0 / 70.33 | 1934 / 0 / 70.79 |
| quinn/bbr | capped | focus | — | 49 / 0 / 2.08 |
| quinn/bbr | phone | focus | 554 / 213 / 6.03 | 564 / 0 / 6.07 |
| quinn/bbr | worse | focus | 1390 / 87 / 10.60 | 1609 / 0 / 11.44 |
| quinn/bbr | capped | fanout-busy | 39 / 0 / 8.42 | 39 / 0 / 8.42 |
| quinn/bbr | phone | fanout-busy | 1083 / 0 / 52.16 | 851 / 0 / 52.73 |
| quinn/bbr | worse | fanout-busy | 1852 / 0 / — | 1913 / 0 / — |
| quiche/bbr2 | capped | steady | 57 / 5 / 5.92 | 67 / 5 / 5.96 |
| quiche/bbr2 | phone | steady | 804 / 628 / 44.33 | 736 / 1876 / 47.64 |
| quiche/bbr2 | worse | steady | 20936 † / 43614 / — | 12531 † / 27603 / — |
| quiche/bbr2 | capped | rate-drop | 1069 / 10 / 10.47 | 924 / 338 / 13.99 |
| quiche/bbr2 | phone | rate-drop | 2004 / 5639 / 71.76 | 1984 / 4167 / 69.26 |
| quiche/bbr2 | worse | rate-drop | 45891 † / 57319 / — | 28470 † / 39960 / — |
| quiche/bbr2 | capped | outage | — | 5004 / 5 / 11.09 |
| quiche/bbr2 | phone | outage | 6254 / 9195 / 55.29 | 6925 / 8565 / 53.51 |
| quiche/bbr2 | worse | outage | 44899 † / 64953 / — | 20138 † / 33495 / — |
| quiche/bbr2 | capped | busy | — | 63 / 5 / 7.99 |
| quiche/bbr2 | phone | busy | 782 / 1281 / 49.78 | 912 / 2905 / 49.17 |
| quiche/bbr2 | worse | busy | 8048 / 28585 / — | 11927 † / 30165 / — |
| quiche/bbr2 | capped | focus | — | 64 / 5 / 2.37 |
| quiche/bbr2 | phone | focus | 557 / 444 / 7.58 | 562 / 455 / 7.74 |
| quiche/bbr2 | worse | focus | 2023 / 5491 / 26.84 | 2293 / 6171 / 22.83 |
| quiche/bbr2 | capped | fanout-busy | 59 / 5 / 12.31 | 59 / 5 / 12.31 |
| quiche/bbr2 | phone | fanout-busy | 738 / 7915 / 112.37 | 1174 / 6791 / — |
| quiche/bbr2 | worse | fanout-busy | 11371 † / 35972 / — | 18108 † / 34184 / — |
