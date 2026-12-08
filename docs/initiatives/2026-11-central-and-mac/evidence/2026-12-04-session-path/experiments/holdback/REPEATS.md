# Phone path across three loss seeds

OBSERVED — Same 100 B/25 ms workload. Each cell gives **live p99 ms / all history s / peak history waiting KiB**. A dash means unfinished at 120 s. † means some live records were still unread at the limit. Totals are ordered by seeds 29, 83 and 181. Compare [the steady matrix](CUBIC.md) and [the BBR matrix](BBR.md) for the full seed-29 sweep.

| Engine/CC | Policy | 29 | 83 | 181 |
| --- | --- | ---: | ---: | ---: |
| quinn/cubic | none | 1993 / 89.65 / 3561.0 | 5622 † / — / 3561.0 | 1054 / 95.97 / 3561.0 |
| quinn/cubic | oracle65 | 1187 / 89.74 / 2723.4 | 44030 / — / 2994.7 | 1081 / 100.97 / 2866.2 |
| quinn/cubic | rate-750-65 | 1328 / 90.85 / 2333.2 | 44226 / — / 2619.8 | 4688 / 106.80 / 2414.9 |
| quinn/cubic | position-64 | 1260 / 88.67 / 64.0 | 982 / 93.38 / 64.0 | 1272 / 98.89 / 64.0 |
| quinn/cubic | flow-64-apply | 1067 / 88.15 / 373.0 | 5081 / 92.04 / 373.0 | 926 / 94.42 / 373.7 |
| quinn/cubic | serial-64-apply | 1039 / 88.98 / 64.0 | 1933 † / — / 63.6 | 1310 / 97.17 / 63.1 |
| quiche/cubic | none | 841 / — / 591.0 | 893 / — / 570.7 | 686 / — / 641.6 |
| quiche/cubic | oracle65 | 832 / — / 16.8 | 2561 / — / 57.1 | 738 / — / 22.2 |
| quiche/cubic | rate-750-65 | 765 / — / 7.7 | 828 / — / 6.6 | 821 / — / 8.1 |
| quiche/cubic | position-64 | 782 / — / 61.0 | 915 / — / 62.9 | 659 / — / 59.6 |
| quiche/cubic | flow-64-apply | 920 / — / 164.4 | 2126 / — / 174.4 | 738 / — / 152.5 |
| quiche/cubic | serial-64-apply | 1098 / — / 39.7 | 5373 / — / 42.6 | 673 † / 119.72 / 41.0 |
| quinn/bbr | none | 2217 / 16.84 / 3399.7 | 1964 / 16.91 / 3398.2 | 1963 / 16.78 / 3399.7 |
| quinn/bbr | oracle65 | 742 / 22.26 / 2.3 | 670 / 21.91 / 2.3 | 745 / 21.88 / 3.7 |
| quinn/bbr | rate-750-65 | 4054 / 18.86 / 627.3 | 4254 / 20.35 / 481.0 | 3986 / 20.29 / 22.4 |
| quinn/bbr | position-64 | 982 / 34.29 / 64.0 | 898 / 30.68 / 64.0 | 845 / 34.70 / 64.0 |
| quinn/bbr | flow-64-apply | 1520 / 27.17 / 364.7 | 1245 / 27.29 / 364.7 | 1517 / 27.93 / 364.7 |
| quinn/bbr | serial-64-apply | 867 / 29.69 / 45.2 | 837 / 29.27 / 45.2 | 859 / 30.44 / 45.2 |
| quiche/bbr2 | none | 3294 / 24.91 / 412.5 | 5250 / 27.31 / 410.3 | 4023 / 29.66 / 431.9 |
| quiche/bbr2 | oracle65 | 3728 / — / 841.0 | 2280 / 31.66 / 94.8 | 1720 / 29.96 / 31.4 |
| quiche/bbr2 | rate-750-65 | 45317 / — / 287.7 | 48007 / — / 303.0 | 42410 / — / 100.7 |
| quiche/bbr2 | position-64 | 929 / 34.63 / 59.8 | 860 / 37.30 / 58.9 | 852 / 39.13 / 64.0 |
| quiche/bbr2 | flow-64-apply | 855 / 43.92 / 59.3 | 1448 / 49.39 / 47.3 | 3393 / 56.81 / 48.5 |
| quiche/bbr2 | serial-64-apply | 804 / 44.33 / 16.0 | 1917 / — / 49.1 | 959 / 48.53 / 16.0 |
