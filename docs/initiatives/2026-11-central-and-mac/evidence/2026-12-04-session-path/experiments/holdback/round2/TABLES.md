# Demand-driven paging measurement tables

OBSERVED — Time values are virtual milliseconds. † means some offered live records remained unread at cutoff and quantiles describe delivered records. A dash indicates no observed completion or sample. KiB uses 1,024 bytes. kB uses 1,000 bytes. Same-connection fault rows include the delivered prefix at the beginning and end of the fault. [Definitions](FINDINGS.md#what-ran) · [CSV inputs and time series](results)

## Live-only controls

| Engine/CC | Link | Live p50/p99 | Control p99 |
| --- | --- | --- | --- |
| quinn/cubic | capped | 26/26 | 26 |
| quinn/cubic | phone | 166/961 | 986 |
| quinn/cubic | worse | 555/1516 | 1541 |
| quiche/cubic | capped | 26/26 | 26 |
| quiche/cubic | phone | 151/530 | 503 |
| quiche/cubic | worse | 509/854 | 1257 |
| quinn/bbr | capped | 26/26 | 26 |
| quinn/bbr | phone | 151/806 | 844 |
| quinn/bbr | worse | 628/1466 | 1274 |
| quiche/bbr2 | capped | 29/29 | 26 |
| quiche/bbr2 | phone | 177/651 | 624 |
| quiche/bbr2 | worse | 560/1701 | 1723 |

## Ordinary pace and extended reading

| Engine/CC | Link | Gesture | K | Budget | Layout | Background | Wire unit | Seed | Moves/gestures | Edge p50/max | First page | Live p50/p99 | Unused kB | Waiting KiB | Debt KiB | Background kB |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quinn/cubic | capped | read | 1 | none | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 123 | 26/63 | 46.7 | 81.0 | 105.0 | 500.0 |
| quinn/cubic | capped | read | 1 | applied64 | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 123 | 26/56 | 46.7 | 48.7 | 64.0 | 500.0 |
| quinn/cubic | capped | read | 3 | none | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 204 | 26/73 | 113.5 | 77.4 | 115.8 | 500.0 |
| quinn/cubic | capped | read | 3 | applied64 | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 201 | 26/55 | 113.5 | 52.9 | 64.0 | 500.0 |
| quinn/cubic | capped | read | 10 | none | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 405 | 26/115 | 447.0 | 321.1 | 332.3 | 500.0 |
| quinn/cubic | capped | read | 10 | applied64 | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 203 | 26/67 | 447.0 | 64.0 | 64.0 | 500.0 |
| quinn/cubic | phone | read | 1 | none | page-reset | idle | client-page | 29 | 5/7 | 407/706 | 691 | 197/533 | 7.1 | 97.7 | 97.7 | 100.0 |
| quinn/cubic | phone | read | 1 | applied64 | page-reset | idle | client-page | 29 | 4/7 | 270/1084 | 691 | 208/927 | 18.0 | 59.9 | 64.0 | 132.1 |
| quinn/cubic | phone | read | 3 | none | page-reset | idle | client-page | 29 | 6/7 | 0/848 | 1348 | 202/827 | 78.8 | 97.7 | 97.7 | 200.0 |
| quinn/cubic | phone | read | 3 | applied64 | page-reset | idle | client-page | 29 | 6/7 | 0/846 | 1346 | 251/798 | 72.5 | 64.0 | 64.0 | 200.0 |
| quinn/cubic | phone | read | 10 | none | page-reset | idle | client-page | 29 | 1/7 | 2682/2682 | 3182 | 213/654 | 285.1 | 322.5 | 332.3 | 116.1 |
| quinn/cubic | phone | read | 10 | applied64 | page-reset | idle | client-page | 29 | 6/7 | 0/876 | 1376 | 212/627 | 104.8 | 64.0 | 64.0 | 116.4 |
| quinn/cubic | worse | read | 1 | none | page-reset | idle | client-page | 29 | 1/7 | 2386/2386 | 2886 | 553/41823 | 25.7 | 97.7 | 97.7 | 17.4 |
| quinn/cubic | worse | read | 1 | applied64 | page-reset | idle | client-page | 29 | 1/7 | 2387/2387 | 2887 | 598/2861 | 25.7 | 64.0 | 64.0 | 7.8 |
| quinn/cubic | worse | read | 3 | none | page-reset | idle | client-page | 29 | 0/7 | —/— | — | 418/1167 | 65.6 | 97.7 | 97.7 | 38.7 |
| quinn/cubic | worse | read | 3 | applied64 | page-reset | idle | client-page | 29 | 0/7 | —/— | — | 490/2449 | 72.1 | 64.0 | 64.0 | 28.0 |
| quinn/cubic | worse | read | 10 | none | page-reset | idle | client-page | 29 | 0/7 | —/— | — | 418/1167 | 65.5 | 323.9 | 332.3 | 38.6 |
| quinn/cubic | worse | read | 10 | applied64 | page-reset | idle | client-page | 29 | 0/7 | —/— | — | 490/2449 | 72.1 | 64.0 | 64.0 | 27.9 |
| quinn/cubic | capped | long-read | 1 | none | page-reset | window | client-page | 29 | 39/39 | 0/0 | 123 | 26/58 | 41.7 | 87.3 | 133.8 | 500.0 |
| quinn/cubic | capped | long-read | 1 | none | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 123 | 26/63 | 41.7 | 91.5 | 133.8 | 500.0 |
| quinn/cubic | capped | long-read | 1 | none | page-reset | off | client-page | 29 | 39/39 | 0/0 | 123 | 26/48 | 41.7 | 110.9 | 133.8 | 0.0 |
| quinn/cubic | capped | long-read | 1 | applied64 | page-reset | window | client-page | 29 | 39/39 | 0/0 | 203 | 26/46 | 41.7 | 64.0 | 64.0 | 500.0 |
| quinn/cubic | capped | long-read | 1 | applied64 | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 123 | 26/50 | 41.7 | 48.7 | 64.0 | 500.0 |
| quinn/cubic | capped | long-read | 1 | applied64 | page-reset | off | client-page | 29 | 39/39 | 0/0 | 123 | 26/46 | 41.7 | 46.6 | 64.0 | 0.0 |
| quinn/cubic | capped | long-read | 3 | none | page-reset | window | client-page | 29 | 39/39 | 0/0 | 204 | 26/60 | 98.4 | 141.4 | 152.5 | 500.0 |
| quinn/cubic | capped | long-read | 3 | none | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 204 | 26/73 | 98.4 | 90.1 | 133.8 | 500.0 |
| quinn/cubic | capped | long-read | 3 | none | page-reset | off | client-page | 29 | 39/39 | 0/0 | 204 | 26/48 | 98.4 | 101.2 | 133.8 | 0.0 |
| quinn/cubic | capped | long-read | 3 | applied64 | page-reset | window | client-page | 29 | 39/39 | 0/0 | 203 | 26/46 | 98.4 | 64.0 | 64.0 | 500.0 |
| quinn/cubic | capped | long-read | 3 | applied64 | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 201 | 26/50 | 98.4 | 52.9 | 64.0 | 500.0 |
| quinn/cubic | capped | long-read | 3 | applied64 | page-reset | off | client-page | 29 | 39/39 | 0/0 | 201 | 26/46 | 98.4 | 52.9 | 64.0 | 0.0 |
| quinn/cubic | capped | long-read | 10 | none | page-reset | window | client-page | 29 | 39/39 | 0/0 | 405 | 26/113 | 316.4 | 385.1 | 396.3 | 500.0 |
| quinn/cubic | capped | long-read | 10 | none | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 405 | 26/98 | 316.4 | 321.1 | 332.3 | 500.0 |
| quinn/cubic | capped | long-read | 10 | none | page-reset | off | client-page | 29 | 39/39 | 0/0 | 405 | 26/88 | 316.4 | 321.1 | 332.3 | 0.0 |
| quinn/cubic | capped | long-read | 10 | applied64 | page-reset | window | client-page | 29 | 39/39 | 0/0 | 203 | 26/46 | 316.4 | 64.0 | 64.0 | 500.0 |
| quinn/cubic | capped | long-read | 10 | applied64 | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 203 | 26/50 | 316.4 | 64.0 | 64.0 | 500.0 |
| quinn/cubic | capped | long-read | 10 | applied64 | page-reset | off | client-page | 29 | 39/39 | 0/0 | 203 | 26/46 | 316.4 | 64.0 | 64.0 | 0.0 |
| quinn/cubic | phone | long-read | 1 | none | page-reset | window | client-page | 29 | 16/39 | 635/2148 | 694 | 222/648 | 53.3 | 192.1 | 197.8 | 497.3 |
| quinn/cubic | phone | long-read | 1 | none | page-reset | idle | client-page | 29 | 16/39 | 610/2411 | 691 | 190/602 | 83.0 | 128.3 | 133.8 | 131.4 |
| quinn/cubic | phone | long-read | 1 | none | page-reset | off | client-page | 29 | 16/39 | 610/2411 | 691 | 183/659 | 83.0 | 128.3 | 133.8 | 0.0 |
| quinn/cubic | phone | long-read | 1 | applied64 | page-reset | window | client-page | 29 | 13/39 | 1207/2092 | 1336 | 202/667 | 23.3 | 64.0 | 64.0 | 500.0 |
| quinn/cubic | phone | long-read | 1 | applied64 | page-reset | idle | client-page | 29 | 15/39 | 889/1591 | 691 | 218/761 | 39.0 | 64.0 | 64.0 | 200.0 |
| quinn/cubic | phone | long-read | 1 | applied64 | page-reset | off | client-page | 29 | 15/39 | 912/1889 | 691 | 183/710 | 34.3 | 37.5 | 45.7 | 0.0 |
| quinn/cubic | phone | long-read | 3 | none | page-reset | window | client-page | 29 | 21/39 | 0/2916 | 1348 | 208/653 | 33.8 | 247.0 | 255.1 | 248.1 |
| quinn/cubic | phone | long-read | 3 | none | page-reset | idle | client-page | 29 | 23/39 | 0/3082 | 1348 | 202/718 | 100.2 | 163.0 | 168.7 | 151.9 |
| quinn/cubic | phone | long-read | 3 | none | page-reset | off | client-page | 29 | 23/39 | 0/3082 | 1348 | 197/758 | 104.5 | 162.9 | 168.6 | 0.0 |
| quinn/cubic | phone | long-read | 3 | applied64 | page-reset | window | client-page | 29 | 20/39 | 75/4491 | 1342 | 202/650 | 32.5 | 64.0 | 64.0 | 274.9 |
| quinn/cubic | phone | long-read | 3 | applied64 | page-reset | idle | client-page | 29 | 23/39 | 0/2570 | 1346 | 223/848 | 100.3 | 64.0 | 64.0 | 168.1 |
| quinn/cubic | phone | long-read | 3 | applied64 | page-reset | off | client-page | 29 | 23/39 | 0/2570 | 1346 | 207/754 | 100.4 | 55.7 | 64.0 | 0.0 |
| quinn/cubic | phone | long-read | 10 | none | page-reset | window | client-page | 29 | 16/39 | 0/2682 | 3182 | 214/604 | 389.5 | 386.5 | 396.3 | 161.7 |
| quinn/cubic | phone | long-read | 10 | none | page-reset | idle | client-page | 29 | 16/39 | 0/2682 | 3182 | 217/604 | 389.5 | 322.5 | 332.3 | 150.5 |
| quinn/cubic | phone | long-read | 10 | none | page-reset | off | client-page | 29 | 16/39 | 0/2682 | 3182 | 210/908 | 389.7 | 322.5 | 332.3 | 0.0 |
| quinn/cubic | phone | long-read | 10 | applied64 | page-reset | window | client-page | 29 | 22/39 | 0/4028 | 1376 | 204/627 | 82.8 | 64.0 | 64.0 | 168.6 |
| quinn/cubic | phone | long-read | 10 | applied64 | page-reset | idle | client-page | 29 | 22/39 | 0/4028 | 1376 | 206/627 | 82.8 | 64.0 | 64.0 | 155.6 |
| quinn/cubic | phone | long-read | 10 | applied64 | page-reset | off | client-page | 29 | 23/39 | 0/4028 | 1376 | 191/689 | 49.9 | 64.0 | 64.0 | 0.0 |
| quinn/cubic | phone | long-read | 3 | none | page-reset | idle | client-page | 83 | 16/39 | 343/2499 | 1359 | 226/853 | 158.4 | 189.8 | 201.6 | 85.6 |
| quinn/cubic | phone | long-read | 3 | applied64 | page-reset | idle | client-page | 83 | 18/39 | 0/5613 | 1696 | 251/1128 | 58.8 | 63.7 | 64.0 | 67.6 |
| quinn/cubic | phone | long-read | 3 | none | page-reset | idle | client-page | 181 | 17/39 | 0/4674 | 1576 | 233/715 | 69.1 | 255.2 | 272.2 | 283.5 |
| quinn/cubic | phone | long-read | 3 | applied64 | page-reset | idle | client-page | 181 | 19/39 | 287/3891 | 1581 | 230/756 | 31.9 | 59.6 | 64.0 | 195.4 |
| quinn/cubic | worse | long-read | 1 | none | page-reset | window | client-page | 29 | 4/39 | 3666/6749 | 2888 | 538/3534 | 21.2 | 104.3 | 106.5 | 62.6 |
| quinn/cubic | worse | long-read | 1 | none | page-reset | idle | client-page | 29 | 4/39 | 2406/4345 | 2886 | 565/2162 | 31.5 | 96.5 | 97.7 | 17.0 |
| quinn/cubic | worse | long-read | 1 | none | page-reset | off | client-page | 29 | 4/39 | 2406/4345 | 2886 | 509/2162 | 31.5 | 38.3 | 42.5 | 0.0 |
| quinn/cubic | worse | long-read | 1 | applied64 | page-reset | window | client-page | 29 | 3/39 | 3059/7519 | 2889 | 525/2575 | 32.4 | 64.0 | 64.0 | 58.4 |
| quinn/cubic | worse | long-read | 1 | applied64 | page-reset | idle | client-page | 29 | 4/39 | 3839/6201 | 2887 | 527/2542 | 18.3 | 64.0 | 64.0 | 27.1 |
| quinn/cubic | worse | long-read | 1 | applied64 | page-reset | off | client-page | 29 | 4/39 | 3839/6201 | 2887 | 498/2542 | 18.3 | 39.7 | 42.5 | 0.0 |
| quinn/cubic | worse | long-read | 3 | none | page-reset | window | client-page | 29 | 4/39 | 231/12763 | 5758 | 793/7304 | 15.1 | 146.8 | 152.5 | 24.7 |
| quinn/cubic | worse | long-read | 3 | none | page-reset | idle | client-page | 29 | 3/39 | 220/5258 | 5758 | 3037/7254 | 13.2 | 97.7 | 97.7 | 4.7 |
| quinn/cubic | worse | long-read | 3 | none | page-reset | off | client-page | 29 | 3/39 | 220/5258 | 5758 | 2956/7254 | 13.2 | 92.6 | 92.6 | 0.0 |
| quinn/cubic | worse | long-read | 3 | applied64 | page-reset | window | client-page | 29 | 4/39 | 3667/6583 | 5379 | 594/2986 | 33.2 | 64.0 | 64.0 | 12.0 |
| quinn/cubic | worse | long-read | 3 | applied64 | page-reset | idle | client-page | 29 | 3/39 | 0/5409 | 5909 | 585/2243 | 57.0 | 64.0 | 64.0 | 17.7 |
| quinn/cubic | worse | long-read | 3 | applied64 | page-reset | off | client-page | 29 | 3/39 | 0/5409 | 5909 | 594/2243 | 57.0 | 64.0 | 64.0 | 0.0 |
| quinn/cubic | worse | long-read | 10 | none | page-reset | window | client-page | 29 | 0/39 | —/— | — | 5359/14423 | 97.7 | 387.9 | 396.3 | 1.4 |
| quinn/cubic | worse | long-read | 10 | none | page-reset | idle | client-page | 29 | 0/39 | —/— | — | 5359/14423 | 97.7 | 323.9 | 332.3 | 1.4 |
| quinn/cubic | worse | long-read | 10 | none | page-reset | off | client-page | 29 | 0/39 | —/— | — | 5359/14423 | 97.7 | 323.9 | 332.3 | 0.0 |
| quinn/cubic | worse | long-read | 10 | applied64 | page-reset | window | client-page | 29 | 1/39 | 9226/9226 | 9726 | 600/2791 | 130.6 | 64.0 | 64.0 | 14.9 |
| quinn/cubic | worse | long-read | 10 | applied64 | page-reset | idle | client-page | 29 | 1/39 | 9226/9226 | 9726 | 600/2791 | 130.6 | 64.0 | 64.0 | 11.8 |
| quinn/cubic | worse | long-read | 10 | applied64 | page-reset | off | client-page | 29 | 1/39 | 9226/9226 | 9726 | 569/2791 | 130.6 | 64.0 | 64.0 | 0.0 |
| quiche/cubic | capped | read | 1 | none | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 122 | 26/89 | 46.7 | 16.0 | 97.7 | 500.0 |
| quiche/cubic | capped | read | 1 | applied64 | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 122 | 26/57 | 46.7 | 16.0 | 64.0 | 500.0 |
| quiche/cubic | capped | read | 3 | none | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 125 | 26/82 | 113.5 | 16.0 | 97.7 | 500.0 |
| quiche/cubic | capped | read | 3 | applied64 | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 125 | 26/55 | 113.5 | 16.0 | 64.0 | 500.0 |
| quiche/cubic | capped | read | 10 | none | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 125 | 26/124 | 447.0 | 16.0 | 152.7 | 500.0 |
| quiche/cubic | capped | read | 10 | applied64 | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 125 | 26/68 | 447.0 | 40.8 | 64.0 | 500.0 |
| quiche/cubic | phone | read | 1 | none | page-reset | idle | client-page | 29 | 3/7 | 452/1222 | 952 | 262/629 | 18.9 | 16.0 | 20.8 | 100.0 |
| quiche/cubic | phone | read | 1 | applied64 | page-reset | idle | client-page | 29 | 3/7 | 452/1163 | 952 | 254/905 | 19.4 | 16.0 | 24.3 | 93.2 |
| quiche/cubic | phone | read | 3 | none | page-reset | idle | client-page | 29 | 5/7 | 496/868 | 996 | 220/618 | 37.2 | 26.4 | 41.2 | 62.8 |
| quiche/cubic | phone | read | 3 | applied64 | page-reset | idle | client-page | 29 | 5/7 | 491/981 | 991 | 247/607 | 38.0 | 26.7 | 44.7 | 63.3 |
| quiche/cubic | phone | read | 10 | none | page-reset | idle | client-page | 29 | 4/7 | 339/730 | 989 | 253/888 | 56.6 | 30.7 | 56.3 | 75.7 |
| quiche/cubic | phone | read | 10 | applied64 | page-reset | idle | client-page | 29 | 4/7 | 404/780 | 991 | 244/699 | 69.0 | 30.4 | 51.0 | 83.2 |
| quiche/cubic | worse | read | 1 | none | page-reset | idle | client-page | 29 | 0/7 | —/— | — | 610/1905 | 8.2 | 12.8 | 20.4 | 19.2 |
| quiche/cubic | worse | read | 1 | applied64 | page-reset | idle | client-page | 29 | 0/7 | —/— | — | 628/1513 | 8.8 | 13.3 | 20.1 | 8.4 |
| quiche/cubic | worse | read | 3 | none | page-reset | idle | client-page | 29 | 0/7 | —/— | — | 613/1905 | 10.2 | 14.1 | 23.6 | 11.4 |
| quiche/cubic | worse | read | 3 | applied64 | page-reset | idle | client-page | 29 | 0/7 | —/— | — | 570/1290 | 8.9 | 14.1 | 25.9 | 5.0 |
| quiche/cubic | worse | read | 10 | none | page-reset | idle | client-page | 29 | 0/7 | —/— | — | 717/1905 | 10.2 | 17.3 | 23.6 | 16.5 |
| quiche/cubic | worse | read | 10 | applied64 | page-reset | idle | client-page | 29 | 0/7 | —/— | — | 515/2031 | 8.9 | 13.3 | 25.9 | 9.0 |
| quiche/cubic | capped | long-read | 1 | none | page-reset | window | client-page | 29 | 39/39 | 0/0 | 122 | 26/59 | 41.7 | 42.5 | 117.6 | 500.0 |
| quiche/cubic | capped | long-read | 1 | none | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 122 | 26/89 | 41.7 | 16.0 | 127.0 | 500.0 |
| quiche/cubic | capped | long-read | 1 | none | page-reset | off | client-page | 29 | 39/39 | 0/0 | 122 | 26/47 | 41.7 | 16.0 | 91.9 | 0.0 |
| quiche/cubic | capped | long-read | 1 | applied64 | page-reset | window | client-page | 29 | 39/39 | 0/0 | 122 | 26/46 | 41.7 | 40.8 | 64.0 | 500.0 |
| quiche/cubic | capped | long-read | 1 | applied64 | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 122 | 26/50 | 41.7 | 16.0 | 64.0 | 500.0 |
| quiche/cubic | capped | long-read | 1 | applied64 | page-reset | off | client-page | 29 | 39/39 | 0/0 | 122 | 26/44 | 41.7 | 16.0 | 64.0 | 0.0 |
| quiche/cubic | capped | long-read | 3 | none | page-reset | window | client-page | 29 | 39/39 | 0/0 | 125 | 26/62 | 98.4 | 51.2 | 117.6 | 500.0 |
| quiche/cubic | capped | long-read | 3 | none | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 125 | 26/82 | 98.4 | 16.0 | 125.8 | 500.0 |
| quiche/cubic | capped | long-read | 3 | none | page-reset | off | client-page | 29 | 39/39 | 0/0 | 125 | 26/48 | 98.4 | 16.0 | 95.4 | 0.0 |
| quiche/cubic | capped | long-read | 3 | applied64 | page-reset | window | client-page | 29 | 39/39 | 0/0 | 125 | 26/46 | 98.4 | 40.8 | 64.0 | 500.0 |
| quiche/cubic | capped | long-read | 3 | applied64 | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 125 | 26/50 | 98.4 | 16.0 | 64.0 | 500.0 |
| quiche/cubic | capped | long-read | 3 | applied64 | page-reset | off | client-page | 29 | 39/39 | 0/0 | 125 | 26/46 | 98.4 | 16.0 | 64.0 | 0.0 |
| quiche/cubic | capped | long-read | 10 | none | page-reset | window | client-page | 29 | 39/39 | 0/0 | 125 | 26/115 | 316.4 | 41.1 | 178.2 | 500.0 |
| quiche/cubic | capped | long-read | 10 | none | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 125 | 26/105 | 316.4 | 16.0 | 152.7 | 500.0 |
| quiche/cubic | capped | long-read | 10 | none | page-reset | off | client-page | 29 | 39/39 | 0/0 | 125 | 26/90 | 316.4 | 16.0 | 152.7 | 0.0 |
| quiche/cubic | capped | long-read | 10 | applied64 | page-reset | window | client-page | 29 | 39/39 | 0/0 | 125 | 26/46 | 316.4 | 40.8 | 64.0 | 500.0 |
| quiche/cubic | capped | long-read | 10 | applied64 | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 125 | 26/50 | 316.4 | 40.8 | 64.0 | 500.0 |
| quiche/cubic | capped | long-read | 10 | applied64 | page-reset | off | client-page | 29 | 39/39 | 0/0 | 125 | 26/46 | 316.4 | 40.8 | 64.0 | 0.0 |
| quiche/cubic | phone | long-read | 1 | none | page-reset | window | client-page | 29 | 9/39 | 2037/2446 | 995 | 274/956 | 38.3 | 69.6 | 82.4 | 183.6 |
| quiche/cubic | phone | long-read | 1 | none | page-reset | idle | client-page | 29 | 9/39 | 1679/3113 | 952 | 217/676 | 32.9 | 16.0 | 31.8 | 99.1 |
| quiche/cubic | phone | long-read | 1 | none | page-reset | off | client-page | 29 | 9/39 | 1679/3316 | 952 | 184/689 | 38.8 | 16.0 | 20.8 | 0.0 |
| quiche/cubic | phone | long-read | 1 | applied64 | page-reset | window | client-page | 29 | 9/39 | 1490/2826 | 991 | 246/906 | 28.4 | 56.9 | 64.0 | 223.8 |
| quiche/cubic | phone | long-read | 1 | applied64 | page-reset | idle | client-page | 29 | 9/39 | 1923/3083 | 952 | 237/905 | 30.0 | 17.2 | 23.5 | 110.4 |
| quiche/cubic | phone | long-read | 1 | applied64 | page-reset | off | client-page | 29 | 9/39 | 1923/4128 | 952 | 212/774 | 8.3 | 16.0 | 21.3 | 0.0 |
| quiche/cubic | phone | long-read | 3 | none | page-reset | window | client-page | 29 | 12/39 | 496/3289 | 996 | 255/1124 | 76.3 | 93.6 | 100.2 | 22.6 |
| quiche/cubic | phone | long-read | 3 | none | page-reset | idle | client-page | 29 | 14/39 | 496/4623 | 996 | 269/1107 | 35.9 | 54.7 | 56.6 | 47.9 |
| quiche/cubic | phone | long-read | 3 | none | page-reset | off | client-page | 29 | 14/39 | 470/5635 | 996 | 267/1035 | 30.9 | 49.3 | 52.7 | 0.0 |
| quiche/cubic | phone | long-read | 3 | applied64 | page-reset | window | client-page | 29 | 14/39 | 550/4150 | 991 | 274/1114 | 12.6 | 58.2 | 62.7 | 18.6 |
| quiche/cubic | phone | long-read | 3 | applied64 | page-reset | idle | client-page | 29 | 15/39 | 491/2744 | 991 | 274/921 | 18.6 | 40.5 | 56.4 | 21.8 |
| quiche/cubic | phone | long-read | 3 | applied64 | page-reset | off | client-page | 29 | 13/39 | 491/3700 | 991 | 255/999 | 38.3 | 35.8 | 44.8 | 0.0 |
| quiche/cubic | phone | long-read | 10 | none | page-reset | window | client-page | 29 | 12/39 | 496/6355 | 996 | 280/960 | 82.5 | 98.8 | 108.0 | 39.2 |
| quiche/cubic | phone | long-read | 10 | none | page-reset | idle | client-page | 29 | 11/39 | 496/5967 | 996 | 269/786 | 123.9 | 100.3 | 106.5 | 40.3 |
| quiche/cubic | phone | long-read | 10 | none | page-reset | off | client-page | 29 | 11/39 | 868/6701 | 996 | 259/1097 | 102.9 | 100.8 | 108.2 | 0.0 |
| quiche/cubic | phone | long-read | 10 | applied64 | page-reset | window | client-page | 29 | 12/39 | 485/3543 | 985 | 280/802 | 103.6 | 56.0 | 60.9 | 22.5 |
| quiche/cubic | phone | long-read | 10 | applied64 | page-reset | idle | client-page | 29 | 12/39 | 404/4788 | 991 | 274/1814 | 94.0 | 59.5 | 63.1 | 19.4 |
| quiche/cubic | phone | long-read | 10 | applied64 | page-reset | off | client-page | 29 | 12/39 | 404/4788 | 991 | 254/689 | 96.3 | 59.5 | 64.0 | 0.0 |
| quiche/cubic | phone | long-read | 3 | none | page-reset | idle | client-page | 83 | 14/39 | 674/4871 | 1236 | 242/791 | 14.9 | 39.4 | 48.2 | 91.2 |
| quiche/cubic | phone | long-read | 3 | applied64 | page-reset | idle | client-page | 83 | 14/39 | 369/5137 | 1282 | 262/814 | 33.0 | 37.6 | 52.6 | 111.7 |
| quiche/cubic | phone | long-read | 3 | none | page-reset | idle | client-page | 181 | 12/39 | 637/4736 | 697 | 217/632 | 57.7 | 47.4 | 51.3 | 48.9 |
| quiche/cubic | phone | long-read | 3 | applied64 | page-reset | idle | client-page | 181 | 15/39 | 457/5510 | 697 | 249/662 | 37.0 | 50.9 | 55.1 | 100.0 |
| quiche/cubic | worse | long-read | 1 | none | page-reset | window | client-page | 29 | 3/39 | 6806/7356 | 7306 | 509/1780 | 3.0 | 61.1 | 64.0 | 49.5 |
| quiche/cubic | worse | long-read | 1 | none | page-reset | idle | client-page | 29 | 3/39 | 6231/7905 | 6731 | 478/1780 | 11.7 | 18.4 | 22.4 | 22.3 |
| quiche/cubic | worse | long-read | 1 | none | page-reset | off | client-page | 29 | 2/39 | 6231/9787 | 6731 | 499/1844 | 21.3 | 14.2 | 20.4 | 0.0 |
| quiche/cubic | worse | long-read | 1 | applied64 | page-reset | window | client-page | 29 | 3/39 | 5591/6639 | 6091 | 402/1585 | 12.5 | 60.5 | 64.0 | 29.1 |
| quiche/cubic | worse | long-read | 1 | applied64 | page-reset | idle | client-page | 29 | 2/39 | 7602/9098 | 8102 | 482/1757 | 15.3 | 15.4 | 21.5 | 17.3 |
| quiche/cubic | worse | long-read | 1 | applied64 | page-reset | off | client-page | 29 | 2/39 | 7602/9098 | 8102 | 486/1757 | 15.3 | 15.4 | 21.5 | 0.0 |
| quiche/cubic | worse | long-read | 3 | none | page-reset | window | client-page | 29 | 1/39 | 10442/10442 | 10942 | 429/1780 | 73.8 | 59.1 | 64.1 | 23.4 |
| quiche/cubic | worse | long-read | 3 | none | page-reset | idle | client-page | 29 | 1/39 | 8068/8068 | 8568 | 476/1780 | 86.1 | 42.0 | 47.5 | 16.7 |
| quiche/cubic | worse | long-read | 3 | none | page-reset | off | client-page | 29 | 1/39 | 8478/8478 | 8978 | 468/1830 | 68.2 | 41.5 | 47.0 | 0.0 |
| quiche/cubic | worse | long-read | 3 | applied64 | page-reset | window | client-page | 29 | 1/39 | 8526/8526 | 9026 | 496/1445 | 78.7 | 59.7 | 63.1 | 20.0 |
| quiche/cubic | worse | long-read | 3 | applied64 | page-reset | idle | client-page | 29 | 2/39 | 8095/9846 | 8595 | 523/1153 | 45.5 | 41.4 | 43.3 | 12.1 |
| quiche/cubic | worse | long-read | 3 | applied64 | page-reset | off | client-page | 29 | 2/39 | 8999/9042 | 9542 | 504/1396 | 37.4 | 40.0 | 44.7 | 0.0 |
| quiche/cubic | worse | long-read | 10 | none | page-reset | window | client-page | 29 | 1/39 | 8068/8068 | 8568 | 499/1910 | 72.2 | 61.2 | 65.0 | 4.3 |
| quiche/cubic | worse | long-read | 10 | none | page-reset | idle | client-page | 29 | 1/39 | 8068/8068 | 8568 | 449/1780 | 89.7 | 62.9 | 66.4 | 20.9 |
| quiche/cubic | worse | long-read | 10 | none | page-reset | off | client-page | 29 | 1/39 | 10442/10442 | 10942 | 451/1780 | 74.9 | 59.2 | 62.9 | 0.0 |
| quiche/cubic | worse | long-read | 10 | applied64 | page-reset | window | client-page | 29 | 1/39 | 8095/8095 | 8595 | 523/1520 | 76.7 | 53.5 | 56.9 | 10.0 |
| quiche/cubic | worse | long-read | 10 | applied64 | page-reset | idle | client-page | 29 | 1/39 | 8095/8095 | 8595 | 515/1413 | 73.7 | 53.4 | 56.7 | 19.9 |
| quiche/cubic | worse | long-read | 10 | applied64 | page-reset | off | client-page | 29 | 1/39 | 9042/9042 | 9542 | 495/2559 | 77.4 | 52.4 | 55.6 | 0.0 |
| quinn/bbr | capped | read | 1 | none | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 80 | 26/101 | 46.7 | 61.3 | 112.6 | 500.0 |
| quinn/bbr | capped | read | 1 | applied64 | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 80 | 26/67 | 46.7 | 32.7 | 64.0 | 500.0 |
| quinn/bbr | capped | read | 3 | none | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 132 | 26/101 | 113.5 | 74.7 | 115.8 | 500.0 |
| quinn/bbr | capped | read | 3 | applied64 | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 117 | 26/67 | 113.5 | 48.0 | 64.0 | 500.0 |
| quinn/bbr | capped | read | 10 | none | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 476 | 26/114 | 447.0 | 308.6 | 332.3 | 500.0 |
| quinn/bbr | capped | read | 10 | applied64 | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 222 | 26/67 | 447.0 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | phone | read | 1 | none | page-reset | idle | client-page | 29 | 6/7 | 202/525 | 417 | 178/712 | 35.7 | 108.5 | 136.9 | 500.0 |
| quinn/bbr | phone | read | 1 | applied64 | page-reset | idle | client-page | 29 | 4/7 | 547/930 | 417 | 161/808 | 43.5 | 48.0 | 64.0 | 400.0 |
| quinn/bbr | phone | read | 3 | none | page-reset | idle | client-page | 29 | 7/7 | 0/284 | 784 | 214/761 | 113.5 | 103.1 | 127.4 | 500.0 |
| quinn/bbr | phone | read | 3 | applied64 | page-reset | idle | client-page | 29 | 7/7 | 0/284 | 784 | 156/622 | 77.4 | 48.0 | 64.0 | 371.2 |
| quinn/bbr | phone | read | 10 | none | page-reset | idle | client-page | 29 | 4/7 | 0/1560 | 2060 | 278/1622 | 333.8 | 315.6 | 332.3 | 500.0 |
| quinn/bbr | phone | read | 10 | applied64 | page-reset | idle | client-page | 29 | 7/7 | 0/207 | 707 | 190/602 | 336.3 | 64.0 | 64.0 | 400.0 |
| quinn/bbr | worse | read | 1 | none | page-reset | idle | client-page | 29 | 2/7 | 1100/1666 | 1600 | 640/1673 | 19.2 | 80.3 | 97.7 | 296.5 |
| quinn/bbr | worse | read | 1 | applied64 | page-reset | idle | client-page | 29 | 2/7 | 1100/1162 | 1600 | 630/1980 | 0.0 | 32.0 | 64.0 | 192.5 |
| quinn/bbr | worse | read | 3 | none | page-reset | idle | client-page | 29 | 2/7 | 719/2187 | 2687 | 770/1634 | 21.3 | 88.1 | 171.8 | 276.4 |
| quinn/bbr | worse | read | 3 | applied64 | page-reset | idle | client-page | 29 | 3/7 | 910/1737 | 2237 | 764/2088 | 7.1 | 48.0 | 64.0 | 179.8 |
| quinn/bbr | worse | read | 10 | none | page-reset | idle | client-page | 29 | 0/7 | —/— | — | 920/2158 | 196.6 | 308.6 | 332.3 | 259.9 |
| quinn/bbr | worse | read | 10 | applied64 | page-reset | idle | client-page | 29 | 2/7 | 265/2625 | 3125 | 573/1338 | 106.3 | 64.0 | 64.0 | 200.8 |
| quinn/bbr | capped | long-read | 1 | none | page-reset | window | client-page | 29 | 39/39 | 0/0 | 83 | 26/64 | 41.7 | 80.0 | 133.8 | 500.0 |
| quinn/bbr | capped | long-read | 1 | none | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 80 | 26/89 | 41.7 | 61.3 | 133.8 | 500.0 |
| quinn/bbr | capped | long-read | 1 | none | page-reset | off | client-page | 29 | 39/39 | 0/0 | 80 | 26/48 | 41.7 | 16.7 | 133.8 | 0.0 |
| quinn/bbr | capped | long-read | 1 | applied64 | page-reset | window | client-page | 29 | 39/39 | 0/0 | 164 | 26/47 | 41.7 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | capped | long-read | 1 | applied64 | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 80 | 26/51 | 41.7 | 32.7 | 64.0 | 500.0 |
| quinn/bbr | capped | long-read | 1 | applied64 | page-reset | off | client-page | 29 | 39/39 | 0/0 | 80 | 26/46 | 41.7 | 16.8 | 64.0 | 0.0 |
| quinn/bbr | capped | long-read | 3 | none | page-reset | window | client-page | 29 | 39/39 | 0/0 | 132 | 26/82 | 98.4 | 128.9 | 152.5 | 500.0 |
| quinn/bbr | capped | long-read | 3 | none | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 132 | 26/97 | 98.4 | 74.7 | 133.8 | 500.0 |
| quinn/bbr | capped | long-read | 3 | none | page-reset | off | client-page | 29 | 39/39 | 0/0 | 132 | 26/64 | 98.4 | 64.9 | 133.8 | 0.0 |
| quinn/bbr | capped | long-read | 3 | applied64 | page-reset | window | client-page | 29 | 39/39 | 0/0 | 210 | 26/47 | 98.4 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | capped | long-read | 3 | applied64 | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 117 | 26/51 | 98.4 | 48.0 | 64.0 | 500.0 |
| quinn/bbr | capped | long-read | 3 | applied64 | page-reset | off | client-page | 29 | 39/39 | 0/0 | 117 | 26/46 | 98.4 | 48.0 | 64.0 | 0.0 |
| quinn/bbr | capped | long-read | 10 | none | page-reset | window | client-page | 29 | 39/39 | 0/0 | 476 | 26/78 | 316.4 | 372.6 | 396.3 | 500.0 |
| quinn/bbr | capped | long-read | 10 | none | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 476 | 26/76 | 316.4 | 308.6 | 332.3 | 500.0 |
| quinn/bbr | capped | long-read | 10 | none | page-reset | off | client-page | 29 | 39/39 | 0/0 | 476 | 26/65 | 316.4 | 308.6 | 332.3 | 0.0 |
| quinn/bbr | capped | long-read | 10 | applied64 | page-reset | window | client-page | 29 | 39/39 | 0/0 | 222 | 26/47 | 316.4 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | capped | long-read | 10 | applied64 | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 222 | 26/51 | 316.4 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | capped | long-read | 10 | applied64 | page-reset | off | client-page | 29 | 39/39 | 0/0 | 222 | 26/47 | 316.4 | 64.0 | 64.0 | 0.0 |
| quinn/bbr | phone | long-read | 1 | none | page-reset | window | client-page | 29 | 27/39 | 319/1097 | 420 | 202/855 | 2.8 | 110.9 | 133.8 | 500.0 |
| quinn/bbr | phone | long-read | 1 | none | page-reset | idle | client-page | 29 | 29/39 | 311/1164 | 417 | 220/1189 | 1.4 | 108.5 | 136.9 | 500.0 |
| quinn/bbr | phone | long-read | 1 | none | page-reset | off | client-page | 29 | 32/39 | 191/1052 | 417 | 178/881 | 24.1 | 94.2 | 133.8 | 0.0 |
| quinn/bbr | phone | long-read | 1 | applied64 | page-reset | window | client-page | 29 | 25/39 | 412/1233 | 707 | 151/781 | 12.7 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | phone | long-read | 1 | applied64 | page-reset | idle | client-page | 29 | 28/39 | 223/1403 | 417 | 152/948 | 11.4 | 48.0 | 64.0 | 500.0 |
| quinn/bbr | phone | long-read | 1 | applied64 | page-reset | off | client-page | 29 | 32/39 | 345/991 | 417 | 183/932 | 23.5 | 30.7 | 64.0 | 0.0 |
| quinn/bbr | phone | long-read | 3 | none | page-reset | window | client-page | 29 | 38/39 | 0/779 | 863 | 212/841 | 95.2 | 135.8 | 193.2 | 500.0 |
| quinn/bbr | phone | long-read | 3 | none | page-reset | idle | client-page | 29 | 39/39 | 0/284 | 784 | 188/881 | 98.4 | 103.1 | 170.6 | 500.0 |
| quinn/bbr | phone | long-read | 3 | none | page-reset | off | client-page | 29 | 39/39 | 0/284 | 784 | 151/914 | 85.6 | 96.4 | 179.1 | 0.0 |
| quinn/bbr | phone | long-read | 3 | applied64 | page-reset | window | client-page | 29 | 37/39 | 0/1057 | 811 | 168/805 | 91.9 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | phone | long-read | 3 | applied64 | page-reset | idle | client-page | 29 | 37/39 | 0/1482 | 784 | 157/609 | 91.9 | 48.0 | 64.0 | 500.0 |
| quinn/bbr | phone | long-read | 3 | applied64 | page-reset | off | client-page | 29 | 39/39 | 0/284 | 784 | 173/752 | 98.4 | 48.0 | 64.0 | 0.0 |
| quinn/bbr | phone | long-read | 10 | none | page-reset | window | client-page | 29 | 36/39 | 0/1633 | 2133 | 207/1738 | 313.6 | 379.6 | 396.3 | 500.0 |
| quinn/bbr | phone | long-read | 10 | none | page-reset | idle | client-page | 29 | 36/39 | 0/1560 | 2060 | 205/1472 | 313.6 | 315.6 | 332.3 | 500.0 |
| quinn/bbr | phone | long-read | 10 | none | page-reset | off | client-page | 29 | 36/39 | 0/1560 | 2060 | 181/1472 | 264.9 | 315.6 | 332.3 | 0.0 |
| quinn/bbr | phone | long-read | 10 | applied64 | page-reset | window | client-page | 29 | 39/39 | 0/207 | 707 | 154/953 | 316.4 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | phone | long-read | 10 | applied64 | page-reset | idle | client-page | 29 | 39/39 | 0/207 | 707 | 182/725 | 316.4 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | phone | long-read | 10 | applied64 | page-reset | off | client-page | 29 | 39/39 | 0/207 | 707 | 159/843 | 316.4 | 64.0 | 64.0 | 0.0 |
| quinn/bbr | phone | long-read | 3 | none | page-reset | idle | client-page | 83 | 38/39 | 0/563 | 858 | 189/911 | 95.2 | 116.5 | 215.6 | 500.0 |
| quinn/bbr | phone | long-read | 3 | applied64 | page-reset | idle | client-page | 83 | 35/39 | 0/1034 | 1534 | 182/795 | 85.3 | 48.0 | 64.0 | 500.0 |
| quinn/bbr | phone | long-read | 3 | none | page-reset | idle | client-page | 181 | 39/39 | 0/255 | 699 | 176/771 | 98.4 | 90.1 | 199.8 | 500.0 |
| quinn/bbr | phone | long-read | 3 | applied64 | page-reset | idle | client-page | 181 | 37/39 | 0/1495 | 703 | 188/845 | 91.9 | 48.0 | 64.0 | 500.0 |
| quinn/bbr | worse | long-read | 1 | none | page-reset | window | client-page | 29 | 13/39 | 1173/1969 | 1673 | 696/1536 | 23.3 | 80.0 | 101.9 | 500.0 |
| quinn/bbr | worse | long-read | 1 | none | page-reset | idle | client-page | 29 | 16/39 | 978/1666 | 1600 | 580/1780 | 32.1 | 116.4 | 133.8 | 159.6 |
| quinn/bbr | worse | long-read | 1 | none | page-reset | off | client-page | 29 | 15/39 | 966/1666 | 1600 | 611/2153 | 41.1 | 39.8 | 45.7 | 0.0 |
| quinn/bbr | worse | long-read | 1 | applied64 | page-reset | window | client-page | 29 | 11/39 | 1605/2406 | 2136 | 678/1435 | 31.1 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | worse | long-read | 1 | applied64 | page-reset | idle | client-page | 29 | 12/39 | 1062/2054 | 1600 | 637/2146 | 42.2 | 34.3 | 64.0 | 321.5 |
| quinn/bbr | worse | long-read | 1 | applied64 | page-reset | off | client-page | 29 | 14/39 | 1040/2916 | 1600 | 558/2226 | 34.4 | 27.2 | 45.7 | 0.0 |
| quinn/bbr | worse | long-read | 3 | none | page-reset | window | client-page | 29 | 22/39 | 337/2187 | 2687 | 891/1804 | 29.7 | 167.2 | 279.0 | 500.0 |
| quinn/bbr | worse | long-read | 3 | none | page-reset | idle | client-page | 29 | 25/39 | 0/2187 | 2687 | 839/2010 | 85.1 | 112.2 | 198.5 | 387.6 |
| quinn/bbr | worse | long-read | 3 | none | page-reset | off | client-page | 29 | 22/39 | 0/2721 | 2687 | 756/4584 | 77.4 | 98.4 | 193.1 | 0.0 |
| quinn/bbr | worse | long-read | 3 | applied64 | page-reset | window | client-page | 29 | 16/39 | 625/2303 | 2271 | 699/1730 | 193.4 | 64.0 | 64.0 | 462.1 |
| quinn/bbr | worse | long-read | 3 | applied64 | page-reset | idle | client-page | 29 | 16/39 | 152/2855 | 2237 | 661/2063 | 193.4 | 48.0 | 64.0 | 200.0 |
| quinn/bbr | worse | long-read | 3 | applied64 | page-reset | off | client-page | 29 | 18/39 | 434/4091 | 2237 | 595/4417 | 51.5 | 48.0 | 64.0 | 0.0 |
| quinn/bbr | worse | long-read | 10 | none | page-reset | window | client-page | 29 | 26/39 | 0/5365 | 5865 | 1249/2852 | 418.8 | 372.6 | 396.3 | 482.3 |
| quinn/bbr | worse | long-read | 10 | none | page-reset | idle | client-page | 29 | 30/39 | 0/4533 | 5033 | 820/2615 | 421.6 | 308.6 | 332.3 | 209.9 |
| quinn/bbr | worse | long-read | 10 | none | page-reset | off | client-page | 29 | 30/39 | 0/4533 | 5033 | 754/2615 | 421.6 | 308.6 | 332.3 | 0.0 |
| quinn/bbr | worse | long-read | 10 | applied64 | page-reset | window | client-page | 29 | 27/39 | 0/3124 | 3125 | 668/1751 | 90.5 | 64.0 | 64.0 | 115.9 |
| quinn/bbr | worse | long-read | 10 | applied64 | page-reset | idle | client-page | 29 | 27/39 | 0/3124 | 3125 | 698/1849 | 90.5 | 64.0 | 64.0 | 104.0 |
| quinn/bbr | worse | long-read | 10 | applied64 | page-reset | off | client-page | 29 | 25/39 | 0/4096 | 3125 | 575/1313 | 103.3 | 64.0 | 64.0 | 0.0 |
| quiche/bbr2 | capped | read | 1 | none | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 175 | 26/86 | 46.7 | 16.0 | 97.7 | 500.0 |
| quiche/bbr2 | capped | read | 1 | applied64 | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 175 | 26/71 | 46.7 | 16.0 | 64.0 | 500.0 |
| quiche/bbr2 | capped | read | 3 | none | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 175 | 26/103 | 113.5 | 16.0 | 97.7 | 500.0 |
| quiche/bbr2 | capped | read | 3 | applied64 | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 175 | 26/68 | 113.5 | 16.0 | 64.0 | 500.0 |
| quiche/bbr2 | capped | read | 10 | none | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 175 | 26/104 | 447.0 | 16.0 | 108.1 | 500.0 |
| quiche/bbr2 | capped | read | 10 | applied64 | page-reset | idle | client-page | 29 | 7/7 | 0/0 | 175 | 26/72 | 447.0 | 34.6 | 64.0 | 500.0 |
| quiche/bbr2 | phone | read | 1 | none | page-reset | idle | client-page | 29 | 4/7 | 507/665 | 1159 | 411/1304 | 43.5 | 16.0 | 97.7 | 388.9 |
| quiche/bbr2 | phone | read | 1 | applied64 | page-reset | idle | client-page | 29 | 5/7 | 418/863 | 1159 | 224/652 | 24.6 | 16.0 | 64.0 | 355.5 |
| quiche/bbr2 | phone | read | 3 | none | page-reset | idle | client-page | 29 | 5/7 | 60/789 | 1289 | 247/771 | 72.7 | 16.0 | 97.7 | 500.0 |
| quiche/bbr2 | phone | read | 3 | applied64 | page-reset | idle | client-page | 29 | 6/7 | 139/709 | 1209 | 265/762 | 110.2 | 24.0 | 64.0 | 300.0 |
| quiche/bbr2 | phone | read | 10 | none | page-reset | idle | client-page | 29 | 5/7 | 18/789 | 1289 | 347/839 | 324.8 | 32.6 | 163.6 | 472.4 |
| quiche/bbr2 | phone | read | 10 | applied64 | page-reset | idle | client-page | 29 | 5/7 | 0/709 | 1209 | 203/821 | 224.1 | 41.9 | 64.0 | 340.7 |
| quiche/bbr2 | worse | read | 1 | none | page-reset | idle | client-page | 29 | 1/7 | 2887/2887 | 3387 | 764/1786 | 11.6 | 22.3 | 39.8 | 71.1 |
| quiche/bbr2 | worse | read | 1 | applied64 | page-reset | idle | client-page | 29 | 1/7 | 3412/3412 | 3912 | 603/1905 | 0.0 | 16.0 | 64.0 | 118.7 |
| quiche/bbr2 | worse | read | 3 | none | page-reset | idle | client-page | 29 | 0/7 | —/— | 6184 | 2114/5349 | 38.3 | 19.7 | 58.8 | 46.1 |
| quiche/bbr2 | worse | read | 3 | applied64 | page-reset | idle | client-page | 29 | 0/7 | —/— | 4130 | 557/1736 | 63.1 | 19.7 | 64.0 | 200.0 |
| quiche/bbr2 | worse | read | 10 | none | page-reset | idle | client-page | 29 | 0/7 | —/— | — | 2331/5383 | 49.4 | 19.8 | 65.2 | 8.3 |
| quiche/bbr2 | worse | read | 10 | applied64 | page-reset | idle | client-page | 29 | 0/7 | —/— | 5267 | 893/3215 | 83.1 | 19.7 | 56.7 | 16.9 |
| quiche/bbr2 | capped | long-read | 1 | none | page-reset | window | client-page | 29 | 39/39 | 0/0 | 175 | 26/67 | 41.7 | 50.6 | 118.7 | 500.0 |
| quiche/bbr2 | capped | long-read | 1 | none | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 175 | 26/86 | 41.7 | 16.0 | 119.2 | 500.0 |
| quiche/bbr2 | capped | long-read | 1 | none | page-reset | off | client-page | 29 | 39/39 | 0/0 | 175 | 26/84 | 41.7 | 16.0 | 80.9 | 0.0 |
| quiche/bbr2 | capped | long-read | 1 | applied64 | page-reset | window | client-page | 29 | 39/39 | 0/0 | 175 | 26/50 | 41.7 | 34.6 | 64.0 | 500.0 |
| quiche/bbr2 | capped | long-read | 1 | applied64 | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 175 | 26/60 | 41.7 | 16.0 | 64.0 | 500.0 |
| quiche/bbr2 | capped | long-read | 1 | applied64 | page-reset | off | client-page | 29 | 39/39 | 0/0 | 175 | 26/70 | 41.7 | 16.0 | 64.0 | 0.0 |
| quiche/bbr2 | capped | long-read | 3 | none | page-reset | window | client-page | 29 | 39/39 | 0/0 | 175 | 26/66 | 98.4 | 42.6 | 119.0 | 500.0 |
| quiche/bbr2 | capped | long-read | 3 | none | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 175 | 26/91 | 98.4 | 16.0 | 118.6 | 500.0 |
| quiche/bbr2 | capped | long-read | 3 | none | page-reset | off | client-page | 29 | 39/39 | 0/0 | 175 | 26/77 | 98.4 | 16.0 | 94.3 | 0.0 |
| quiche/bbr2 | capped | long-read | 3 | applied64 | page-reset | window | client-page | 29 | 39/39 | 0/0 | 175 | 26/50 | 98.4 | 34.6 | 64.0 | 500.0 |
| quiche/bbr2 | capped | long-read | 3 | applied64 | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 175 | 26/53 | 98.4 | 16.0 | 64.0 | 500.0 |
| quiche/bbr2 | capped | long-read | 3 | applied64 | page-reset | off | client-page | 29 | 39/39 | 0/0 | 175 | 26/65 | 98.4 | 16.0 | 64.0 | 0.0 |
| quiche/bbr2 | capped | long-read | 10 | none | page-reset | window | client-page | 29 | 39/39 | 0/0 | 175 | 26/79 | 316.4 | 56.1 | 119.4 | 500.0 |
| quiche/bbr2 | capped | long-read | 10 | none | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 175 | 26/91 | 316.4 | 16.0 | 119.4 | 500.0 |
| quiche/bbr2 | capped | long-read | 10 | none | page-reset | off | client-page | 29 | 39/39 | 0/0 | 175 | 26/77 | 316.4 | 16.0 | 119.4 | 0.0 |
| quiche/bbr2 | capped | long-read | 10 | applied64 | page-reset | window | client-page | 29 | 39/39 | 0/0 | 175 | 26/50 | 316.4 | 34.6 | 64.0 | 500.0 |
| quiche/bbr2 | capped | long-read | 10 | applied64 | page-reset | idle | client-page | 29 | 39/39 | 0/0 | 175 | 26/65 | 316.4 | 34.6 | 64.0 | 500.0 |
| quiche/bbr2 | capped | long-read | 10 | applied64 | page-reset | off | client-page | 29 | 39/39 | 0/0 | 175 | 26/50 | 316.4 | 34.6 | 64.0 | 0.0 |
| quiche/bbr2 | phone | long-read | 1 | none | page-reset | window | client-page | 29 | 24/39 | 432/1883 | 1159 | 162/873 | 0.0 | 62.9 | 133.8 | 500.0 |
| quiche/bbr2 | phone | long-read | 1 | none | page-reset | idle | client-page | 29 | 20/39 | 553/2205 | 1159 | 262/1488 | 36.4 | 19.7 | 45.7 | 272.5 |
| quiche/bbr2 | phone | long-read | 1 | none | page-reset | off | client-page | 29 | 20/39 | 463/2508 | 1159 | 258/963 | 26.5 | 19.1 | 49.4 | 0.0 |
| quiche/bbr2 | phone | long-read | 1 | applied64 | page-reset | window | client-page | 29 | 20/39 | 558/3324 | 1159 | 175/1367 | 41.0 | 45.8 | 64.0 | 500.0 |
| quiche/bbr2 | phone | long-read | 1 | applied64 | page-reset | idle | client-page | 29 | 20/39 | 504/2279 | 1159 | 199/696 | 39.3 | 16.0 | 62.6 | 355.2 |
| quiche/bbr2 | phone | long-read | 1 | applied64 | page-reset | off | client-page | 29 | 22/39 | 467/2350 | 1159 | 176/1007 | 22.7 | 16.0 | 64.0 | 0.0 |
| quiche/bbr2 | phone | long-read | 3 | none | page-reset | window | client-page | 29 | 37/39 | 0/789 | 1289 | 246/1198 | 91.9 | 43.1 | 125.0 | 500.0 |
| quiche/bbr2 | phone | long-read | 3 | none | page-reset | idle | client-page | 29 | 37/39 | 0/789 | 1289 | 216/1035 | 91.9 | 17.5 | 171.4 | 500.0 |
| quiche/bbr2 | phone | long-read | 3 | none | page-reset | off | client-page | 29 | 33/39 | 0/953 | 1289 | 198/1006 | 180.6 | 32.0 | 152.3 | 0.0 |
| quiche/bbr2 | phone | long-read | 3 | applied64 | page-reset | window | client-page | 29 | 34/39 | 0/923 | 1209 | 201/846 | 97.6 | 64.0 | 64.0 | 500.0 |
| quiche/bbr2 | phone | long-read | 3 | applied64 | page-reset | idle | client-page | 29 | 37/39 | 0/709 | 1209 | 208/1207 | 68.9 | 32.0 | 64.0 | 500.0 |
| quiche/bbr2 | phone | long-read | 3 | applied64 | page-reset | off | client-page | 29 | 37/39 | 0/709 | 1209 | 178/742 | 91.9 | 32.0 | 64.0 | 0.0 |
| quiche/bbr2 | phone | long-read | 10 | none | page-reset | window | client-page | 29 | 37/39 | 0/789 | 1289 | 268/1381 | 304.5 | 96.0 | 221.1 | 500.0 |
| quiche/bbr2 | phone | long-read | 10 | none | page-reset | idle | client-page | 29 | 37/39 | 0/789 | 1289 | 208/1097 | 304.5 | 36.2 | 169.5 | 500.0 |
| quiche/bbr2 | phone | long-read | 10 | none | page-reset | off | client-page | 29 | 37/39 | 0/789 | 1289 | 287/1403 | 292.9 | 48.7 | 165.0 | 0.0 |
| quiche/bbr2 | phone | long-read | 10 | applied64 | page-reset | window | client-page | 29 | 38/39 | 0/709 | 1209 | 235/837 | 325.5 | 64.0 | 64.0 | 500.0 |
| quiche/bbr2 | phone | long-read | 10 | applied64 | page-reset | idle | client-page | 29 | 38/39 | 0/709 | 1209 | 228/787 | 302.9 | 64.0 | 64.0 | 299.1 |
| quiche/bbr2 | phone | long-read | 10 | applied64 | page-reset | off | client-page | 29 | 37/39 | 0/709 | 1209 | 198/762 | 304.5 | 64.0 | 64.0 | 0.0 |
| quiche/bbr2 | phone | long-read | 3 | none | page-reset | idle | client-page | 83 | 37/39 | 0/922 | 1422 | 251/1410 | 91.9 | 18.6 | 138.0 | 500.0 |
| quiche/bbr2 | phone | long-read | 3 | applied64 | page-reset | idle | client-page | 83 | 34/39 | 0/1268 | 1768 | 287/978 | 68.3 | 42.1 | 64.0 | 358.0 |
| quiche/bbr2 | phone | long-read | 3 | none | page-reset | idle | client-page | 181 | 38/39 | 0/782 | 1282 | 265/880 | 95.2 | 16.0 | 161.1 | 500.0 |
| quiche/bbr2 | phone | long-read | 3 | applied64 | page-reset | idle | client-page | 181 | 36/39 | 0/882 | 1346 | 242/872 | 88.6 | 48.0 | 64.0 | 390.3 |
| quiche/bbr2 | worse | long-read | 1 | none | page-reset | window | client-page | 29 | 2/39 | 3199/15966 | 3699 | 6474/26157 | 0.0 | 55.3 | 83.8 | 70.4 |
| quiche/bbr2 | worse | long-read | 1 | none | page-reset | idle | client-page | 29 | 6/39 | 2299/3115 | 3387 | 871/2059 | 35.7 | 24.7 | 41.6 | 47.6 |
| quiche/bbr2 | worse | long-read | 1 | none | page-reset | off | client-page | 29 | 6/39 | 2674/3115 | 3387 | 794/2048 | 35.7 | 16.0 | 26.8 | 0.0 |
| quiche/bbr2 | worse | long-read | 1 | applied64 | page-reset | window | client-page | 29 | 2/39 | 4559/8252 | 5059 | 5428/16698 | 3.9 | 52.1 | 62.1 | 56.4 |
| quiche/bbr2 | worse | long-read | 1 | applied64 | page-reset | idle | client-page | 29 | 9/39 | 1908/3394 | 3894 | 654/1912 | 0.0 | 16.0 | 64.0 | 247.8 |
| quiche/bbr2 | worse | long-read | 1 | applied64 | page-reset | off | client-page | 29 | 6/39 | 2953/4355 | 3912 | 670/2862 | 9.1 | 16.0 | 32.4 | 0.0 |
| quiche/bbr2 | worse | long-read | 3 | none | page-reset | window | client-page | 29 | 4/39 | 3247/6516 | 3747 | 2676/5300 | 38.5 | 80.4 | 93.8 | 39.9 |
| quiche/bbr2 | worse | long-read | 3 | none | page-reset | idle | client-page | 29 | 4/39 | 3247/5906 | 3747 | 3791/9383 | 4.2 | 28.5 | 66.9 | 12.6 |
| quiche/bbr2 | worse | long-read | 3 | none | page-reset | off | client-page | 29 | 4/39 | 3227/5826 | 3727 | 4364/12142 | 20.9 | 55.4 | 74.9 | 0.0 |
| quiche/bbr2 | worse | long-read | 3 | applied64 | page-reset | window | client-page | 29 | 7/39 | 817/6059 | 6559 | 1286/3922 | 52.2 | 28.0 | 64.0 | 107.9 |
| quiche/bbr2 | worse | long-read | 3 | applied64 | page-reset | idle | client-page | 29 | 8/39 | 700/6059 | 6559 | 875/3922 | 60.5 | 31.1 | 59.1 | 75.4 |
| quiche/bbr2 | worse | long-read | 3 | applied64 | page-reset | off | client-page | 29 | 4/39 | 2355/9394 | 6538 | 2067/5505 | 39.6 | 30.8 | 56.6 | 0.0 |
| quiche/bbr2 | worse | long-read | 10 | none | page-reset | window | client-page | 29 | 4/39 | 3575/7480 | 7980 | 1686/5660 | 68.0 | 103.3 | 125.3 | 37.4 |
| quiche/bbr2 | worse | long-read | 10 | none | page-reset | idle | client-page | 29 | 3/39 | 4050/5536 | 6036 | 4041/8837 | 32.6 | 52.8 | 65.2 | 0.6 |
| quiche/bbr2 | worse | long-read | 10 | none | page-reset | off | client-page | 29 | 16/39 | 426/3619 | 4119 | 1195/6842 | 274.3 | 149.3 | 251.0 | 0.0 |
| quiche/bbr2 | worse | long-read | 10 | applied64 | page-reset | window | client-page | 29 | 3/39 | 3677/4767 | 5267 | 2317/5136 | 60.8 | 46.9 | 63.3 | 36.5 |
| quiche/bbr2 | worse | long-read | 10 | applied64 | page-reset | idle | client-page | 29 | 3/39 | 3782/4767 | 5267 | 3034/5593 | 30.3 | 36.2 | 56.7 | 51.5 |
| quiche/bbr2 | worse | long-read | 10 | applied64 | page-reset | off | client-page | 29 | 16/39 | 378/3630 | 4130 | 753/2397 | 72.9 | 28.6 | 64.0 | 0.0 |

## Held PageUp and fling

| Engine/CC | Link | Gesture | K | Budget | Layout | Background | Wire unit | Seed | Moves/gestures | Edge p50/max | First page | Live p50/p99 | Unused kB | Waiting KiB | Debt KiB | Background kB |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quinn/cubic | capped | held | 1 | none | page-reset | idle | client-page | 29 | 39/84 | 63/187 | 123 | 26/76 | 41.7 | 101.2 | 133.8 | 500.0 |
| quinn/cubic | capped | held | 1 | applied64 | page-reset | idle | client-page | 29 | 38/84 | 58/251 | 123 | 26/55 | 30.6 | 48.7 | 64.0 | 500.0 |
| quinn/cubic | capped | held | 3 | none | page-reset | unbounded | client-page | 29 | 77/84 | 0/129 | 204 | 26/226 | 101.8 | 565.7 | 576.8 | 500.0 |
| quinn/cubic | capped | held | 3 | none | page-reset | window | client-page | 29 | 76/84 | 0/108 | 204 | 26/176 | 98.1 | 141.4 | 233.9 | 500.0 |
| quinn/cubic | capped | held | 3 | none | page-reset | idle | client-page | 29 | 80/84 | 0/66 | 204 | 26/136 | 111.8 | 87.4 | 161.6 | 500.0 |
| quinn/cubic | capped | held | 3 | applied64 | page-reset | unbounded | client-page | 29 | 51/84 | 9/265 | 203 | 26/49 | 86.3 | 64.0 | 64.0 | 500.0 |
| quinn/cubic | capped | held | 3 | applied64 | page-reset | window | client-page | 29 | 51/84 | 9/265 | 203 | 26/49 | 86.3 | 64.0 | 64.0 | 500.0 |
| quinn/cubic | capped | held | 3 | applied64 | page-reset | idle | client-page | 29 | 59/84 | 0/276 | 201 | 26/53 | 53.5 | 52.9 | 64.0 | 500.0 |
| quinn/cubic | capped | held | 10 | none | page-reset | idle | client-page | 29 | 84/84 | 0/0 | 405 | 35/146 | 434.1 | 321.1 | 332.3 | 500.0 |
| quinn/cubic | capped | held | 10 | applied64 | page-reset | idle | client-page | 29 | 67/84 | 0/350 | 203 | 26/56 | 77.5 | 64.0 | 64.0 | 500.0 |
| quinn/cubic | capped | fling | 1 | none | page-reset | idle | client-page | 29 | 13/30 | 62/92 | 123 | 26/69 | 23.3 | 98.1 | 129.3 | 500.0 |
| quinn/cubic | capped | fling | 1 | applied64 | page-reset | idle | client-page | 29 | 13/30 | 65/94 | 123 | 26/56 | 23.3 | 48.7 | 64.0 | 500.0 |
| quinn/cubic | capped | fling | 3 | none | page-reset | unbounded | client-page | 29 | 21/30 | 0/204 | 204 | 26/246 | 99.4 | 565.7 | 576.8 | 500.0 |
| quinn/cubic | capped | fling | 3 | none | page-reset | window | client-page | 29 | 21/30 | 0/179 | 204 | 26/120 | 99.4 | 141.4 | 179.2 | 500.0 |
| quinn/cubic | capped | fling | 3 | none | page-reset | idle | client-page | 29 | 21/30 | 0/192 | 204 | 26/115 | 99.4 | 83.1 | 179.2 | 500.0 |
| quinn/cubic | capped | fling | 3 | applied64 | page-reset | unbounded | client-page | 29 | 21/30 | 0/264 | 203 | 26/64 | 99.4 | 64.0 | 64.0 | 500.0 |
| quinn/cubic | capped | fling | 3 | applied64 | page-reset | window | client-page | 29 | 21/30 | 0/264 | 203 | 26/64 | 99.4 | 64.0 | 64.0 | 500.0 |
| quinn/cubic | capped | fling | 3 | applied64 | page-reset | idle | client-page | 29 | 21/30 | 0/84 | 201 | 26/61 | 99.4 | 52.9 | 64.0 | 500.0 |
| quinn/cubic | capped | fling | 10 | none | page-reset | idle | client-page | 29 | 30/30 | 0/0 | 405 | 26/243 | 439.9 | 321.1 | 332.3 | 500.0 |
| quinn/cubic | capped | fling | 10 | applied64 | page-reset | idle | client-page | 29 | 30/30 | 0/0 | 203 | 26/58 | 439.9 | 64.0 | 64.0 | 500.0 |
| quinn/cubic | phone | held | 1 | none | page-reset | idle | client-page | 29 | 5/84 | 697/1064 | 691 | 197/533 | 7.1 | 97.7 | 97.7 | 100.0 |
| quinn/cubic | phone | held | 1 | applied64 | page-reset | idle | client-page | 29 | 4/84 | 594/1278 | 691 | 208/927 | 18.0 | 59.9 | 64.0 | 132.1 |
| quinn/cubic | phone | held | 3 | none | page-reset | unbounded | client-page | 29 | 6/84 | 0/1403 | 1348 | 217/654 | 52.1 | 567.1 | 576.8 | 193.0 |
| quinn/cubic | phone | held | 3 | none | page-reset | window | client-page | 29 | 6/84 | 5/1043 | 1348 | 204/600 | 65.1 | 142.7 | 157.6 | 173.1 |
| quinn/cubic | phone | held | 3 | none | page-reset | idle | client-page | 29 | 7/84 | 0/963 | 1348 | 212/666 | 42.1 | 97.7 | 110.9 | 118.5 |
| quinn/cubic | phone | held | 3 | applied64 | page-reset | unbounded | client-page | 29 | 7/84 | 237/1120 | 1342 | 207/627 | 12.4 | 64.0 | 64.0 | 180.6 |
| quinn/cubic | phone | held | 3 | applied64 | page-reset | window | client-page | 29 | 7/84 | 237/1120 | 1342 | 207/627 | 12.4 | 64.0 | 64.0 | 180.6 |
| quinn/cubic | phone | held | 3 | applied64 | page-reset | idle | client-page | 29 | 7/84 | 308/846 | 1346 | 201/615 | 55.3 | 61.3 | 64.0 | 115.2 |
| quinn/cubic | phone | held | 10 | none | page-reset | idle | client-page | 29 | 1/84 | 2682/2682 | 3182 | 213/654 | 285.1 | 322.5 | 332.3 | 116.1 |
| quinn/cubic | phone | held | 10 | applied64 | page-reset | idle | client-page | 29 | 7/84 | 278/876 | 1376 | 196/671 | 70.7 | 64.0 | 64.0 | 115.2 |
| quinn/cubic | phone | fling | 1 | none | page-reset | idle | client-page | 29 | 5/30 | 207/1213 | 691 | 195/1018 | 23.2 | 100.6 | 129.3 | 366.1 |
| quinn/cubic | phone | fling | 1 | applied64 | page-reset | idle | client-page | 29 | 4/30 | 370/984 | 691 | 208/927 | 18.0 | 59.9 | 64.0 | 132.1 |
| quinn/cubic | phone | fling | 3 | none | page-reset | unbounded | client-page | 29 | 5/30 | 0/1849 | 1348 | 217/667 | 69.1 | 567.1 | 576.8 | 204.7 |
| quinn/cubic | phone | fling | 3 | none | page-reset | window | client-page | 29 | 5/30 | 0/1849 | 1348 | 205/614 | 69.0 | 142.7 | 165.3 | 200.2 |
| quinn/cubic | phone | fling | 3 | none | page-reset | idle | client-page | 29 | 5/30 | 0/1758 | 1348 | 213/662 | 71.7 | 161.4 | 198.9 | 129.6 |
| quinn/cubic | phone | fling | 3 | applied64 | page-reset | unbounded | client-page | 29 | 6/30 | 292/842 | 1342 | 214/656 | 19.7 | 64.0 | 64.0 | 209.0 |
| quinn/cubic | phone | fling | 3 | applied64 | page-reset | window | client-page | 29 | 6/30 | 292/842 | 1342 | 214/656 | 19.7 | 64.0 | 64.0 | 209.0 |
| quinn/cubic | phone | fling | 3 | applied64 | page-reset | idle | client-page | 29 | 5/30 | 0/1772 | 1346 | 203/578 | 67.4 | 55.0 | 64.0 | 127.3 |
| quinn/cubic | phone | fling | 10 | none | page-reset | idle | client-page | 29 | 1/30 | 2682/2682 | 3182 | 213/654 | 285.1 | 322.5 | 332.3 | 116.1 |
| quinn/cubic | phone | fling | 10 | applied64 | page-reset | idle | client-page | 29 | 6/30 | 0/958 | 1376 | 209/638 | 102.0 | 64.0 | 64.0 | 115.2 |
| quinn/cubic | worse | held | 1 | none | page-reset | idle | client-page | 29 | 1/84 | 2386/2386 | 2886 | 553/41823 | 25.7 | 97.7 | 97.7 | 17.4 |
| quinn/cubic | worse | held | 1 | applied64 | page-reset | idle | client-page | 29 | 1/84 | 2387/2387 | 2887 | 598/2861 | 25.7 | 64.0 | 64.0 | 7.8 |
| quinn/cubic | worse | held | 3 | none | page-reset | unbounded | client-page | 29 | 0/84 | —/— | — | 418/1167 | 65.6 | 568.5 | 576.8 | 36.5 |
| quinn/cubic | worse | held | 3 | none | page-reset | window | client-page | 29 | 0/84 | —/— | — | 450/1193 | 65.6 | 144.1 | 152.5 | 30.0 |
| quinn/cubic | worse | held | 3 | none | page-reset | idle | client-page | 29 | 0/84 | —/— | — | 418/1167 | 65.6 | 97.7 | 97.7 | 38.7 |
| quinn/cubic | worse | held | 3 | applied64 | page-reset | unbounded | client-page | 29 | 0/84 | —/— | — | 490/2448 | 72.1 | 64.0 | 64.0 | 34.6 |
| quinn/cubic | worse | held | 3 | applied64 | page-reset | window | client-page | 29 | 0/84 | —/— | — | 490/2448 | 72.1 | 64.0 | 64.0 | 34.6 |
| quinn/cubic | worse | held | 3 | applied64 | page-reset | idle | client-page | 29 | 0/84 | —/— | — | 490/2449 | 72.1 | 64.0 | 64.0 | 28.0 |
| quinn/cubic | worse | held | 10 | none | page-reset | idle | client-page | 29 | 0/84 | —/— | — | 418/1167 | 65.5 | 323.9 | 332.3 | 38.6 |
| quinn/cubic | worse | held | 10 | applied64 | page-reset | idle | client-page | 29 | 0/84 | —/— | — | 490/2449 | 72.1 | 64.0 | 64.0 | 27.9 |
| quinn/cubic | worse | fling | 1 | none | page-reset | idle | client-page | 29 | 1/30 | 2386/2386 | 2886 | 553/41823 | 25.7 | 97.7 | 97.7 | 17.4 |
| quinn/cubic | worse | fling | 1 | applied64 | page-reset | idle | client-page | 29 | 1/30 | 2387/2387 | 2887 | 598/2861 | 25.7 | 64.0 | 64.0 | 7.8 |
| quinn/cubic | worse | fling | 3 | none | page-reset | unbounded | client-page | 29 | 0/30 | —/— | — | 418/1167 | 65.6 | 568.5 | 576.8 | 36.5 |
| quinn/cubic | worse | fling | 3 | none | page-reset | window | client-page | 29 | 0/30 | —/— | — | 450/1193 | 65.6 | 144.1 | 152.5 | 30.0 |
| quinn/cubic | worse | fling | 3 | none | page-reset | idle | client-page | 29 | 0/30 | —/— | — | 418/1167 | 65.6 | 97.7 | 97.7 | 38.7 |
| quinn/cubic | worse | fling | 3 | applied64 | page-reset | unbounded | client-page | 29 | 0/30 | —/— | — | 490/2448 | 72.1 | 64.0 | 64.0 | 34.6 |
| quinn/cubic | worse | fling | 3 | applied64 | page-reset | window | client-page | 29 | 0/30 | —/— | — | 490/2448 | 72.1 | 64.0 | 64.0 | 34.6 |
| quinn/cubic | worse | fling | 3 | applied64 | page-reset | idle | client-page | 29 | 0/30 | —/— | — | 490/2449 | 72.1 | 64.0 | 64.0 | 28.0 |
| quinn/cubic | worse | fling | 10 | none | page-reset | idle | client-page | 29 | 0/30 | —/— | — | 418/1167 | 65.5 | 323.9 | 332.3 | 38.6 |
| quinn/cubic | worse | fling | 10 | applied64 | page-reset | idle | client-page | 29 | 0/30 | —/— | — | 490/2449 | 72.1 | 64.0 | 64.0 | 27.9 |
| quiche/cubic | capped | held | 1 | none | page-reset | idle | client-page | 29 | 39/84 | 66/188 | 122 | 26/112 | 40.9 | 16.0 | 112.2 | 500.0 |
| quiche/cubic | capped | held | 1 | applied64 | page-reset | idle | client-page | 29 | 38/84 | 56/210 | 122 | 26/67 | 30.6 | 16.0 | 64.0 | 500.0 |
| quiche/cubic | capped | held | 3 | none | page-reset | unbounded | client-page | 29 | 77/84 | 0/141 | 125 | 26/212 | 103.0 | 23.2 | 219.3 | 500.0 |
| quiche/cubic | capped | held | 3 | none | page-reset | window | client-page | 29 | 75/84 | 0/133 | 125 | 26/155 | 95.3 | 51.2 | 164.4 | 500.0 |
| quiche/cubic | capped | held | 3 | none | page-reset | idle | client-page | 29 | 80/84 | 0/72 | 125 | 26/142 | 112.8 | 16.0 | 150.5 | 500.0 |
| quiche/cubic | capped | held | 3 | applied64 | page-reset | unbounded | client-page | 29 | 51/84 | 2/265 | 125 | 26/50 | 87.5 | 46.5 | 52.1 | 500.0 |
| quiche/cubic | capped | held | 3 | applied64 | page-reset | window | client-page | 29 | 51/84 | 2/265 | 125 | 26/50 | 87.5 | 46.5 | 52.1 | 500.0 |
| quiche/cubic | capped | held | 3 | applied64 | page-reset | idle | client-page | 29 | 59/84 | 0/277 | 125 | 26/54 | 53.5 | 47.2 | 64.0 | 500.0 |
| quiche/cubic | capped | held | 10 | none | page-reset | idle | client-page | 29 | 84/84 | 0/0 | 125 | 32/153 | 433.3 | 16.0 | 167.2 | 500.0 |
| quiche/cubic | capped | held | 10 | applied64 | page-reset | idle | client-page | 29 | 67/84 | 0/350 | 125 | 26/55 | 78.1 | 40.8 | 64.0 | 500.0 |
| quiche/cubic | capped | fling | 1 | none | page-reset | idle | client-page | 29 | 13/30 | 63/153 | 122 | 26/89 | 23.3 | 16.0 | 97.7 | 500.0 |
| quiche/cubic | capped | fling | 1 | applied64 | page-reset | idle | client-page | 29 | 13/30 | 66/94 | 122 | 26/64 | 23.3 | 16.0 | 64.0 | 500.0 |
| quiche/cubic | capped | fling | 3 | none | page-reset | unbounded | client-page | 29 | 21/30 | 0/219 | 125 | 26/213 | 99.4 | 23.2 | 224.6 | 500.0 |
| quiche/cubic | capped | fling | 3 | none | page-reset | window | client-page | 29 | 21/30 | 0/139 | 125 | 26/123 | 99.4 | 51.2 | 151.6 | 500.0 |
| quiche/cubic | capped | fling | 3 | none | page-reset | idle | client-page | 29 | 21/30 | 0/139 | 125 | 26/123 | 99.4 | 16.0 | 144.3 | 500.0 |
| quiche/cubic | capped | fling | 3 | applied64 | page-reset | unbounded | client-page | 29 | 21/30 | 0/265 | 125 | 26/65 | 99.4 | 46.8 | 64.0 | 500.0 |
| quiche/cubic | capped | fling | 3 | applied64 | page-reset | window | client-page | 29 | 21/30 | 0/265 | 125 | 26/65 | 99.4 | 46.8 | 64.0 | 500.0 |
| quiche/cubic | capped | fling | 3 | applied64 | page-reset | idle | client-page | 29 | 21/30 | 0/84 | 125 | 26/68 | 99.4 | 46.7 | 64.0 | 500.0 |
| quiche/cubic | capped | fling | 10 | none | page-reset | idle | client-page | 29 | 30/30 | 0/0 | 125 | 26/227 | 439.9 | 16.0 | 262.4 | 500.0 |
| quiche/cubic | capped | fling | 10 | applied64 | page-reset | idle | client-page | 29 | 30/30 | 0/0 | 125 | 26/59 | 439.9 | 47.4 | 64.0 | 500.0 |
| quiche/cubic | phone | held | 1 | none | page-reset | idle | client-page | 29 | 3/84 | 615/1260 | 952 | 243/652 | 18.9 | 16.0 | 20.8 | 108.5 |
| quiche/cubic | phone | held | 1 | applied64 | page-reset | idle | client-page | 29 | 3/84 | 641/1201 | 952 | 254/905 | 19.4 | 16.0 | 24.3 | 93.2 |
| quiche/cubic | phone | held | 3 | none | page-reset | unbounded | client-page | 29 | 4/84 | 320/864 | 996 | 206/583 | 59.0 | 32.8 | 45.9 | 56.1 |
| quiche/cubic | phone | held | 3 | none | page-reset | window | client-page | 29 | 4/84 | 349/864 | 996 | 217/636 | 59.2 | 30.5 | 45.9 | 65.0 |
| quiche/cubic | phone | held | 3 | none | page-reset | idle | client-page | 29 | 5/84 | 496/912 | 996 | 214/608 | 47.5 | 24.4 | 41.2 | 61.3 |
| quiche/cubic | phone | held | 3 | applied64 | page-reset | unbounded | client-page | 29 | 4/84 | 491/595 | 991 | 249/614 | 80.5 | 40.3 | 50.7 | 83.0 |
| quiche/cubic | phone | held | 3 | applied64 | page-reset | window | client-page | 29 | 4/84 | 491/595 | 991 | 249/614 | 80.5 | 40.3 | 50.7 | 83.0 |
| quiche/cubic | phone | held | 3 | applied64 | page-reset | idle | client-page | 29 | 4/84 | 491/595 | 991 | 234/574 | 69.8 | 28.4 | 44.7 | 92.9 |
| quiche/cubic | phone | held | 10 | none | page-reset | idle | client-page | 29 | 4/84 | 496/864 | 996 | 204/590 | 56.9 | 30.0 | 46.9 | 56.2 |
| quiche/cubic | phone | held | 10 | applied64 | page-reset | idle | client-page | 29 | 4/84 | 491/673 | 991 | 271/864 | 84.5 | 32.0 | 47.7 | 85.4 |
| quiche/cubic | phone | fling | 1 | none | page-reset | idle | client-page | 29 | 3/30 | 452/1022 | 952 | 243/652 | 18.9 | 16.0 | 20.8 | 108.5 |
| quiche/cubic | phone | fling | 1 | applied64 | page-reset | idle | client-page | 29 | 3/30 | 452/963 | 952 | 254/905 | 19.4 | 16.0 | 24.3 | 93.2 |
| quiche/cubic | phone | fling | 3 | none | page-reset | unbounded | client-page | 29 | 4/30 | 306/668 | 996 | 200/583 | 61.3 | 34.5 | 45.9 | 60.9 |
| quiche/cubic | phone | fling | 3 | none | page-reset | window | client-page | 29 | 4/30 | 306/668 | 996 | 210/583 | 61.3 | 30.1 | 45.9 | 62.4 |
| quiche/cubic | phone | fling | 3 | none | page-reset | idle | client-page | 29 | 5/30 | 496/1066 | 996 | 205/636 | 46.9 | 23.6 | 41.2 | 89.0 |
| quiche/cubic | phone | fling | 3 | applied64 | page-reset | unbounded | client-page | 29 | 4/30 | 108/684 | 991 | 242/561 | 80.6 | 37.6 | 47.7 | 87.0 |
| quiche/cubic | phone | fling | 3 | applied64 | page-reset | window | client-page | 29 | 4/30 | 108/684 | 991 | 256/726 | 81.5 | 39.8 | 47.8 | 84.4 |
| quiche/cubic | phone | fling | 3 | applied64 | page-reset | idle | client-page | 29 | 5/30 | 491/1364 | 991 | 240/560 | 38.0 | 26.7 | 44.7 | 64.4 |
| quiche/cubic | phone | fling | 10 | none | page-reset | idle | client-page | 29 | 4/30 | 239/489 | 989 | 253/888 | 56.6 | 30.7 | 56.3 | 76.1 |
| quiche/cubic | phone | fling | 10 | applied64 | page-reset | idle | client-page | 29 | 4/30 | 108/684 | 991 | 246/911 | 72.3 | 33.8 | 51.3 | 88.1 |
| quiche/cubic | worse | held | 1 | none | page-reset | idle | client-page | 29 | 0/84 | —/— | — | 610/1905 | 8.2 | 12.8 | 20.4 | 19.2 |
| quiche/cubic | worse | held | 1 | applied64 | page-reset | idle | client-page | 29 | 0/84 | —/— | — | 628/1513 | 8.8 | 13.6 | 20.1 | 8.4 |
| quiche/cubic | worse | held | 3 | none | page-reset | unbounded | client-page | 29 | 0/84 | —/— | — | 613/1905 | 10.2 | 14.1 | 23.6 | 11.4 |
| quiche/cubic | worse | held | 3 | none | page-reset | window | client-page | 29 | 0/84 | —/— | — | 620/1905 | 10.2 | 16.2 | 23.6 | 12.9 |
| quiche/cubic | worse | held | 3 | none | page-reset | idle | client-page | 29 | 0/84 | —/— | — | 613/1905 | 10.2 | 14.1 | 23.6 | 11.4 |
| quiche/cubic | worse | held | 3 | applied64 | page-reset | unbounded | client-page | 29 | 0/84 | —/— | — | 570/1290 | 8.9 | 14.1 | 25.9 | 5.0 |
| quiche/cubic | worse | held | 3 | applied64 | page-reset | window | client-page | 29 | 0/84 | —/— | — | 636/1293 | 8.9 | 12.3 | 25.9 | 7.5 |
| quiche/cubic | worse | held | 3 | applied64 | page-reset | idle | client-page | 29 | 0/84 | —/— | — | 498/1416 | 21.9 | 16.1 | 30.0 | 11.0 |
| quiche/cubic | worse | held | 10 | none | page-reset | idle | client-page | 29 | 0/84 | —/— | — | 717/1905 | 10.2 | 17.3 | 23.6 | 16.5 |
| quiche/cubic | worse | held | 10 | applied64 | page-reset | idle | client-page | 29 | 0/84 | —/— | — | 615/1649 | 8.9 | 13.7 | 25.9 | 8.7 |
| quiche/cubic | worse | fling | 1 | none | page-reset | idle | client-page | 29 | 0/30 | —/— | — | 609/1905 | 8.2 | 12.8 | 20.4 | 19.2 |
| quiche/cubic | worse | fling | 1 | applied64 | page-reset | idle | client-page | 29 | 0/30 | —/— | — | 628/1513 | 8.8 | 13.3 | 20.1 | 8.4 |
| quiche/cubic | worse | fling | 3 | none | page-reset | unbounded | client-page | 29 | 0/30 | —/— | — | 613/1905 | 10.2 | 14.1 | 23.6 | 11.4 |
| quiche/cubic | worse | fling | 3 | none | page-reset | window | client-page | 29 | 0/30 | —/— | — | 670/1905 | 10.2 | 18.2 | 23.6 | 11.5 |
| quiche/cubic | worse | fling | 3 | none | page-reset | idle | client-page | 29 | 0/30 | —/— | — | 545/1905 | 10.2 | 14.1 | 23.6 | 10.2 |
| quiche/cubic | worse | fling | 3 | applied64 | page-reset | unbounded | client-page | 29 | 0/30 | —/— | — | 570/1290 | 8.9 | 14.1 | 25.9 | 5.0 |
| quiche/cubic | worse | fling | 3 | applied64 | page-reset | window | client-page | 29 | 0/30 | —/— | — | 570/1290 | 8.9 | 14.1 | 25.9 | 5.0 |
| quiche/cubic | worse | fling | 3 | applied64 | page-reset | idle | client-page | 29 | 0/30 | —/— | — | 570/1290 | 8.9 | 14.1 | 25.9 | 5.0 |
| quiche/cubic | worse | fling | 10 | none | page-reset | idle | client-page | 29 | 0/30 | —/— | — | 717/1905 | 10.2 | 17.3 | 23.6 | 16.5 |
| quiche/cubic | worse | fling | 10 | applied64 | page-reset | idle | client-page | 29 | 0/30 | —/— | — | 668/2168 | 8.9 | 13.6 | 25.9 | 9.6 |
| quinn/bbr | capped | held | 1 | none | page-reset | idle | client-page | 29 | 39/84 | 59/175 | 80 | 26/119 | 39.9 | 55.0 | 133.8 | 500.0 |
| quinn/bbr | capped | held | 1 | applied64 | page-reset | idle | client-page | 29 | 38/84 | 67/217 | 80 | 26/67 | 29.2 | 28.6 | 64.0 | 500.0 |
| quinn/bbr | capped | held | 3 | none | page-reset | unbounded | client-page | 29 | 76/84 | 0/90 | 132 | 26/154 | 98.1 | 531.0 | 576.8 | 500.0 |
| quinn/bbr | capped | held | 3 | none | page-reset | window | client-page | 29 | 77/84 | 0/108 | 132 | 26/163 | 101.8 | 128.9 | 191.0 | 500.0 |
| quinn/bbr | capped | held | 3 | none | page-reset | idle | client-page | 29 | 76/84 | 0/94 | 132 | 26/129 | 98.1 | 102.7 | 160.9 | 500.0 |
| quinn/bbr | capped | held | 3 | applied64 | page-reset | unbounded | client-page | 29 | 52/84 | 8/298 | 210 | 26/50 | 92.9 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | capped | held | 3 | applied64 | page-reset | window | client-page | 29 | 52/84 | 8/298 | 210 | 26/50 | 92.9 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | capped | held | 3 | applied64 | page-reset | idle | client-page | 29 | 60/84 | 0/268 | 117 | 26/62 | 56.3 | 48.0 | 64.0 | 500.0 |
| quinn/bbr | capped | held | 10 | none | page-reset | idle | client-page | 29 | 84/84 | 0/0 | 476 | 28/141 | 432.7 | 308.6 | 332.3 | 500.0 |
| quinn/bbr | capped | held | 10 | applied64 | page-reset | idle | client-page | 29 | 67/84 | 0/308 | 222 | 26/66 | 109.2 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | capped | fling | 1 | none | page-reset | idle | client-page | 29 | 13/30 | 66/126 | 80 | 26/95 | 23.3 | 55.0 | 112.6 | 500.0 |
| quinn/bbr | capped | fling | 1 | applied64 | page-reset | idle | client-page | 29 | 13/30 | 66/103 | 80 | 26/67 | 23.3 | 28.6 | 64.0 | 500.0 |
| quinn/bbr | capped | fling | 3 | none | page-reset | unbounded | client-page | 29 | 21/30 | 0/193 | 132 | 26/154 | 99.4 | 531.0 | 576.8 | 500.0 |
| quinn/bbr | capped | fling | 3 | none | page-reset | window | client-page | 29 | 21/30 | 0/137 | 132 | 26/145 | 99.4 | 128.9 | 179.2 | 500.0 |
| quinn/bbr | capped | fling | 3 | none | page-reset | idle | client-page | 29 | 21/30 | 0/194 | 132 | 26/101 | 99.4 | 101.9 | 179.2 | 500.0 |
| quinn/bbr | capped | fling | 3 | applied64 | page-reset | unbounded | client-page | 29 | 21/30 | 0/264 | 210 | 26/67 | 99.4 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | capped | fling | 3 | applied64 | page-reset | window | client-page | 29 | 21/30 | 0/264 | 210 | 26/67 | 99.4 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | capped | fling | 3 | applied64 | page-reset | idle | client-page | 29 | 21/30 | 0/264 | 117 | 26/67 | 99.4 | 48.0 | 64.0 | 500.0 |
| quinn/bbr | capped | fling | 10 | none | page-reset | idle | client-page | 29 | 29/30 | 0/20 | 476 | 26/175 | 418.9 | 308.6 | 332.3 | 500.0 |
| quinn/bbr | capped | fling | 10 | applied64 | page-reset | idle | client-page | 29 | 30/30 | 0/0 | 222 | 26/64 | 439.9 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | phone | held | 1 | none | page-reset | idle | client-page | 29 | 6/84 | 371/882 | 417 | 178/712 | 35.7 | 108.5 | 136.9 | 500.0 |
| quinn/bbr | phone | held | 1 | applied64 | page-reset | idle | client-page | 29 | 4/84 | 742/1380 | 417 | 161/808 | 43.5 | 48.0 | 64.0 | 400.0 |
| quinn/bbr | phone | held | 3 | none | page-reset | unbounded | client-page | 29 | 7/84 | 30/1371 | 1077 | 344/1930 | 85.7 | 556.0 | 576.8 | 500.0 |
| quinn/bbr | phone | held | 3 | none | page-reset | window | client-page | 29 | 9/84 | 0/1460 | 863 | 297/888 | 72.4 | 135.8 | 162.1 | 500.0 |
| quinn/bbr | phone | held | 3 | none | page-reset | idle | client-page | 29 | 15/84 | 142/673 | 784 | 282/1195 | 63.9 | 113.0 | 215.0 | 456.1 |
| quinn/bbr | phone | held | 3 | applied64 | page-reset | unbounded | client-page | 29 | 11/84 | 179/912 | 811 | 193/869 | 68.7 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | phone | held | 3 | applied64 | page-reset | window | client-page | 29 | 11/84 | 179/912 | 811 | 193/869 | 68.7 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | phone | held | 3 | applied64 | page-reset | idle | client-page | 29 | 12/84 | 89/740 | 784 | 179/556 | 62.6 | 64.0 | 64.0 | 302.8 |
| quinn/bbr | phone | held | 10 | none | page-reset | idle | client-page | 29 | 15/84 | 0/1560 | 2060 | 565/1697 | 222.5 | 315.6 | 392.0 | 438.8 |
| quinn/bbr | phone | held | 10 | applied64 | page-reset | idle | client-page | 29 | 15/84 | 115/803 | 707 | 242/808 | 91.7 | 64.0 | 64.0 | 305.6 |
| quinn/bbr | phone | fling | 1 | none | page-reset | idle | client-page | 29 | 6/30 | 349/907 | 417 | 209/712 | 35.7 | 108.5 | 136.9 | 500.0 |
| quinn/bbr | phone | fling | 1 | applied64 | page-reset | idle | client-page | 29 | 4/30 | 378/1030 | 417 | 161/808 | 43.5 | 48.0 | 64.0 | 400.0 |
| quinn/bbr | phone | fling | 3 | none | page-reset | unbounded | client-page | 29 | 7/30 | 7/2034 | 1077 | 427/1721 | 112.7 | 556.0 | 576.8 | 500.0 |
| quinn/bbr | phone | fling | 3 | none | page-reset | window | client-page | 29 | 7/30 | 0/1189 | 863 | 247/878 | 88.8 | 135.8 | 162.1 | 500.0 |
| quinn/bbr | phone | fling | 3 | none | page-reset | idle | client-page | 29 | 11/30 | 0/989 | 784 | 241/855 | 96.6 | 81.7 | 102.6 | 486.8 |
| quinn/bbr | phone | fling | 3 | applied64 | page-reset | unbounded | client-page | 29 | 10/30 | 18/538 | 811 | 200/635 | 93.3 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | phone | fling | 3 | applied64 | page-reset | window | client-page | 29 | 10/30 | 18/538 | 811 | 200/635 | 93.3 | 64.0 | 64.0 | 500.0 |
| quinn/bbr | phone | fling | 3 | applied64 | page-reset | idle | client-page | 29 | 8/30 | 0/1492 | 784 | 205/750 | 54.7 | 48.0 | 64.0 | 500.0 |
| quinn/bbr | phone | fling | 10 | none | page-reset | idle | client-page | 29 | 12/30 | 0/1560 | 2060 | 501/2101 | 172.4 | 315.6 | 379.6 | 465.8 |
| quinn/bbr | phone | fling | 10 | applied64 | page-reset | idle | client-page | 29 | 13/30 | 0/583 | 707 | 181/656 | 136.5 | 64.0 | 64.0 | 378.3 |
| quinn/bbr | worse | held | 1 | none | page-reset | idle | client-page | 29 | 2/84 | 1100/2032 | 1600 | 640/1673 | 19.2 | 80.3 | 97.7 | 296.5 |
| quinn/bbr | worse | held | 1 | applied64 | page-reset | idle | client-page | 29 | 2/84 | 1100/1528 | 1600 | 630/1980 | 0.0 | 32.0 | 64.0 | 192.5 |
| quinn/bbr | worse | held | 3 | none | page-reset | unbounded | client-page | 29 | 3/84 | 943/2187 | 2687 | 1441/3741 | 0.0 | 550.4 | 576.8 | 500.0 |
| quinn/bbr | worse | held | 3 | none | page-reset | window | client-page | 29 | 3/84 | 611/2187 | 2687 | 755/1942 | 52.3 | 128.9 | 158.4 | 188.2 |
| quinn/bbr | worse | held | 3 | none | page-reset | idle | client-page | 29 | 3/84 | 993/2187 | 2687 | 757/2132 | 0.0 | 112.1 | 195.7 | 227.6 |
| quinn/bbr | worse | held | 3 | applied64 | page-reset | unbounded | client-page | 29 | 3/84 | 819/1771 | 2271 | 605/1880 | 29.8 | 64.0 | 64.0 | 202.4 |
| quinn/bbr | worse | held | 3 | applied64 | page-reset | window | client-page | 29 | 3/84 | 819/1771 | 2271 | 605/1880 | 29.8 | 64.0 | 64.0 | 202.4 |
| quinn/bbr | worse | held | 3 | applied64 | page-reset | idle | client-page | 29 | 3/84 | 1146/1737 | 2237 | 764/2088 | 7.1 | 48.0 | 64.0 | 179.8 |
| quinn/bbr | worse | held | 10 | none | page-reset | idle | client-page | 29 | 0/84 | —/— | — | 920/2158 | 196.6 | 308.6 | 332.3 | 259.9 |
| quinn/bbr | worse | held | 10 | applied64 | page-reset | idle | client-page | 29 | 4/84 | 0/2625 | 3125 | 603/1503 | 52.6 | 64.0 | 64.0 | 190.4 |
| quinn/bbr | worse | fling | 1 | none | page-reset | idle | client-page | 29 | 2/30 | 1100/1766 | 1600 | 640/1673 | 19.2 | 80.3 | 97.7 | 296.5 |
| quinn/bbr | worse | fling | 1 | applied64 | page-reset | idle | client-page | 29 | 2/30 | 1100/1262 | 1600 | 630/1980 | 0.0 | 32.0 | 64.0 | 192.5 |
| quinn/bbr | worse | fling | 3 | none | page-reset | unbounded | client-page | 29 | 2/30 | 369/2187 | 2687 | 1330/3211 | 22.7 | 550.4 | 576.8 | 500.0 |
| quinn/bbr | worse | fling | 3 | none | page-reset | window | client-page | 29 | 3/30 | 37/2187 | 2687 | 755/1942 | 52.3 | 128.9 | 158.4 | 188.2 |
| quinn/bbr | worse | fling | 3 | none | page-reset | idle | client-page | 29 | 2/30 | 419/2187 | 2687 | 770/1634 | 21.3 | 88.1 | 171.8 | 276.4 |
| quinn/bbr | worse | fling | 3 | applied64 | page-reset | unbounded | client-page | 29 | 3/30 | 525/1771 | 2271 | 717/1865 | 26.0 | 64.0 | 64.0 | 294.1 |
| quinn/bbr | worse | fling | 3 | applied64 | page-reset | window | client-page | 29 | 3/30 | 525/1771 | 2271 | 717/1865 | 26.0 | 64.0 | 64.0 | 294.1 |
| quinn/bbr | worse | fling | 3 | applied64 | page-reset | idle | client-page | 29 | 2/30 | 810/1737 | 2237 | 591/2088 | 28.4 | 48.0 | 64.0 | 184.7 |
| quinn/bbr | worse | fling | 10 | none | page-reset | idle | client-page | 29 | 0/30 | —/— | — | 920/2158 | 196.6 | 308.6 | 332.3 | 259.9 |
| quinn/bbr | worse | fling | 10 | applied64 | page-reset | idle | client-page | 29 | 2/30 | 465/2625 | 3125 | 573/1338 | 106.3 | 64.0 | 64.0 | 200.8 |
| quiche/bbr2 | capped | held | 1 | none | page-reset | idle | client-page | 29 | 38/84 | 66/161 | 175 | 26/107 | 30.6 | 16.0 | 119.7 | 500.0 |
| quiche/bbr2 | capped | held | 1 | applied64 | page-reset | idle | client-page | 29 | 36/84 | 66/243 | 175 | 26/76 | 37.4 | 16.0 | 64.0 | 500.0 |
| quiche/bbr2 | capped | held | 3 | none | page-reset | unbounded | client-page | 29 | 33/84 | 67/406 | 175 | 47/279 | 143.1 | 46.5 | 138.4 | 500.0 |
| quiche/bbr2 | capped | held | 3 | none | page-reset | window | client-page | 29 | 33/84 | 49/424 | 175 | 29/280 | 210.6 | 42.6 | 115.0 | 500.0 |
| quiche/bbr2 | capped | held | 3 | none | page-reset | idle | client-page | 29 | 79/84 | 0/72 | 175 | 26/108 | 108.8 | 16.0 | 98.3 | 500.0 |
| quiche/bbr2 | capped | held | 3 | applied64 | page-reset | unbounded | client-page | 29 | 50/84 | 4/253 | 175 | 26/65 | 190.4 | 37.6 | 52.4 | 500.0 |
| quiche/bbr2 | capped | held | 3 | applied64 | page-reset | window | client-page | 29 | 50/84 | 4/253 | 175 | 26/65 | 190.4 | 37.6 | 52.4 | 500.0 |
| quiche/bbr2 | capped | held | 3 | applied64 | page-reset | idle | client-page | 29 | 59/84 | 0/278 | 175 | 26/66 | 53.5 | 45.8 | 64.0 | 500.0 |
| quiche/bbr2 | capped | held | 10 | none | page-reset | idle | client-page | 29 | 49/84 | 0/402 | 175 | 60/280 | 158.3 | 45.4 | 137.1 | 500.0 |
| quiche/bbr2 | capped | held | 10 | applied64 | page-reset | idle | client-page | 29 | 66/84 | 0/325 | 175 | 26/77 | 81.2 | 34.6 | 64.0 | 500.0 |
| quiche/bbr2 | capped | fling | 1 | none | page-reset | idle | client-page | 29 | 12/30 | 56/107 | 175 | 26/119 | 42.2 | 16.0 | 97.7 | 500.0 |
| quiche/bbr2 | capped | fling | 1 | applied64 | page-reset | idle | client-page | 29 | 10/30 | 0/100 | 175 | 26/61 | 20.0 | 16.0 | 64.0 | 500.0 |
| quiche/bbr2 | capped | fling | 3 | none | page-reset | unbounded | client-page | 29 | 21/30 | 0/141 | 175 | 26/110 | 99.4 | 25.2 | 106.2 | 500.0 |
| quiche/bbr2 | capped | fling | 3 | none | page-reset | window | client-page | 29 | 21/30 | 0/142 | 175 | 26/81 | 99.4 | 42.6 | 105.6 | 500.0 |
| quiche/bbr2 | capped | fling | 3 | none | page-reset | idle | client-page | 29 | 21/30 | 0/142 | 175 | 26/104 | 99.4 | 16.0 | 105.6 | 500.0 |
| quiche/bbr2 | capped | fling | 3 | applied64 | page-reset | unbounded | client-page | 29 | 20/30 | 0/113 | 175 | 26/77 | 96.1 | 38.4 | 64.0 | 500.0 |
| quiche/bbr2 | capped | fling | 3 | applied64 | page-reset | window | client-page | 29 | 20/30 | 0/113 | 175 | 26/77 | 96.1 | 38.4 | 64.0 | 500.0 |
| quiche/bbr2 | capped | fling | 3 | applied64 | page-reset | idle | client-page | 29 | 21/30 | 0/84 | 175 | 26/71 | 99.4 | 45.6 | 64.0 | 500.0 |
| quiche/bbr2 | capped | fling | 10 | none | page-reset | idle | client-page | 29 | 30/30 | 0/0 | 175 | 26/119 | 439.9 | 16.0 | 103.7 | 500.0 |
| quiche/bbr2 | capped | fling | 10 | applied64 | page-reset | idle | client-page | 29 | 30/30 | 0/0 | 175 | 26/70 | 439.9 | 46.3 | 64.0 | 500.0 |
| quiche/bbr2 | phone | held | 1 | none | page-reset | idle | client-page | 29 | 5/84 | 635/1011 | 1159 | 240/660 | 3.5 | 16.0 | 97.7 | 430.4 |
| quiche/bbr2 | phone | held | 1 | applied64 | page-reset | idle | client-page | 29 | 5/84 | 659/1191 | 1159 | 224/652 | 24.6 | 16.0 | 64.0 | 355.5 |
| quiche/bbr2 | phone | held | 3 | none | page-reset | unbounded | client-page | 29 | 7/84 | 538/789 | 1289 | 652/2703 | 69.2 | 71.6 | 290.9 | 500.0 |
| quiche/bbr2 | phone | held | 3 | none | page-reset | window | client-page | 29 | 7/84 | 393/1153 | 1289 | 307/853 | 103.3 | 48.0 | 140.4 | 500.0 |
| quiche/bbr2 | phone | held | 3 | none | page-reset | idle | client-page | 29 | 11/84 | 189/789 | 1289 | 323/799 | 87.1 | 16.0 | 97.7 | 400.0 |
| quiche/bbr2 | phone | held | 3 | applied64 | page-reset | unbounded | client-page | 29 | 8/84 | 283/854 | 1209 | 303/1064 | 59.7 | 64.0 | 64.0 | 500.0 |
| quiche/bbr2 | phone | held | 3 | applied64 | page-reset | window | client-page | 29 | 4/84 | 185/856 | 1209 | 261/812 | 97.1 | 64.0 | 64.0 | 434.6 |
| quiche/bbr2 | phone | held | 3 | applied64 | page-reset | idle | client-page | 29 | 7/84 | 184/1211 | 1209 | 291/891 | 64.7 | 48.0 | 64.0 | 400.0 |
| quiche/bbr2 | phone | held | 10 | none | page-reset | idle | client-page | 29 | 11/84 | 289/789 | 1289 | 538/1961 | 173.1 | 59.9 | 236.3 | 300.0 |
| quiche/bbr2 | phone | held | 10 | applied64 | page-reset | idle | client-page | 29 | 9/84 | 283/854 | 1209 | 195/821 | 65.5 | 54.3 | 64.0 | 365.5 |
| quiche/bbr2 | phone | fling | 1 | none | page-reset | idle | client-page | 29 | 4/30 | 262/965 | 1159 | 359/1276 | 43.5 | 16.0 | 84.6 | 248.5 |
| quiche/bbr2 | phone | fling | 1 | applied64 | page-reset | idle | client-page | 29 | 4/30 | 156/1163 | 1159 | 201/677 | 43.3 | 16.0 | 64.0 | 477.2 |
| quiche/bbr2 | phone | fling | 3 | none | page-reset | unbounded | client-page | 29 | 6/30 | 165/789 | 1289 | 464/2771 | 103.8 | 76.2 | 270.0 | 500.0 |
| quiche/bbr2 | phone | fling | 3 | none | page-reset | window | client-page | 29 | 7/30 | 73/789 | 1289 | 280/928 | 74.6 | 76.5 | 157.7 | 500.0 |
| quiche/bbr2 | phone | fling | 3 | none | page-reset | idle | client-page | 29 | 7/30 | 159/789 | 1289 | 404/1004 | 44.2 | 32.0 | 107.7 | 500.0 |
| quiche/bbr2 | phone | fling | 3 | applied64 | page-reset | unbounded | client-page | 29 | 7/30 | 387/709 | 1209 | 316/762 | 97.8 | 64.0 | 64.0 | 500.0 |
| quiche/bbr2 | phone | fling | 3 | applied64 | page-reset | window | client-page | 29 | 6/30 | 45/851 | 1209 | 255/821 | 79.0 | 64.0 | 64.0 | 500.0 |
| quiche/bbr2 | phone | fling | 3 | applied64 | page-reset | idle | client-page | 29 | 6/30 | 14/857 | 1209 | 266/762 | 101.9 | 47.4 | 64.0 | 356.8 |
| quiche/bbr2 | phone | fling | 10 | none | page-reset | idle | client-page | 29 | 8/30 | 0/789 | 1289 | 379/1028 | 269.3 | 36.3 | 203.6 | 410.5 |
| quiche/bbr2 | phone | fling | 10 | applied64 | page-reset | idle | client-page | 29 | 6/30 | 456/709 | 1209 | 290/978 | 122.5 | 64.0 | 64.0 | 334.5 |
| quiche/bbr2 | worse | held | 1 | none | page-reset | idle | client-page | 29 | 1/84 | 2887/2887 | 3387 | 764/1786 | 11.6 | 22.3 | 39.8 | 71.1 |
| quiche/bbr2 | worse | held | 1 | applied64 | page-reset | idle | client-page | 29 | 1/84 | 3412/3412 | 3912 | 611/1905 | 0.0 | 16.0 | 64.0 | 117.5 |
| quiche/bbr2 | worse | held | 3 | none | page-reset | unbounded | client-page | 29 | 1/84 | 3247/3247 | 3747 | 3122/5459 | 26.7 | 19.8 | 71.2 | 7.5 |
| quiche/bbr2 | worse | held | 3 | none | page-reset | window | client-page | 29 | 1/84 | 3247/3247 | 3747 | 2147/7973 | 26.7 | 20.4 | 63.5 | 77.7 |
| quiche/bbr2 | worse | held | 3 | none | page-reset | idle | client-page | 29 | 0/84 | —/— | 6184 | 2114/5349 | 38.3 | 19.7 | 58.8 | 46.1 |
| quiche/bbr2 | worse | held | 3 | applied64 | page-reset | unbounded | client-page | 29 | 0/84 | —/— | 4130 | 623/1355 | 63.1 | 62.1 | 62.9 | 264.8 |
| quiche/bbr2 | worse | held | 3 | applied64 | page-reset | window | client-page | 29 | 0/84 | —/— | — | 1505/3874 | 63.0 | 19.7 | 64.0 | 31.6 |
| quiche/bbr2 | worse | held | 3 | applied64 | page-reset | idle | client-page | 29 | 0/84 | —/— | 4325 | 644/2229 | 70.8 | 20.4 | 64.0 | 197.1 |
| quiche/bbr2 | worse | held | 10 | none | page-reset | idle | client-page | 29 | 0/84 | —/— | — | 2123/3683 | 49.4 | 19.8 | 63.3 | 28.8 |
| quiche/bbr2 | worse | held | 10 | applied64 | page-reset | idle | client-page | 29 | 1/84 | 3290/3290 | 3790 | 1598/3827 | 65.4 | 19.7 | 46.4 | 10.4 |
| quiche/bbr2 | worse | fling | 1 | none | page-reset | idle | client-page | 29 | 1/30 | 2887/2887 | 3387 | 764/1786 | 11.6 | 22.3 | 39.8 | 71.1 |
| quiche/bbr2 | worse | fling | 1 | applied64 | page-reset | idle | client-page | 29 | 1/30 | 3412/3412 | 3912 | 603/1905 | 0.0 | 16.0 | 64.0 | 118.7 |
| quiche/bbr2 | worse | fling | 3 | none | page-reset | unbounded | client-page | 29 | 1/30 | 3247/3247 | 3747 | 3122/5459 | 26.7 | 19.8 | 71.2 | 7.5 |
| quiche/bbr2 | worse | fling | 3 | none | page-reset | window | client-page | 29 | 1/30 | 3247/3247 | 3747 | 2680/3980 | 26.7 | 19.8 | 59.9 | 28.5 |
| quiche/bbr2 | worse | fling | 3 | none | page-reset | idle | client-page | 29 | 1/30 | 3355/3355 | 3855 | 2696/5757 | 22.4 | 19.7 | 58.6 | 46.3 |
| quiche/bbr2 | worse | fling | 3 | applied64 | page-reset | unbounded | client-page | 29 | 0/30 | —/— | 7619 | 1648/3802 | 88.0 | 19.7 | 57.0 | 14.3 |
| quiche/bbr2 | worse | fling | 3 | applied64 | page-reset | window | client-page | 29 | 0/30 | —/— | — | 1491/5709 | 63.0 | 19.7 | 64.0 | 27.7 |
| quiche/bbr2 | worse | fling | 3 | applied64 | page-reset | idle | client-page | 29 | 0/30 | —/— | 4130 | 612/1504 | 53.4 | 19.7 | 64.0 | 247.4 |
| quiche/bbr2 | worse | fling | 10 | none | page-reset | idle | client-page | 29 | 0/30 | —/— | — | 2233/5192 | 49.4 | 19.8 | 63.2 | 45.2 |
| quiche/bbr2 | worse | fling | 10 | applied64 | page-reset | idle | client-page | 29 | 1/30 | 3290/3290 | 3790 | 1948/3792 | 68.1 | 19.7 | 46.4 | 9.4 |

## Cold Home with and without a return to the tail

| Engine/CC | Link | Gesture | K | Budget | Layout | Background | Wire unit | Seed | Home ready | Alive live p50/p99 | First 4 s live p99 | Reached device kB | Unused kB | Waiting KiB | Debt KiB |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quinn/cubic | capped | home-end | 1 | none | page-reset | idle | client-page | 29 | — | 26/272 | 322 | 1916.1 | 1916.1 | 360.2 | 429.6 |
| quinn/cubic | capped | home-end | 1 | none | ordered-drain | idle | client-page | 29 | — | 26/316 | 331 | 2275.7 | 2275.7 | 365.9 | 429.6 |
| quinn/cubic | capped | home-end | 1 | applied64 | page-reset | idle | client-page | 29 | — | 26/67 | 69 | 1360.8 | 1360.8 | 52.9 | 64.0 |
| quinn/cubic | capped | home-end | 1 | applied64 | ordered-drain | idle | client-page | 29 | — | 26/68 | 69 | 1538.5 | 1538.5 | 52.9 | 64.0 |
| quinn/cubic | capped | home-end | 3 | none | page-reset | idle | client-page | 29 | — | 26/425 | 426 | 2449.1 | 2449.1 | 1061.8 | 1108.5 |
| quinn/cubic | capped | home-end | 3 | none | ordered-drain | idle | client-page | 29 | — | 26/579 | 604 | 2275.7 | 2275.7 | 1042.6 | 1118.4 |
| quinn/cubic | capped | home-end | 3 | applied64 | page-reset | idle | client-page | 29 | — | 26/56 | 68 | 1410.0 | 1410.0 | 52.9 | 64.0 |
| quinn/cubic | capped | home-end | 3 | applied64 | ordered-drain | idle | client-page | 29 | — | 26/53 | 68 | 1538.5 | 1538.5 | 52.9 | 64.0 |
| quinn/cubic | capped | home-end | 10 | none | page-reset | idle | client-page | 29 | — | 26/762 | 787 | 2431.3 | 2431.3 | 3688.8 | 3698.6 |
| quinn/cubic | capped | home-end | 10 | none | ordered-drain | idle | client-page | 29 | — | 49/762 | 787 | 3788.6 | 3788.6 | 3498.4 | 3577.3 |
| quinn/cubic | capped | home-end | 10 | applied64 | page-reset | idle | client-page | 29 | — | 26/53 | 67 | 1410.0 | 1410.0 | 64.0 | 64.0 |
| quinn/cubic | capped | home-end | 10 | applied64 | ordered-drain | idle | client-page | 29 | — | 26/53 | 68 | 1538.5 | 1538.5 | 52.9 | 64.0 |
| quinn/cubic | capped | home-stay | 1 | none | page-reset | idle | client-page | 29 | 4372 | 56/336 | 360 | 3788.6 | 0.0 | 365.9 | 438.7 |
| quinn/cubic | capped | home-stay | 1 | none | page-reset | off | client-page | 29 | 4372 | 61/336 | 360 | 3788.6 | 0.0 | 365.9 | 438.7 |
| quinn/cubic | capped | home-stay | 1 | none | ordered-drain | idle | client-page | 29 | 4372 | 56/336 | 360 | 3788.6 | 0.0 | 365.9 | 438.7 |
| quinn/cubic | capped | home-stay | 1 | none | ordered-drain | off | client-page | 29 | 4372 | 59/336 | 360 | 3788.6 | 0.0 | 365.9 | 438.7 |
| quinn/cubic | capped | home-stay | 1 | applied64 | page-reset | idle | client-page | 29 | 6126 | 26/69 | 69 | 3788.6 | 0.0 | 52.9 | 64.0 |
| quinn/cubic | capped | home-stay | 1 | applied64 | page-reset | off | client-page | 29 | 6126 | 26/69 | 69 | 3788.6 | 0.0 | 52.9 | 64.0 |
| quinn/cubic | capped | home-stay | 1 | applied64 | ordered-drain | idle | client-page | 29 | 6126 | 26/69 | 69 | 3788.6 | 0.0 | 52.9 | 64.0 |
| quinn/cubic | capped | home-stay | 1 | applied64 | ordered-drain | off | client-page | 29 | 6126 | 26/69 | 69 | 3788.6 | 0.0 | 52.9 | 64.0 |
| quinn/cubic | capped | home-stay | 3 | none | page-reset | idle | client-page | 29 | 3931 | 106/426 | 427 | 3788.6 | 0.0 | 1061.8 | 1148.5 |
| quinn/cubic | capped | home-stay | 3 | none | page-reset | off | client-page | 29 | 3931 | 207/426 | 427 | 3788.6 | 0.0 | 1061.8 | 1148.5 |
| quinn/cubic | capped | home-stay | 3 | none | ordered-drain | idle | client-page | 29 | 3922 | 148/581 | 604 | 3788.6 | 0.0 | 1042.6 | 1146.5 |
| quinn/cubic | capped | home-stay | 3 | none | ordered-drain | off | client-page | 29 | 3922 | 256/581 | 604 | 3788.6 | 0.0 | 1042.6 | 1146.5 |
| quinn/cubic | capped | home-stay | 3 | applied64 | page-reset | idle | client-page | 29 | 5871 | 26/54 | 44 | 3788.6 | 0.0 | 52.9 | 64.0 |
| quinn/cubic | capped | home-stay | 3 | applied64 | page-reset | off | client-page | 29 | 5871 | 26/42 | 44 | 3788.6 | 0.0 | 52.9 | 64.0 |
| quinn/cubic | capped | home-stay | 3 | applied64 | ordered-drain | idle | client-page | 29 | 5871 | 26/53 | 44 | 3788.6 | 0.0 | 52.9 | 64.0 |
| quinn/cubic | capped | home-stay | 3 | applied64 | ordered-drain | off | client-page | 29 | 5871 | 26/42 | 44 | 3788.6 | 0.0 | 52.9 | 64.0 |
| quinn/cubic | capped | home-stay | 10 | none | page-reset | idle | client-page | 29 | 3920 | 196/773 | 787 | 3788.6 | 0.0 | 3688.8 | 3698.6 |
| quinn/cubic | capped | home-stay | 10 | none | page-reset | off | client-page | 29 | 3920 | 295/773 | 787 | 3788.6 | 0.0 | 3688.8 | 3698.6 |
| quinn/cubic | capped | home-stay | 10 | none | ordered-drain | idle | client-page | 29 | 3921 | 197/773 | 787 | 3788.6 | 0.0 | 3498.4 | 3577.3 |
| quinn/cubic | capped | home-stay | 10 | none | ordered-drain | off | client-page | 29 | 3921 | 296/773 | 787 | 3788.6 | 0.0 | 3498.4 | 3577.3 |
| quinn/cubic | capped | home-stay | 10 | applied64 | page-reset | idle | client-page | 29 | 5871 | 26/53 | 44 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/cubic | capped | home-stay | 10 | applied64 | page-reset | off | client-page | 29 | 5871 | 26/42 | 44 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/cubic | capped | home-stay | 10 | applied64 | ordered-drain | idle | client-page | 29 | 5871 | 26/53 | 44 | 3788.6 | 0.0 | 52.9 | 64.0 |
| quinn/cubic | capped | home-stay | 10 | applied64 | ordered-drain | off | client-page | 29 | 5871 | 26/42 | 44 | 3788.6 | 0.0 | 52.9 | 64.0 |
| quinn/cubic | phone | home-end | 1 | none | page-reset | idle | client-page | 29 | — | 194/671 | 621 | 178.3 | 178.3 | 322.4 | 332.2 |
| quinn/cubic | phone | home-end | 1 | none | ordered-drain | idle | client-page | 29 | — | 208/670 | 621 | 340.1 | 340.1 | 322.4 | 332.2 |
| quinn/cubic | phone | home-end | 1 | applied64 | page-reset | idle | client-page | 29 | — | 196/649 | 649 | 165.5 | 165.5 | 64.0 | 64.0 |
| quinn/cubic | phone | home-end | 1 | applied64 | ordered-drain | idle | client-page | 29 | — | 213/662 | 704 | 340.1 | 340.1 | 54.3 | 64.0 |
| quinn/cubic | phone | home-end | 3 | none | page-reset | idle | client-page | 29 | — | 194/671 | 621 | 194.6 | 194.6 | 1063.2 | 1072.9 |
| quinn/cubic | phone | home-end | 3 | none | ordered-drain | idle | client-page | 29 | — | 208/670 | 621 | 440.1 | 440.1 | 1063.2 | 1072.9 |
| quinn/cubic | phone | home-end | 3 | applied64 | page-reset | idle | client-page | 29 | — | 207/690 | 740 | 188.0 | 188.0 | 64.0 | 64.0 |
| quinn/cubic | phone | home-end | 3 | applied64 | ordered-drain | idle | client-page | 29 | — | 213/662 | 704 | 340.1 | 340.1 | 54.3 | 64.0 |
| quinn/cubic | phone | home-end | 10 | none | page-reset | idle | client-page | 29 | — | 197/658 | 621 | 201.5 | 201.5 | 3690.2 | 3700.0 |
| quinn/cubic | phone | home-end | 10 | none | ordered-drain | idle | client-page | 29 | — | 208/670 | 621 | 440.1 | 440.1 | 3689.6 | 3690.2 |
| quinn/cubic | phone | home-end | 10 | applied64 | page-reset | idle | client-page | 29 | — | 207/858 | 908 | 168.9 | 168.9 | 64.0 | 64.0 |
| quinn/cubic | phone | home-end | 10 | applied64 | ordered-drain | idle | client-page | 29 | — | 213/662 | 704 | 340.1 | 340.1 | 54.3 | 64.0 |
| quinn/cubic | phone | home-stay | 1 | none | page-reset | idle | client-page | 29 | 90810 | 222/1203 | 600 | 3788.6 | 0.0 | 433.1 | 440.0 |
| quinn/cubic | phone | home-stay | 1 | none | page-reset | off | client-page | 29 | 90810 | 222/1234 | 600 | 3788.6 | 0.0 | 433.1 | 440.0 |
| quinn/cubic | phone | home-stay | 1 | none | ordered-drain | idle | client-page | 29 | 91846 | 219/2095 | 600 | 3788.6 | 0.0 | 434.5 | 440.0 |
| quinn/cubic | phone | home-stay | 1 | none | ordered-drain | off | client-page | 29 | 91846 | 215/2195 | 600 | 3788.6 | 0.0 | 434.5 | 440.0 |
| quinn/cubic | phone | home-stay | 1 | applied64 | page-reset | idle | client-page | 29 | 92138 | 221/983 | 704 | 3788.6 | 0.0 | 61.8 | 64.0 |
| quinn/cubic | phone | home-stay | 1 | applied64 | page-reset | off | client-page | 29 | 94928 | 221/2232 | 704 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/cubic | phone | home-stay | 1 | applied64 | ordered-drain | idle | client-page | 29 | 97111 | 232/2627 | 704 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/cubic | phone | home-stay | 1 | applied64 | ordered-drain | off | client-page | 29 | 97409 | 232/2666 | 704 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/cubic | phone | home-stay | 3 | none | page-reset | idle | client-page | 29 | 89403 | 223/1541 | 600 | 3788.6 | 0.0 | 1063.2 | 1072.9 |
| quinn/cubic | phone | home-stay | 3 | none | page-reset | off | client-page | 29 | 89403 | 223/1356 | 600 | 3788.6 | 0.0 | 1063.2 | 1072.9 |
| quinn/cubic | phone | home-stay | 3 | none | ordered-drain | idle | client-page | 29 | 91521 | 219/2550 | 600 | 3788.6 | 0.0 | 1185.9 | 1197.1 |
| quinn/cubic | phone | home-stay | 3 | none | ordered-drain | off | client-page | 29 | 91521 | 221/2593 | 600 | 3788.6 | 0.0 | 1185.9 | 1197.1 |
| quinn/cubic | phone | home-stay | 3 | applied64 | page-reset | idle | client-page | 29 | 92957 | 232/2527 | 740 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/cubic | phone | home-stay | 3 | applied64 | page-reset | off | client-page | 29 | 92957 | 239/2595 | 740 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/cubic | phone | home-stay | 3 | applied64 | ordered-drain | idle | client-page | 29 | 93003 | 232/2551 | 704 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/cubic | phone | home-stay | 3 | applied64 | ordered-drain | off | client-page | 29 | 93003 | 232/2601 | 704 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/cubic | phone | home-stay | 10 | none | page-reset | idle | client-page | 29 | — | 608/45737 | 600 | 2343.4 | 2343.4 | 3690.2 | 3700.0 |
| quinn/cubic | phone | home-stay | 10 | none | page-reset | off | client-page | 29 | — | 608/45737 | 600 | 2343.4 | 2343.4 | 3690.2 | 3700.0 |
| quinn/cubic | phone | home-stay | 10 | none | ordered-drain | idle | client-page | 29 | — | 608/45737 | 600 | 2343.6 | 2343.6 | 3689.6 | 3690.2 |
| quinn/cubic | phone | home-stay | 10 | none | ordered-drain | off | client-page | 29 | — | 608/45737 | 600 | 2343.6 | 2343.6 | 3689.6 | 3690.2 |
| quinn/cubic | phone | home-stay | 10 | applied64 | page-reset | idle | client-page | 29 | 90666 | 217/1031 | 602 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/cubic | phone | home-stay | 10 | applied64 | page-reset | off | client-page | 29 | 90666 | 219/1056 | 602 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/cubic | phone | home-stay | 10 | applied64 | ordered-drain | idle | client-page | 29 | 92616 | 220/2548 | 704 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/cubic | phone | home-stay | 10 | applied64 | ordered-drain | off | client-page | 29 | 92616 | 221/2616 | 704 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/cubic | worse | home-end | 1 | none | page-reset | idle | client-page | 29 | — | 525/23501 | 1025 | 23.8 | 23.8 | 323.8 | 332.2 |
| quinn/cubic | worse | home-end | 1 | none | ordered-drain | idle | client-page | 29 | — | 525/23501 | 1025 | 98.0 | 98.0 | 323.8 | 332.2 |
| quinn/cubic | worse | home-end | 1 | applied64 | page-reset | idle | client-page | 29 | — | 441/3115 | 1023 | 23.8 | 23.8 | 64.0 | 64.0 |
| quinn/cubic | worse | home-end | 1 | applied64 | ordered-drain | idle | client-page | 29 | — | 446/2752 | 1023 | 104.8 | 104.8 | 64.0 | 64.0 |
| quinn/cubic | worse | home-end | 3 | none | page-reset | idle | client-page | 29 | — | 525/23501 | 1025 | 23.8 | 23.8 | 1064.6 | 1072.9 |
| quinn/cubic | worse | home-end | 3 | none | ordered-drain | idle | client-page | 29 | — | 525/23501 | 1025 | 98.0 | 98.0 | 1064.6 | 1072.9 |
| quinn/cubic | worse | home-end | 3 | applied64 | page-reset | idle | client-page | 29 | — | 441/3115 | 1023 | 23.8 | 23.8 | 64.0 | 64.0 |
| quinn/cubic | worse | home-end | 3 | applied64 | ordered-drain | idle | client-page | 29 | — | 446/2752 | 1023 | 104.8 | 104.8 | 64.0 | 64.0 |
| quinn/cubic | worse | home-end | 10 | none | page-reset | idle | client-page | 29 | — | 524/23508 | 1025 | 23.7 | 23.7 | 3691.6 | 3700.0 |
| quinn/cubic | worse | home-end | 10 | none | ordered-drain | idle | client-page | 29 | — | 525/23501 | 1025 | 98.0 | 98.0 | 3690.6 | 3700.0 |
| quinn/cubic | worse | home-end | 10 | applied64 | page-reset | idle | client-page | 29 | — | 441/3115 | 1023 | 23.8 | 23.8 | 64.0 | 64.0 |
| quinn/cubic | worse | home-end | 10 | applied64 | ordered-drain | idle | client-page | 29 | — | 446/2752 | 1023 | 104.8 | 104.8 | 64.0 | 64.0 |
| quinn/cubic | worse | home-stay | 1 | none | page-reset | idle | client-page | 29 | — | 1197/28459 | 1025 | 842.1 | 842.1 | 485.6 | 504.9 |
| quinn/cubic | worse | home-stay | 1 | none | page-reset | off | client-page | 29 | — | 1186/28459 | 1025 | 895.5 | 895.5 | 402.0 | 410.0 |
| quinn/cubic | worse | home-stay | 1 | none | ordered-drain | idle | client-page | 29 | — | 1197/28459 | 1025 | 842.1 | 842.1 | 485.6 | 504.9 |
| quinn/cubic | worse | home-stay | 1 | none | ordered-drain | off | client-page | 29 | — | 1155/28459 | 1025 | 895.6 | 895.6 | 402.0 | 410.0 |
| quinn/cubic | worse | home-stay | 1 | applied64 | page-reset | idle | client-page | 29 | — | 537/6720 | 1023 | 1275.0 | 1275.0 | 63.9 | 64.0 |
| quinn/cubic | worse | home-stay | 1 | applied64 | page-reset | off | client-page | 29 | — | 512/3287 | 1023 | 1334.6 | 1334.6 | 64.0 | 64.0 |
| quinn/cubic | worse | home-stay | 1 | applied64 | ordered-drain | idle | client-page | 29 | — | 587/13416 | 1023 | 1136.8 | 1136.8 | 63.9 | 64.0 |
| quinn/cubic | worse | home-stay | 1 | applied64 | ordered-drain | off | client-page | 29 | — | 512/3287 | 1023 | 1334.5 | 1334.5 | 64.0 | 64.0 |
| quinn/cubic | worse | home-stay | 3 | none | page-reset | idle | client-page | 29 | — | 2337/28609† | 1025 | 797.5 | 797.5 | 1064.6 | 1072.9 |
| quinn/cubic | worse | home-stay | 3 | none | page-reset | off | client-page | 29 | — | 2337/28609† | 1025 | 797.5 | 797.5 | 1064.6 | 1072.9 |
| quinn/cubic | worse | home-stay | 3 | none | ordered-drain | idle | client-page | 29 | — | 1049/28459 | 1025 | 978.6 | 978.6 | 1069.5 | 1076.3 |
| quinn/cubic | worse | home-stay | 3 | none | ordered-drain | off | client-page | 29 | — | 1049/28459 | 1025 | 978.6 | 978.6 | 1069.5 | 1076.3 |
| quinn/cubic | worse | home-stay | 3 | applied64 | page-reset | idle | client-page | 29 | — | 537/3840 | 1023 | 1319.1 | 1319.1 | 64.0 | 64.0 |
| quinn/cubic | worse | home-stay | 3 | applied64 | page-reset | off | client-page | 29 | — | 537/3840 | 1023 | 1319.1 | 1319.1 | 64.0 | 64.0 |
| quinn/cubic | worse | home-stay | 3 | applied64 | ordered-drain | idle | client-page | 29 | — | 569/8792 | 1023 | 1149.9 | 1149.9 | 64.0 | 64.0 |
| quinn/cubic | worse | home-stay | 3 | applied64 | ordered-drain | off | client-page | 29 | — | 569/8792 | 1023 | 1149.9 | 1149.9 | 64.0 | 64.0 |
| quinn/cubic | worse | home-stay | 10 | none | page-reset | idle | client-page | 29 | — | 2337/28609† | 1025 | 797.6 | 797.6 | 3691.6 | 3700.0 |
| quinn/cubic | worse | home-stay | 10 | none | page-reset | off | client-page | 29 | — | 2337/28609† | 1025 | 797.6 | 797.6 | 3691.6 | 3700.0 |
| quinn/cubic | worse | home-stay | 10 | none | ordered-drain | idle | client-page | 29 | — | 2337/28609† | 1025 | 797.6 | 797.6 | 3690.6 | 3700.0 |
| quinn/cubic | worse | home-stay | 10 | none | ordered-drain | off | client-page | 29 | — | 2337/28609† | 1025 | 797.6 | 797.6 | 3690.6 | 3700.0 |
| quinn/cubic | worse | home-stay | 10 | applied64 | page-reset | idle | client-page | 29 | — | 569/11890 | 1023 | 1203.4 | 1203.4 | 64.0 | 64.0 |
| quinn/cubic | worse | home-stay | 10 | applied64 | page-reset | off | client-page | 29 | — | 569/11890 | 1023 | 1203.4 | 1203.4 | 64.0 | 64.0 |
| quinn/cubic | worse | home-stay | 10 | applied64 | ordered-drain | idle | client-page | 29 | — | 503/2679† | 1023 | 1156.8 | 1156.8 | 63.9 | 64.0 |
| quinn/cubic | worse | home-stay | 10 | applied64 | ordered-drain | off | client-page | 29 | — | 503/2679† | 1023 | 1156.8 | 1156.8 | 63.9 | 64.0 |
| quinn/cubic | phone | home-stay | 3 | none | page-reset | off | client-page | 83 | 97780 | 222/3442 | 547 | 3788.6 | 0.0 | 1063.2 | 1072.9 |
| quinn/cubic | phone | home-stay | 3 | applied64 | page-reset | off | client-page | 83 | 98404 | 234/4972 | 691 | 3788.6 | 0.0 | 63.1 | 64.0 |
| quinn/cubic | phone | home-stay | 3 | none | page-reset | off | client-page | 181 | 102994 | 232/1083 | 510 | 3788.6 | 0.0 | 1063.2 | 1072.9 |
| quinn/cubic | phone | home-stay | 3 | applied64 | page-reset | off | client-page | 181 | 106320 | 242/1081 | 542 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/cubic | worse | home-stay | 3 | none | page-reset | off | client-page | 83 | — | 5080/33534 | 1142 | 733.9 | 733.9 | 1065.0 | 1072.9 |
| quinn/cubic | worse | home-stay | 3 | applied64 | page-reset | off | client-page | 83 | — | 563/5404 | 1602 | 1368.2 | 1368.2 | 64.0 | 64.0 |
| quinn/cubic | worse | home-stay | 3 | none | page-reset | off | client-page | 181 | — | 720/14794 | 3119 | 1283.1 | 1283.1 | 1065.0 | 1072.9 |
| quinn/cubic | worse | home-stay | 3 | applied64 | page-reset | off | client-page | 181 | — | 634/7966 | 3134 | 1276.5 | 1276.5 | 64.0 | 64.0 |
| quinn/cubic | capped | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 5746 | 27/74 | 77 | 3788.6 | 0.0 | 112.0 | 112.0 |
| quinn/cubic | capped | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 4432 | 124/198 | 202 | 3788.6 | 0.0 | 224.1 | 224.1 |
| quinn/cubic | capped | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 5473 | 27/67 | 46 | 3788.6 | 0.0 | 75.5 | 97.7 |
| quinn/cubic | capped | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 3984 | 83/136 | 136 | 3788.6 | 0.0 | 160.1 | 160.1 |
| quinn/cubic | phone | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 100794 | 219/2522 | 665 | 3788.6 | 0.0 | 112.0 | 112.0 |
| quinn/cubic | phone | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 94796 | 237/5158 | 586 | 3788.6 | 0.0 | 224.1 | 224.1 |
| quinn/cubic | phone | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 101212 | 218/2460 | 552 | 3788.6 | 0.0 | 120.8 | 137.4 |
| quinn/cubic | phone | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 96876 | 232/5662 | 870 | 3788.6 | 0.0 | 160.1 | 160.1 |
| quinn/cubic | worse | home-stay | 3 | none | page-reset | window | chunk16 | 29 | — | 512/2704† | 1025 | 997.7 | 997.7 | 112.0 | 112.0 |
| quinn/cubic | worse | home-stay | 10 | none | page-reset | window | chunk16 | 29 | — | 1162/28459 | 1025 | 917.0 | 917.0 | 224.1 | 224.1 |
| quinn/cubic | worse | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | — | 593/8212 | 1025 | 1087.5 | 1087.5 | 112.7 | 122.0 |
| quinn/cubic | worse | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | — | 1162/28459 | 1025 | 917.0 | 917.0 | 160.1 | 160.1 |
| quiche/cubic | capped | home-end | 1 | none | page-reset | idle | client-page | 29 | — | 26/317 | 339 | 1845.8 | 1845.8 | 16.0 | 349.5 |
| quiche/cubic | capped | home-end | 1 | none | ordered-drain | idle | client-page | 29 | — | 26/317 | 339 | 1845.8 | 1845.8 | 16.0 | 349.5 |
| quiche/cubic | capped | home-end | 1 | applied64 | page-reset | idle | client-page | 29 | — | 26/68 | 70 | 1360.8 | 1360.8 | 16.0 | 64.0 |
| quiche/cubic | capped | home-end | 1 | applied64 | ordered-drain | idle | client-page | 29 | — | 26/69 | 70 | 1538.5 | 1538.5 | 16.0 | 64.0 |
| quiche/cubic | capped | home-end | 3 | none | page-reset | idle | client-page | 29 | — | 26/722 | 772 | 2246.2 | 2246.2 | 229.6 | 983.4 |
| quiche/cubic | capped | home-end | 3 | none | ordered-drain | idle | client-page | 29 | — | 26/425 | 425 | 2726.3 | 2726.3 | 254.9 | 1011.6 |
| quiche/cubic | capped | home-end | 3 | applied64 | page-reset | idle | client-page | 29 | — | 26/55 | 69 | 1410.6 | 1410.6 | 41.5 | 64.0 |
| quiche/cubic | capped | home-end | 3 | applied64 | ordered-drain | idle | client-page | 29 | — | 26/55 | 69 | 1538.5 | 1538.5 | 16.0 | 64.0 |
| quiche/cubic | capped | home-end | 10 | none | page-reset | idle | client-page | 29 | — | 26/425 | 426 | 2220.4 | 2220.4 | 228.6 | 982.8 |
| quiche/cubic | capped | home-end | 10 | none | ordered-drain | idle | client-page | 29 | — | 26/425 | 426 | 2726.3 | 2726.3 | 255.0 | 1011.6 |
| quiche/cubic | capped | home-end | 10 | applied64 | page-reset | idle | client-page | 29 | — | 26/54 | 68 | 1410.6 | 1410.6 | 41.5 | 64.0 |
| quiche/cubic | capped | home-end | 10 | applied64 | ordered-drain | idle | client-page | 29 | — | 26/55 | 69 | 1538.5 | 1538.5 | 16.0 | 64.0 |
| quiche/cubic | capped | home-stay | 1 | none | page-reset | idle | client-page | 29 | 4461 | 67/398 | 399 | 3788.6 | 0.0 | 16.0 | 423.6 |
| quiche/cubic | capped | home-stay | 1 | none | page-reset | off | client-page | 29 | 4461 | 72/398 | 399 | 3788.6 | 0.0 | 16.0 | 423.6 |
| quiche/cubic | capped | home-stay | 1 | none | ordered-drain | idle | client-page | 29 | 4461 | 67/398 | 399 | 3788.6 | 0.0 | 16.0 | 423.5 |
| quiche/cubic | capped | home-stay | 1 | none | ordered-drain | off | client-page | 29 | 4461 | 72/398 | 399 | 3788.6 | 0.0 | 16.0 | 423.5 |
| quiche/cubic | capped | home-stay | 1 | applied64 | page-reset | idle | client-page | 29 | 6126 | 26/69 | 70 | 3788.6 | 0.0 | 16.0 | 64.0 |
| quiche/cubic | capped | home-stay | 1 | applied64 | page-reset | off | client-page | 29 | 6126 | 26/69 | 70 | 3788.6 | 0.0 | 16.0 | 64.0 |
| quiche/cubic | capped | home-stay | 1 | applied64 | ordered-drain | idle | client-page | 29 | 6126 | 26/69 | 70 | 3788.6 | 0.0 | 16.0 | 64.0 |
| quiche/cubic | capped | home-stay | 1 | applied64 | ordered-drain | off | client-page | 29 | 6126 | 26/69 | 70 | 3788.6 | 0.0 | 16.0 | 64.0 |
| quiche/cubic | capped | home-stay | 3 | none | page-reset | idle | client-page | 29 | 4050 | 194/747 | 772 | 3788.6 | 0.0 | 257.9 | 1038.5 |
| quiche/cubic | capped | home-stay | 3 | none | page-reset | off | client-page | 29 | 4051 | 269/747 | 772 | 3788.6 | 0.0 | 257.6 | 1039.1 |
| quiche/cubic | capped | home-stay | 3 | none | ordered-drain | idle | client-page | 29 | 4052 | 197/425 | 425 | 3788.6 | 0.0 | 254.9 | 1011.6 |
| quiche/cubic | capped | home-stay | 3 | none | ordered-drain | off | client-page | 29 | 4052 | 271/425 | 425 | 3788.6 | 0.0 | 254.9 | 1011.6 |
| quiche/cubic | capped | home-stay | 3 | applied64 | page-reset | idle | client-page | 29 | 5870 | 26/55 | 45 | 3788.6 | 0.0 | 41.5 | 64.0 |
| quiche/cubic | capped | home-stay | 3 | applied64 | page-reset | off | client-page | 29 | 5870 | 26/45 | 45 | 3788.6 | 0.0 | 41.5 | 41.5 |
| quiche/cubic | capped | home-stay | 3 | applied64 | ordered-drain | idle | client-page | 29 | 5870 | 26/55 | 45 | 3788.6 | 0.0 | 16.0 | 64.0 |
| quiche/cubic | capped | home-stay | 3 | applied64 | ordered-drain | off | client-page | 29 | 5870 | 26/45 | 45 | 3788.6 | 0.0 | 16.0 | 41.5 |
| quiche/cubic | capped | home-stay | 10 | none | page-reset | idle | client-page | 29 | 4054 | 197/748 | 773 | 3788.6 | 0.0 | 299.1 | 1043.0 |
| quiche/cubic | capped | home-stay | 10 | none | page-reset | off | client-page | 29 | 4055 | 272/748 | 773 | 3788.6 | 0.0 | 299.1 | 1043.0 |
| quiche/cubic | capped | home-stay | 10 | none | ordered-drain | idle | client-page | 29 | 4053 | 197/426 | 426 | 3788.6 | 0.0 | 295.6 | 1011.6 |
| quiche/cubic | capped | home-stay | 10 | none | ordered-drain | off | client-page | 29 | 4053 | 272/426 | 426 | 3788.6 | 0.0 | 295.5 | 1011.6 |
| quiche/cubic | capped | home-stay | 10 | applied64 | page-reset | idle | client-page | 29 | 5870 | 26/55 | 45 | 3788.6 | 0.0 | 41.5 | 64.0 |
| quiche/cubic | capped | home-stay | 10 | applied64 | page-reset | off | client-page | 29 | 5870 | 26/45 | 45 | 3788.6 | 0.0 | 41.5 | 41.5 |
| quiche/cubic | capped | home-stay | 10 | applied64 | ordered-drain | idle | client-page | 29 | 5870 | 26/55 | 45 | 3788.6 | 0.0 | 16.0 | 64.0 |
| quiche/cubic | capped | home-stay | 10 | applied64 | ordered-drain | off | client-page | 29 | 5870 | 26/45 | 45 | 3788.6 | 0.0 | 16.0 | 41.5 |
| quiche/cubic | phone | home-end | 1 | none | page-reset | idle | client-page | 29 | — | 211/568 | 608 | 105.3 | 105.3 | 22.0 | 53.4 |
| quiche/cubic | phone | home-end | 1 | none | ordered-drain | idle | client-page | 29 | — | 250/633 | 608 | 245.3 | 245.3 | 50.4 | 57.8 |
| quiche/cubic | phone | home-end | 1 | applied64 | page-reset | idle | client-page | 29 | — | 246/750 | 750 | 103.2 | 103.2 | 21.7 | 53.0 |
| quiche/cubic | phone | home-end | 1 | applied64 | ordered-drain | idle | client-page | 29 | — | 212/563 | 588 | 237.8 | 237.8 | 48.8 | 54.1 |
| quiche/cubic | phone | home-end | 3 | none | page-reset | idle | client-page | 29 | — | 197/568 | 608 | 105.3 | 105.3 | 22.0 | 53.4 |
| quiche/cubic | phone | home-end | 3 | none | ordered-drain | idle | client-page | 29 | — | 253/650 | 608 | 249.4 | 249.4 | 51.0 | 54.9 |
| quiche/cubic | phone | home-end | 3 | applied64 | page-reset | idle | client-page | 29 | — | 246/750 | 750 | 103.2 | 103.2 | 21.7 | 53.0 |
| quiche/cubic | phone | home-end | 3 | applied64 | ordered-drain | idle | client-page | 29 | — | 212/563 | 588 | 236.7 | 236.7 | 48.7 | 53.7 |
| quiche/cubic | phone | home-end | 10 | none | page-reset | idle | client-page | 29 | — | 211/568 | 608 | 105.3 | 105.3 | 22.0 | 53.4 |
| quiche/cubic | phone | home-end | 10 | none | ordered-drain | idle | client-page | 29 | — | 253/650 | 608 | 249.4 | 249.4 | 51.0 | 54.9 |
| quiche/cubic | phone | home-end | 10 | applied64 | page-reset | idle | client-page | 29 | — | 252/750 | 750 | 103.2 | 103.2 | 21.7 | 53.0 |
| quiche/cubic | phone | home-end | 10 | applied64 | ordered-drain | idle | client-page | 29 | — | 256/700 | 750 | 244.6 | 244.6 | 53.7 | 57.0 |
| quiche/cubic | phone | home-stay | 1 | none | page-reset | idle | client-page | 29 | — | 237/708 | 608 | 2931.0 | 2931.0 | 93.1 | 107.9 |
| quiche/cubic | phone | home-stay | 1 | none | page-reset | off | client-page | 29 | — | 236/694 | 608 | 2780.6 | 2780.6 | 91.3 | 104.4 |
| quiche/cubic | phone | home-stay | 1 | none | ordered-drain | idle | client-page | 29 | 107172 | 245/915 | 608 | 3788.6 | 0.0 | 90.3 | 207.2 |
| quiche/cubic | phone | home-stay | 1 | none | ordered-drain | off | client-page | 29 | — | 239/734 | 608 | 3100.0 | 3100.0 | 82.3 | 89.4 |
| quiche/cubic | phone | home-stay | 1 | applied64 | page-reset | idle | client-page | 29 | — | 233/811 | 750 | 2823.3 | 2823.3 | 60.3 | 64.0 |
| quiche/cubic | phone | home-stay | 1 | applied64 | page-reset | off | client-page | 29 | — | 231/833 | 750 | 2843.9 | 2843.9 | 60.6 | 64.0 |
| quiche/cubic | phone | home-stay | 1 | applied64 | ordered-drain | idle | client-page | 29 | — | 252/809 | 750 | 2680.6 | 2680.6 | 57.5 | 64.0 |
| quiche/cubic | phone | home-stay | 1 | applied64 | ordered-drain | off | client-page | 29 | — | 237/834 | 750 | 2765.4 | 2765.4 | 60.9 | 64.0 |
| quiche/cubic | phone | home-stay | 3 | none | page-reset | idle | client-page | 29 | — | 237/780 | 608 | 3317.1 | 3317.1 | 483.7 | 489.9 |
| quiche/cubic | phone | home-stay | 3 | none | page-reset | off | client-page | 29 | — | 247/799 | 608 | 2819.9 | 2819.9 | 506.5 | 516.6 |
| quiche/cubic | phone | home-stay | 3 | none | ordered-drain | idle | client-page | 29 | — | 248/677 | 608 | 3214.1 | 3214.1 | 587.3 | 592.4 |
| quiche/cubic | phone | home-stay | 3 | none | ordered-drain | off | client-page | 29 | — | 250/774 | 608 | 3323.3 | 3323.3 | 595.3 | 610.7 |
| quiche/cubic | phone | home-stay | 3 | applied64 | page-reset | idle | client-page | 29 | — | 238/853 | 749 | 2912.1 | 2912.1 | 60.6 | 64.0 |
| quiche/cubic | phone | home-stay | 3 | applied64 | page-reset | off | client-page | 29 | — | 240/858 | 750 | 2996.6 | 2996.6 | 63.6 | 64.0 |
| quiche/cubic | phone | home-stay | 3 | applied64 | ordered-drain | idle | client-page | 29 | — | 246/883 | 750 | 2712.9 | 2712.9 | 60.6 | 64.0 |
| quiche/cubic | phone | home-stay | 3 | applied64 | ordered-drain | off | client-page | 29 | — | 260/867 | 750 | 3119.9 | 3119.9 | 61.8 | 64.0 |
| quiche/cubic | phone | home-stay | 10 | none | page-reset | idle | client-page | 29 | — | 251/951 | 608 | 3051.7 | 3051.7 | 578.0 | 585.7 |
| quiche/cubic | phone | home-stay | 10 | none | page-reset | off | client-page | 29 | — | 235/789 | 608 | 2945.4 | 2945.4 | 600.7 | 612.0 |
| quiche/cubic | phone | home-stay | 10 | none | ordered-drain | idle | client-page | 29 | — | 240/730 | 608 | 3526.0 | 3526.0 | 592.1 | 601.3 |
| quiche/cubic | phone | home-stay | 10 | none | ordered-drain | off | client-page | 29 | — | 244/902 | 608 | 3246.3 | 3246.3 | 601.2 | 613.3 |
| quiche/cubic | phone | home-stay | 10 | applied64 | page-reset | idle | client-page | 29 | — | 246/862 | 750 | 2916.0 | 2916.0 | 61.6 | 64.0 |
| quiche/cubic | phone | home-stay | 10 | applied64 | page-reset | off | client-page | 29 | — | 249/783 | 750 | 3150.0 | 3150.0 | 61.9 | 64.0 |
| quiche/cubic | phone | home-stay | 10 | applied64 | ordered-drain | idle | client-page | 29 | — | 237/803 | 750 | 2619.9 | 2619.9 | 60.6 | 64.0 |
| quiche/cubic | phone | home-stay | 10 | applied64 | ordered-drain | off | client-page | 29 | — | 252/810 | 750 | 2814.6 | 2814.6 | 61.7 | 64.0 |
| quiche/cubic | worse | home-end | 1 | none | page-reset | idle | client-page | 29 | — | 720/1528 | 1343 | 8.2 | 8.2 | 16.1 | 18.8 |
| quiche/cubic | worse | home-end | 1 | none | ordered-drain | idle | client-page | 29 | — | 618/1316 | 1341 | 33.7 | 33.7 | 26.3 | 26.3 |
| quiche/cubic | worse | home-end | 1 | applied64 | page-reset | idle | client-page | 29 | — | 642/1862 | 1341 | 8.2 | 8.2 | 15.6 | 18.8 |
| quiche/cubic | worse | home-end | 1 | applied64 | ordered-drain | idle | client-page | 29 | — | 670/1837 | 1340 | 33.7 | 33.7 | 30.3 | 37.8 |
| quiche/cubic | worse | home-end | 3 | none | page-reset | idle | client-page | 29 | — | 720/1527 | 1343 | 8.2 | 8.2 | 16.1 | 18.8 |
| quiche/cubic | worse | home-end | 3 | none | ordered-drain | idle | client-page | 29 | — | 532/1316 | 1341 | 34.8 | 34.8 | 24.9 | 26.2 |
| quiche/cubic | worse | home-end | 3 | applied64 | page-reset | idle | client-page | 29 | — | 682/1985 | 1341 | 8.2 | 8.2 | 15.8 | 18.8 |
| quiche/cubic | worse | home-end | 3 | applied64 | ordered-drain | idle | client-page | 29 | — | 600/1290 | 1340 | 33.0 | 33.0 | 29.5 | 37.8 |
| quiche/cubic | worse | home-end | 10 | none | page-reset | idle | client-page | 29 | — | 695/1370 | 1343 | 8.2 | 8.2 | 14.4 | 18.8 |
| quiche/cubic | worse | home-end | 10 | none | ordered-drain | idle | client-page | 29 | — | 607/1705 | 1341 | 26.5 | 26.5 | 23.9 | 25.2 |
| quiche/cubic | worse | home-end | 10 | applied64 | page-reset | idle | client-page | 29 | — | 598/1898 | 1341 | 8.2 | 8.2 | 16.6 | 19.1 |
| quiche/cubic | worse | home-end | 10 | applied64 | ordered-drain | idle | client-page | 29 | — | 663/1837 | 1340 | 33.7 | 33.7 | 30.3 | 37.8 |
| quiche/cubic | worse | home-stay | 1 | none | page-reset | idle | client-page | 29 | — | 609/4761 | 1955 | 512.5 | 512.5 | 132.3 | 140.3 |
| quiche/cubic | worse | home-stay | 1 | none | page-reset | off | client-page | 29 | — | 698/10618 | 1955 | 474.1 | 474.1 | 134.5 | 159.9 |
| quiche/cubic | worse | home-stay | 1 | none | ordered-drain | idle | client-page | 29 | — | 641/5805 | 1955 | 473.8 | 473.8 | 140.3 | 144.8 |
| quiche/cubic | worse | home-stay | 1 | none | ordered-drain | off | client-page | 29 | — | 626/6932 | 1955 | 519.7 | 519.7 | 128.6 | 133.7 |
| quiche/cubic | worse | home-stay | 1 | applied64 | page-reset | idle | client-page | 29 | — | 714/13541† | 1340 | 398.2 | 398.2 | 63.0 | 64.0 |
| quiche/cubic | worse | home-stay | 1 | applied64 | page-reset | off | client-page | 29 | — | 805/20564 | 1340 | 437.5 | 437.5 | 63.6 | 64.0 |
| quiche/cubic | worse | home-stay | 1 | applied64 | ordered-drain | idle | client-page | 29 | — | 643/8811 | 1340 | 477.0 | 477.0 | 63.5 | 64.0 |
| quiche/cubic | worse | home-stay | 1 | applied64 | ordered-drain | off | client-page | 29 | — | 696/6471 | 1340 | 402.6 | 402.6 | 64.0 | 64.0 |
| quiche/cubic | worse | home-stay | 3 | none | page-reset | idle | client-page | 29 | — | 626/5563 | 1955 | 503.2 | 503.2 | 349.9 | 354.2 |
| quiche/cubic | worse | home-stay | 3 | none | page-reset | off | client-page | 29 | — | 600/5763 | 1955 | 572.1 | 572.1 | 387.2 | 391.9 |
| quiche/cubic | worse | home-stay | 3 | none | ordered-drain | idle | client-page | 29 | — | 608/2599 | 1955 | 527.1 | 527.1 | 354.4 | 370.2 |
| quiche/cubic | worse | home-stay | 3 | none | ordered-drain | off | client-page | 29 | — | 558/2091 | 1955 | 633.3 | 633.3 | 378.2 | 384.8 |
| quiche/cubic | worse | home-stay | 3 | applied64 | page-reset | idle | client-page | 29 | — | 762/21563 | 1340 | 447.4 | 447.4 | 63.7 | 64.0 |
| quiche/cubic | worse | home-stay | 3 | applied64 | page-reset | off | client-page | 29 | — | 804/12873 | 1340 | 411.5 | 411.5 | 64.0 | 64.0 |
| quiche/cubic | worse | home-stay | 3 | applied64 | ordered-drain | idle | client-page | 29 | — | 625/6220 | 1340 | 513.3 | 513.3 | 64.0 | 64.0 |
| quiche/cubic | worse | home-stay | 3 | applied64 | ordered-drain | off | client-page | 29 | — | 711/7762 | 1340 | 480.7 | 480.7 | 64.0 | 64.0 |
| quiche/cubic | worse | home-stay | 10 | none | page-reset | idle | client-page | 29 | — | 569/4433 | 1955 | 579.2 | 579.2 | 366.3 | 372.6 |
| quiche/cubic | worse | home-stay | 10 | none | page-reset | off | client-page | 29 | — | 654/5500 | 1955 | 459.1 | 459.1 | 338.7 | 344.8 |
| quiche/cubic | worse | home-stay | 10 | none | ordered-drain | idle | client-page | 29 | — | 626/4857 | 1955 | 481.1 | 481.1 | 358.4 | 362.3 |
| quiche/cubic | worse | home-stay | 10 | none | ordered-drain | off | client-page | 29 | — | 826/11173 | 1955 | 403.8 | 403.8 | 323.5 | 337.1 |
| quiche/cubic | worse | home-stay | 10 | applied64 | page-reset | idle | client-page | 29 | — | 852/19077 | 1340 | 366.1 | 366.1 | 64.0 | 64.0 |
| quiche/cubic | worse | home-stay | 10 | applied64 | page-reset | off | client-page | 29 | — | 706/9254 | 1340 | 398.2 | 398.2 | 64.0 | 64.0 |
| quiche/cubic | worse | home-stay | 10 | applied64 | ordered-drain | idle | client-page | 29 | — | 678/10274 | 1340 | 527.2 | 527.2 | 64.0 | 64.0 |
| quiche/cubic | worse | home-stay | 10 | applied64 | ordered-drain | off | client-page | 29 | — | 599/3211 | 1340 | 492.2 | 492.2 | 64.0 | 64.0 |
| quiche/cubic | phone | home-stay | 3 | none | page-reset | off | client-page | 83 | — | 262/6564 | 524 | 2122.0 | 2122.0 | 424.7 | 429.0 |
| quiche/cubic | phone | home-stay | 3 | applied64 | page-reset | off | client-page | 83 | — | 267/2479 | 626 | 2249.5 | 2249.5 | 61.7 | 64.0 |
| quiche/cubic | phone | home-stay | 3 | none | page-reset | off | client-page | 181 | — | 248/738 | 515 | 3438.9 | 3438.9 | 470.3 | 486.6 |
| quiche/cubic | phone | home-stay | 3 | applied64 | page-reset | off | client-page | 181 | — | 241/672 | 556 | 3284.6 | 3284.6 | 59.5 | 64.0 |
| quiche/cubic | worse | home-stay | 3 | none | page-reset | off | client-page | 83 | — | 557/2957 | 1195 | 716.3 | 716.3 | 421.6 | 434.6 |
| quiche/cubic | worse | home-stay | 3 | applied64 | page-reset | off | client-page | 83 | — | 1472/22466† | 1352 | 254.7 | 254.7 | 64.0 | 64.0 |
| quiche/cubic | worse | home-stay | 3 | none | page-reset | off | client-page | 181 | — | 617/8366 | 1340 | 505.3 | 505.3 | 347.7 | 350.6 |
| quiche/cubic | worse | home-stay | 3 | applied64 | page-reset | off | client-page | 181 | — | 880/10123† | 1302 | 420.2 | 420.2 | 64.0 | 64.0 |
| quiche/cubic | capped | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 5731 | 28/74 | 75 | 3788.6 | 0.0 | 32.6 | 88.2 |
| quiche/cubic | capped | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 4496 | 125/204 | 206 | 3788.6 | 0.0 | 41.4 | 200.1 |
| quiche/cubic | capped | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 5402 | 26/82 | 41 | 3788.6 | 0.0 | 16.0 | 97.7 |
| quiche/cubic | capped | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 3980 | 116/139 | 139 | 3788.6 | 0.0 | 16.0 | 136.1 |
| quiche/cubic | phone | home-stay | 3 | none | page-reset | window | chunk16 | 29 | — | 250/729 | 590 | 2836.4 | 2836.4 | 89.4 | 100.8 |
| quiche/cubic | phone | home-stay | 10 | none | page-reset | window | chunk16 | 29 | — | 261/803 | 615 | 3050.1 | 3050.1 | 149.7 | 155.7 |
| quiche/cubic | phone | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | — | 241/884 | 553 | 2917.1 | 2917.1 | 26.5 | 58.8 |
| quiche/cubic | phone | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | — | 254/977 | 838 | 3003.0 | 3003.0 | 86.5 | 92.6 |
| quiche/cubic | worse | home-stay | 3 | none | page-reset | window | chunk16 | 29 | — | 588/2410 | 1341 | 533.2 | 533.2 | 97.0 | 101.5 |
| quiche/cubic | worse | home-stay | 10 | none | page-reset | window | chunk16 | 29 | — | 956/17752 | 1341 | 384.7 | 384.7 | 153.5 | 155.9 |
| quiche/cubic | worse | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | — | 608/3805 | 1341 | 607.2 | 607.2 | 30.7 | 36.5 |
| quiche/cubic | worse | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | — | 646/4146 | 1341 | 479.0 | 479.0 | 96.8 | 101.3 |
| quinn/bbr | capped | home-end | 1 | none | page-reset | idle | client-page | 29 | — | 26/236 | 242 | 1845.8 | 1845.8 | 363.7 | 429.6 |
| quinn/bbr | capped | home-end | 1 | none | ordered-drain | idle | client-page | 29 | — | 26/236 | 242 | 1845.8 | 1845.8 | 361.0 | 429.6 |
| quinn/bbr | capped | home-end | 1 | applied64 | page-reset | idle | client-page | 29 | — | 26/65 | 67 | 1360.8 | 1360.8 | 42.4 | 64.0 |
| quinn/bbr | capped | home-end | 1 | applied64 | ordered-drain | idle | client-page | 29 | — | 26/53 | 56 | 1538.5 | 1538.5 | 38.3 | 64.0 |
| quinn/bbr | capped | home-end | 3 | none | page-reset | idle | client-page | 29 | — | 26/426 | 427 | 2043.0 | 2043.0 | 937.1 | 1100.3 |
| quinn/bbr | capped | home-end | 3 | none | ordered-drain | idle | client-page | 29 | — | 26/270 | 270 | 3061.5 | 3061.5 | 1039.6 | 1140.9 |
| quinn/bbr | capped | home-end | 3 | applied64 | page-reset | idle | client-page | 29 | — | 26/67 | 69 | 1441.7 | 1441.7 | 48.0 | 64.0 |
| quinn/bbr | capped | home-end | 3 | applied64 | ordered-drain | idle | client-page | 29 | — | 26/53 | 61 | 1538.5 | 1538.5 | 38.3 | 64.0 |
| quinn/bbr | capped | home-end | 10 | none | page-reset | idle | client-page | 29 | — | 26/379 | 379 | 2400.4 | 2400.4 | 3543.1 | 3698.6 |
| quinn/bbr | capped | home-end | 10 | none | ordered-drain | idle | client-page | 29 | — | 49/355 | 355 | 3788.6 | 3788.6 | 3521.2 | 3526.7 |
| quinn/bbr | capped | home-end | 10 | applied64 | page-reset | idle | client-page | 29 | — | 26/56 | 67 | 1441.7 | 1441.7 | 64.0 | 64.0 |
| quinn/bbr | capped | home-end | 10 | applied64 | ordered-drain | idle | client-page | 29 | — | 26/53 | 61 | 1538.5 | 1538.5 | 38.3 | 64.0 |
| quinn/bbr | capped | home-stay | 1 | none | page-reset | idle | client-page | 29 | 4449 | 52/338 | 362 | 3788.6 | 0.0 | 363.7 | 438.7 |
| quinn/bbr | capped | home-stay | 1 | none | page-reset | off | client-page | 29 | 4449 | 59/338 | 362 | 3788.6 | 0.0 | 363.7 | 438.7 |
| quinn/bbr | capped | home-stay | 1 | none | ordered-drain | idle | client-page | 29 | 4449 | 53/338 | 362 | 3788.6 | 0.0 | 361.0 | 438.7 |
| quinn/bbr | capped | home-stay | 1 | none | ordered-drain | off | client-page | 29 | 4449 | 60/338 | 362 | 3788.6 | 0.0 | 361.0 | 438.7 |
| quinn/bbr | capped | home-stay | 1 | applied64 | page-reset | idle | client-page | 29 | 6126 | 26/68 | 68 | 3788.6 | 0.0 | 38.3 | 64.0 |
| quinn/bbr | capped | home-stay | 1 | applied64 | page-reset | off | client-page | 29 | 6126 | 26/68 | 68 | 3788.6 | 0.0 | 38.3 | 64.0 |
| quinn/bbr | capped | home-stay | 1 | applied64 | ordered-drain | idle | client-page | 29 | 6126 | 26/68 | 67 | 3788.6 | 0.0 | 42.8 | 64.0 |
| quinn/bbr | capped | home-stay | 1 | applied64 | ordered-drain | off | client-page | 29 | 6126 | 26/67 | 67 | 3788.6 | 0.0 | 42.8 | 64.0 |
| quinn/bbr | capped | home-stay | 3 | none | page-reset | idle | client-page | 29 | 3992 | 95/1144 | 1169 | 3788.6 | 0.0 | 937.1 | 1100.3 |
| quinn/bbr | capped | home-stay | 3 | none | page-reset | off | client-page | 29 | 3992 | 128/1144 | 1169 | 3788.6 | 0.0 | 937.1 | 1100.3 |
| quinn/bbr | capped | home-stay | 3 | none | ordered-drain | idle | client-page | 29 | 3996 | 88/270 | 270 | 3788.6 | 0.0 | 1039.6 | 1146.2 |
| quinn/bbr | capped | home-stay | 3 | none | ordered-drain | off | client-page | 29 | 3996 | 153/270 | 270 | 3788.6 | 0.0 | 1039.6 | 1146.2 |
| quinn/bbr | capped | home-stay | 3 | applied64 | page-reset | idle | client-page | 29 | 5828 | 26/56 | 56 | 3788.6 | 0.0 | 48.0 | 64.0 |
| quinn/bbr | capped | home-stay | 3 | applied64 | page-reset | off | client-page | 29 | 5828 | 26/40 | 56 | 3788.6 | 0.0 | 48.0 | 64.0 |
| quinn/bbr | capped | home-stay | 3 | applied64 | ordered-drain | idle | client-page | 29 | 5858 | 26/56 | 56 | 3788.6 | 0.0 | 38.3 | 64.0 |
| quinn/bbr | capped | home-stay | 3 | applied64 | ordered-drain | off | client-page | 29 | 5858 | 26/42 | 56 | 3788.6 | 0.0 | 38.3 | 64.0 |
| quinn/bbr | capped | home-stay | 10 | none | page-reset | idle | client-page | 29 | 3990 | 94/379 | 379 | 3788.6 | 0.0 | 3543.1 | 3698.6 |
| quinn/bbr | capped | home-stay | 10 | none | page-reset | off | client-page | 29 | 3990 | 157/379 | 379 | 3788.6 | 0.0 | 3543.1 | 3698.6 |
| quinn/bbr | capped | home-stay | 10 | none | ordered-drain | idle | client-page | 29 | 3995 | 97/355 | 355 | 3788.6 | 0.0 | 3521.2 | 3526.7 |
| quinn/bbr | capped | home-stay | 10 | none | ordered-drain | off | client-page | 29 | 3995 | 153/355 | 355 | 3788.6 | 0.0 | 3521.2 | 3526.7 |
| quinn/bbr | capped | home-stay | 10 | applied64 | page-reset | idle | client-page | 29 | 5828 | 26/56 | 56 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/bbr | capped | home-stay | 10 | applied64 | page-reset | off | client-page | 29 | 5828 | 26/40 | 56 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/bbr | capped | home-stay | 10 | applied64 | ordered-drain | idle | client-page | 29 | 5858 | 26/56 | 56 | 3788.6 | 0.0 | 38.3 | 64.0 |
| quinn/bbr | capped | home-stay | 10 | applied64 | ordered-drain | off | client-page | 29 | 5858 | 26/42 | 56 | 3788.6 | 0.0 | 38.3 | 64.0 |
| quinn/bbr | phone | home-end | 1 | none | page-reset | idle | client-page | 29 | — | 307/1919 | 1969 | 340.1 | 340.1 | 298.1 | 332.2 |
| quinn/bbr | phone | home-end | 1 | none | ordered-drain | idle | client-page | 29 | — | 237/1944 | 1969 | 340.1 | 340.1 | 298.1 | 332.2 |
| quinn/bbr | phone | home-end | 1 | applied64 | page-reset | idle | client-page | 29 | — | 151/691 | 555 | 240.0 | 240.0 | 46.6 | 64.0 |
| quinn/bbr | phone | home-end | 1 | applied64 | ordered-drain | idle | client-page | 29 | — | 168/585 | 555 | 340.1 | 340.1 | 46.6 | 64.0 |
| quinn/bbr | phone | home-end | 3 | none | page-reset | idle | client-page | 29 | — | 274/1727 | 1777 | 342.5 | 342.5 | 1034.2 | 1072.9 |
| quinn/bbr | phone | home-end | 3 | none | ordered-drain | idle | client-page | 29 | — | 778/1977 | 1985 | 1098.7 | 1098.7 | 993.4 | 1072.9 |
| quinn/bbr | phone | home-end | 3 | applied64 | page-reset | idle | client-page | 29 | — | 169/611 | 611 | 257.7 | 257.7 | 48.7 | 64.0 |
| quinn/bbr | phone | home-end | 3 | applied64 | ordered-drain | idle | client-page | 29 | — | 168/585 | 555 | 340.1 | 340.1 | 46.6 | 64.0 |
| quinn/bbr | phone | home-end | 10 | none | page-reset | idle | client-page | 29 | — | 302/1727 | 1777 | 331.0 | 331.0 | 3658.4 | 3700.0 |
| quinn/bbr | phone | home-end | 10 | none | ordered-drain | idle | client-page | 29 | — | 1121/1977 | 1985 | 1494.2 | 1494.2 | 3541.7 | 3679.8 |
| quinn/bbr | phone | home-end | 10 | applied64 | page-reset | idle | client-page | 29 | — | 203/878 | 611 | 283.9 | 283.9 | 64.0 | 64.0 |
| quinn/bbr | phone | home-end | 10 | applied64 | ordered-drain | idle | client-page | 29 | — | 168/585 | 555 | 340.1 | 340.1 | 46.6 | 64.0 |
| quinn/bbr | phone | home-stay | 1 | none | page-reset | idle | client-page | 29 | 22026 | 469/1719 | 1969 | 3788.6 | 0.0 | 402.6 | 440.0 |
| quinn/bbr | phone | home-stay | 1 | none | page-reset | off | client-page | 29 | 21846 | 540/1769 | 1969 | 3788.6 | 0.0 | 403.3 | 440.0 |
| quinn/bbr | phone | home-stay | 1 | none | ordered-drain | idle | client-page | 29 | 22184 | 507/1719 | 1969 | 3788.6 | 0.0 | 406.1 | 440.0 |
| quinn/bbr | phone | home-stay | 1 | none | ordered-drain | off | client-page | 29 | 22408 | 549/1906 | 1969 | 3788.6 | 0.0 | 399.8 | 440.0 |
| quinn/bbr | phone | home-stay | 1 | applied64 | page-reset | idle | client-page | 29 | 37537 | 175/1069 | 555 | 3788.6 | 0.0 | 46.6 | 64.0 |
| quinn/bbr | phone | home-stay | 1 | applied64 | page-reset | off | client-page | 29 | 36775 | 175/841 | 555 | 3788.6 | 0.0 | 46.6 | 64.0 |
| quinn/bbr | phone | home-stay | 1 | applied64 | ordered-drain | idle | client-page | 29 | 36215 | 167/758 | 555 | 3788.6 | 0.0 | 46.6 | 64.0 |
| quinn/bbr | phone | home-stay | 1 | applied64 | ordered-drain | off | client-page | 29 | 35998 | 172/692 | 555 | 3788.6 | 0.0 | 46.6 | 64.0 |
| quinn/bbr | phone | home-stay | 3 | none | page-reset | idle | client-page | 29 | 18140 | 639/2432 | 2632 | 3788.6 | 0.0 | 1101.8 | 1166.1 |
| quinn/bbr | phone | home-stay | 3 | none | page-reset | off | client-page | 29 | 18140 | 800/2457 | 2632 | 3788.6 | 0.0 | 1101.8 | 1166.1 |
| quinn/bbr | phone | home-stay | 3 | none | ordered-drain | idle | client-page | 29 | 16970 | 917/2589 | 2664 | 3788.6 | 0.0 | 993.4 | 1180.2 |
| quinn/bbr | phone | home-stay | 3 | none | ordered-drain | off | client-page | 29 | 16970 | 1067/2614 | 2664 | 3788.6 | 0.0 | 993.4 | 1180.2 |
| quinn/bbr | phone | home-stay | 3 | applied64 | page-reset | idle | client-page | 29 | 34703 | 172/858 | 611 | 3788.6 | 0.0 | 48.8 | 64.0 |
| quinn/bbr | phone | home-stay | 3 | applied64 | page-reset | off | client-page | 29 | 34703 | 175/883 | 611 | 3788.6 | 0.0 | 48.8 | 64.0 |
| quinn/bbr | phone | home-stay | 3 | applied64 | ordered-drain | idle | client-page | 29 | 34590 | 177/853 | 561 | 3788.6 | 0.0 | 61.3 | 64.0 |
| quinn/bbr | phone | home-stay | 3 | applied64 | ordered-drain | off | client-page | 29 | 34590 | 176/880 | 561 | 3788.6 | 0.0 | 61.3 | 64.0 |
| quinn/bbr | phone | home-stay | 10 | none | page-reset | idle | client-page | 29 | 17222 | 940/2471 | 2646 | 3788.6 | 0.0 | 3658.4 | 3700.0 |
| quinn/bbr | phone | home-stay | 10 | none | page-reset | off | client-page | 29 | 17222 | 1054/2496 | 2646 | 3788.6 | 0.0 | 3658.4 | 3700.0 |
| quinn/bbr | phone | home-stay | 10 | none | ordered-drain | idle | client-page | 29 | 17135 | 785/2464 | 2664 | 3788.6 | 0.0 | 3541.7 | 3679.8 |
| quinn/bbr | phone | home-stay | 10 | none | ordered-drain | off | client-page | 29 | 17135 | 935/2514 | 2664 | 3788.6 | 0.0 | 3541.7 | 3679.8 |
| quinn/bbr | phone | home-stay | 10 | applied64 | page-reset | idle | client-page | 29 | 32623 | 163/1183 | 816 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/bbr | phone | home-stay | 10 | applied64 | page-reset | off | client-page | 29 | 32623 | 177/1258 | 816 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/bbr | phone | home-stay | 10 | applied64 | ordered-drain | idle | client-page | 29 | 35061 | 171/864 | 561 | 3788.6 | 0.0 | 46.6 | 64.0 |
| quinn/bbr | phone | home-stay | 10 | applied64 | ordered-drain | off | client-page | 29 | 35061 | 173/889 | 561 | 3788.6 | 0.0 | 46.6 | 64.0 |
| quinn/bbr | worse | home-end | 1 | none | page-reset | idle | client-page | 29 | — | 712/1316 | 1355 | 86.4 | 86.4 | 296.8 | 332.2 |
| quinn/bbr | worse | home-end | 1 | none | ordered-drain | idle | client-page | 29 | — | 803/2279 | 2329 | 340.1 | 340.1 | 296.8 | 332.2 |
| quinn/bbr | worse | home-end | 1 | applied64 | page-reset | idle | client-page | 29 | — | 723/2001 | 2051 | 135.8 | 135.8 | 39.7 | 64.0 |
| quinn/bbr | worse | home-end | 1 | applied64 | ordered-drain | idle | client-page | 29 | — | 641/1505 | 1555 | 340.1 | 340.1 | 39.7 | 64.0 |
| quinn/bbr | worse | home-end | 3 | none | page-reset | idle | client-page | 29 | — | 695/1905 | 1274 | 90.0 | 90.0 | 1034.2 | 1072.9 |
| quinn/bbr | worse | home-end | 3 | none | ordered-drain | idle | client-page | 29 | — | 1949/3288 | 3298 | 406.2 | 406.2 | 1018.3 | 1072.9 |
| quinn/bbr | worse | home-end | 3 | applied64 | page-reset | idle | client-page | 29 | — | 490/1355 | 1405 | 135.0 | 135.0 | 48.0 | 64.0 |
| quinn/bbr | worse | home-end | 3 | applied64 | ordered-drain | idle | client-page | 29 | — | 641/1505 | 1555 | 340.1 | 340.1 | 39.7 | 64.0 |
| quinn/bbr | worse | home-end | 10 | none | page-reset | idle | client-page | 29 | — | 655/2190 | 2240 | 98.5 | 98.5 | 3659.8 | 3700.0 |
| quinn/bbr | worse | home-end | 10 | none | ordered-drain | idle | client-page | 29 | — | 1949/3288 | 3298 | 406.2 | 406.2 | 3645.3 | 3700.0 |
| quinn/bbr | worse | home-end | 10 | applied64 | page-reset | idle | client-page | 29 | — | 490/1355 | 1405 | 135.0 | 135.0 | 64.0 | 64.0 |
| quinn/bbr | worse | home-end | 10 | applied64 | ordered-drain | idle | client-page | 29 | — | 641/1505 | 1555 | 340.1 | 340.1 | 39.7 | 64.0 |
| quinn/bbr | worse | home-stay | 1 | none | page-reset | idle | client-page | 29 | 53819 | 1146/3371 | 2242 | 3788.6 | 0.0 | 413.0 | 440.0 |
| quinn/bbr | worse | home-stay | 1 | none | page-reset | off | client-page | 29 | 52897 | 1125/3143 | 2242 | 3788.6 | 0.0 | 408.9 | 440.0 |
| quinn/bbr | worse | home-stay | 1 | none | ordered-drain | idle | client-page | 29 | 60019 | 1146/8335 | 2242 | 3788.6 | 0.0 | 405.4 | 440.0 |
| quinn/bbr | worse | home-stay | 1 | none | ordered-drain | off | client-page | 29 | 60019 | 1216/8435 | 2242 | 3788.6 | 0.0 | 405.4 | 440.0 |
| quinn/bbr | worse | home-stay | 1 | applied64 | page-reset | idle | client-page | 29 | 90656 | 645/1772 | 1555 | 3788.6 | 0.0 | 61.2 | 64.0 |
| quinn/bbr | worse | home-stay | 1 | applied64 | page-reset | off | client-page | 29 | 90005 | 680/2172 | 1555 | 3788.6 | 0.0 | 61.2 | 64.0 |
| quinn/bbr | worse | home-stay | 1 | applied64 | ordered-drain | idle | client-page | 29 | 93210 | 654/1827 | 1555 | 3788.6 | 0.0 | 62.6 | 64.0 |
| quinn/bbr | worse | home-stay | 1 | applied64 | ordered-drain | off | client-page | 29 | 95322 | 685/2590 | 1555 | 3788.6 | 0.0 | 62.0 | 64.0 |
| quinn/bbr | worse | home-stay | 3 | none | page-reset | idle | client-page | 29 | 41225 | 1372/3876 | 4151 | 3788.6 | 0.0 | 1034.2 | 1121.8 |
| quinn/bbr | worse | home-stay | 3 | none | page-reset | off | client-page | 29 | 41225 | 1605/3940 | 4151 | 3788.6 | 0.0 | 1034.2 | 1121.8 |
| quinn/bbr | worse | home-stay | 3 | none | ordered-drain | idle | client-page | 29 | 40466 | 1358/4643 | 5143 | 3788.6 | 0.0 | 1018.3 | 1141.4 |
| quinn/bbr | worse | home-stay | 3 | none | ordered-drain | off | client-page | 29 | 40466 | 1574/4768 | 5143 | 3788.6 | 0.0 | 1018.3 | 1141.4 |
| quinn/bbr | worse | home-stay | 3 | applied64 | page-reset | idle | client-page | 29 | 76604 | 695/1888 | 1588 | 3788.6 | 0.0 | 48.8 | 64.0 |
| quinn/bbr | worse | home-stay | 3 | applied64 | page-reset | off | client-page | 29 | 76604 | 696/1921 | 1588 | 3788.6 | 0.0 | 48.8 | 64.0 |
| quinn/bbr | worse | home-stay | 3 | applied64 | ordered-drain | idle | client-page | 29 | 81745 | 708/2021 | 1555 | 3788.6 | 0.0 | 41.1 | 64.0 |
| quinn/bbr | worse | home-stay | 3 | applied64 | ordered-drain | off | client-page | 29 | 81745 | 690/2060 | 1555 | 3788.6 | 0.0 | 41.1 | 64.0 |
| quinn/bbr | worse | home-stay | 10 | none | page-reset | idle | client-page | 29 | 40080 | 1354/3990 | 4151 | 3788.6 | 0.0 | 3659.8 | 3700.0 |
| quinn/bbr | worse | home-stay | 10 | none | page-reset | off | client-page | 29 | 40080 | 1471/4031 | 4151 | 3788.6 | 0.0 | 3659.8 | 3700.0 |
| quinn/bbr | worse | home-stay | 10 | none | ordered-drain | idle | client-page | 29 | 40545 | 1422/4643 | 5143 | 3788.6 | 0.0 | 3645.3 | 3700.0 |
| quinn/bbr | worse | home-stay | 10 | none | ordered-drain | off | client-page | 29 | 40545 | 1657/4743 | 5143 | 3788.6 | 0.0 | 3645.3 | 3700.0 |
| quinn/bbr | worse | home-stay | 10 | applied64 | page-reset | idle | client-page | 29 | 77991 | 708/1867 | 1589 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/bbr | worse | home-stay | 10 | applied64 | page-reset | off | client-page | 29 | 77991 | 696/1892 | 1589 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quinn/bbr | worse | home-stay | 10 | applied64 | ordered-drain | idle | client-page | 29 | 81797 | 680/2098 | 1555 | 3788.6 | 0.0 | 62.6 | 64.0 |
| quinn/bbr | worse | home-stay | 10 | applied64 | ordered-drain | off | client-page | 29 | 81797 | 661/1631 | 1555 | 3788.6 | 0.0 | 62.6 | 64.0 |
| quinn/bbr | phone | home-stay | 3 | none | page-reset | off | client-page | 83 | 18852 | 852/3162 | 3337 | 3788.6 | 0.0 | 1161.0 | 1197.7 |
| quinn/bbr | phone | home-stay | 3 | applied64 | page-reset | off | client-page | 83 | 32335 | 172/764 | 542 | 3788.6 | 0.0 | 48.0 | 64.0 |
| quinn/bbr | phone | home-stay | 3 | none | page-reset | off | client-page | 181 | 17548 | 631/1748 | 1898 | 3788.6 | 0.0 | 1048.2 | 1145.3 |
| quinn/bbr | phone | home-stay | 3 | applied64 | page-reset | off | client-page | 181 | 33407 | 172/991 | 1041 | 3788.6 | 0.0 | 48.5 | 64.0 |
| quinn/bbr | worse | home-stay | 3 | none | page-reset | off | client-page | 83 | 40882 | 1633/3737 | 2375 | 3788.6 | 0.0 | 1092.1 | 1197.7 |
| quinn/bbr | worse | home-stay | 3 | applied64 | page-reset | off | client-page | 83 | 77481 | 700/2658 | 1608 | 3788.6 | 0.0 | 50.1 | 64.0 |
| quinn/bbr | worse | home-stay | 3 | none | page-reset | off | client-page | 181 | 40593 | 1501/3274 | 3235 | 3788.6 | 0.0 | 1042.6 | 1130.8 |
| quinn/bbr | worse | home-stay | 3 | applied64 | page-reset | off | client-page | 181 | 86077 | 731/3294 | 1095 | 3788.6 | 0.0 | 62.6 | 64.0 |
| quinn/bbr | capped | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 5645 | 27/80 | 91 | 3788.6 | 0.0 | 112.0 | 112.0 |
| quinn/bbr | capped | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 4487 | 121/154 | 155 | 3788.6 | 0.0 | 224.1 | 224.1 |
| quinn/bbr | capped | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 5509 | 27/101 | 57 | 3788.6 | 0.0 | 48.0 | 97.7 |
| quinn/bbr | capped | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 3919 | 91/139 | 151 | 3788.6 | 0.0 | 160.1 | 160.1 |
| quinn/bbr | phone | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 40847 | 179/804 | 779 | 3788.6 | 0.0 | 112.0 | 112.0 |
| quinn/bbr | phone | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 22890 | 474/1469 | 1619 | 3788.6 | 0.0 | 224.1 | 224.1 |
| quinn/bbr | phone | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 41893 | 181/1044 | 613 | 3788.6 | 0.0 | 50.2 | 145.7 |
| quinn/bbr | phone | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 21842 | 340/1022 | 1197 | 3788.6 | 0.0 | 160.1 | 160.1 |
| quinn/bbr | worse | home-stay | 3 | none | page-reset | window | chunk16 | 29 | — | 712/15693 | 1609 | 3497.4 | 3497.4 | 112.0 | 112.0 |
| quinn/bbr | worse | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 56486 | 1053/2696 | 1588 | 3788.6 | 0.0 | 224.1 | 224.1 |
| quinn/bbr | worse | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 104374 | 655/2355 | 1419 | 3788.6 | 0.0 | 105.5 | 145.7 |
| quinn/bbr | worse | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 52088 | 965/2486 | 1274 | 3788.6 | 0.0 | 160.1 | 257.8 |
| quiche/bbr2 | capped | home-end | 1 | none | page-reset | idle | client-page | 29 | — | 26/117 | 119 | 1845.3 | 1845.3 | 16.0 | 106.8 |
| quiche/bbr2 | capped | home-end | 1 | none | ordered-drain | idle | client-page | 29 | — | 26/119 | 119 | 1845.8 | 1845.8 | 16.0 | 106.8 |
| quiche/bbr2 | capped | home-end | 1 | applied64 | page-reset | idle | client-page | 29 | — | 26/71 | 72 | 1330.4 | 1330.4 | 16.0 | 64.0 |
| quiche/bbr2 | capped | home-end | 1 | applied64 | ordered-drain | idle | client-page | 29 | — | 26/71 | 71 | 1538.5 | 1538.5 | 16.0 | 64.0 |
| quiche/bbr2 | capped | home-end | 3 | none | page-reset | idle | client-page | 29 | — | 26/279 | 279 | 1225.6 | 1225.6 | 47.4 | 139.6 |
| quiche/bbr2 | capped | home-end | 3 | none | ordered-drain | idle | client-page | 29 | — | 26/279 | 279 | 1538.5 | 1538.5 | 57.8 | 149.9 |
| quiche/bbr2 | capped | home-end | 3 | applied64 | page-reset | idle | client-page | 29 | — | 26/70 | 77 | 1372.5 | 1372.5 | 34.6 | 64.0 |
| quiche/bbr2 | capped | home-end | 3 | applied64 | ordered-drain | idle | client-page | 29 | — | 26/70 | 71 | 1538.5 | 1538.5 | 16.0 | 64.0 |
| quiche/bbr2 | capped | home-end | 10 | none | page-reset | idle | client-page | 29 | — | 26/279 | 280 | 1225.6 | 1225.6 | 47.8 | 139.9 |
| quiche/bbr2 | capped | home-end | 10 | none | ordered-drain | idle | client-page | 29 | — | 26/279 | 279 | 1538.5 | 1538.5 | 57.7 | 149.9 |
| quiche/bbr2 | capped | home-end | 10 | applied64 | page-reset | idle | client-page | 29 | — | 26/70 | 71 | 1372.5 | 1372.5 | 34.6 | 64.0 |
| quiche/bbr2 | capped | home-end | 10 | applied64 | ordered-drain | idle | client-page | 29 | — | 26/70 | 71 | 1538.5 | 1538.5 | 16.0 | 64.0 |
| quiche/bbr2 | capped | home-stay | 1 | none | page-reset | idle | client-page | 29 | 4537 | 62/122 | 124 | 3788.6 | 0.0 | 16.0 | 118.9 |
| quiche/bbr2 | capped | home-stay | 1 | none | page-reset | off | client-page | 29 | 4537 | 64/122 | 124 | 3788.6 | 0.0 | 16.0 | 118.9 |
| quiche/bbr2 | capped | home-stay | 1 | none | ordered-drain | idle | client-page | 29 | 4538 | 62/122 | 124 | 3788.6 | 0.0 | 16.3 | 118.9 |
| quiche/bbr2 | capped | home-stay | 1 | none | ordered-drain | off | client-page | 29 | 4538 | 64/122 | 124 | 3788.6 | 0.0 | 16.3 | 118.9 |
| quiche/bbr2 | capped | home-stay | 1 | applied64 | page-reset | idle | client-page | 29 | 6177 | 26/72 | 72 | 3788.6 | 0.0 | 16.0 | 64.0 |
| quiche/bbr2 | capped | home-stay | 1 | applied64 | page-reset | off | client-page | 29 | 6177 | 26/71 | 72 | 3788.6 | 0.0 | 16.0 | 64.0 |
| quiche/bbr2 | capped | home-stay | 1 | applied64 | ordered-drain | idle | client-page | 29 | 6177 | 26/72 | 72 | 3788.6 | 0.0 | 16.0 | 64.0 |
| quiche/bbr2 | capped | home-stay | 1 | applied64 | ordered-drain | off | client-page | 29 | 6177 | 26/71 | 72 | 3788.6 | 0.0 | 16.0 | 64.0 |
| quiche/bbr2 | capped | home-stay | 3 | none | page-reset | idle | client-page | 29 | 10083 | 275/279 | 279 | 3788.6 | 0.0 | 158.8 | 250.0 |
| quiche/bbr2 | capped | home-stay | 3 | none | page-reset | off | client-page | 29 | 10100 | 275/279 | 280 | 3788.6 | 0.0 | 164.1 | 255.1 |
| quiche/bbr2 | capped | home-stay | 3 | none | ordered-drain | idle | client-page | 29 | 10072 | 275/279 | 279 | 3788.6 | 0.0 | 154.7 | 245.7 |
| quiche/bbr2 | capped | home-stay | 3 | none | ordered-drain | off | client-page | 29 | 10069 | 275/279 | 279 | 3788.6 | 0.0 | 153.3 | 244.4 |
| quiche/bbr2 | capped | home-stay | 3 | applied64 | page-reset | idle | client-page | 29 | 5924 | 26/70 | 71 | 3788.6 | 0.0 | 34.6 | 64.0 |
| quiche/bbr2 | capped | home-stay | 3 | applied64 | page-reset | off | client-page | 29 | 5924 | 26/51 | 71 | 3788.6 | 0.0 | 34.6 | 41.9 |
| quiche/bbr2 | capped | home-stay | 3 | applied64 | ordered-drain | idle | client-page | 29 | 5924 | 26/70 | 71 | 3788.6 | 0.0 | 16.0 | 64.0 |
| quiche/bbr2 | capped | home-stay | 3 | applied64 | ordered-drain | off | client-page | 29 | 5924 | 26/51 | 71 | 3788.6 | 0.0 | 16.0 | 41.9 |
| quiche/bbr2 | capped | home-stay | 10 | none | page-reset | idle | client-page | 29 | 10078 | 275/279 | 279 | 3788.6 | 0.0 | 157.5 | 248.3 |
| quiche/bbr2 | capped | home-stay | 10 | none | page-reset | off | client-page | 29 | 10078 | 275/279 | 279 | 3788.6 | 0.0 | 157.6 | 248.5 |
| quiche/bbr2 | capped | home-stay | 10 | none | ordered-drain | idle | client-page | 29 | 10072 | 275/279 | 279 | 3788.6 | 0.0 | 154.6 | 245.6 |
| quiche/bbr2 | capped | home-stay | 10 | none | ordered-drain | off | client-page | 29 | 10076 | 275/279 | 279 | 3788.6 | 0.0 | 155.8 | 246.7 |
| quiche/bbr2 | capped | home-stay | 10 | applied64 | page-reset | idle | client-page | 29 | 5924 | 26/70 | 71 | 3788.6 | 0.0 | 34.6 | 64.0 |
| quiche/bbr2 | capped | home-stay | 10 | applied64 | page-reset | off | client-page | 29 | 5924 | 26/51 | 71 | 3788.6 | 0.0 | 34.6 | 41.9 |
| quiche/bbr2 | capped | home-stay | 10 | applied64 | ordered-drain | idle | client-page | 29 | 5924 | 26/70 | 71 | 3788.6 | 0.0 | 16.0 | 64.0 |
| quiche/bbr2 | capped | home-stay | 10 | applied64 | ordered-drain | off | client-page | 29 | 5924 | 26/51 | 71 | 3788.6 | 0.0 | 16.0 | 41.9 |
| quiche/bbr2 | phone | home-end | 1 | none | page-reset | idle | client-page | 29 | — | 298/796 | 821 | 79.8 | 79.8 | 24.1 | 121.4 |
| quiche/bbr2 | phone | home-end | 1 | none | ordered-drain | idle | client-page | 29 | — | 355/1090 | 821 | 340.1 | 340.1 | 33.2 | 145.0 |
| quiche/bbr2 | phone | home-end | 1 | applied64 | page-reset | idle | client-page | 29 | — | 237/762 | 812 | 133.3 | 133.3 | 16.0 | 64.0 |
| quiche/bbr2 | phone | home-end | 1 | applied64 | ordered-drain | idle | client-page | 29 | — | 206/762 | 812 | 340.1 | 340.1 | 16.0 | 64.0 |
| quiche/bbr2 | phone | home-end | 3 | none | page-reset | idle | client-page | 29 | — | 260/771 | 821 | 119.6 | 119.6 | 23.3 | 106.1 |
| quiche/bbr2 | phone | home-end | 3 | none | ordered-drain | idle | client-page | 29 | — | 355/1090 | 821 | 340.1 | 340.1 | 33.2 | 145.0 |
| quiche/bbr2 | phone | home-end | 3 | applied64 | page-reset | idle | client-page | 29 | — | 228/824 | 837 | 154.1 | 154.1 | 19.9 | 64.0 |
| quiche/bbr2 | phone | home-end | 3 | applied64 | ordered-drain | idle | client-page | 29 | — | 241/762 | 812 | 340.1 | 340.1 | 16.0 | 64.0 |
| quiche/bbr2 | phone | home-end | 10 | none | page-reset | idle | client-page | 29 | — | 275/807 | 832 | 119.6 | 119.6 | 23.3 | 106.1 |
| quiche/bbr2 | phone | home-end | 10 | none | ordered-drain | idle | client-page | 29 | — | 320/1023 | 821 | 340.1 | 340.1 | 36.9 | 182.1 |
| quiche/bbr2 | phone | home-end | 10 | applied64 | page-reset | idle | client-page | 29 | — | 226/762 | 812 | 132.1 | 132.1 | 16.0 | 64.0 |
| quiche/bbr2 | phone | home-end | 10 | applied64 | ordered-drain | idle | client-page | 29 | — | 182/762 | 812 | 340.1 | 340.1 | 16.0 | 64.0 |
| quiche/bbr2 | phone | home-stay | 1 | none | page-reset | idle | client-page | 29 | 25788 | 405/1518 | 929 | 3788.6 | 0.0 | 68.5 | 285.5 |
| quiche/bbr2 | phone | home-stay | 1 | none | page-reset | off | client-page | 29 | 24239 | 314/1996 | 821 | 3788.6 | 0.0 | 64.6 | 307.0 |
| quiche/bbr2 | phone | home-stay | 1 | none | ordered-drain | idle | client-page | 29 | 29384 | 250/1534 | 821 | 3788.6 | 0.0 | 52.5 | 261.8 |
| quiche/bbr2 | phone | home-stay | 1 | none | ordered-drain | off | client-page | 29 | 24333 | 314/1559 | 821 | 3788.6 | 0.0 | 72.7 | 268.7 |
| quiche/bbr2 | phone | home-stay | 1 | applied64 | page-reset | idle | client-page | 29 | 58308 | 207/754 | 812 | 3788.6 | 0.0 | 33.8 | 64.0 |
| quiche/bbr2 | phone | home-stay | 1 | applied64 | page-reset | off | client-page | 29 | 45342 | 209/737 | 812 | 3788.6 | 0.0 | 18.4 | 64.0 |
| quiche/bbr2 | phone | home-stay | 1 | applied64 | ordered-drain | idle | client-page | 29 | 52065 | 213/737 | 812 | 3788.6 | 0.0 | 25.9 | 64.0 |
| quiche/bbr2 | phone | home-stay | 1 | applied64 | ordered-drain | off | client-page | 29 | 45811 | 207/740 | 812 | 3788.6 | 0.0 | 16.7 | 64.0 |
| quiche/bbr2 | phone | home-stay | 3 | none | page-reset | idle | client-page | 29 | 28740 | 759/4776 | 1777 | 3788.6 | 0.0 | 314.3 | 554.9 |
| quiche/bbr2 | phone | home-stay | 3 | none | page-reset | off | client-page | 29 | 28161 | 657/4401 | 821 | 3788.6 | 0.0 | 305.0 | 485.2 |
| quiche/bbr2 | phone | home-stay | 3 | none | ordered-drain | idle | client-page | 29 | 27738 | 524/3483 | 1768 | 3788.6 | 0.0 | 368.1 | 549.0 |
| quiche/bbr2 | phone | home-stay | 3 | none | ordered-drain | off | client-page | 29 | 27887 | 837/4044 | 1649 | 3788.6 | 0.0 | 385.8 | 550.0 |
| quiche/bbr2 | phone | home-stay | 3 | applied64 | page-reset | idle | client-page | 29 | 41238 | 252/802 | 812 | 3788.6 | 0.0 | 48.0 | 64.0 |
| quiche/bbr2 | phone | home-stay | 3 | applied64 | page-reset | off | client-page | 29 | 39910 | 219/796 | 812 | 3788.6 | 0.0 | 48.0 | 64.0 |
| quiche/bbr2 | phone | home-stay | 3 | applied64 | ordered-drain | idle | client-page | 29 | 41343 | 220/837 | 812 | 3788.6 | 0.0 | 18.1 | 64.0 |
| quiche/bbr2 | phone | home-stay | 3 | applied64 | ordered-drain | off | client-page | 29 | 42676 | 209/802 | 812 | 3788.6 | 0.0 | 17.3 | 64.0 |
| quiche/bbr2 | phone | home-stay | 10 | none | page-reset | idle | client-page | 29 | 27369 | 696/4234 | 1681 | 3788.6 | 0.0 | 389.9 | 572.2 |
| quiche/bbr2 | phone | home-stay | 10 | none | page-reset | off | client-page | 29 | 26408 | 565/4377 | 821 | 3788.6 | 0.0 | 404.0 | 613.9 |
| quiche/bbr2 | phone | home-stay | 10 | none | ordered-drain | idle | client-page | 29 | 25714 | 462/3210 | 1804 | 3788.6 | 0.0 | 372.8 | 572.3 |
| quiche/bbr2 | phone | home-stay | 10 | none | ordered-drain | off | client-page | 29 | 28492 | 767/4864 | 1664 | 3788.6 | 0.0 | 383.1 | 661.2 |
| quiche/bbr2 | phone | home-stay | 10 | applied64 | page-reset | idle | client-page | 29 | 41256 | 239/874 | 812 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quiche/bbr2 | phone | home-stay | 10 | applied64 | page-reset | off | client-page | 29 | 41804 | 202/804 | 812 | 3788.6 | 0.0 | 64.0 | 64.0 |
| quiche/bbr2 | phone | home-stay | 10 | applied64 | ordered-drain | idle | client-page | 29 | 39671 | 207/809 | 812 | 3788.6 | 0.0 | 19.5 | 64.0 |
| quiche/bbr2 | phone | home-stay | 10 | applied64 | ordered-drain | off | client-page | 29 | 40052 | 224/798 | 812 | 3788.6 | 0.0 | 16.0 | 64.0 |
| quiche/bbr2 | worse | home-end | 1 | none | page-reset | idle | client-page | 29 | — | 1555/3609 | 3659 | 15.2 | 15.2 | 24.9 | 76.1 |
| quiche/bbr2 | worse | home-end | 1 | none | ordered-drain | idle | client-page | 29 | — | 2954/5246 | 5296 | 83.9 | 83.9 | 37.0 | 83.0 |
| quiche/bbr2 | worse | home-end | 1 | applied64 | page-reset | idle | client-page | 29 | — | 1803/4357 | 3588 | 15.2 | 15.2 | 16.0 | 48.8 |
| quiche/bbr2 | worse | home-end | 1 | applied64 | ordered-drain | idle | client-page | 29 | — | 1722/3970 | 3925 | 118.4 | 118.4 | 18.0 | 64.0 |
| quiche/bbr2 | worse | home-end | 3 | none | page-reset | idle | client-page | 29 | — | 1559/3321 | 3281 | 14.3 | 14.3 | 21.9 | 67.2 |
| quiche/bbr2 | worse | home-end | 3 | none | ordered-drain | idle | client-page | 29 | — | 2790/4343 | 3545 | 84.9 | 84.9 | 34.0 | 85.5 |
| quiche/bbr2 | worse | home-end | 3 | applied64 | page-reset | idle | client-page | 29 | — | 1689/3589 | 2127 | 14.3 | 14.3 | 19.7 | 64.0 |
| quiche/bbr2 | worse | home-end | 3 | applied64 | ordered-drain | idle | client-page | 29 | — | 1806/3952 | 2616 | 115.6 | 115.6 | 27.0 | 64.0 |
| quiche/bbr2 | worse | home-end | 10 | none | page-reset | idle | client-page | 29 | — | 2314/4858 | 3221 | 14.3 | 14.3 | 21.5 | 79.4 |
| quiche/bbr2 | worse | home-end | 10 | none | ordered-drain | idle | client-page | 29 | — | 1593/3649 | 3111 | 109.5 | 109.5 | 33.2 | 83.8 |
| quiche/bbr2 | worse | home-end | 10 | applied64 | page-reset | idle | client-page | 29 | — | 2648/4683 | 3236 | 14.3 | 14.3 | 19.7 | 64.0 |
| quiche/bbr2 | worse | home-end | 10 | applied64 | ordered-drain | idle | client-page | 29 | — | 2288/5492 | 4138 | 108.8 | 108.8 | 27.7 | 60.3 |
| quiche/bbr2 | worse | home-stay | 1 | none | page-reset | idle | client-page | 29 | — | 2965/22148† | 2808 | 522.9 | 522.9 | 225.0 | 231.5 |
| quiche/bbr2 | worse | home-stay | 1 | none | page-reset | off | client-page | 29 | — | 2138/13783† | 4751 | 548.7 | 548.7 | 208.5 | 212.7 |
| quiche/bbr2 | worse | home-stay | 1 | none | ordered-drain | idle | client-page | 29 | — | 3923/18568† | 2808 | 298.9 | 298.9 | 150.4 | 161.5 |
| quiche/bbr2 | worse | home-stay | 1 | none | ordered-drain | off | client-page | 29 | — | 3958/21602† | 4654 | 308.8 | 308.8 | 150.4 | 164.9 |
| quiche/bbr2 | worse | home-stay | 1 | applied64 | page-reset | idle | client-page | 29 | — | 3776/8468† | 3088 | 177.9 | 177.9 | 63.8 | 64.0 |
| quiche/bbr2 | worse | home-stay | 1 | applied64 | page-reset | off | client-page | 29 | — | 4311/10980† | 3088 | 167.5 | 167.5 | 63.6 | 64.0 |
| quiche/bbr2 | worse | home-stay | 1 | applied64 | ordered-drain | idle | client-page | 29 | — | 2692/9197† | 3088 | 479.0 | 479.0 | 59.1 | 64.0 |
| quiche/bbr2 | worse | home-stay | 1 | applied64 | ordered-drain | off | client-page | 29 | — | 2544/9319† | 3088 | 457.6 | 457.6 | 62.8 | 64.0 |
| quiche/bbr2 | worse | home-stay | 3 | none | page-reset | idle | client-page | 29 | — | 3398/11936† | 3277 | 365.7 | 365.7 | 399.0 | 399.3 |
| quiche/bbr2 | worse | home-stay | 3 | none | page-reset | off | client-page | 29 | — | 3363/15646† | 3320 | 409.6 | 409.6 | 430.0 | 430.0 |
| quiche/bbr2 | worse | home-stay | 3 | none | ordered-drain | idle | client-page | 29 | — | 4050/25534† | 3636 | 374.4 | 374.4 | 404.6 | 406.3 |
| quiche/bbr2 | worse | home-stay | 3 | none | ordered-drain | off | client-page | 29 | — | 50069/58973† | 2808 | 110.2 | 110.2 | 54.2 | 70.3 |
| quiche/bbr2 | worse | home-stay | 3 | applied64 | page-reset | idle | client-page | 29 | — | 1080/7329 | 1182 | 2186.4 | 2186.4 | 61.6 | 64.0 |
| quiche/bbr2 | worse | home-stay | 3 | applied64 | page-reset | off | client-page | 29 | — | 1186/5370† | 1223 | 1685.6 | 1685.6 | 63.3 | 64.0 |
| quiche/bbr2 | worse | home-stay | 3 | applied64 | ordered-drain | idle | client-page | 29 | — | 3426/13224† | 4390 | 425.0 | 425.0 | 63.7 | 64.0 |
| quiche/bbr2 | worse | home-stay | 3 | applied64 | ordered-drain | off | client-page | 29 | — | 2712/8652† | 3088 | 578.2 | 578.2 | 64.0 | 64.0 |
| quiche/bbr2 | worse | home-stay | 10 | none | page-reset | idle | client-page | 29 | — | 3797/16841† | 3299 | 418.0 | 418.0 | 372.3 | 372.3 |
| quiche/bbr2 | worse | home-stay | 10 | none | page-reset | off | client-page | 29 | — | 4881/10688† | 3280 | 148.5 | 148.5 | 200.6 | 202.0 |
| quiche/bbr2 | worse | home-stay | 10 | none | ordered-drain | idle | client-page | 29 | — | 3667/16708† | 3534 | 337.5 | 337.5 | 412.1 | 413.2 |
| quiche/bbr2 | worse | home-stay | 10 | none | ordered-drain | off | client-page | 29 | — | 3930/24207† | 3636 | 315.1 | 315.1 | 393.6 | 402.0 |
| quiche/bbr2 | worse | home-stay | 10 | applied64 | page-reset | idle | client-page | 29 | — | 3452/13125† | 3931 | 429.5 | 429.5 | 64.0 | 64.0 |
| quiche/bbr2 | worse | home-stay | 10 | applied64 | page-reset | off | client-page | 29 | — | 3335/7792† | 3979 | 328.7 | 328.7 | 64.0 | 64.0 |
| quiche/bbr2 | worse | home-stay | 10 | applied64 | ordered-drain | idle | client-page | 29 | — | 2943/13760† | 3907 | 548.1 | 548.1 | 63.9 | 64.0 |
| quiche/bbr2 | worse | home-stay | 10 | applied64 | ordered-drain | off | client-page | 29 | — | 1858/11107† | 1202 | 1305.6 | 1305.6 | 64.0 | 64.0 |
| quiche/bbr2 | phone | home-stay | 3 | none | page-reset | off | client-page | 83 | 29358 | 1528/5518 | 1012 | 3788.6 | 0.0 | 244.9 | 846.3 |
| quiche/bbr2 | phone | home-stay | 3 | applied64 | page-reset | off | client-page | 83 | 46447 | 232/899 | 854 | 3788.6 | 0.0 | 47.9 | 64.0 |
| quiche/bbr2 | phone | home-stay | 3 | none | page-reset | off | client-page | 181 | 28106 | 1484/4627 | 1057 | 3788.6 | 0.0 | 255.0 | 696.2 |
| quiche/bbr2 | phone | home-stay | 3 | applied64 | page-reset | off | client-page | 181 | 48442 | 211/760 | 613 | 3788.6 | 0.0 | 48.0 | 64.0 |
| quiche/bbr2 | worse | home-stay | 3 | none | page-reset | off | client-page | 83 | — | 2586/6009 | 1747 | 1369.8 | 1369.8 | 561.1 | 561.8 |
| quiche/bbr2 | worse | home-stay | 3 | applied64 | page-reset | off | client-page | 83 | — | 2624/17329† | 1666 | 843.1 | 843.1 | 63.9 | 64.0 |
| quiche/bbr2 | worse | home-stay | 3 | none | page-reset | off | client-page | 181 | — | 2318/6985† | 3826 | 1110.4 | 1110.4 | 530.3 | 536.6 |
| quiche/bbr2 | worse | home-stay | 3 | applied64 | page-reset | off | client-page | 181 | — | 2232/8374† | 1207 | 1002.2 | 1002.2 | 63.9 | 64.0 |
| quiche/bbr2 | capped | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 5855 | 28/71 | 75 | 3788.6 | 0.0 | 26.3 | 78.5 |
| quiche/bbr2 | capped | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 10218 | 275/280 | 280 | 3788.6 | 0.0 | 91.5 | 181.6 |
| quiche/bbr2 | capped | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 5643 | 28/111 | 71 | 3788.6 | 0.0 | 16.0 | 97.7 |
| quiche/bbr2 | capped | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 10183 | 275/280 | 280 | 3788.6 | 0.0 | 27.2 | 116.2 |
| quiche/bbr2 | phone | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 55450 | 232/844 | 822 | 3788.6 | 0.0 | 78.2 | 106.3 |
| quiche/bbr2 | phone | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 25860 | 448/2839 | 1684 | 3788.6 | 0.0 | 102.1 | 191.9 |
| quiche/bbr2 | phone | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 56187 | 213/920 | 846 | 3788.6 | 0.0 | 32.0 | 48.0 |
| quiche/bbr2 | phone | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 23306 | 319/1072 | 1347 | 3788.6 | 0.0 | 113.2 | 158.4 |
| quiche/bbr2 | worse | home-stay | 3 | none | page-reset | window | chunk16 | 29 | — | 4285/26590† | 3420 | 142.2 | 142.2 | 94.3 | 105.7 |
| quiche/bbr2 | worse | home-stay | 10 | none | page-reset | window | chunk16 | 29 | — | 3807/16135† | 2827 | 328.3 | 328.3 | 157.0 | 160.4 |
| quiche/bbr2 | worse | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | — | 2739/15203† | 2090 | 434.2 | 434.2 | 37.4 | 46.7 |
| quiche/bbr2 | worse | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | — | 4152/22820† | 4463 | 347.3 | 347.3 | 109.0 | 118.4 |

## Abandon and change focus

| Engine/CC | Link | Gesture | K | Budget | Layout | Background | Wire unit | Seed | After End live | New focus ready | Resets | Unsent dropped kB | Unused received kB | Old packetized after notice kB | Old bytes read after End kB |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quinn/cubic | capped | focus | 3 | none | page-reset | off | client-page | 29 | 372 | 432 | 3 | 620.8 | 1654.9 | 0.0 | 399.4 |
| quinn/cubic | capped | focus | 3 | none | ordered-drain | off | client-page | 29 | 426 | 615 | 0 | 0.0 | 1845.8 | 0.0 | 948.5 |
| quinn/cubic | capped | focus | 3 | applied64 | page-reset | off | client-page | 29 | 26 | 85 | 3 | 0.0 | 885.7 | 0.0 | 24.6 |
| quinn/cubic | capped | focus | 3 | applied64 | ordered-drain | off | client-page | 29 | 26 | 411 | 0 | 0.0 | 1098.7 | 212.9 | 237.5 |
| quinn/cubic | capped | held | 3 | none | page-reset | off | client-page | 29 | 28 | — | 2 | 0.0 | 111.8 | 0.0 | 65.3 |
| quinn/cubic | capped | held | 3 | applied64 | page-reset | off | client-page | 29 | 27 | — | 3 | 0.0 | 55.4 | 0.0 | 25.4 |
| quinn/cubic | capped | held | 3 | none | page-drain | off | client-page | 29 | 28 | — | 0 | 0.0 | 112.9 | 0.0 | 66.3 |
| quinn/cubic | capped | held | 3 | applied64 | page-drain | off | client-page | 29 | 27 | — | 0 | 0.0 | 80.4 | 25.1 | 50.5 |
| quinn/cubic | capped | held | 3 | none | ordered-drain | off | client-page | 29 | 28 | — | 0 | 0.0 | 112.9 | 0.0 | 66.3 |
| quinn/cubic | capped | held | 3 | applied64 | ordered-drain | off | client-page | 29 | 30 | — | 0 | 0.0 | 110.6 | 37.4 | 64.8 |
| quinn/cubic | capped | held | 3 | none | ordered-reset | off | client-page | 29 | 28 | — | 1 | 0.0 | 111.8 | 0.0 | 65.3 |
| quinn/cubic | capped | held | 3 | applied64 | ordered-reset | off | client-page | 29 | 30 | — | 1 | 0.0 | 73.2 | 0.0 | 27.4 |
| quinn/cubic | capped | home-end | 3 | none | page-reset | off | client-page | 29 | 359 | — | 3 | 275.8 | 2449.1 | 0.0 | 391.5 |
| quinn/cubic | capped | home-end | 3 | applied64 | page-reset | off | client-page | 29 | 26 | — | 3 | 0.0 | 1410.0 | 0.0 | 24.6 |
| quinn/cubic | capped | home-end | 3 | none | page-drain | off | client-page | 29 | 359 | — | 0 | 0.0 | 2726.3 | 275.8 | 668.7 |
| quinn/cubic | capped | home-end | 3 | applied64 | page-drain | off | client-page | 29 | 26 | — | 0 | 0.0 | 2275.7 | 865.7 | 890.3 |
| quinn/cubic | capped | home-end | 3 | none | ordered-drain | off | client-page | 29 | 156 | — | 0 | 0.0 | 2275.7 | 0.0 | 782.9 |
| quinn/cubic | capped | home-end | 3 | applied64 | ordered-drain | off | client-page | 29 | 26 | — | 0 | 0.0 | 1538.5 | 128.5 | 153.1 |
| quinn/cubic | capped | home-end | 3 | none | ordered-reset | off | client-page | 29 | 156 | — | 1 | 0.0 | 2193.6 | 0.0 | 700.8 |
| quinn/cubic | capped | home-end | 3 | applied64 | ordered-reset | off | client-page | 29 | 26 | — | 1 | 0.0 | 1410.0 | 0.0 | 24.6 |
| quinn/cubic | capped | focus | 3 | none | page-drain | off | client-page | 29 | 372 | 533 | 0 | 0.0 | 2275.7 | 620.8 | 1020.2 |
| quinn/cubic | capped | focus | 3 | applied64 | page-drain | off | client-page | 29 | 26 | 604 | 0 | 0.0 | 1538.5 | 652.8 | 677.3 |
| quinn/cubic | capped | focus | 3 | none | ordered-reset | off | client-page | 29 | 426 | 527 | 1 | 0.0 | 1492.8 | 0.0 | 595.5 |
| quinn/cubic | capped | focus | 3 | applied64 | ordered-reset | off | client-page | 29 | 26 | 85 | 1 | 0.0 | 885.7 | 0.0 | 24.6 |
| quinn/cubic | phone | focus | 3 | none | page-reset | off | client-page | 29 | 159 | 590 | 3 | 960.9 | 137.7 | 0.0 | 37.0 |
| quinn/cubic | phone | focus | 3 | none | ordered-drain | off | client-page | 29 | 159 | — | 0 | 0.0 | 440.1 | 312.3 | 339.4 |
| quinn/cubic | phone | focus | 3 | applied64 | page-reset | off | client-page | 29 | 159 | 1070 | 3 | 19.0 | 137.4 | 0.0 | 35.4 |
| quinn/cubic | phone | focus | 3 | applied64 | ordered-drain | off | client-page | 29 | 151 | 6035 | 0 | 0.0 | 340.1 | 211.2 | 238.8 |
| quinn/cubic | phone | held | 3 | none | page-reset | off | client-page | 29 | 272 | — | 3 | 56.0 | 42.1 | 0.0 | 4.8 |
| quinn/cubic | phone | held | 3 | applied64 | page-reset | off | client-page | 29 | 487 | — | 3 | 43.8 | 55.3 | 0.0 | 0.0 |
| quinn/cubic | phone | held | 3 | none | page-drain | off | client-page | 29 | 272 | — | 0 | 0.0 | 113.5 | 56.0 | 76.2 |
| quinn/cubic | phone | held | 3 | applied64 | page-drain | off | client-page | 29 | 490 | — | 0 | 0.0 | 113.5 | 43.8 | 58.2 |
| quinn/cubic | phone | held | 3 | none | ordered-drain | off | client-page | 29 | 180 | — | 0 | 0.0 | 86.8 | 41.8 | 59.8 |
| quinn/cubic | phone | held | 3 | applied64 | ordered-drain | off | client-page | 29 | 280 | — | 0 | 0.0 | 113.5 | 60.4 | 78.0 |
| quinn/cubic | phone | held | 3 | none | ordered-reset | off | client-page | 29 | 180 | — | 1 | 41.8 | 42.5 | 0.0 | 15.6 |
| quinn/cubic | phone | held | 3 | applied64 | ordered-reset | off | client-page | 29 | 280 | — | 1 | 47.9 | 38.2 | 0.0 | 2.6 |
| quinn/cubic | phone | home-end | 3 | none | page-reset | off | client-page | 29 | 194 | — | 3 | 877.0 | 194.6 | 0.0 | 21.2 |
| quinn/cubic | phone | home-end | 3 | applied64 | page-reset | off | client-page | 29 | 440 | — | 3 | 24.9 | 188.0 | 0.0 | 20.8 |
| quinn/cubic | phone | home-end | 3 | none | page-drain | off | client-page | 29 | 194 | — | 0 | 0.0 | 440.1 | 231.2 | 266.7 |
| quinn/cubic | phone | home-end | 3 | applied64 | page-drain | off | client-page | 29 | 440 | — | 0 | 0.0 | 409.1 | 209.7 | 241.8 |
| quinn/cubic | phone | home-end | 3 | none | ordered-drain | off | client-page | 29 | 194 | — | 0 | 0.0 | 440.1 | 232.5 | 266.7 |
| quinn/cubic | phone | home-end | 3 | applied64 | ordered-drain | off | client-page | 29 | 221 | — | 0 | 0.0 | 340.1 | 138.9 | 182.7 |
| quinn/cubic | phone | home-end | 3 | none | ordered-reset | off | client-page | 29 | 194 | — | 1 | 878.3 | 178.3 | 0.0 | 4.9 |
| quinn/cubic | phone | home-end | 3 | applied64 | ordered-reset | off | client-page | 29 | 221 | — | 1 | 21.7 | 165.5 | 0.0 | 8.1 |
| quinn/cubic | phone | focus | 3 | none | page-drain | off | client-page | 29 | 159 | 2100 | 0 | 0.0 | 406.2 | 278.4 | 305.4 |
| quinn/cubic | phone | focus | 3 | applied64 | page-drain | off | client-page | 29 | 159 | — | 0 | 0.0 | 402.6 | 268.0 | 300.6 |
| quinn/cubic | phone | focus | 3 | none | ordered-reset | off | client-page | 29 | 159 | 589 | 1 | 961.0 | 137.7 | 0.0 | 37.0 |
| quinn/cubic | phone | focus | 3 | applied64 | ordered-reset | off | client-page | 29 | 151 | 1051 | 1 | 27.5 | 129.0 | 0.0 | 27.6 |
| quinn/cubic | worse | focus | 3 | none | page-reset | off | client-page | 29 | 473 | 2080 | 3 | 1089.2 | 9.5 | 0.0 | 6.7 |
| quinn/cubic | worse | focus | 3 | none | ordered-drain | off | client-page | 29 | 473 | — | 0 | 0.0 | 98.1 | 99.0 | 95.3 |
| quinn/cubic | worse | focus | 3 | applied64 | page-reset | off | client-page | 29 | 473 | 2077 | 3 | 56.0 | 9.5 | 0.0 | 6.7 |
| quinn/cubic | worse | focus | 3 | applied64 | ordered-drain | off | client-page | 29 | 473 | — | 0 | 0.0 | 104.3 | 104.7 | 101.4 |
| quinn/cubic | worse | held | 3 | none | page-reset | off | client-page | 29 | 295 | — | 3 | 25.0 | 65.6 | 0.0 | 10.8 |
| quinn/cubic | worse | held | 3 | applied64 | page-reset | off | client-page | 29 | 296 | — | 3 | 18.5 | 72.1 | 0.0 | 17.4 |
| quinn/cubic | worse | held | 3 | none | page-drain | off | client-page | 29 | 295 | — | 0 | 0.0 | 90.6 | 25.0 | 35.8 |
| quinn/cubic | worse | held | 3 | applied64 | page-drain | off | client-page | 29 | 296 | — | 0 | 0.0 | 90.6 | 18.5 | 35.9 |
| quinn/cubic | worse | held | 3 | none | ordered-drain | off | client-page | 29 | 295 | — | 0 | 0.0 | 75.1 | 49.2 | 49.5 |
| quinn/cubic | worse | held | 3 | applied64 | ordered-drain | off | client-page | 29 | 296 | — | 0 | 0.0 | 75.7 | 45.0 | 50.1 |
| quinn/cubic | worse | held | 3 | none | ordered-reset | off | client-page | 29 | 295 | — | 1 | 57.4 | 36.4 | 0.0 | 10.8 |
| quinn/cubic | worse | held | 3 | applied64 | ordered-reset | off | client-page | 29 | 296 | — | 1 | 41.0 | 39.2 | 0.0 | 13.7 |
| quinn/cubic | worse | home-end | 3 | none | page-reset | off | client-page | 29 | 276 | — | 3 | 1074.9 | 23.8 | 0.0 | 7.9 |
| quinn/cubic | worse | home-end | 3 | applied64 | page-reset | off | client-page | 29 | 271 | — | 3 | 57.6 | 23.8 | 0.0 | 7.9 |
| quinn/cubic | worse | home-end | 3 | none | page-drain | off | client-page | 29 | 276 | — | 0 | 0.0 | 89.5 | 81.9 | 73.6 |
| quinn/cubic | worse | home-end | 3 | applied64 | page-drain | off | client-page | 29 | 271 | — | 0 | 0.0 | 104.8 | 89.5 | 88.9 |
| quinn/cubic | worse | home-end | 3 | none | ordered-drain | off | client-page | 29 | 276 | — | 0 | 0.0 | 98.0 | 81.9 | 82.1 |
| quinn/cubic | worse | home-end | 3 | applied64 | ordered-drain | off | client-page | 29 | 271 | — | 0 | 0.0 | 104.8 | 89.5 | 88.9 |
| quinn/cubic | worse | home-end | 3 | none | ordered-reset | off | client-page | 29 | 276 | — | 1 | 1074.8 | 23.8 | 0.0 | 7.9 |
| quinn/cubic | worse | home-end | 3 | applied64 | ordered-reset | off | client-page | 29 | 271 | — | 1 | 57.6 | 23.8 | 0.0 | 7.9 |
| quinn/cubic | worse | focus | 3 | none | page-drain | off | client-page | 29 | 473 | — | 0 | 0.0 | 98.1 | 75.3 | 73.3 |
| quinn/cubic | worse | focus | 3 | applied64 | page-drain | off | client-page | 29 | 473 | — | 0 | 0.0 | 104.3 | 104.7 | 101.5 |
| quinn/cubic | worse | focus | 3 | none | ordered-reset | off | client-page | 29 | 473 | 2080 | 1 | 1089.1 | 9.5 | 0.0 | 6.7 |
| quinn/cubic | worse | focus | 3 | applied64 | ordered-reset | off | client-page | 29 | 473 | 2077 | 1 | 56.0 | 9.5 | 0.0 | 6.7 |
| quiche/cubic | capped | focus | 3 | none | page-reset | off | client-page | 29 | 425 | 531 | 3 | 73.6 | 1610.6 | 0.0 | 377.3 |
| quiche/cubic | capped | focus | 3 | none | ordered-drain | off | client-page | 29 | 425 | 674 | 0 | 0.0 | 1845.8 | 162.4 | 612.8 |
| quiche/cubic | capped | focus | 3 | applied64 | page-reset | off | client-page | 29 | 26 | 86 | 3 | 0.0 | 886.4 | 0.0 | 23.1 |
| quiche/cubic | capped | focus | 3 | applied64 | ordered-drain | off | client-page | 29 | 26 | 409 | 0 | 0.0 | 1098.7 | 212.3 | 235.4 |
| quiche/cubic | capped | held | 3 | none | page-reset | off | client-page | 29 | 29 | — | 2 | 0.0 | 112.8 | 0.0 | 66.2 |
| quiche/cubic | capped | held | 3 | applied64 | page-reset | off | client-page | 29 | 27 | — | 3 | 0.0 | 54.5 | 0.0 | 24.5 |
| quiche/cubic | capped | held | 3 | none | page-drain | off | client-page | 29 | 29 | — | 0 | 0.0 | 112.9 | 0.0 | 66.3 |
| quiche/cubic | capped | held | 3 | applied64 | page-drain | off | client-page | 29 | 27 | — | 0 | 0.0 | 80.4 | 26.0 | 50.5 |
| quiche/cubic | capped | held | 3 | none | ordered-drain | off | client-page | 29 | 29 | — | 0 | 0.0 | 112.9 | 0.0 | 66.3 |
| quiche/cubic | capped | held | 3 | applied64 | ordered-drain | off | client-page | 29 | 29 | — | 0 | 0.0 | 64.8 | 37.4 | 64.7 |
| quiche/cubic | capped | held | 3 | none | ordered-reset | off | client-page | 29 | 29 | — | 1 | 0.0 | 112.8 | 0.0 | 66.2 |
| quiche/cubic | capped | held | 3 | applied64 | ordered-reset | off | client-page | 29 | 29 | — | 1 | 0.0 | 27.4 | 0.0 | 27.3 |
| quiche/cubic | capped | home-end | 3 | none | page-reset | off | client-page | 29 | 355 | — | 3 | 222.4 | 2244.4 | 0.0 | 632.0 |
| quiche/cubic | capped | home-end | 3 | applied64 | page-reset | off | client-page | 29 | 26 | — | 3 | 0.0 | 1410.6 | 0.0 | 23.1 |
| quiche/cubic | capped | home-end | 3 | none | page-drain | off | client-page | 29 | 355 | — | 0 | 0.0 | 2726.3 | 329.3 | 1114.0 |
| quiche/cubic | capped | home-end | 3 | applied64 | page-drain | off | client-page | 29 | 26 | — | 0 | 0.0 | 2275.7 | 865.1 | 888.1 |
| quiche/cubic | capped | home-end | 3 | none | ordered-drain | off | client-page | 29 | 356 | — | 0 | 0.0 | 2726.3 | 341.5 | 1118.4 |
| quiche/cubic | capped | home-end | 3 | applied64 | ordered-drain | off | client-page | 29 | 26 | — | 0 | 0.0 | 1538.5 | 127.9 | 150.9 |
| quiche/cubic | capped | home-end | 3 | none | ordered-reset | off | client-page | 29 | 356 | — | 1 | 233.0 | 2101.7 | 0.0 | 493.8 |
| quiche/cubic | capped | home-end | 3 | applied64 | ordered-reset | off | client-page | 29 | 26 | — | 1 | 0.0 | 1410.7 | 0.0 | 23.1 |
| quiche/cubic | capped | focus | 3 | none | page-drain | off | client-page | 29 | 425 | 664 | 0 | 0.0 | 1845.8 | 161.4 | 612.6 |
| quiche/cubic | capped | focus | 3 | applied64 | page-drain | off | client-page | 29 | 26 | 656 | 0 | 0.0 | 1538.5 | 652.1 | 675.2 |
| quiche/cubic | capped | focus | 3 | none | ordered-reset | off | client-page | 29 | 425 | 531 | 1 | 73.1 | 1607.9 | 0.0 | 374.8 |
| quiche/cubic | capped | focus | 3 | applied64 | ordered-reset | off | client-page | 29 | 26 | 86 | 1 | 0.0 | 886.4 | 0.0 | 23.1 |
| quiche/cubic | phone | focus | 3 | none | page-reset | off | client-page | 29 | 447 | 1118 | 3 | 8.0 | 76.9 | 0.0 | 0.0 |
| quiche/cubic | phone | focus | 3 | none | ordered-drain | off | client-page | 29 | 447 | — | 0 | 0.0 | 248.3 | 152.4 | 171.4 |
| quiche/cubic | phone | focus | 3 | applied64 | page-reset | off | client-page | 29 | 441 | 1112 | 3 | 7.2 | 76.1 | 0.0 | 0.0 |
| quiche/cubic | phone | focus | 3 | applied64 | ordered-drain | off | client-page | 29 | 429 | — | 0 | 0.0 | 300.6 | 210.9 | 225.1 |
| quiche/cubic | phone | held | 3 | none | page-reset | off | client-page | 29 | 840 | — | 3 | 23.9 | 47.5 | 0.0 | 18.1 |
| quiche/cubic | phone | held | 3 | applied64 | page-reset | off | client-page | 29 | 362 | — | 3 | 17.0 | 74.4 | 0.0 | 6.6 |
| quiche/cubic | phone | held | 3 | none | page-drain | off | client-page | 29 | 267 | — | 0 | 0.0 | 103.7 | 47.6 | 58.1 |
| quiche/cubic | phone | held | 3 | applied64 | page-drain | off | client-page | 29 | 365 | — | 0 | 0.0 | 94.7 | 63.9 | 71.7 |
| quiche/cubic | phone | held | 3 | none | ordered-drain | off | client-page | 29 | 253 | — | 0 | 0.0 | 60.2 | 39.1 | 49.5 |
| quiche/cubic | phone | held | 3 | applied64 | ordered-drain | off | client-page | 29 | 257 | — | 0 | 0.0 | 60.2 | 38.3 | 48.5 |
| quiche/cubic | phone | held | 3 | none | ordered-reset | off | client-page | 29 | 253 | — | 1 | 31.7 | 19.0 | 0.0 | 8.3 |
| quiche/cubic | phone | held | 3 | applied64 | ordered-reset | off | client-page | 29 | 206 | — | 1 | 31.0 | 9.9 | 0.0 | 0.0 |
| quiche/cubic | phone | home-end | 3 | none | page-reset | off | client-page | 29 | 309 | — | 3 | 21.1 | 105.7 | 0.0 | 0.0 |
| quiche/cubic | phone | home-end | 3 | applied64 | page-reset | off | client-page | 29 | 300 | — | 3 | 21.7 | 103.2 | 0.0 | 0.4 |
| quiche/cubic | phone | home-end | 3 | none | page-drain | off | client-page | 29 | 310 | — | 0 | 0.0 | 249.4 | 121.9 | 144.4 |
| quiche/cubic | phone | home-end | 3 | applied64 | page-drain | off | client-page | 29 | 300 | — | 0 | 0.0 | 250.9 | 122.7 | 148.1 |
| quiche/cubic | phone | home-end | 3 | none | ordered-drain | off | client-page | 29 | 310 | — | 0 | 0.0 | 249.4 | 121.9 | 144.4 |
| quiche/cubic | phone | home-end | 3 | applied64 | ordered-drain | off | client-page | 29 | 300 | — | 0 | 0.0 | 241.6 | 111.5 | 138.8 |
| quiche/cubic | phone | home-end | 3 | none | ordered-reset | off | client-page | 29 | 310 | — | 1 | 21.1 | 122.0 | 0.0 | 5.0 |
| quiche/cubic | phone | home-end | 3 | applied64 | ordered-reset | off | client-page | 29 | 300 | — | 1 | 21.7 | 103.2 | 0.0 | 0.4 |
| quiche/cubic | phone | focus | 3 | none | page-drain | off | client-page | 29 | 447 | — | 0 | 0.0 | 247.8 | 150.7 | 170.8 |
| quiche/cubic | phone | focus | 3 | applied64 | page-drain | off | client-page | 29 | 441 | — | 0 | 0.0 | 294.6 | 200.8 | 216.5 |
| quiche/cubic | phone | focus | 3 | none | ordered-reset | off | client-page | 29 | 447 | 1118 | 1 | 8.0 | 76.9 | 0.0 | 0.0 |
| quiche/cubic | phone | focus | 3 | applied64 | ordered-reset | off | client-page | 29 | 441 | 1127 | 1 | 7.2 | 76.1 | 0.0 | 0.0 |
| quiche/cubic | worse | focus | 3 | none | page-reset | off | client-page | 29 | 232 | — | 3 | 0.0 | 13.1 | 0.0 | 0.0 |
| quiche/cubic | worse | focus | 3 | none | ordered-drain | off | client-page | 29 | 232 | — | 0 | 0.0 | 10.0 | 0.0 | 0.0 |
| quiche/cubic | worse | focus | 3 | applied64 | page-reset | off | client-page | 29 | 232 | — | 3 | 0.0 | 15.8 | 0.0 | 0.0 |
| quiche/cubic | worse | focus | 3 | applied64 | ordered-drain | off | client-page | 29 | 232 | — | 0 | 0.0 | 13.6 | 0.0 | 0.0 |
| quiche/cubic | worse | held | 3 | none | page-reset | off | client-page | 29 | 493 | — | 3 | 11.8 | 10.2 | 0.0 | 1.2 |
| quiche/cubic | worse | held | 3 | applied64 | page-reset | off | client-page | 29 | 485 | — | 3 | 10.8 | 8.9 | 0.0 | 0.3 |
| quiche/cubic | worse | held | 3 | none | page-drain | off | client-page | 29 | 493 | — | 0 | 0.0 | 35.7 | 14.7 | 26.7 |
| quiche/cubic | worse | held | 3 | applied64 | page-drain | off | client-page | 29 | 485 | — | 0 | 0.0 | 33.0 | 12.1 | 24.4 |
| quiche/cubic | worse | held | 3 | none | ordered-drain | off | client-page | 29 | 486 | — | 0 | 0.0 | 37.8 | 17.5 | 29.6 |
| quiche/cubic | worse | held | 3 | applied64 | ordered-drain | off | client-page | 29 | 460 | — | 0 | 0.0 | 32.7 | 9.9 | 24.0 |
| quiche/cubic | worse | held | 3 | none | ordered-reset | off | client-page | 29 | 486 | — | 1 | 14.1 | 8.2 | 0.0 | 0.0 |
| quiche/cubic | worse | held | 3 | applied64 | ordered-reset | off | client-page | 29 | 460 | — | 1 | 14.7 | 8.8 | 0.0 | 0.2 |
| quiche/cubic | worse | home-end | 3 | none | page-reset | off | client-page | 29 | 1366 | — | 3 | 8.2 | 8.2 | 0.0 | 2.5 |
| quiche/cubic | worse | home-end | 3 | applied64 | page-reset | off | client-page | 29 | 1366 | — | 3 | 8.2 | 8.2 | 0.0 | 2.5 |
| quiche/cubic | worse | home-end | 3 | none | page-drain | off | client-page | 29 | 1366 | — | 0 | 0.0 | 34.5 | 15.8 | 28.8 |
| quiche/cubic | worse | home-end | 3 | applied64 | page-drain | off | client-page | 29 | 1365 | — | 0 | 0.0 | 33.7 | 15.9 | 28.0 |
| quiche/cubic | worse | home-end | 3 | none | ordered-drain | off | client-page | 29 | 1366 | — | 0 | 0.0 | 26.5 | 8.6 | 20.9 |
| quiche/cubic | worse | home-end | 3 | applied64 | ordered-drain | off | client-page | 29 | 1365 | — | 0 | 0.0 | 33.7 | 15.9 | 28.0 |
| quiche/cubic | worse | home-end | 3 | none | ordered-reset | off | client-page | 29 | 1366 | — | 1 | 8.2 | 8.2 | 0.0 | 2.5 |
| quiche/cubic | worse | home-end | 3 | applied64 | ordered-reset | off | client-page | 29 | 1366 | — | 1 | 8.2 | 8.2 | 0.0 | 2.5 |
| quiche/cubic | worse | focus | 3 | none | page-drain | off | client-page | 29 | 232 | — | 0 | 0.0 | 13.7 | 0.0 | 0.0 |
| quiche/cubic | worse | focus | 3 | applied64 | page-drain | off | client-page | 29 | 232 | — | 0 | 0.0 | 11.9 | 0.0 | 0.0 |
| quiche/cubic | worse | focus | 3 | none | ordered-reset | off | client-page | 29 | 232 | — | 1 | 0.0 | 10.5 | 0.0 | 0.0 |
| quiche/cubic | worse | focus | 3 | applied64 | ordered-reset | off | client-page | 29 | 232 | — | 1 | 0.0 | 12.2 | 0.0 | 0.0 |
| quinn/bbr | capped | focus | 3 | none | page-reset | off | client-page | 29 | 282 | 383 | 3 | 729.9 | 1545.8 | 0.0 | 350.0 |
| quinn/bbr | capped | focus | 3 | none | ordered-drain | off | client-page | 29 | 268 | 1117 | 0 | 0.0 | 2275.7 | 789.3 | 1084.5 |
| quinn/bbr | capped | focus | 3 | applied64 | page-reset | off | client-page | 29 | 40 | 85 | 3 | 0.0 | 917.5 | 0.0 | 38.6 |
| quinn/bbr | capped | focus | 3 | applied64 | ordered-drain | off | client-page | 29 | 33 | 405 | 0 | 0.0 | 1098.7 | 200.1 | 231.8 |
| quinn/bbr | capped | held | 3 | none | page-reset | off | client-page | 29 | 28 | — | 2 | 0.0 | 111.2 | 0.0 | 64.7 |
| quinn/bbr | capped | held | 3 | applied64 | page-reset | off | client-page | 29 | 28 | — | 3 | 0.0 | 56.3 | 0.0 | 26.3 |
| quinn/bbr | capped | held | 3 | none | page-drain | off | client-page | 29 | 28 | — | 0 | 0.0 | 112.9 | 0.0 | 66.3 |
| quinn/bbr | capped | held | 3 | applied64 | page-drain | off | client-page | 29 | 28 | — | 0 | 0.0 | 80.4 | 24.2 | 50.5 |
| quinn/bbr | capped | held | 3 | none | ordered-drain | off | client-page | 29 | 31 | — | 0 | 0.0 | 106.3 | 0.0 | 77.7 |
| quinn/bbr | capped | held | 3 | applied64 | ordered-drain | off | client-page | 29 | 37 | — | 0 | 0.0 | 72.6 | 24.4 | 60.3 |
| quinn/bbr | capped | held | 3 | none | ordered-reset | off | client-page | 29 | 31 | — | 1 | 0.0 | 105.3 | 0.0 | 76.7 |
| quinn/bbr | capped | held | 3 | applied64 | ordered-reset | off | client-page | 29 | 37 | — | 1 | 0.0 | 48.3 | 0.0 | 35.9 |
| quinn/bbr | capped | home-end | 3 | none | page-reset | off | client-page | 29 | 214 | — | 3 | 196.8 | 2043.0 | 0.0 | 47.6 |
| quinn/bbr | capped | home-end | 3 | applied64 | page-reset | off | client-page | 29 | 40 | — | 3 | 0.0 | 1441.7 | 0.0 | 38.6 |
| quinn/bbr | capped | home-end | 3 | none | page-drain | off | client-page | 29 | 214 | — | 0 | 0.0 | 2726.3 | 401.7 | 730.9 |
| quinn/bbr | capped | home-end | 3 | applied64 | page-drain | off | client-page | 29 | 40 | — | 0 | 0.0 | 2275.7 | 834.0 | 872.5 |
| quinn/bbr | capped | home-end | 3 | none | ordered-drain | off | client-page | 29 | 270 | — | 0 | 0.0 | 3061.5 | 775.6 | 1069.4 |
| quinn/bbr | capped | home-end | 3 | applied64 | ordered-drain | off | client-page | 29 | 33 | — | 0 | 0.0 | 1538.5 | 115.7 | 147.3 |
| quinn/bbr | capped | home-end | 3 | none | ordered-reset | off | client-page | 29 | 270 | — | 1 | 775.6 | 2284.5 | 0.0 | 292.4 |
| quinn/bbr | capped | home-end | 3 | applied64 | ordered-reset | off | client-page | 29 | 33 | — | 1 | 0.0 | 1422.9 | 0.0 | 31.7 |
| quinn/bbr | capped | focus | 3 | none | page-drain | off | client-page | 29 | 282 | 484 | 0 | 0.0 | 2275.7 | 729.9 | 1079.9 |
| quinn/bbr | capped | focus | 3 | applied64 | page-drain | off | client-page | 29 | 40 | 613 | 0 | 0.0 | 1538.5 | 621.1 | 659.6 |
| quinn/bbr | capped | focus | 3 | none | ordered-reset | off | client-page | 29 | 268 | 328 | 1 | 789.3 | 1486.4 | 0.0 | 295.2 |
| quinn/bbr | capped | focus | 3 | applied64 | ordered-reset | off | client-page | 29 | 33 | 85 | 1 | 0.0 | 898.6 | 0.0 | 31.7 |
| quinn/bbr | phone | focus | 3 | none | page-reset | off | client-page | 29 | 826 | 1037 | 3 | 658.6 | 165.0 | 0.0 | 0.0 |
| quinn/bbr | phone | focus | 3 | none | ordered-drain | off | client-page | 29 | 1270 | 4270 | 0 | 0.0 | 1098.7 | 652.4 | 952.6 |
| quinn/bbr | phone | focus | 3 | applied64 | page-reset | off | client-page | 29 | 542 | 1109 | 3 | 0.0 | 176.5 | 0.0 | 48.4 |
| quinn/bbr | phone | focus | 3 | applied64 | ordered-drain | off | client-page | 29 | 158 | 2349 | 0 | 0.0 | 340.1 | 160.2 | 209.2 |
| quinn/bbr | phone | held | 3 | none | page-reset | off | client-page | 29 | 811 | — | 3 | 0.0 | 63.9 | 0.0 | 63.9 |
| quinn/bbr | phone | held | 3 | applied64 | page-reset | off | client-page | 29 | 151 | — | 3 | 0.0 | 34.7 | 0.0 | 30.5 |
| quinn/bbr | phone | held | 3 | none | page-drain | off | client-page | 29 | 1372 | — | 0 | 0.0 | 220.2 | 0.0 | 220.2 |
| quinn/bbr | phone | held | 3 | applied64 | page-drain | off | client-page | 29 | 151 | — | 0 | 0.0 | 57.7 | 1.0 | 53.5 |
| quinn/bbr | phone | held | 3 | none | ordered-drain | off | client-page | 29 | 729 | — | 0 | 0.0 | 220.2 | 0.0 | 200.9 |
| quinn/bbr | phone | held | 3 | applied64 | ordered-drain | off | client-page | 29 | 151 | — | 0 | 0.0 | 42.2 | 3.6 | 3.6 |
| quinn/bbr | phone | held | 3 | none | ordered-reset | off | client-page | 29 | 615 | — | 1 | 0.0 | 45.5 | 0.0 | 26.3 |
| quinn/bbr | phone | held | 3 | applied64 | ordered-reset | off | client-page | 29 | 151 | — | 1 | 0.0 | 38.7 | 0.0 | 0.0 |
| quinn/bbr | phone | home-end | 3 | none | page-reset | off | client-page | 29 | 865 | — | 3 | 506.2 | 342.5 | 0.0 | 175.1 |
| quinn/bbr | phone | home-end | 3 | applied64 | page-reset | off | client-page | 29 | 151 | — | 3 | 0.0 | 257.7 | 0.0 | 39.9 |
| quinn/bbr | phone | home-end | 3 | none | page-drain | off | client-page | 29 | 1985 | — | 0 | 0.0 | 1098.7 | 506.2 | 931.3 |
| quinn/bbr | phone | home-end | 3 | applied64 | page-drain | off | client-page | 29 | 151 | — | 0 | 0.0 | 965.3 | 773.2 | 747.5 |
| quinn/bbr | phone | home-end | 3 | none | ordered-drain | off | client-page | 29 | 1260 | — | 0 | 0.0 | 1098.7 | 481.4 | 950.1 |
| quinn/bbr | phone | home-end | 3 | applied64 | ordered-drain | off | client-page | 29 | 151 | — | 0 | 0.0 | 340.1 | 93.4 | 126.7 |
| quinn/bbr | phone | home-end | 3 | none | ordered-reset | off | client-page | 29 | 856 | — | 1 | 481.4 | 339.2 | 0.0 | 190.7 |
| quinn/bbr | phone | home-end | 3 | applied64 | ordered-reset | off | client-page | 29 | 151 | — | 1 | 0.0 | 240.0 | 0.0 | 26.5 |
| quinn/bbr | phone | focus | 3 | none | page-drain | off | client-page | 29 | 872 | 1193 | 0 | 0.0 | 1098.7 | 658.6 | 933.7 |
| quinn/bbr | phone | focus | 3 | applied64 | page-drain | off | client-page | 29 | 478 | 4844 | 0 | 0.0 | 911.5 | 771.9 | 783.4 |
| quinn/bbr | phone | focus | 3 | none | ordered-reset | off | client-page | 29 | 866 | 842 | 1 | 652.4 | 148.6 | 0.0 | 2.5 |
| quinn/bbr | phone | focus | 3 | applied64 | ordered-reset | off | client-page | 29 | 158 | 761 | 1 | 16.6 | 171.6 | 0.0 | 40.6 |
| quinn/bbr | worse | focus | 3 | none | page-reset | off | client-page | 29 | 622 | 2064 | 3 | 1043.5 | 55.2 | 0.0 | 52.4 |
| quinn/bbr | worse | focus | 3 | none | ordered-drain | off | client-page | 29 | 640 | — | 0 | 0.0 | 411.8 | 952.9 | 409.0 |
| quinn/bbr | worse | focus | 3 | applied64 | page-reset | off | client-page | 29 | 622 | 2332 | 3 | 10.3 | 55.2 | 0.0 | 52.4 |
| quinn/bbr | worse | focus | 3 | applied64 | ordered-drain | off | client-page | 29 | 617 | — | 0 | 0.0 | 367.0 | 284.2 | 337.3 |
| quinn/bbr | worse | held | 3 | none | page-reset | off | client-page | 29 | 811 | — | 3 | 0.0 | 24.0 | 0.0 | 24.0 |
| quinn/bbr | worse | held | 3 | applied64 | page-reset | off | client-page | 29 | 840 | — | 3 | 0.0 | 22.7 | 0.0 | 10.0 |
| quinn/bbr | worse | held | 3 | none | page-drain | off | client-page | 29 | 810 | — | 0 | 0.0 | 100.4 | 0.0 | 100.4 |
| quinn/bbr | worse | held | 3 | applied64 | page-drain | off | client-page | 29 | 1875 | — | 0 | 0.0 | 75.8 | 3.2 | 63.1 |
| quinn/bbr | worse | held | 3 | none | ordered-drain | off | client-page | 29 | 1191 | — | 0 | 0.0 | 100.4 | 0.0 | 72.3 |
| quinn/bbr | worse | held | 3 | applied64 | ordered-drain | off | client-page | 29 | 620 | — | 0 | 0.0 | 75.8 | 13.0 | 13.0 |
| quinn/bbr | worse | held | 3 | none | ordered-reset | off | client-page | 29 | 645 | — | 1 | 0.0 | 30.9 | 0.0 | 2.8 |
| quinn/bbr | worse | held | 3 | applied64 | ordered-reset | off | client-page | 29 | 620 | — | 1 | 0.0 | 62.8 | 0.0 | 0.0 |
| quinn/bbr | worse | home-end | 3 | none | page-reset | off | client-page | 29 | 419 | — | 3 | 989.0 | 90.0 | 0.0 | 29.5 |
| quinn/bbr | worse | home-end | 3 | applied64 | page-reset | off | client-page | 29 | 815 | — | 3 | 0.0 | 135.0 | 0.0 | 60.0 |
| quinn/bbr | worse | home-end | 3 | none | page-drain | off | client-page | 29 | 419 | — | 0 | 0.0 | 274.2 | 927.6 | 213.7 |
| quinn/bbr | worse | home-end | 3 | applied64 | page-drain | off | client-page | 29 | 925 | — | 0 | 0.0 | 329.6 | 237.8 | 254.6 |
| quinn/bbr | worse | home-end | 3 | none | ordered-drain | off | client-page | 29 | 425 | — | 0 | 0.0 | 406.2 | 905.2 | 344.9 |
| quinn/bbr | worse | home-end | 3 | applied64 | ordered-drain | off | client-page | 29 | 798 | — | 0 | 0.0 | 340.1 | 204.4 | 263.0 |
| quinn/bbr | worse | home-end | 3 | none | ordered-reset | off | client-page | 29 | 425 | — | 1 | 992.6 | 86.4 | 0.0 | 25.1 |
| quinn/bbr | worse | home-end | 3 | applied64 | ordered-reset | off | client-page | 29 | 798 | — | 1 | 0.0 | 135.8 | 0.0 | 58.7 |
| quinn/bbr | worse | focus | 3 | none | page-drain | off | client-page | 29 | 622 | 5148 | 0 | 0.0 | 493.2 | 1011.0 | 490.4 |
| quinn/bbr | worse | focus | 3 | applied64 | page-drain | off | client-page | 29 | 623 | — | 0 | 0.0 | 325.7 | 301.2 | 306.5 |
| quinn/bbr | worse | focus | 3 | none | ordered-reset | off | client-page | 29 | 640 | 2060 | 1 | 1042.7 | 55.9 | 0.0 | 53.1 |
| quinn/bbr | worse | focus | 3 | applied64 | ordered-reset | off | client-page | 29 | 640 | 2362 | 1 | 9.6 | 55.9 | 0.0 | 53.1 |
| quiche/bbr2 | capped | focus | 3 | none | page-reset | off | client-page | 29 | 278 | 405 | 3 | 35.0 | 956.1 | 0.0 | 103.7 |
| quiche/bbr2 | capped | focus | 3 | none | ordered-drain | off | client-page | 29 | 278 | 826 | 0 | 0.0 | 1098.7 | 142.6 | 246.3 |
| quiche/bbr2 | capped | focus | 3 | applied64 | page-reset | off | client-page | 29 | 33 | 86 | 3 | 0.0 | 848.2 | 0.0 | 30.1 |
| quiche/bbr2 | capped | focus | 3 | applied64 | ordered-drain | off | client-page | 29 | 33 | 474 | 0 | 0.0 | 1098.7 | 250.4 | 280.5 |
| quiche/bbr2 | capped | held | 3 | none | page-reset | off | client-page | 29 | 166 | — | 3 | 0.7 | 91.0 | 0.0 | 85.2 |
| quiche/bbr2 | capped | held | 3 | applied64 | page-reset | off | client-page | 29 | 29 | — | 3 | 0.0 | 46.3 | 0.0 | 23.4 |
| quiche/bbr2 | capped | held | 3 | none | page-drain | off | client-page | 29 | 167 | — | 0 | 0.0 | 95.6 | 4.4 | 91.0 |
| quiche/bbr2 | capped | held | 3 | applied64 | page-drain | off | client-page | 29 | 29 | — | 0 | 0.0 | 80.4 | 34.1 | 57.5 |
| quiche/bbr2 | capped | held | 3 | none | ordered-drain | off | client-page | 29 | 164 | — | 0 | 0.0 | 95.6 | 3.4 | 89.8 |
| quiche/bbr2 | capped | held | 3 | applied64 | ordered-drain | off | client-page | 29 | 30 | — | 0 | 0.0 | 64.8 | 37.4 | 64.7 |
| quiche/bbr2 | capped | held | 3 | none | ordered-reset | off | client-page | 29 | 164 | — | 1 | 1.3 | 91.2 | 0.0 | 85.4 |
| quiche/bbr2 | capped | held | 3 | applied64 | ordered-reset | off | client-page | 29 | 30 | — | 1 | 0.0 | 27.4 | 0.0 | 27.3 |
| quiche/bbr2 | capped | home-end | 3 | none | page-reset | off | client-page | 29 | 278 | — | 3 | 47.6 | 1225.7 | 0.0 | 102.5 |
| quiche/bbr2 | capped | home-end | 3 | applied64 | page-reset | off | client-page | 29 | 33 | — | 3 | 0.0 | 1372.5 | 0.0 | 30.1 |
| quiche/bbr2 | capped | home-end | 3 | none | page-drain | off | client-page | 29 | 277 | — | 0 | 0.0 | 1538.5 | 312.0 | 415.5 |
| quiche/bbr2 | capped | home-end | 3 | applied64 | page-drain | off | client-page | 29 | 33 | — | 0 | 0.0 | 2275.7 | 903.2 | 933.3 |
| quiche/bbr2 | capped | home-end | 3 | none | ordered-drain | off | client-page | 29 | 277 | — | 0 | 0.0 | 1538.5 | 312.0 | 415.6 |
| quiche/bbr2 | capped | home-end | 3 | applied64 | ordered-drain | off | client-page | 29 | 33 | — | 0 | 0.0 | 1538.5 | 166.0 | 196.1 |
| quiche/bbr2 | capped | home-end | 3 | none | ordered-reset | off | client-page | 29 | 277 | — | 1 | 46.3 | 1225.7 | 0.0 | 102.7 |
| quiche/bbr2 | capped | home-end | 3 | applied64 | ordered-reset | off | client-page | 29 | 33 | — | 1 | 0.0 | 1372.5 | 0.0 | 30.1 |
| quiche/bbr2 | capped | focus | 3 | none | page-drain | off | client-page | 29 | 278 | 801 | 0 | 0.0 | 1098.7 | 142.5 | 246.2 |
| quiche/bbr2 | capped | focus | 3 | applied64 | page-drain | off | client-page | 29 | 33 | 704 | 0 | 0.0 | 1538.5 | 690.3 | 720.4 |
| quiche/bbr2 | capped | focus | 3 | none | ordered-reset | off | client-page | 29 | 278 | 405 | 1 | 34.0 | 956.0 | 0.0 | 103.7 |
| quiche/bbr2 | capped | focus | 3 | applied64 | ordered-reset | off | client-page | 29 | 33 | 86 | 1 | 0.0 | 848.2 | 0.0 | 30.1 |
| quiche/bbr2 | phone | focus | 3 | none | page-reset | off | client-page | 29 | 162 | 917 | 3 | 5.3 | 56.2 | 0.0 | 12.6 |
| quiche/bbr2 | phone | focus | 3 | none | ordered-drain | off | client-page | 29 | 162 | 2557 | 0 | 0.0 | 340.1 | 267.7 | 296.5 |
| quiche/bbr2 | phone | focus | 3 | applied64 | page-reset | off | client-page | 29 | 791 | 978 | 3 | 5.5 | 50.4 | 0.0 | 6.9 |
| quiche/bbr2 | phone | focus | 3 | applied64 | ordered-drain | off | client-page | 29 | 466 | 3503 | 0 | 0.0 | 340.1 | 267.6 | 296.6 |
| quiche/bbr2 | phone | held | 3 | none | page-reset | off | client-page | 29 | 151 | — | 2 | 0.0 | 52.7 | 0.0 | 2.4 |
| quiche/bbr2 | phone | held | 3 | applied64 | page-reset | off | client-page | 29 | 450 | — | 2 | 0.0 | 87.7 | 0.0 | 21.0 |
| quiche/bbr2 | phone | held | 3 | none | page-drain | off | client-page | 29 | 340 | — | 0 | 0.0 | 99.9 | 0.0 | 99.9 |
| quiche/bbr2 | phone | held | 3 | applied64 | page-drain | off | client-page | 29 | 450 | — | 0 | 0.0 | 113.5 | 0.0 | 46.9 |
| quiche/bbr2 | phone | held | 3 | none | ordered-drain | off | client-page | 29 | 455 | — | 0 | 0.0 | 86.8 | 0.0 | 62.2 |
| quiche/bbr2 | phone | held | 3 | applied64 | ordered-drain | off | client-page | 29 | 407 | — | 0 | 0.0 | 59.0 | 14.1 | 31.2 |
| quiche/bbr2 | phone | held | 3 | none | ordered-reset | off | client-page | 29 | 278 | — | 1 | 0.0 | 85.1 | 0.0 | 60.4 |
| quiche/bbr2 | phone | held | 3 | applied64 | ordered-reset | off | client-page | 29 | 371 | — | 1 | 0.0 | 92.9 | 0.0 | 49.0 |
| quiche/bbr2 | phone | home-end | 3 | none | page-reset | off | client-page | 29 | 335 | — | 3 | 21.6 | 119.6 | 0.0 | 40.9 |
| quiche/bbr2 | phone | home-end | 3 | applied64 | page-reset | off | client-page | 29 | 178 | — | 3 | 0.0 | 154.1 | 0.0 | 65.5 |
| quiche/bbr2 | phone | home-end | 3 | none | page-drain | off | client-page | 29 | 335 | — | 0 | 0.0 | 340.1 | 157.1 | 261.4 |
| quiche/bbr2 | phone | home-end | 3 | applied64 | page-drain | off | client-page | 29 | 152 | — | 0 | 0.0 | 340.1 | 206.8 | 272.4 |
| quiche/bbr2 | phone | home-end | 3 | none | ordered-drain | off | client-page | 29 | 366 | — | 0 | 0.0 | 340.1 | 158.5 | 260.3 |
| quiche/bbr2 | phone | home-end | 3 | applied64 | ordered-drain | off | client-page | 29 | 152 | — | 0 | 0.0 | 340.1 | 206.9 | 272.4 |
| quiche/bbr2 | phone | home-end | 3 | none | ordered-reset | off | client-page | 29 | 161 | — | 1 | 23.8 | 179.7 | 0.0 | 93.5 |
| quiche/bbr2 | phone | home-end | 3 | applied64 | ordered-reset | off | client-page | 29 | 152 | — | 1 | 0.0 | 133.2 | 0.0 | 65.5 |
| quiche/bbr2 | phone | focus | 3 | none | page-drain | off | client-page | 29 | 162 | 2559 | 0 | 0.0 | 340.1 | 267.7 | 296.5 |
| quiche/bbr2 | phone | focus | 3 | applied64 | page-drain | off | client-page | 29 | 466 | 2214 | 0 | 0.0 | 340.1 | 267.5 | 296.6 |
| quiche/bbr2 | phone | focus | 3 | none | ordered-reset | off | client-page | 29 | 162 | 924 | 1 | 5.3 | 56.2 | 0.0 | 12.6 |
| quiche/bbr2 | phone | focus | 3 | applied64 | ordered-reset | off | client-page | 29 | 802 | 995 | 1 | 5.8 | 50.4 | 0.0 | 6.9 |
| quiche/bbr2 | worse | focus | 3 | none | page-reset | off | client-page | 29 | 236 | 3667 | 3 | 0.0 | 0.0 | 0.0 | 0.0 |
| quiche/bbr2 | worse | focus | 3 | none | ordered-drain | off | client-page | 29 | 236 | 3667 | 0 | 0.0 | 0.0 | 0.0 | 0.0 |
| quiche/bbr2 | worse | focus | 3 | applied64 | page-reset | off | client-page | 29 | 236 | 3440 | 3 | 0.0 | 0.0 | 0.0 | 0.0 |
| quiche/bbr2 | worse | focus | 3 | applied64 | ordered-drain | off | client-page | 29 | 236 | 3439 | 0 | 0.0 | 0.0 | 0.0 | 0.0 |
| quiche/bbr2 | worse | held | 3 | none | page-reset | off | client-page | 29 | 2059 | — | 3 | 11.8 | 37.1 | 0.0 | 9.4 |
| quiche/bbr2 | worse | held | 3 | applied64 | page-reset | off | client-page | 29 | 2878 | — | 3 | 8.9 | 23.8 | 0.0 | 13.3 |
| quiche/bbr2 | worse | held | 3 | none | page-drain | off | client-page | 29 | 2059 | — | 0 | 0.0 | 90.6 | 11.8 | 62.9 |
| quiche/bbr2 | worse | held | 3 | applied64 | page-drain | off | client-page | 29 | 3629 | — | 0 | 0.0 | 90.6 | 9.7 | 54.2 |
| quiche/bbr2 | worse | held | 3 | none | ordered-drain | off | client-page | 29 | 2730 | — | 0 | 0.0 | 83.7 | 40.8 | 70.1 |
| quiche/bbr2 | worse | held | 3 | applied64 | ordered-drain | off | client-page | 29 | 3530 | — | 0 | 0.0 | 90.6 | 7.8 | 67.6 |
| quiche/bbr2 | worse | held | 3 | none | ordered-reset | off | client-page | 29 | 3390 | — | 1 | 19.1 | 7.5 | 0.0 | 0.0 |
| quiche/bbr2 | worse | held | 3 | applied64 | ordered-reset | off | client-page | 29 | 3294 | — | 1 | 3.7 | 50.8 | 0.0 | 27.8 |
| quiche/bbr2 | worse | home-end | 3 | none | page-reset | off | client-page | 29 | 602 | — | 3 | 1.6 | 14.3 | 0.0 | 14.3 |
| quiche/bbr2 | worse | home-end | 3 | applied64 | page-reset | off | client-page | 29 | 602 | — | 3 | 1.6 | 14.3 | 0.0 | 14.3 |
| quiche/bbr2 | worse | home-end | 3 | none | page-drain | off | client-page | 29 | 602 | — | 0 | 0.0 | 109.1 | 120.8 | 109.1 |
| quiche/bbr2 | worse | home-end | 3 | applied64 | page-drain | off | client-page | 29 | 602 | — | 0 | 0.0 | 97.8 | 104.7 | 97.8 |
| quiche/bbr2 | worse | home-end | 3 | none | ordered-drain | off | client-page | 29 | 602 | — | 0 | 0.0 | 83.9 | 102.7 | 83.9 |
| quiche/bbr2 | worse | home-end | 3 | applied64 | ordered-drain | off | client-page | 29 | 602 | — | 0 | 0.0 | 116.5 | 120.8 | 116.5 |
| quiche/bbr2 | worse | home-end | 3 | none | ordered-reset | off | client-page | 29 | 602 | — | 1 | 1.6 | 15.2 | 0.0 | 15.2 |
| quiche/bbr2 | worse | home-end | 3 | applied64 | ordered-reset | off | client-page | 29 | 602 | — | 1 | 1.6 | 15.2 | 0.0 | 15.2 |
| quiche/bbr2 | worse | focus | 3 | none | page-drain | off | client-page | 29 | 236 | 3667 | 0 | 0.0 | 0.0 | 0.0 | 0.0 |
| quiche/bbr2 | worse | focus | 3 | applied64 | page-drain | off | client-page | 29 | 236 | 3439 | 0 | 0.0 | 0.0 | 0.0 | 0.0 |
| quiche/bbr2 | worse | focus | 3 | none | ordered-reset | off | client-page | 29 | 236 | 3667 | 1 | 0.0 | 0.0 | 0.0 | 0.0 |
| quiche/bbr2 | worse | focus | 3 | applied64 | ordered-reset | off | client-page | 29 | 236 | 3439 | 1 | 0.0 | 0.0 | 0.0 | 0.0 |

## Large pages, outage, rate change and fanout

| Engine/CC | Link | Gesture | K | Budget | Layout | Background | Wire unit | Seed | First page | Live p50/p99 | At break bytes | At return bytes | Page after return | First new live after return | Stage at cutoff kB | Waiting KiB | Debt KiB | Background jobs finished |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quinn/cubic | capped | heavy | 3 | none | page-reset | off | client-page | 29 | 270 | 26/44 | — | — | — | — | 137.0 | 122.7 | 133.8 | 0 |
| quinn/cubic | capped | heavy | 3 | none | ordered-drain | off | client-page | 29 | 270 | 26/44 | — | — | — | — | 137.0 | 122.7 | 133.8 | 0 |
| quinn/cubic | capped | heavy | 3 | applied64 | page-reset | off | client-page | 29 | 289 | 26/41 | — | — | — | — | 137.0 | 52.9 | 64.0 | 0 |
| quinn/cubic | capped | heavy | 3 | applied64 | ordered-drain | off | client-page | 29 | 289 | 26/41 | — | — | — | — | 137.0 | 52.9 | 64.0 | 0 |
| quinn/cubic | capped | rate-drop | 3 | none | page-reset | off | client-page | 29 | 1229 | 27/442 | 31043 | 137000 | 0 | 46 | 137.0 | 122.7 | 133.8 | 0 |
| quinn/cubic | capped | rate-drop | 3 | none | ordered-drain | off | client-page | 29 | 1229 | 27/442 | 31043 | 137000 | 0 | 46 | 137.0 | 122.7 | 133.8 | 0 |
| quinn/cubic | capped | rate-drop | 3 | applied64 | page-reset | off | client-page | 29 | 1236 | 27/736 | 31043 | 137000 | 0 | 46 | 137.0 | 52.9 | 64.0 | 0 |
| quinn/cubic | capped | rate-drop | 3 | applied64 | ordered-drain | off | client-page | 29 | 1236 | 27/736 | 31043 | 137000 | 0 | 46 | 137.0 | 52.9 | 64.0 | 0 |
| quinn/cubic | capped | outage | 3 | none | page-reset | off | client-page | 29 | 7141 | 2144/6529 | 31043 | 31043 | 2011 | 1690 | 137.0 | 122.7 | 133.8 | 0 |
| quinn/cubic | capped | outage | 3 | none | ordered-drain | off | client-page | 29 | 7141 | 2144/6529 | 31043 | 31043 | 2011 | 1690 | 137.0 | 122.7 | 133.8 | 0 |
| quinn/cubic | capped | outage | 3 | applied64 | page-reset | off | client-page | 29 | 7141 | 2144/6529 | 31043 | 31043 | 2011 | 1690 | 137.0 | 52.9 | 64.0 | 0 |
| quinn/cubic | capped | outage | 3 | applied64 | ordered-drain | off | client-page | 29 | 7141 | 2144/6529 | 31043 | 31043 | 2011 | 1690 | 137.0 | 52.9 | 64.0 | 0 |
| quinn/cubic | capped | fanout | 3 | none | page-reset | unbounded | client-page | 29 | 272 | 246/773 | — | — | — | — | 137.0 | 3150.4 | 3161.5 | 31 |
| quinn/cubic | capped | fanout | 3 | none | ordered-drain | unbounded | client-page | 29 | 272 | 246/773 | — | — | — | — | 137.0 | 3150.4 | 3161.5 | 31 |
| quinn/cubic | capped | fanout | 3 | applied64 | page-reset | unbounded | client-page | 29 | 513 | 26/42 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/cubic | capped | fanout | 3 | applied64 | ordered-drain | unbounded | client-page | 29 | 513 | 26/42 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/cubic | capped | fanout | 3 | none | page-reset | window | client-page | 29 | 272 | 26/60 | — | — | — | — | 137.0 | 186.7 | 197.8 | 31 |
| quinn/cubic | capped | fanout | 3 | applied64 | page-reset | window | client-page | 29 | 513 | 26/42 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/cubic | capped | fanout | 3 | none | page-reset | idle | client-page | 29 | 270 | 26/78 | — | — | — | — | 137.0 | 122.7 | 133.8 | 31 |
| quinn/cubic | capped | fanout | 3 | applied64 | page-reset | idle | client-page | 29 | 289 | 26/68 | — | — | — | — | 137.0 | 52.9 | 64.0 | 31 |
| quinn/cubic | capped | heavy | 3 | atomic64 | page-reset | off | client-page | 29 | — | 26/26 | — | — | — | — | 65.5 | 52.9 | 64.0 | 0 |
| quinn/cubic | phone | heavy | 3 | none | page-reset | off | client-page | 29 | 1709 | 195/605 | — | — | — | — | 137.0 | 124.1 | 133.8 | 0 |
| quinn/cubic | phone | heavy | 3 | none | ordered-drain | off | client-page | 29 | 1709 | 195/605 | — | — | — | — | 137.0 | 124.1 | 133.8 | 0 |
| quinn/cubic | phone | heavy | 3 | applied64 | page-reset | off | client-page | 29 | 1795 | 216/831 | — | — | — | — | 137.0 | 54.3 | 64.0 | 0 |
| quinn/cubic | phone | heavy | 3 | applied64 | ordered-drain | off | client-page | 29 | 1795 | 216/831 | — | — | — | — | 137.0 | 54.3 | 64.0 | 0 |
| quinn/cubic | phone | rate-drop | 3 | none | page-reset | off | client-page | 29 | 5820 | 573/1839 | 18562 | 113432 | 170 | 172 | 137.0 | 124.1 | 133.8 | 0 |
| quinn/cubic | phone | rate-drop | 3 | none | ordered-drain | off | client-page | 29 | 5820 | 573/1839 | 18562 | 113432 | 170 | 172 | 137.0 | 124.1 | 133.8 | 0 |
| quinn/cubic | phone | rate-drop | 3 | applied64 | page-reset | off | client-page | 29 | 5820 | 535/1864 | 18562 | 113412 | 170 | 172 | 137.0 | 54.3 | 64.0 | 0 |
| quinn/cubic | phone | rate-drop | 3 | applied64 | ordered-drain | off | client-page | 29 | 5820 | 535/1864 | 18562 | 113412 | 170 | 172 | 137.0 | 54.3 | 64.0 | 0 |
| quinn/cubic | phone | outage | 3 | none | page-reset | off | client-page | 29 | 12722 | 1055/6643 | 18562 | 18562 | 7072 | 2560 | 137.0 | 124.1 | 133.8 | 0 |
| quinn/cubic | phone | outage | 3 | none | ordered-drain | off | client-page | 29 | 12722 | 1055/6643 | 18562 | 18562 | 7072 | 2560 | 137.0 | 124.1 | 133.8 | 0 |
| quinn/cubic | phone | outage | 3 | applied64 | page-reset | off | client-page | 29 | 12503 | 1158/6632 | 18562 | 18562 | 6853 | 2552 | 137.0 | 64.0 | 64.0 | 0 |
| quinn/cubic | phone | outage | 3 | applied64 | ordered-drain | off | client-page | 29 | 12503 | 1158/6632 | 18562 | 18562 | 6853 | 2552 | 137.0 | 64.0 | 64.0 | 0 |
| quinn/cubic | phone | fanout | 3 | none | page-reset | unbounded | client-page | 29 | 1712 | 608/45737 | — | — | — | — | 137.0 | 3151.8 | 3161.5 | 0 |
| quinn/cubic | phone | fanout | 3 | none | ordered-drain | unbounded | client-page | 29 | 1712 | 608/45737 | — | — | — | — | 137.0 | 3151.8 | 3161.5 | 0 |
| quinn/cubic | phone | fanout | 3 | applied64 | page-reset | unbounded | client-page | 29 | 2940 | 235/2587 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/cubic | phone | fanout | 3 | applied64 | ordered-drain | unbounded | client-page | 29 | 2940 | 235/2587 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/cubic | phone | fanout | 3 | none | page-reset | window | client-page | 29 | 1712 | 242/2642 | — | — | — | — | 137.0 | 188.1 | 197.8 | 31 |
| quinn/cubic | phone | fanout | 3 | applied64 | page-reset | window | client-page | 29 | 2940 | 235/2587 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/cubic | phone | fanout | 3 | none | page-reset | idle | client-page | 29 | 1709 | 221/1645 | — | — | — | — | 137.0 | 124.1 | 133.8 | 31 |
| quinn/cubic | phone | fanout | 3 | applied64 | page-reset | idle | client-page | 29 | 1795 | 215/1911 | — | — | — | — | 137.0 | 61.5 | 64.0 | 31 |
| quinn/cubic | phone | heavy | 3 | atomic64 | page-reset | off | client-page | 29 | — | 466/42325 | — | — | — | — | 65.5 | 54.3 | 64.0 | 0 |
| quinn/cubic | worse | heavy | 3 | none | page-reset | off | client-page | 29 | 64048 | 12349/28973 | — | — | — | — | 137.0 | 125.5 | 133.8 | 0 |
| quinn/cubic | worse | heavy | 3 | none | ordered-drain | off | client-page | 29 | 64048 | 12349/28973 | — | — | — | — | 137.0 | 125.5 | 133.8 | 0 |
| quinn/cubic | worse | heavy | 3 | applied64 | page-reset | off | client-page | 29 | 19399 | 578/3029 | — | — | — | — | 137.0 | 58.9 | 64.0 | 0 |
| quinn/cubic | worse | heavy | 3 | applied64 | ordered-drain | off | client-page | 29 | 19399 | 578/3029 | — | — | — | — | 137.0 | 58.9 | 64.0 | 0 |
| quinn/cubic | worse | rate-drop | 3 | none | page-reset | off | client-page | 29 | 19077 | 771/5766 | 0 | 34081 | 13127 | 365 | 137.0 | 125.5 | 133.8 | 0 |
| quinn/cubic | worse | rate-drop | 3 | none | ordered-drain | off | client-page | 29 | 19077 | 771/5766 | 0 | 34081 | 13127 | 365 | 137.0 | 125.5 | 133.8 | 0 |
| quinn/cubic | worse | rate-drop | 3 | applied64 | page-reset | off | client-page | 29 | 19141 | 676/2632 | 0 | 28490 | 13191 | 1100 | 137.0 | 59.5 | 64.0 | 0 |
| quinn/cubic | worse | rate-drop | 3 | applied64 | ordered-drain | off | client-page | 29 | 19141 | 676/2632 | 0 | 28490 | 13191 | 1100 | 137.0 | 59.5 | 64.0 | 0 |
| quinn/cubic | worse | outage | 3 | none | page-reset | off | client-page | 29 | 29827 | 1992/12440 | 0 | 0 | 23877 | 8528 | 137.0 | 133.8 | 133.8 | 0 |
| quinn/cubic | worse | outage | 3 | none | ordered-drain | off | client-page | 29 | 29827 | 1992/12440 | 0 | 0 | 23877 | 8528 | 137.0 | 133.8 | 133.8 | 0 |
| quinn/cubic | worse | outage | 3 | applied64 | page-reset | off | client-page | 29 | 35850 | 2562/12376 | 0 | 0 | 29900 | 8528 | 137.0 | 64.0 | 64.0 | 0 |
| quinn/cubic | worse | outage | 3 | applied64 | ordered-drain | off | client-page | 29 | 35850 | 2562/12376 | 0 | 0 | 29900 | 8528 | 137.0 | 64.0 | 64.0 | 0 |
| quinn/cubic | worse | fanout | 3 | none | page-reset | unbounded | client-page | 29 | 64054 | 2337/28609† | — | — | — | — | 137.0 | 3153.2 | 3161.5 | 0 |
| quinn/cubic | worse | fanout | 3 | none | ordered-drain | unbounded | client-page | 29 | 64054 | 2337/28609† | — | — | — | — | 137.0 | 3153.2 | 3161.5 | 0 |
| quinn/cubic | worse | fanout | 3 | applied64 | page-reset | unbounded | client-page | 29 | 18225 | 518/5233† | — | — | — | — | 137.0 | 64.0 | 64.0 | 8 |
| quinn/cubic | worse | fanout | 3 | applied64 | ordered-drain | unbounded | client-page | 29 | 18225 | 518/5233† | — | — | — | — | 137.0 | 64.0 | 64.0 | 8 |
| quinn/cubic | worse | fanout | 3 | none | page-reset | window | client-page | 29 | 64054 | 1048/28459 | — | — | — | — | 137.0 | 189.5 | 197.8 | 7 |
| quinn/cubic | worse | fanout | 3 | applied64 | page-reset | window | client-page | 29 | 18225 | 518/5233† | — | — | — | — | 137.0 | 64.0 | 64.0 | 8 |
| quinn/cubic | worse | fanout | 3 | none | page-reset | idle | client-page | 29 | 64048 | 1013/28459 | — | — | — | — | 137.0 | 125.5 | 133.8 | 6 |
| quinn/cubic | worse | fanout | 3 | applied64 | page-reset | idle | client-page | 29 | 19399 | 544/3056 | — | — | — | — | 137.0 | 63.8 | 64.0 | 9 |
| quinn/cubic | worse | heavy | 3 | atomic64 | page-reset | off | client-page | 29 | — | 829/10372 | — | — | — | — | 65.5 | 55.7 | 64.0 | 0 |
| quinn/cubic | capped | heavy | 1 | none | page-reset | off | client-page | 29 | 270 | 26/44 | — | — | — | — | 137.0 | 122.7 | 133.8 | 0 |
| quinn/cubic | capped | heavy | 10 | none | page-reset | off | client-page | 29 | 270 | 26/44 | — | — | — | — | 137.0 | 122.7 | 133.8 | 0 |
| quinn/cubic | phone | heavy | 1 | none | page-reset | off | client-page | 29 | 1709 | 195/605 | — | — | — | — | 137.0 | 124.1 | 133.8 | 0 |
| quinn/cubic | phone | heavy | 10 | none | page-reset | off | client-page | 29 | 1709 | 195/605 | — | — | — | — | 137.0 | 124.1 | 133.8 | 0 |
| quinn/cubic | phone | heavy | 3 | none | page-reset | off | client-page | 83 | 2360 | 153/529 | — | — | — | — | 137.0 | 124.1 | 133.8 | 0 |
| quinn/cubic | phone | heavy | 3 | applied64 | page-reset | off | client-page | 83 | 2398 | 151/750 | — | — | — | — | 137.0 | 54.3 | 64.0 | 0 |
| quinn/cubic | phone | outage | 3 | none | page-reset | off | client-page | 83 | 16104 | 1081/6656 | 18562 | 18562 | 10454 | 4131 | 137.0 | 124.1 | 133.8 | 0 |
| quinn/cubic | phone | outage | 3 | applied64 | page-reset | off | client-page | 83 | 16153 | 1071/6640 | 18562 | 18562 | 10503 | 4132 | 137.0 | 64.0 | 64.0 | 0 |
| quinn/cubic | phone | fanout | 3 | none | page-reset | unbounded | client-page | 83 | 2543 | 279/20448 | — | — | — | — | 137.0 | 3151.8 | 3161.5 | 31 |
| quinn/cubic | phone | fanout | 3 | applied64 | page-reset | unbounded | client-page | 83 | 2983 | 221/757 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/cubic | phone | heavy | 3 | none | page-reset | off | client-page | 181 | 2208 | 151/491 | — | — | — | — | 137.0 | 124.1 | 133.8 | 0 |
| quinn/cubic | phone | heavy | 3 | applied64 | page-reset | off | client-page | 181 | 2208 | 151/491 | — | — | — | — | 137.0 | 54.3 | 64.0 | 0 |
| quinn/cubic | phone | outage | 3 | none | page-reset | off | client-page | 181 | 10455 | 1499/6674 | 15826 | 15826 | 4805 | 2265 | 137.0 | 124.1 | 133.8 | 0 |
| quinn/cubic | phone | outage | 3 | applied64 | page-reset | off | client-page | 181 | 10423 | 1497/6658 | 15826 | 15826 | 4773 | 2249 | 137.0 | 62.6 | 64.0 | 0 |
| quinn/cubic | phone | fanout | 3 | none | page-reset | unbounded | client-page | 181 | 2213 | 235/2351 | — | — | — | — | 137.0 | 3151.8 | 3161.5 | 31 |
| quinn/cubic | phone | fanout | 3 | applied64 | page-reset | unbounded | client-page | 181 | 2520 | 228/1712 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/cubic | worse | heavy | 1 | none | page-reset | off | client-page | 29 | 64048 | 12349/28973 | — | — | — | — | 137.0 | 125.5 | 133.8 | 0 |
| quinn/cubic | worse | heavy | 10 | none | page-reset | off | client-page | 29 | 64048 | 12349/28973 | — | — | — | — | 137.0 | 125.5 | 133.8 | 0 |
| quinn/cubic | worse | heavy | 3 | none | page-reset | off | client-page | 83 | 4548 | 492/1135 | — | — | — | — | 137.0 | 125.8 | 133.8 | 0 |
| quinn/cubic | worse | heavy | 3 | applied64 | page-reset | off | client-page | 83 | 5903 | 583/1489 | — | — | — | — | 137.0 | 56.0 | 64.0 | 0 |
| quinn/cubic | worse | outage | 3 | none | page-reset | off | client-page | 83 | 24724 | 1270/9816 | 11772 | 11772 | 18774 | 6766 | 137.0 | 125.8 | 133.8 | 0 |
| quinn/cubic | worse | outage | 3 | applied64 | page-reset | off | client-page | 83 | 14113 | 796/6162 | 11772 | 11772 | 8163 | 2095 | 137.0 | 64.0 | 64.0 | 0 |
| quinn/cubic | worse | fanout | 3 | none | page-reset | unbounded | client-page | 83 | 4549 | 5080/33534 | — | — | — | — | 137.0 | 3153.5 | 3161.5 | 0 |
| quinn/cubic | worse | fanout | 3 | applied64 | page-reset | unbounded | client-page | 83 | 9668 | 581/4708 | — | — | — | — | 137.0 | 64.0 | 64.0 | 10 |
| quinn/cubic | worse | heavy | 3 | none | page-reset | off | client-page | 181 | 3182 | 595/1349 | — | — | — | — | 137.0 | 125.8 | 133.8 | 0 |
| quinn/cubic | worse | heavy | 3 | applied64 | page-reset | off | client-page | 181 | 3421 | 621/1349 | — | — | — | — | 137.0 | 56.0 | 64.0 | 0 |
| quinn/cubic | worse | outage | 3 | none | page-reset | off | client-page | 181 | 20477 | 1425/10200 | 11772 | 11772 | 14527 | 6452 | 137.0 | 125.8 | 133.8 | 0 |
| quinn/cubic | worse | outage | 3 | applied64 | page-reset | off | client-page | 181 | 11207 | 1055/6187 | 11772 | 11772 | 5257 | 1230 | 137.0 | 64.0 | 64.0 | 0 |
| quinn/cubic | worse | fanout | 3 | none | page-reset | unbounded | client-page | 181 | 3548 | 713/14794 | — | — | — | — | 137.0 | 3153.5 | 3161.5 | 0 |
| quinn/cubic | worse | fanout | 3 | applied64 | page-reset | unbounded | client-page | 181 | 6538 | 630/8751 | — | — | — | — | 137.0 | 64.0 | 64.0 | 10 |
| quinn/cubic | capped | mid-rate | 3 | none | page-reset | off | client-page | 29 | 1229 | 27/442 | 31043 | 137000 | 0 | 46 | 137.0 | 122.7 | 133.8 | 0 |
| quinn/cubic | capped | mid-rate | 3 | applied64 | page-reset | off | client-page | 29 | 1236 | 27/736 | 31043 | 137000 | 0 | 46 | 137.0 | 52.9 | 64.0 | 0 |
| quinn/cubic | capped | mid-outage | 3 | none | page-reset | off | client-page | 29 | 7141 | 2144/6529 | 31043 | 31043 | 2011 | 1690 | 137.0 | 122.7 | 133.8 | 0 |
| quinn/cubic | capped | mid-outage | 3 | applied64 | page-reset | off | client-page | 29 | 7141 | 2144/6529 | 31043 | 31043 | 2011 | 1690 | 137.0 | 52.9 | 64.0 | 0 |
| quinn/cubic | capped | heavy-cluster | 3 | none | page-reset | off | client-page | 29 | 541 | 26/146 | — | — | — | — | 411.0 | 390.3 | 401.4 | 0 |
| quinn/cubic | capped | heavy-cluster | 3 | applied64 | page-reset | off | client-page | 29 | 483 | 26/42 | — | — | — | — | 411.0 | 52.9 | 64.0 | 0 |
| quinn/cubic | phone | mid-rate | 3 | none | page-reset | off | client-page | 29 | 4621 | 502/1340 | 31935 | 137000 | 0 | 216 | 137.0 | 124.1 | 133.8 | 0 |
| quinn/cubic | phone | mid-rate | 3 | applied64 | page-reset | off | client-page | 29 | 5455 | 508/1822 | 31935 | 137000 | 0 | 284 | 137.0 | 54.3 | 64.0 | 0 |
| quinn/cubic | phone | mid-outage | 3 | none | page-reset | off | client-page | 29 | 10353 | 1536/6632 | 31935 | 31935 | 4453 | 2198 | 137.0 | 124.1 | 133.8 | 0 |
| quinn/cubic | phone | mid-outage | 3 | applied64 | page-reset | off | client-page | 29 | 9601 | 1375/6902 | 31935 | 31935 | 3701 | 1941 | 137.0 | 61.9 | 64.0 | 0 |
| quinn/cubic | phone | heavy-cluster | 3 | none | page-reset | off | client-page | 29 | 7457 | 196/654 | — | — | — | — | 411.0 | 391.7 | 401.4 | 0 |
| quinn/cubic | phone | heavy-cluster | 3 | applied64 | page-reset | off | client-page | 29 | 3602 | 189/665 | — | — | — | — | 411.0 | 58.1 | 64.0 | 0 |
| quinn/cubic | worse | mid-rate | 3 | none | page-reset | off | client-page | 29 | 25949 | 850/7780 | 15917 | 53746 | 18649 | 267 | 137.0 | 125.5 | 133.8 | 0 |
| quinn/cubic | worse | mid-rate | 3 | applied64 | page-reset | off | client-page | 29 | 28816 | 692/3939 | 15909 | 51466 | 21516 | 323 | 137.0 | 59.9 | 64.0 | 0 |
| quinn/cubic | worse | mid-outage | 3 | none | page-reset | off | client-page | 29 | 33629 | 1595/9200 | 15917 | 15917 | 26329 | 5852 | 137.0 | 125.5 | 133.8 | 0 |
| quinn/cubic | worse | mid-outage | 3 | applied64 | page-reset | off | client-page | 29 | 31387 | 946/9154 | 15909 | 15909 | 24087 | 5790 | 137.0 | 64.0 | 64.0 | 0 |
| quinn/cubic | worse | heavy-cluster | 3 | none | page-reset | off | client-page | 29 | 74102 | 10040/28884 | — | — | — | — | 411.0 | 393.1 | 401.4 | 0 |
| quinn/cubic | worse | heavy-cluster | 3 | applied64 | page-reset | off | client-page | 29 | 34921 | 521/2886 | — | — | — | — | 411.0 | 64.0 | 64.0 | 0 |
| quiche/cubic | capped | heavy | 3 | none | page-reset | off | client-page | 29 | 267 | 26/42 | — | — | — | — | 137.0 | 11.4 | 54.9 | 0 |
| quiche/cubic | capped | heavy | 3 | none | ordered-drain | off | client-page | 29 | 267 | 26/42 | — | — | — | — | 137.0 | 11.4 | 54.9 | 0 |
| quiche/cubic | capped | heavy | 3 | applied64 | page-reset | off | client-page | 29 | 289 | 26/39 | — | — | — | — | 137.0 | 16.0 | 41.5 | 0 |
| quiche/cubic | capped | heavy | 3 | applied64 | ordered-drain | off | client-page | 29 | 289 | 26/39 | — | — | — | — | 137.0 | 16.0 | 41.5 | 0 |
| quiche/cubic | capped | rate-drop | 3 | none | page-reset | off | client-page | 29 | 1250 | 27/431 | 34435 | 137000 | 0 | 46 | 137.0 | 11.4 | 71.8 | 0 |
| quiche/cubic | capped | rate-drop | 3 | none | ordered-drain | off | client-page | 29 | 1249 | 27/431 | 34435 | 137000 | 0 | 46 | 137.0 | 11.4 | 71.8 | 0 |
| quiche/cubic | capped | rate-drop | 3 | applied64 | page-reset | off | client-page | 29 | 1257 | 27/433 | 34435 | 137000 | 0 | 46 | 137.0 | 11.4 | 61.7 | 0 |
| quiche/cubic | capped | rate-drop | 3 | applied64 | ordered-drain | off | client-page | 29 | 1257 | 27/433 | 34435 | 137000 | 0 | 46 | 137.0 | 11.4 | 61.7 | 0 |
| quiche/cubic | capped | outage | 3 | none | page-reset | off | client-page | 29 | 7016 | 2095/6466 | 34435 | 34435 | 1886 | 1567 | 137.0 | 19.0 | 34.6 | 0 |
| quiche/cubic | capped | outage | 3 | none | ordered-drain | off | client-page | 29 | 7016 | 2095/6466 | 34435 | 34435 | 1886 | 1567 | 137.0 | 19.0 | 34.6 | 0 |
| quiche/cubic | capped | outage | 3 | applied64 | page-reset | off | client-page | 29 | 7016 | 2095/6466 | 34435 | 34435 | 1886 | 1567 | 137.0 | 19.0 | 34.6 | 0 |
| quiche/cubic | capped | outage | 3 | applied64 | ordered-drain | off | client-page | 29 | 7016 | 2095/6466 | 34435 | 34435 | 1886 | 1567 | 137.0 | 19.0 | 34.6 | 0 |
| quiche/cubic | capped | fanout | 3 | none | page-reset | unbounded | client-page | 29 | 267 | 203/425 | — | — | — | — | 137.0 | 276.3 | 1012.7 | 31 |
| quiche/cubic | capped | fanout | 3 | none | ordered-drain | unbounded | client-page | 29 | 267 | 211/425 | — | — | — | — | 137.0 | 276.1 | 1008.4 | 31 |
| quiche/cubic | capped | fanout | 3 | applied64 | page-reset | unbounded | client-page | 29 | 313 | 26/45 | — | — | — | — | 137.0 | 41.5 | 41.5 | 31 |
| quiche/cubic | capped | fanout | 3 | applied64 | ordered-drain | unbounded | client-page | 29 | 313 | 26/45 | — | — | — | — | 137.0 | 41.5 | 41.5 | 31 |
| quiche/cubic | capped | fanout | 3 | none | page-reset | window | client-page | 29 | 267 | 26/59 | — | — | — | — | 137.0 | 32.8 | 82.7 | 31 |
| quiche/cubic | capped | fanout | 3 | applied64 | page-reset | window | client-page | 29 | 313 | 26/45 | — | — | — | — | 137.0 | 41.5 | 41.5 | 31 |
| quiche/cubic | capped | fanout | 3 | none | page-reset | idle | client-page | 29 | 267 | 26/119 | — | — | — | — | 137.0 | 16.0 | 97.7 | 31 |
| quiche/cubic | capped | fanout | 3 | applied64 | page-reset | idle | client-page | 29 | 289 | 26/70 | — | — | — | — | 137.0 | 16.0 | 64.0 | 31 |
| quiche/cubic | capped | heavy | 3 | atomic64 | page-reset | off | client-page | 29 | — | 26/26 | — | — | — | — | 65.5 | 11.4 | 30.4 | 0 |
| quiche/cubic | phone | heavy | 3 | none | page-reset | off | client-page | 29 | 2799 | 166/617 | — | — | — | — | 137.0 | 14.5 | 48.9 | 0 |
| quiche/cubic | phone | heavy | 3 | none | ordered-drain | off | client-page | 29 | 2562 | 153/593 | — | — | — | — | 137.0 | 17.9 | 53.4 | 0 |
| quiche/cubic | phone | heavy | 3 | applied64 | page-reset | off | client-page | 29 | 2811 | 160/579 | — | — | — | — | 137.0 | 15.5 | 49.7 | 0 |
| quiche/cubic | phone | heavy | 3 | applied64 | ordered-drain | off | client-page | 29 | 2758 | 171/725 | — | — | — | — | 137.0 | 18.2 | 53.0 | 0 |
| quiche/cubic | phone | rate-drop | 3 | none | page-reset | off | client-page | 29 | 7903 | 416/1569 | 15983 | 96421 | 2253 | 452 | 137.0 | 45.5 | 66.9 | 0 |
| quiche/cubic | phone | rate-drop | 3 | none | ordered-drain | off | client-page | 29 | 7903 | 404/1569 | 15983 | 96421 | 2253 | 452 | 137.0 | 45.5 | 66.9 | 0 |
| quiche/cubic | phone | rate-drop | 3 | applied64 | page-reset | off | client-page | 29 | 8502 | 382/1169 | 15983 | 93510 | 2852 | 432 | 137.0 | 42.8 | 61.7 | 0 |
| quiche/cubic | phone | rate-drop | 3 | applied64 | ordered-drain | off | client-page | 29 | 8810 | 353/1491 | 15983 | 93741 | 3160 | 356 | 137.0 | 40.2 | 64.0 | 0 |
| quiche/cubic | phone | outage | 3 | none | page-reset | off | client-page | 29 | 11846 | 491/6868 | 15983 | 15983 | 6196 | 2163 | 137.0 | 39.2 | 77.1 | 0 |
| quiche/cubic | phone | outage | 3 | none | ordered-drain | off | client-page | 29 | 11845 | 466/6868 | 15983 | 15983 | 6195 | 2163 | 137.0 | 39.2 | 77.1 | 0 |
| quiche/cubic | phone | outage | 3 | applied64 | page-reset | off | client-page | 29 | 10916 | 912/6868 | 15983 | 15983 | 5266 | 2163 | 137.0 | 36.5 | 61.8 | 0 |
| quiche/cubic | phone | outage | 3 | applied64 | ordered-drain | off | client-page | 29 | 11160 | 762/6868 | 15983 | 15983 | 5510 | 2163 | 137.0 | 36.5 | 61.8 | 0 |
| quiche/cubic | phone | fanout | 3 | none | page-reset | unbounded | client-page | 29 | 2562 | 258/926 | — | — | — | — | 137.0 | 491.6 | 498.1 | 31 |
| quiche/cubic | phone | fanout | 3 | none | ordered-drain | unbounded | client-page | 29 | 2562 | 239/756 | — | — | — | — | 137.0 | 518.9 | 525.8 | 26 |
| quiche/cubic | phone | fanout | 3 | applied64 | page-reset | unbounded | client-page | 29 | 2758 | 246/815 | — | — | — | — | 137.0 | 61.1 | 64.0 | 27 |
| quiche/cubic | phone | fanout | 3 | applied64 | ordered-drain | unbounded | client-page | 29 | 2758 | 248/775 | — | — | — | — | 137.0 | 60.2 | 64.0 | 26 |
| quiche/cubic | phone | fanout | 3 | none | page-reset | window | client-page | 29 | 2562 | 254/1003 | — | — | — | — | 137.0 | 62.9 | 64.0 | 27 |
| quiche/cubic | phone | fanout | 3 | applied64 | page-reset | window | client-page | 29 | 2750 | 256/721 | — | — | — | — | 137.0 | 62.5 | 64.0 | 24 |
| quiche/cubic | phone | fanout | 3 | none | page-reset | idle | client-page | 29 | 2562 | 213/755 | — | — | — | — | 137.0 | 33.0 | 81.7 | 27 |
| quiche/cubic | phone | fanout | 3 | applied64 | page-reset | idle | client-page | 29 | 2758 | 221/831 | — | — | — | — | 137.0 | 27.0 | 60.6 | 24 |
| quiche/cubic | phone | heavy | 3 | atomic64 | page-reset | off | client-page | 29 | — | 151/678 | — | — | — | — | 65.5 | 10.8 | 42.5 | 0 |
| quiche/cubic | worse | heavy | 3 | none | page-reset | off | client-page | 29 | 20543 | 460/1780 | — | — | — | — | 137.0 | 42.4 | 50.5 | 0 |
| quiche/cubic | worse | heavy | 3 | none | ordered-drain | off | client-page | 29 | 26116 | 460/1730 | — | — | — | — | 137.0 | 51.8 | 56.1 | 0 |
| quiche/cubic | worse | heavy | 3 | applied64 | page-reset | off | client-page | 29 | 26757 | 458/1785 | — | — | — | — | 137.0 | 48.5 | 50.3 | 0 |
| quiche/cubic | worse | heavy | 3 | applied64 | ordered-drain | off | client-page | 29 | 28707 | 536/1714 | — | — | — | — | 137.0 | 48.8 | 50.1 | 0 |
| quiche/cubic | worse | rate-drop | 3 | none | page-reset | off | client-page | 29 | 24905 | 558/2320 | 0 | 15225 | 18955 | 1605 | 137.0 | 50.4 | 55.3 | 0 |
| quiche/cubic | worse | rate-drop | 3 | none | ordered-drain | off | client-page | 29 | 28757 | 570/2270 | 0 | 15230 | 22807 | 1606 | 137.0 | 54.4 | 54.5 | 0 |
| quiche/cubic | worse | rate-drop | 3 | applied64 | page-reset | off | client-page | 29 | 30125 | 604/2044 | 0 | 15893 | 24175 | 400 | 137.0 | 50.2 | 53.2 | 0 |
| quiche/cubic | worse | rate-drop | 3 | applied64 | ordered-drain | off | client-page | 29 | 27191 | 576/2008 | 0 | 15895 | 21241 | 401 | 137.0 | 49.9 | 53.7 | 0 |
| quiche/cubic | worse | outage | 3 | none | page-reset | off | client-page | 29 | 34194 | 573/5764 | 0 | 0 | 28244 | 1800 | 137.0 | 55.1 | 58.7 | 0 |
| quiche/cubic | worse | outage | 3 | none | ordered-drain | off | client-page | 29 | 31354 | 570/5789 | 0 | 0 | 25404 | 1800 | 137.0 | 53.7 | 57.9 | 0 |
| quiche/cubic | worse | outage | 3 | applied64 | page-reset | off | client-page | 29 | 37725 | 582/5739 | 0 | 0 | 31775 | 1800 | 137.0 | 56.3 | 63.9 | 0 |
| quiche/cubic | worse | outage | 3 | applied64 | ordered-drain | off | client-page | 29 | 30840 | 579/5789 | 0 | 0 | 24890 | 1800 | 137.0 | 54.5 | 64.0 | 0 |
| quiche/cubic | worse | fanout | 3 | none | page-reset | unbounded | client-page | 29 | 22380 | 544/2095 | — | — | — | — | 137.0 | 373.2 | 373.9 | 2 |
| quiche/cubic | worse | fanout | 3 | none | ordered-drain | unbounded | client-page | 29 | 25538 | 599/7954 | — | — | — | — | 137.0 | 374.9 | 380.9 | 0 |
| quiche/cubic | worse | fanout | 3 | applied64 | page-reset | unbounded | client-page | 29 | 26803 | 709/15924 | — | — | — | — | 137.0 | 63.8 | 64.0 | 2 |
| quiche/cubic | worse | fanout | 3 | applied64 | ordered-drain | unbounded | client-page | 29 | 33175 | 602/3898 | — | — | — | — | 137.0 | 64.0 | 64.0 | 3 |
| quiche/cubic | worse | fanout | 3 | none | page-reset | window | client-page | 29 | 23844 | 839/9660 | — | — | — | — | 137.0 | 71.6 | 76.7 | 2 |
| quiche/cubic | worse | fanout | 3 | applied64 | page-reset | window | client-page | 29 | 24454 | 726/8464 | — | — | — | — | 137.0 | 64.0 | 64.0 | 3 |
| quiche/cubic | worse | fanout | 3 | none | page-reset | idle | client-page | 29 | 22352 | 673/7407 | — | — | — | — | 137.0 | 65.1 | 67.1 | 3 |
| quiche/cubic | worse | fanout | 3 | applied64 | page-reset | idle | client-page | 29 | 28771 | 914/26220 | — | — | — | — | 137.0 | 49.4 | 64.0 | 2 |
| quiche/cubic | worse | heavy | 3 | atomic64 | page-reset | off | client-page | 29 | — | 645/4230 | — | — | — | — | 65.5 | 30.0 | 36.8 | 0 |
| quiche/cubic | capped | heavy | 1 | none | page-reset | off | client-page | 29 | 267 | 26/42 | — | — | — | — | 137.0 | 11.4 | 54.9 | 0 |
| quiche/cubic | capped | heavy | 10 | none | page-reset | off | client-page | 29 | 267 | 26/42 | — | — | — | — | 137.0 | 11.4 | 54.9 | 0 |
| quiche/cubic | phone | heavy | 1 | none | page-reset | off | client-page | 29 | 2562 | 153/593 | — | — | — | — | 137.0 | 17.9 | 53.4 | 0 |
| quiche/cubic | phone | heavy | 10 | none | page-reset | off | client-page | 29 | 2799 | 166/617 | — | — | — | — | 137.0 | 14.5 | 48.9 | 0 |
| quiche/cubic | phone | heavy | 3 | none | page-reset | off | client-page | 83 | 3699 | 216/528 | — | — | — | — | 137.0 | 22.2 | 44.4 | 0 |
| quiche/cubic | phone | heavy | 3 | applied64 | page-reset | off | client-page | 83 | 3931 | 211/605 | — | — | — | — | 137.0 | 22.7 | 41.5 | 0 |
| quiche/cubic | phone | outage | 3 | none | page-reset | off | client-page | 83 | 13059 | 529/6851 | 11845 | 11845 | 7409 | 2494 | 137.0 | 41.3 | 51.1 | 0 |
| quiche/cubic | phone | outage | 3 | applied64 | page-reset | off | client-page | 83 | 12731 | 570/6876 | 11845 | 11845 | 7081 | 2490 | 137.0 | 40.7 | 48.8 | 0 |
| quiche/cubic | phone | fanout | 3 | none | page-reset | unbounded | client-page | 83 | 3737 | 277/745 | — | — | — | — | 137.0 | 555.8 | 563.4 | 17 |
| quiche/cubic | phone | fanout | 3 | applied64 | page-reset | unbounded | client-page | 83 | 3645 | 277/1566 | — | — | — | — | 137.0 | 62.9 | 64.0 | 20 |
| quiche/cubic | phone | heavy | 3 | none | page-reset | off | client-page | 181 | 2725 | 166/491 | — | — | — | — | 137.0 | 15.0 | 29.3 | 0 |
| quiche/cubic | phone | heavy | 3 | applied64 | page-reset | off | client-page | 181 | 3154 | 209/605 | — | — | — | — | 137.0 | 16.2 | 52.6 | 0 |
| quiche/cubic | phone | outage | 3 | none | page-reset | off | client-page | 181 | 12118 | 895/6868 | 19483 | 19483 | 6468 | 2182 | 137.0 | 28.5 | 42.6 | 0 |
| quiche/cubic | phone | outage | 3 | applied64 | page-reset | off | client-page | 181 | 12708 | 576/6868 | 19483 | 19483 | 7058 | 2182 | 137.0 | 34.2 | 51.1 | 0 |
| quiche/cubic | phone | fanout | 3 | none | page-reset | unbounded | client-page | 181 | 2724 | 247/908 | — | — | — | — | 137.0 | 549.3 | 556.0 | 31 |
| quiche/cubic | phone | fanout | 3 | applied64 | page-reset | unbounded | client-page | 181 | 3234 | 253/758 | — | — | — | — | 137.0 | 62.4 | 64.0 | 27 |
| quiche/cubic | worse | heavy | 1 | none | page-reset | off | client-page | 29 | 23879 | 470/1755 | — | — | — | — | 137.0 | 51.8 | 56.1 | 0 |
| quiche/cubic | worse | heavy | 10 | none | page-reset | off | client-page | 29 | 23733 | 538/4679 | — | — | — | — | 137.0 | 48.1 | 53.7 | 0 |
| quiche/cubic | worse | heavy | 3 | none | page-reset | off | client-page | 83 | 31467 | 967/8948 | — | — | — | — | 137.0 | 51.2 | 54.2 | 0 |
| quiche/cubic | worse | heavy | 3 | applied64 | page-reset | off | client-page | 83 | 65677 | 3196/18724 | — | — | — | — | 137.0 | 53.8 | 55.0 | 0 |
| quiche/cubic | worse | outage | 3 | none | page-reset | off | client-page | 83 | 91656 | 8162/42173 | 11847 | 11847 | 85706 | 2798 | 137.0 | 64.6 | 71.7 | 0 |
| quiche/cubic | worse | outage | 3 | applied64 | page-reset | off | client-page | 83 | 49453 | 3739/12281 | 11847 | 11847 | 43503 | 3014 | 137.0 | 60.3 | 64.0 | 0 |
| quiche/cubic | worse | fanout | 3 | none | page-reset | unbounded | client-page | 83 | 36286 | 560/1778 | — | — | — | — | 137.0 | 402.1 | 406.7 | 2 |
| quiche/cubic | worse | fanout | 3 | applied64 | page-reset | unbounded | client-page | 83 | 35283 | 760/7583 | — | — | — | — | 137.0 | 63.9 | 64.0 | 4 |
| quiche/cubic | worse | heavy | 3 | none | page-reset | off | client-page | 181 | 29269 | 793/2653 | — | — | — | — | 137.0 | 51.2 | 51.2 | 0 |
| quiche/cubic | worse | heavy | 3 | applied64 | page-reset | off | client-page | 181 | 26896 | 575/1829 | — | — | — | — | 137.0 | 52.3 | 63.2 | 0 |
| quiche/cubic | worse | outage | 3 | none | page-reset | off | client-page | 181 | 33374 | 971/6243 | 6992 | 6992 | 27424 | 2815 | 137.0 | 63.7 | 78.5 | 0 |
| quiche/cubic | worse | outage | 3 | applied64 | page-reset | off | client-page | 181 | 39395 | 940/6095 | 6992 | 6992 | 33445 | 2640 | 137.0 | 60.9 | 64.0 | 0 |
| quiche/cubic | worse | fanout | 3 | none | page-reset | unbounded | client-page | 181 | 30167 | 874/8718 | — | — | — | — | 137.0 | 336.3 | 339.6 | 0 |
| quiche/cubic | worse | fanout | 3 | applied64 | page-reset | unbounded | client-page | 181 | 27959 | 692/3673 | — | — | — | — | 137.0 | 64.0 | 64.0 | 3 |
| quiche/cubic | capped | mid-rate | 3 | none | page-reset | off | client-page | 29 | 1250 | 27/431 | 34435 | 137000 | 0 | 46 | 137.0 | 11.4 | 71.8 | 0 |
| quiche/cubic | capped | mid-rate | 3 | applied64 | page-reset | off | client-page | 29 | 1257 | 27/433 | 34435 | 137000 | 0 | 46 | 137.0 | 11.4 | 61.7 | 0 |
| quiche/cubic | capped | mid-outage | 3 | none | page-reset | off | client-page | 29 | 7016 | 2095/6466 | 34435 | 34435 | 1886 | 1567 | 137.0 | 19.0 | 34.6 | 0 |
| quiche/cubic | capped | mid-outage | 3 | applied64 | page-reset | off | client-page | 29 | 7016 | 2095/6466 | 34435 | 34435 | 1886 | 1567 | 137.0 | 19.0 | 34.6 | 0 |
| quiche/cubic | capped | heavy-cluster | 3 | none | page-reset | off | client-page | 29 | 273 | 26/156 | — | — | — | — | 411.0 | 14.6 | 179.9 | 0 |
| quiche/cubic | capped | heavy-cluster | 3 | applied64 | page-reset | off | client-page | 29 | 322 | 26/45 | — | — | — | — | 411.0 | 32.5 | 41.5 | 0 |
| quiche/cubic | phone | mid-rate | 3 | none | page-reset | off | client-page | 29 | 7435 | 486/1264 | 15983 | 118345 | 1535 | 685 | 137.0 | 35.6 | 65.1 | 0 |
| quiche/cubic | phone | mid-rate | 3 | applied64 | page-reset | off | client-page | 29 | 7895 | 414/1941 | 15983 | 114479 | 1995 | 456 | 137.0 | 34.7 | 64.0 | 0 |
| quiche/cubic | phone | mid-outage | 3 | none | page-reset | off | client-page | 29 | 12669 | 419/6982 | 15983 | 15983 | 6769 | 2166 | 137.0 | 54.9 | 75.2 | 0 |
| quiche/cubic | phone | mid-outage | 3 | applied64 | page-reset | off | client-page | 29 | 12890 | 446/6886 | 15983 | 15983 | 6990 | 2075 | 137.0 | 44.1 | 64.0 | 0 |
| quiche/cubic | phone | heavy-cluster | 3 | none | page-reset | off | client-page | 29 | 3449 | 225/639 | — | — | — | — | 411.0 | 73.4 | 77.9 | 0 |
| quiche/cubic | phone | heavy-cluster | 3 | applied64 | page-reset | off | client-page | 29 | 3160 | 256/790 | — | — | — | — | 411.0 | 58.8 | 64.0 | 0 |
| quiche/cubic | worse | mid-rate | 3 | none | page-reset | off | client-page | 29 | 27819 | 534/1676 | 5683 | 23416 | 20519 | 696 | 137.0 | 51.2 | 52.6 | 0 |
| quiche/cubic | worse | mid-rate | 3 | applied64 | page-reset | off | client-page | 29 | 24993 | 548/1759 | 5683 | 20122 | 17693 | 667 | 137.0 | 40.1 | 52.6 | 0 |
| quiche/cubic | worse | mid-outage | 3 | none | page-reset | off | client-page | 29 | 49083 | 823/9243 | 5683 | 5683 | 41783 | 6903 | 137.0 | 71.1 | 72.4 | 0 |
| quiche/cubic | worse | mid-outage | 3 | applied64 | page-reset | off | client-page | 29 | 45033 | 753/9457 | 5683 | 5683 | 37733 | 6982 | 137.0 | 57.4 | 62.3 | 0 |
| quiche/cubic | worse | heavy-cluster | 3 | none | page-reset | off | client-page | 29 | 51030 | 619/5708 | — | — | — | — | 411.0 | 171.8 | 174.8 | 0 |
| quiche/cubic | worse | heavy-cluster | 3 | applied64 | page-reset | off | client-page | 29 | 41383 | 734/20695 | — | — | — | — | 411.0 | 62.1 | 64.0 | 0 |
| quinn/bbr | capped | heavy | 3 | none | page-reset | off | client-page | 29 | 188 | 26/88 | — | — | — | — | 137.0 | 77.6 | 133.8 | 0 |
| quinn/bbr | capped | heavy | 3 | none | ordered-drain | off | client-page | 29 | 188 | 26/88 | — | — | — | — | 137.0 | 77.6 | 133.8 | 0 |
| quinn/bbr | capped | heavy | 3 | applied64 | page-reset | off | client-page | 29 | 277 | 26/42 | — | — | — | — | 137.0 | 38.3 | 64.0 | 0 |
| quinn/bbr | capped | heavy | 3 | applied64 | ordered-drain | off | client-page | 29 | 277 | 26/42 | — | — | — | — | 137.0 | 38.3 | 64.0 | 0 |
| quinn/bbr | capped | rate-drop | 3 | none | page-reset | off | client-page | 29 | 478 | 27/436 | 78864 | 137000 | 0 | 46 | 137.0 | 77.6 | 133.8 | 0 |
| quinn/bbr | capped | rate-drop | 3 | none | ordered-drain | off | client-page | 29 | 478 | 27/436 | 78864 | 137000 | 0 | 46 | 137.0 | 77.6 | 133.8 | 0 |
| quinn/bbr | capped | rate-drop | 3 | applied64 | page-reset | off | client-page | 29 | 839 | 27/368 | 65524 | 137000 | 0 | 46 | 137.0 | 38.3 | 64.0 | 0 |
| quinn/bbr | capped | rate-drop | 3 | applied64 | ordered-drain | off | client-page | 29 | 839 | 27/368 | 65524 | 137000 | 0 | 46 | 137.0 | 38.3 | 64.0 | 0 |
| quinn/bbr | capped | outage | 3 | none | page-reset | off | client-page | 29 | 5307 | 1543/5129 | 77444 | 77444 | 177 | 175 | 137.0 | 77.6 | 133.8 | 0 |
| quinn/bbr | capped | outage | 3 | none | ordered-drain | off | client-page | 29 | 5307 | 1543/5129 | 77444 | 77444 | 177 | 175 | 137.0 | 77.6 | 133.8 | 0 |
| quinn/bbr | capped | outage | 3 | applied64 | page-reset | off | client-page | 29 | 5670 | 1585/5322 | 65524 | 65524 | 540 | 409 | 137.0 | 47.9 | 64.0 | 0 |
| quinn/bbr | capped | outage | 3 | applied64 | ordered-drain | off | client-page | 29 | 5670 | 1585/5322 | 65524 | 65524 | 540 | 409 | 137.0 | 47.9 | 64.0 | 0 |
| quinn/bbr | capped | fanout | 3 | none | page-reset | unbounded | client-page | 29 | 190 | 109/379 | — | — | — | — | 137.0 | 3104.6 | 3161.5 | 31 |
| quinn/bbr | capped | fanout | 3 | none | ordered-drain | unbounded | client-page | 29 | 190 | 109/379 | — | — | — | — | 137.0 | 3104.6 | 3161.5 | 31 |
| quinn/bbr | capped | fanout | 3 | applied64 | page-reset | unbounded | client-page | 29 | 509 | 26/42 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/bbr | capped | fanout | 3 | applied64 | ordered-drain | unbounded | client-page | 29 | 509 | 26/42 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/bbr | capped | fanout | 3 | none | page-reset | window | client-page | 29 | 190 | 26/113 | — | — | — | — | 137.0 | 140.9 | 197.8 | 31 |
| quinn/bbr | capped | fanout | 3 | applied64 | page-reset | window | client-page | 29 | 509 | 26/42 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/bbr | capped | fanout | 3 | none | page-reset | idle | client-page | 29 | 188 | 26/118 | — | — | — | — | 137.0 | 77.6 | 133.8 | 31 |
| quinn/bbr | capped | fanout | 3 | applied64 | page-reset | idle | client-page | 29 | 277 | 26/69 | — | — | — | — | 137.0 | 42.4 | 64.0 | 31 |
| quinn/bbr | capped | heavy | 3 | atomic64 | page-reset | off | client-page | 29 | — | 26/26 | — | — | — | — | 65.5 | 35.5 | 64.0 | 0 |
| quinn/bbr | phone | heavy | 3 | none | page-reset | off | client-page | 29 | 1150 | 234/831 | — | — | — | — | 137.0 | 110.9 | 133.8 | 0 |
| quinn/bbr | phone | heavy | 3 | none | ordered-drain | off | client-page | 29 | 1150 | 234/831 | — | — | — | — | 137.0 | 110.9 | 133.8 | 0 |
| quinn/bbr | phone | heavy | 3 | applied64 | page-reset | off | client-page | 29 | 1615 | 172/831 | — | — | — | — | 137.0 | 46.6 | 64.0 | 0 |
| quinn/bbr | phone | heavy | 3 | applied64 | ordered-drain | off | client-page | 29 | 1615 | 172/831 | — | — | — | — | 137.0 | 46.6 | 64.0 | 0 |
| quinn/bbr | phone | rate-drop | 3 | none | page-reset | off | client-page | 29 | 1599 | 163/1249 | 37684 | 137000 | 0 | 151 | 137.0 | 110.9 | 133.8 | 0 |
| quinn/bbr | phone | rate-drop | 3 | none | ordered-drain | off | client-page | 29 | 1599 | 163/1249 | 37684 | 137000 | 0 | 151 | 137.0 | 110.9 | 133.8 | 0 |
| quinn/bbr | phone | rate-drop | 3 | applied64 | page-reset | off | client-page | 29 | 3164 | 177/2352 | 37684 | 137000 | 0 | 151 | 137.0 | 46.6 | 64.0 | 0 |
| quinn/bbr | phone | rate-drop | 3 | applied64 | ordered-drain | off | client-page | 29 | 3164 | 177/2352 | 37684 | 137000 | 0 | 151 | 137.0 | 46.6 | 64.0 | 0 |
| quinn/bbr | phone | outage | 3 | none | page-reset | off | client-page | 29 | 6682 | 1953/5808 | 37684 | 37684 | 1032 | 1050 | 137.0 | 110.9 | 133.8 | 0 |
| quinn/bbr | phone | outage | 3 | none | ordered-drain | off | client-page | 29 | 6682 | 1953/5808 | 37684 | 37684 | 1032 | 1050 | 137.0 | 110.9 | 133.8 | 0 |
| quinn/bbr | phone | outage | 3 | applied64 | page-reset | off | client-page | 29 | 7268 | 1057/5533 | 37684 | 37684 | 1618 | 686 | 137.0 | 46.6 | 64.0 | 0 |
| quinn/bbr | phone | outage | 3 | applied64 | ordered-drain | off | client-page | 29 | 7268 | 1057/5533 | 37684 | 37684 | 1618 | 686 | 137.0 | 46.6 | 64.0 | 0 |
| quinn/bbr | phone | fanout | 3 | none | page-reset | unbounded | client-page | 29 | 1180 | 1046/2521 | — | — | — | — | 137.0 | 3139.3 | 3161.5 | 31 |
| quinn/bbr | phone | fanout | 3 | none | ordered-drain | unbounded | client-page | 29 | 1180 | 1046/2521 | — | — | — | — | 137.0 | 3139.3 | 3161.5 | 31 |
| quinn/bbr | phone | fanout | 3 | applied64 | page-reset | unbounded | client-page | 29 | 2157 | 172/929 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/bbr | phone | fanout | 3 | applied64 | ordered-drain | unbounded | client-page | 29 | 2157 | 172/929 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/bbr | phone | fanout | 3 | none | page-reset | window | client-page | 29 | 1180 | 165/1208 | — | — | — | — | 137.0 | 175.6 | 197.8 | 31 |
| quinn/bbr | phone | fanout | 3 | applied64 | page-reset | window | client-page | 29 | 2157 | 172/929 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/bbr | phone | fanout | 3 | none | page-reset | idle | client-page | 29 | 1150 | 239/851 | — | — | — | — | 137.0 | 110.9 | 133.8 | 31 |
| quinn/bbr | phone | fanout | 3 | applied64 | page-reset | idle | client-page | 29 | 1615 | 161/789 | — | — | — | — | 137.0 | 46.6 | 64.0 | 31 |
| quinn/bbr | phone | heavy | 3 | atomic64 | page-reset | off | client-page | 29 | — | 151/731 | — | — | — | — | 65.5 | 46.6 | 64.0 | 0 |
| quinn/bbr | worse | heavy | 3 | none | page-reset | off | client-page | 29 | 4115 | 605/1287 | — | — | — | — | 137.0 | 106.7 | 133.8 | 0 |
| quinn/bbr | worse | heavy | 3 | none | ordered-drain | off | client-page | 29 | 4115 | 605/1287 | — | — | — | — | 137.0 | 106.7 | 133.8 | 0 |
| quinn/bbr | worse | heavy | 3 | applied64 | page-reset | off | client-page | 29 | 4506 | 667/1530 | — | — | — | — | 137.0 | 39.7 | 64.0 | 0 |
| quinn/bbr | worse | heavy | 3 | applied64 | ordered-drain | off | client-page | 29 | 4506 | 667/1530 | — | — | — | — | 137.0 | 39.7 | 64.0 | 0 |
| quinn/bbr | worse | rate-drop | 3 | none | page-reset | off | client-page | 29 | 8357 | 730/3047 | 0 | 19421 | 2407 | 1772 | 137.0 | 128.0 | 133.8 | 0 |
| quinn/bbr | worse | rate-drop | 3 | none | ordered-drain | off | client-page | 29 | 8357 | 730/3047 | 0 | 19421 | 2407 | 1772 | 137.0 | 128.0 | 133.8 | 0 |
| quinn/bbr | worse | rate-drop | 3 | applied64 | page-reset | off | client-page | 29 | 8722 | 713/2456 | 0 | 13830 | 2772 | 1129 | 137.0 | 63.8 | 64.0 | 0 |
| quinn/bbr | worse | rate-drop | 3 | applied64 | ordered-drain | off | client-page | 29 | 8722 | 713/2456 | 0 | 13830 | 2772 | 1129 | 137.0 | 63.8 | 64.0 | 0 |
| quinn/bbr | worse | outage | 3 | none | page-reset | off | client-page | 29 | 10230 | 1007/5830 | 0 | 0 | 4280 | 863 | 137.0 | 112.3 | 133.8 | 0 |
| quinn/bbr | worse | outage | 3 | none | ordered-drain | off | client-page | 29 | 10230 | 1007/5830 | 0 | 0 | 4280 | 863 | 137.0 | 112.3 | 133.8 | 0 |
| quinn/bbr | worse | outage | 3 | applied64 | page-reset | off | client-page | 29 | 11518 | 769/5805 | 0 | 0 | 5568 | 863 | 137.0 | 45.2 | 64.0 | 0 |
| quinn/bbr | worse | outage | 3 | applied64 | ordered-drain | off | client-page | 29 | 11518 | 769/5805 | 0 | 0 | 5568 | 863 | 137.0 | 45.2 | 64.0 | 0 |
| quinn/bbr | worse | fanout | 3 | none | page-reset | unbounded | client-page | 29 | 5632 | 1532/4417 | — | — | — | — | 137.0 | 3133.7 | 3161.5 | 31 |
| quinn/bbr | worse | fanout | 3 | none | ordered-drain | unbounded | client-page | 29 | 5632 | 1532/4417 | — | — | — | — | 137.0 | 3133.7 | 3161.5 | 31 |
| quinn/bbr | worse | fanout | 3 | applied64 | page-reset | unbounded | client-page | 29 | 5552 | 683/1741 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/bbr | worse | fanout | 3 | applied64 | ordered-drain | unbounded | client-page | 29 | 5552 | 683/1741 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/bbr | worse | fanout | 3 | none | page-reset | window | client-page | 29 | 4344 | 636/2037 | — | — | — | — | 137.0 | 170.0 | 197.8 | 31 |
| quinn/bbr | worse | fanout | 3 | applied64 | page-reset | window | client-page | 29 | 5552 | 683/1741 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/bbr | worse | fanout | 3 | none | page-reset | idle | client-page | 29 | 4115 | 770/1658 | — | — | — | — | 137.0 | 106.7 | 133.8 | 31 |
| quinn/bbr | worse | fanout | 3 | applied64 | page-reset | idle | client-page | 29 | 4506 | 586/1498 | — | — | — | — | 137.0 | 61.2 | 64.0 | 31 |
| quinn/bbr | worse | heavy | 3 | atomic64 | page-reset | off | client-page | 29 | — | 553/1722 | — | — | — | — | 65.5 | 39.7 | 64.0 | 0 |
| quinn/bbr | capped | heavy | 1 | none | page-reset | off | client-page | 29 | 188 | 26/88 | — | — | — | — | 137.0 | 77.6 | 133.8 | 0 |
| quinn/bbr | capped | heavy | 10 | none | page-reset | off | client-page | 29 | 188 | 26/88 | — | — | — | — | 137.0 | 77.6 | 133.8 | 0 |
| quinn/bbr | phone | heavy | 1 | none | page-reset | off | client-page | 29 | 1150 | 234/831 | — | — | — | — | 137.0 | 110.9 | 133.8 | 0 |
| quinn/bbr | phone | heavy | 10 | none | page-reset | off | client-page | 29 | 1150 | 234/831 | — | — | — | — | 137.0 | 110.9 | 133.8 | 0 |
| quinn/bbr | phone | heavy | 3 | none | page-reset | off | client-page | 83 | 1150 | 151/602 | — | — | — | — | 137.0 | 110.9 | 133.8 | 0 |
| quinn/bbr | phone | heavy | 3 | applied64 | page-reset | off | client-page | 83 | 1630 | 151/554 | — | — | — | — | 137.0 | 46.6 | 64.0 | 0 |
| quinn/bbr | phone | outage | 3 | none | page-reset | off | client-page | 83 | 6624 | 1651/5808 | 32004 | 32004 | 974 | 940 | 137.0 | 110.9 | 133.8 | 0 |
| quinn/bbr | phone | outage | 3 | applied64 | page-reset | off | client-page | 83 | 6825 | 1326/5608 | 32004 | 32004 | 1175 | 612 | 137.0 | 46.6 | 64.0 | 0 |
| quinn/bbr | phone | fanout | 3 | none | page-reset | unbounded | client-page | 83 | 1566 | 1171/2630 | — | — | — | — | 137.0 | 3139.3 | 3161.5 | 31 |
| quinn/bbr | phone | fanout | 3 | applied64 | page-reset | unbounded | client-page | 83 | 2115 | 178/907 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/bbr | phone | heavy | 3 | none | page-reset | off | client-page | 181 | 1150 | 151/605 | — | — | — | — | 137.0 | 110.9 | 133.8 | 0 |
| quinn/bbr | phone | heavy | 3 | applied64 | page-reset | off | client-page | 181 | 1445 | 151/605 | — | — | — | — | 137.0 | 46.6 | 64.0 | 0 |
| quinn/bbr | phone | outage | 3 | none | page-reset | off | client-page | 181 | 6698 | 1601/5808 | 16384 | 16384 | 1048 | 744 | 137.0 | 110.9 | 133.8 | 0 |
| quinn/bbr | phone | outage | 3 | applied64 | page-reset | off | client-page | 181 | 7021 | 1176/5533 | 16384 | 16384 | 1371 | 607 | 137.0 | 46.6 | 64.0 | 0 |
| quinn/bbr | phone | fanout | 3 | none | page-reset | unbounded | client-page | 181 | 1213 | 890/2120 | — | — | — | — | 137.0 | 3139.3 | 3161.5 | 31 |
| quinn/bbr | phone | fanout | 3 | applied64 | page-reset | unbounded | client-page | 181 | 2102 | 179/783 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/bbr | worse | heavy | 1 | none | page-reset | off | client-page | 29 | 4115 | 605/1287 | — | — | — | — | 137.0 | 106.7 | 133.8 | 0 |
| quinn/bbr | worse | heavy | 10 | none | page-reset | off | client-page | 29 | 4115 | 605/1287 | — | — | — | — | 137.0 | 106.7 | 133.8 | 0 |
| quinn/bbr | worse | heavy | 3 | none | page-reset | off | client-page | 83 | 2426 | 670/1946 | — | — | — | — | 137.0 | 112.5 | 133.8 | 0 |
| quinn/bbr | worse | heavy | 3 | applied64 | page-reset | off | client-page | 83 | 3733 | 571/1572 | — | — | — | — | 137.0 | 46.7 | 64.0 | 0 |
| quinn/bbr | worse | outage | 3 | none | page-reset | off | client-page | 83 | 8445 | 1791/6557 | 25883 | 25883 | 2495 | 1377 | 137.0 | 112.5 | 133.8 | 0 |
| quinn/bbr | worse | outage | 3 | applied64 | page-reset | off | client-page | 83 | 8622 | 1849/6255 | 25883 | 25883 | 2672 | 1510 | 137.0 | 46.7 | 64.0 | 0 |
| quinn/bbr | worse | fanout | 3 | none | page-reset | unbounded | client-page | 83 | 4967 | 1562/4413 | — | — | — | — | 137.0 | 3140.3 | 3161.5 | 31 |
| quinn/bbr | worse | fanout | 3 | applied64 | page-reset | unbounded | client-page | 83 | 5476 | 721/2892 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/bbr | worse | heavy | 3 | none | page-reset | off | client-page | 181 | 2431 | 774/1496 | — | — | — | — | 137.0 | 112.5 | 133.8 | 0 |
| quinn/bbr | worse | heavy | 3 | applied64 | page-reset | off | client-page | 181 | 5037 | 658/5400 | — | — | — | — | 137.0 | 46.7 | 64.0 | 0 |
| quinn/bbr | worse | outage | 3 | none | page-reset | off | client-page | 181 | 8912 | 1844/6280† | 12214 | 12214 | 2962 | 1942 | 137.0 | 112.5 | 133.8 | 0 |
| quinn/bbr | worse | outage | 3 | applied64 | page-reset | off | client-page | 181 | 9448 | 1496/6280† | 12214 | 12214 | 3498 | 1621 | 137.0 | 46.7 | 64.0 | 0 |
| quinn/bbr | worse | fanout | 3 | none | page-reset | unbounded | client-page | 181 | 7486 | 1511/4694 | — | — | — | — | 137.0 | 3140.3 | 3161.5 | 31 |
| quinn/bbr | worse | fanout | 3 | applied64 | page-reset | unbounded | client-page | 181 | 4195 | 695/1639 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quinn/bbr | capped | mid-rate | 3 | none | page-reset | off | client-page | 29 | 478 | 27/436 | 78864 | 137000 | 0 | 46 | 137.0 | 77.6 | 133.8 | 0 |
| quinn/bbr | capped | mid-rate | 3 | applied64 | page-reset | off | client-page | 29 | 839 | 27/368 | 65524 | 137000 | 0 | 46 | 137.0 | 38.3 | 64.0 | 0 |
| quinn/bbr | capped | mid-outage | 3 | none | page-reset | off | client-page | 29 | 5307 | 1543/5129 | 77444 | 77444 | 177 | 175 | 137.0 | 77.6 | 133.8 | 0 |
| quinn/bbr | capped | mid-outage | 3 | applied64 | page-reset | off | client-page | 29 | 5670 | 1585/5322 | 65524 | 65524 | 540 | 409 | 137.0 | 47.9 | 64.0 | 0 |
| quinn/bbr | capped | heavy-cluster | 3 | none | page-reset | off | client-page | 29 | 613 | 26/139 | — | — | — | — | 411.0 | 344.5 | 401.4 | 0 |
| quinn/bbr | capped | heavy-cluster | 3 | applied64 | page-reset | off | client-page | 29 | 468 | 26/42 | — | — | — | — | 411.0 | 48.0 | 64.0 | 0 |
| quinn/bbr | phone | mid-rate | 3 | none | page-reset | off | client-page | 29 | 1357 | 157/829 | 130975 | 137000 | 0 | 151 | 137.0 | 110.9 | 133.8 | 0 |
| quinn/bbr | phone | mid-rate | 3 | applied64 | page-reset | off | client-page | 29 | 3118 | 157/2327 | 103220 | 137000 | 0 | 151 | 137.0 | 46.6 | 64.0 | 0 |
| quinn/bbr | phone | mid-outage | 3 | none | page-reset | off | client-page | 29 | 6457 | 2039/5913 | 130975 | 130975 | 557 | 1114 | 137.0 | 110.9 | 133.8 | 0 |
| quinn/bbr | phone | mid-outage | 3 | applied64 | page-reset | off | client-page | 29 | 7664 | 1189/5533 | 103220 | 103220 | 1764 | 878 | 137.0 | 46.6 | 64.0 | 0 |
| quinn/bbr | phone | heavy-cluster | 3 | none | page-reset | off | client-page | 29 | 2545 | 215/1719 | — | — | — | — | 411.0 | 379.2 | 401.4 | 0 |
| quinn/bbr | phone | heavy-cluster | 3 | applied64 | page-reset | off | client-page | 29 | 2162 | 151/594 | — | — | — | — | 411.0 | 48.7 | 64.0 | 0 |
| quinn/bbr | worse | mid-rate | 3 | none | page-reset | off | client-page | 29 | 8547 | 872/2356 | 72241 | 93695 | 1247 | 797 | 137.0 | 106.7 | 133.8 | 0 |
| quinn/bbr | worse | mid-rate | 3 | applied64 | page-reset | off | client-page | 29 | 7697 | 966/4016 | 87894 | 112874 | 397 | 726 | 137.0 | 39.7 | 64.0 | 0 |
| quinn/bbr | worse | mid-outage | 3 | none | page-reset | off | client-page | 29 | 13906 | 3444/9726 | 72241 | 72241 | 6606 | 6144 | 137.0 | 106.7 | 133.8 | 0 |
| quinn/bbr | worse | mid-outage | 3 | applied64 | page-reset | off | client-page | 29 | 10832 | 942/5955 | 87894 | 87894 | 3532 | 1436 | 137.0 | 39.7 | 64.0 | 0 |
| quinn/bbr | worse | heavy-cluster | 3 | none | page-reset | off | client-page | 29 | 6058 | 774/2397 | — | — | — | — | 411.0 | 373.6 | 401.4 | 0 |
| quinn/bbr | worse | heavy-cluster | 3 | applied64 | page-reset | off | client-page | 29 | 4804 | 548/1513 | — | — | — | — | 411.0 | 48.0 | 64.0 | 0 |
| quiche/bbr2 | capped | heavy | 3 | none | page-reset | off | client-page | 29 | 352 | 26/65 | — | — | — | — | 137.0 | 14.0 | 35.4 | 0 |
| quiche/bbr2 | capped | heavy | 3 | none | ordered-drain | off | client-page | 29 | 352 | 26/65 | — | — | — | — | 137.0 | 14.0 | 35.4 | 0 |
| quiche/bbr2 | capped | heavy | 3 | applied64 | page-reset | off | client-page | 29 | 362 | 26/65 | — | — | — | — | 137.0 | 14.0 | 32.4 | 0 |
| quiche/bbr2 | capped | heavy | 3 | applied64 | ordered-drain | off | client-page | 29 | 362 | 26/65 | — | — | — | — | 137.0 | 14.0 | 32.4 | 0 |
| quiche/bbr2 | capped | rate-drop | 3 | none | page-reset | off | client-page | 29 | 1401 | 27/271 | 18816 | 137000 | 0 | 46 | 137.0 | 14.0 | 30.9 | 0 |
| quiche/bbr2 | capped | rate-drop | 3 | none | ordered-drain | off | client-page | 29 | 1401 | 27/271 | 18816 | 137000 | 0 | 46 | 137.0 | 14.0 | 30.9 | 0 |
| quiche/bbr2 | capped | rate-drop | 3 | applied64 | page-reset | off | client-page | 29 | 1409 | 27/278 | 18819 | 137000 | 0 | 46 | 137.0 | 14.0 | 30.9 | 0 |
| quiche/bbr2 | capped | rate-drop | 3 | applied64 | ordered-drain | off | client-page | 29 | 1409 | 27/278 | 18819 | 137000 | 0 | 46 | 137.0 | 14.0 | 30.9 | 0 |
| quiche/bbr2 | capped | outage | 3 | none | page-reset | off | client-page | 29 | 5436 | 1448/5104 | 18815 | 18815 | 306 | 182 | 137.0 | 25.8 | 66.1 | 0 |
| quiche/bbr2 | capped | outage | 3 | none | ordered-drain | off | client-page | 29 | 5436 | 1448/5104 | 18816 | 18816 | 306 | 182 | 137.0 | 25.8 | 66.1 | 0 |
| quiche/bbr2 | capped | outage | 3 | applied64 | page-reset | off | client-page | 29 | 5463 | 1448/5104 | 18818 | 18818 | 333 | 182 | 137.0 | 25.5 | 48.1 | 0 |
| quiche/bbr2 | capped | outage | 3 | applied64 | ordered-drain | off | client-page | 29 | 5463 | 1448/5104 | 18817 | 18817 | 333 | 182 | 137.0 | 25.5 | 48.1 | 0 |
| quiche/bbr2 | capped | fanout | 3 | none | page-reset | unbounded | client-page | 29 | 352 | 275/279 | — | — | — | — | 137.0 | 137.8 | 228.5 | 31 |
| quiche/bbr2 | capped | fanout | 3 | none | ordered-drain | unbounded | client-page | 29 | 352 | 275/279 | — | — | — | — | 137.0 | 138.3 | 229.0 | 31 |
| quiche/bbr2 | capped | fanout | 3 | applied64 | page-reset | unbounded | client-page | 29 | 362 | 26/65 | — | — | — | — | 137.0 | 34.6 | 41.9 | 31 |
| quiche/bbr2 | capped | fanout | 3 | applied64 | ordered-drain | unbounded | client-page | 29 | 362 | 26/65 | — | — | — | — | 137.0 | 34.6 | 41.9 | 31 |
| quiche/bbr2 | capped | fanout | 3 | none | page-reset | window | client-page | 29 | 352 | 26/65 | — | — | — | — | 137.0 | 46.1 | 54.3 | 31 |
| quiche/bbr2 | capped | fanout | 3 | applied64 | page-reset | window | client-page | 29 | 362 | 26/65 | — | — | — | — | 137.0 | 34.6 | 41.9 | 31 |
| quiche/bbr2 | capped | fanout | 3 | none | page-reset | idle | client-page | 29 | 352 | 26/120 | — | — | — | — | 137.0 | 16.0 | 97.7 | 31 |
| quiche/bbr2 | capped | fanout | 3 | applied64 | page-reset | idle | client-page | 29 | 362 | 26/72 | — | — | — | — | 137.0 | 16.0 | 64.0 | 31 |
| quiche/bbr2 | capped | heavy | 3 | atomic64 | page-reset | off | client-page | 29 | — | 26/26 | — | — | — | — | 65.5 | 14.0 | 24.7 | 0 |
| quiche/bbr2 | phone | heavy | 3 | none | page-reset | off | client-page | 29 | 2522 | 158/796 | — | — | — | — | 137.0 | 15.3 | 76.8 | 0 |
| quiche/bbr2 | phone | heavy | 3 | none | ordered-drain | off | client-page | 29 | 2505 | 158/796 | — | — | — | — | 137.0 | 15.3 | 75.5 | 0 |
| quiche/bbr2 | phone | heavy | 3 | applied64 | page-reset | off | client-page | 29 | 2721 | 152/787 | — | — | — | — | 137.0 | 14.6 | 64.0 | 0 |
| quiche/bbr2 | phone | heavy | 3 | applied64 | ordered-drain | off | client-page | 29 | 2725 | 152/787 | — | — | — | — | 137.0 | 14.2 | 64.0 | 0 |
| quiche/bbr2 | phone | rate-drop | 3 | none | page-reset | off | client-page | 29 | 100485 | 27390/67027 | 11664 | 73886 | 94835 | 1563 | 137.0 | 47.8 | 63.7 | 0 |
| quiche/bbr2 | phone | rate-drop | 3 | none | ordered-drain | off | client-page | 29 | 102062 | 28414/68638 | 11664 | 73886 | 96412 | 1563 | 137.0 | 47.8 | 63.7 | 0 |
| quiche/bbr2 | phone | rate-drop | 3 | applied64 | page-reset | off | client-page | 29 | — | 9825/64803† | 11664 | 70608 | — | 1689 | 83.7 | 42.4 | 64.0 | 0 |
| quiche/bbr2 | phone | rate-drop | 3 | applied64 | ordered-drain | off | client-page | 29 | 56645 | 11282/31213 | 11664 | 70612 | 50995 | 1673 | 137.0 | 49.9 | 64.0 | 0 |
| quiche/bbr2 | phone | outage | 3 | none | page-reset | off | client-page | 29 | 8685 | 1722/6195 | 11664 | 11664 | 3035 | 1628 | 137.0 | 32.2 | 74.9 | 0 |
| quiche/bbr2 | phone | outage | 3 | none | ordered-drain | off | client-page | 29 | 8685 | 1722/6195 | 11664 | 11664 | 3035 | 1628 | 137.0 | 32.2 | 74.9 | 0 |
| quiche/bbr2 | phone | outage | 3 | applied64 | page-reset | off | client-page | 29 | 15240 | 4839/12200 | 11664 | 11664 | 9590 | 7745 | 137.0 | 31.0 | 64.0 | 0 |
| quiche/bbr2 | phone | outage | 3 | applied64 | ordered-drain | off | client-page | 29 | 15091 | 4897/12200 | 11664 | 11664 | 9441 | 7745 | 137.0 | 30.0 | 64.0 | 0 |
| quiche/bbr2 | phone | fanout | 3 | none | page-reset | unbounded | client-page | 29 | 2545 | 738/4418 | — | — | — | — | 137.0 | 349.3 | 468.0 | 31 |
| quiche/bbr2 | phone | fanout | 3 | none | ordered-drain | unbounded | client-page | 29 | 2575 | 810/3359 | — | — | — | — | 137.0 | 341.0 | 511.8 | 31 |
| quiche/bbr2 | phone | fanout | 3 | applied64 | page-reset | unbounded | client-page | 29 | 2721 | 203/969 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quiche/bbr2 | phone | fanout | 3 | applied64 | ordered-drain | unbounded | client-page | 29 | 2721 | 189/787 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quiche/bbr2 | phone | fanout | 3 | none | page-reset | window | client-page | 29 | 2575 | 233/880 | — | — | — | — | 137.0 | 64.0 | 119.8 | 31 |
| quiche/bbr2 | phone | fanout | 3 | applied64 | page-reset | window | client-page | 29 | 2721 | 188/837 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quiche/bbr2 | phone | fanout | 3 | none | page-reset | idle | client-page | 29 | 2522 | 222/1629 | — | — | — | — | 137.0 | 16.0 | 97.7 | 31 |
| quiche/bbr2 | phone | fanout | 3 | applied64 | page-reset | idle | client-page | 29 | 2721 | 210/750 | — | — | — | — | 137.0 | 17.3 | 64.0 | 31 |
| quiche/bbr2 | phone | heavy | 3 | atomic64 | page-reset | off | client-page | 29 | — | 8589/28911† | — | — | — | — | 65.5 | 13.3 | 20.0 | 0 |
| quiche/bbr2 | worse | heavy | 3 | none | page-reset | off | client-page | 29 | 55477 | 7080/22838 | — | — | — | — | 137.0 | 30.0 | 78.8 | 0 |
| quiche/bbr2 | worse | heavy | 3 | none | ordered-drain | off | client-page | 29 | 59513 | 8192/27110 | — | — | — | — | 137.0 | 31.3 | 68.0 | 0 |
| quiche/bbr2 | worse | heavy | 3 | applied64 | page-reset | off | client-page | 29 | 17806 | 2424/5747 | — | — | — | — | 137.0 | 21.7 | 58.8 | 0 |
| quiche/bbr2 | worse | heavy | 3 | applied64 | ordered-drain | off | client-page | 29 | 19438 | 2780/5564 | — | — | — | — | 137.0 | 21.0 | 58.8 | 0 |
| quiche/bbr2 | worse | rate-drop | 3 | none | page-reset | off | client-page | 29 | — | 6323/64065† | 0 | 16331 | — | 4033 | 50.2 | 71.1 | 72.8 | 0 |
| quiche/bbr2 | worse | rate-drop | 3 | none | ordered-drain | off | client-page | 29 | — | 7120/54413† | 0 | 16331 | — | 5628 | 48.5 | 61.2 | 75.7 | 0 |
| quiche/bbr2 | worse | rate-drop | 3 | applied64 | page-reset | off | client-page | 29 | — | 18503/83405† | 0 | 13995 | — | 4595 | 27.2 | 46.1 | 64.0 | 0 |
| quiche/bbr2 | worse | rate-drop | 3 | applied64 | ordered-drain | off | client-page | 29 | — | 18503/84646† | 0 | 13995 | — | 4596 | 27.2 | 46.1 | 64.0 | 0 |
| quiche/bbr2 | worse | outage | 3 | none | page-reset | off | client-page | 29 | 19594 | 2698/6877 | 0 | 0 | 13644 | 2322 | 137.0 | 44.7 | 96.6 | 0 |
| quiche/bbr2 | worse | outage | 3 | none | ordered-drain | off | client-page | 29 | 23913 | 2858/17228 | 0 | 0 | 17963 | 2323 | 137.0 | 46.8 | 99.5 | 0 |
| quiche/bbr2 | worse | outage | 3 | applied64 | page-reset | off | client-page | 29 | 11965 | 1304/6905 | 0 | 0 | 6015 | 2326 | 137.0 | 28.8 | 64.0 | 0 |
| quiche/bbr2 | worse | outage | 3 | applied64 | ordered-drain | off | client-page | 29 | 16474 | 1886/6902 | 0 | 0 | 10524 | 2323 | 137.0 | 24.8 | 64.0 | 0 |
| quiche/bbr2 | worse | fanout | 3 | none | page-reset | unbounded | client-page | 29 | 51784 | 3755/22176† | — | — | — | — | 137.0 | 420.7 | 421.3 | 0 |
| quiche/bbr2 | worse | fanout | 3 | none | ordered-drain | unbounded | client-page | 29 | 47561 | 3658/20499† | — | — | — | — | 137.0 | 420.9 | 424.1 | 0 |
| quiche/bbr2 | worse | fanout | 3 | applied64 | page-reset | unbounded | client-page | 29 | 17650 | 2932/13711† | — | — | — | — | 137.0 | 64.0 | 64.0 | 2 |
| quiche/bbr2 | worse | fanout | 3 | applied64 | ordered-drain | unbounded | client-page | 29 | 17583 | 3131/11713† | — | — | — | — | 137.0 | 63.9 | 64.0 | 1 |
| quiche/bbr2 | worse | fanout | 3 | none | page-reset | window | client-page | 29 | 20061 | 3640/13327† | — | — | — | — | 137.0 | 63.2 | 73.7 | 2 |
| quiche/bbr2 | worse | fanout | 3 | applied64 | page-reset | window | client-page | 29 | 6413 | 1628/8981† | — | — | — | — | 137.0 | 64.0 | 64.0 | 13 |
| quiche/bbr2 | worse | fanout | 3 | none | page-reset | idle | client-page | 29 | 63522 | 2060/29165 | — | — | — | — | 137.0 | 48.6 | 82.1 | 4 |
| quiche/bbr2 | worse | fanout | 3 | applied64 | page-reset | idle | client-page | 29 | 16012 | 1714/6493† | — | — | — | — | 137.0 | 53.6 | 58.3 | 4 |
| quiche/bbr2 | worse | heavy | 3 | atomic64 | page-reset | off | client-page | 29 | — | 14194/49399† | — | — | — | — | 65.5 | 16.0 | 34.9 | 0 |
| quiche/bbr2 | capped | heavy | 1 | none | page-reset | off | client-page | 29 | 352 | 26/65 | — | — | — | — | 137.0 | 14.0 | 35.4 | 0 |
| quiche/bbr2 | capped | heavy | 10 | none | page-reset | off | client-page | 29 | 352 | 26/65 | — | — | — | — | 137.0 | 14.0 | 35.4 | 0 |
| quiche/bbr2 | phone | heavy | 1 | none | page-reset | off | client-page | 29 | 2505 | 158/796 | — | — | — | — | 137.0 | 15.3 | 75.5 | 0 |
| quiche/bbr2 | phone | heavy | 10 | none | page-reset | off | client-page | 29 | 2522 | 158/796 | — | — | — | — | 137.0 | 15.3 | 76.8 | 0 |
| quiche/bbr2 | phone | heavy | 3 | none | page-reset | off | client-page | 83 | 2495 | 167/829 | — | — | — | — | 137.0 | 14.9 | 58.3 | 0 |
| quiche/bbr2 | phone | heavy | 3 | applied64 | page-reset | off | client-page | 83 | 2484 | 184/828 | — | — | — | — | 137.0 | 13.7 | 63.7 | 0 |
| quiche/bbr2 | phone | outage | 3 | none | page-reset | off | client-page | 83 | 8898 | 2273/6724 | 11664 | 11664 | 3248 | 2248 | 137.0 | 35.8 | 69.7 | 0 |
| quiche/bbr2 | phone | outage | 3 | applied64 | page-reset | off | client-page | 83 | 9346 | 2035/7010 | 11664 | 11664 | 3696 | 2235 | 137.0 | 34.9 | 64.0 | 0 |
| quiche/bbr2 | phone | fanout | 3 | none | page-reset | unbounded | client-page | 83 | 2353 | 754/3373 | — | — | — | — | 137.0 | 385.6 | 528.5 | 31 |
| quiche/bbr2 | phone | fanout | 3 | applied64 | page-reset | unbounded | client-page | 83 | 2484 | 223/879 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quiche/bbr2 | phone | heavy | 3 | none | page-reset | off | client-page | 181 | 2444 | 220/509 | — | — | — | — | 137.0 | 13.3 | 63.2 | 0 |
| quiche/bbr2 | phone | heavy | 3 | applied64 | page-reset | off | client-page | 181 | 2720 | 193/495 | — | — | — | — | 137.0 | 13.9 | 64.0 | 0 |
| quiche/bbr2 | phone | outage | 3 | none | page-reset | off | client-page | 181 | 8669 | 1746/6195 | 11664 | 11664 | 3019 | 1628 | 137.0 | 29.6 | 77.0 | 0 |
| quiche/bbr2 | phone | outage | 3 | applied64 | page-reset | off | client-page | 181 | 8946 | 1628/6195 | 11664 | 11664 | 3296 | 1628 | 137.0 | 28.0 | 64.0 | 0 |
| quiche/bbr2 | phone | fanout | 3 | none | page-reset | unbounded | client-page | 181 | 3469 | 1071/5163 | — | — | — | — | 137.0 | 377.3 | 634.2 | 31 |
| quiche/bbr2 | phone | fanout | 3 | applied64 | page-reset | unbounded | client-page | 181 | 2720 | 247/870 | — | — | — | — | 137.0 | 64.0 | 64.0 | 31 |
| quiche/bbr2 | worse | heavy | 1 | none | page-reset | off | client-page | 29 | 81243 | 11182/27577 | — | — | — | — | 137.0 | 31.2 | 68.0 | 0 |
| quiche/bbr2 | worse | heavy | 10 | none | page-reset | off | client-page | 29 | 94022 | 13509/35463 | — | — | — | — | 137.0 | 31.3 | 68.0 | 0 |
| quiche/bbr2 | worse | heavy | 3 | none | page-reset | off | client-page | 83 | 5684 | 696/9365 | — | — | — | — | 137.0 | 23.1 | 69.5 | 0 |
| quiche/bbr2 | worse | heavy | 3 | applied64 | page-reset | off | client-page | 83 | 5840 | 802/1481† | — | — | — | — | 137.0 | 16.0 | 64.0 | 0 |
| quiche/bbr2 | worse | outage | 3 | none | page-reset | off | client-page | 83 | 14061 | 1905/6883 | 13284 | 13284 | 8111 | 3296 | 137.0 | 41.2 | 98.9 | 0 |
| quiche/bbr2 | worse | outage | 3 | applied64 | page-reset | off | client-page | 83 | 11527 | 1946/7019 | 13285 | 13285 | 5577 | 2853 | 137.0 | 28.2 | 64.0 | 0 |
| quiche/bbr2 | worse | fanout | 3 | none | page-reset | unbounded | client-page | 83 | 4371 | 1953/6736† | — | — | — | — | 137.0 | 750.4 | 758.3 | 7 |
| quiche/bbr2 | worse | fanout | 3 | applied64 | page-reset | unbounded | client-page | 83 | 5944 | 1621/8123 | — | — | — | — | 137.0 | 63.6 | 64.0 | 8 |
| quiche/bbr2 | worse | heavy | 3 | none | page-reset | off | client-page | 181 | 4204 | 545/1271 | — | — | — | — | 137.0 | 28.5 | 84.2 | 0 |
| quiche/bbr2 | worse | heavy | 3 | applied64 | page-reset | off | client-page | 181 | 4138 | 602/1252 | — | — | — | — | 137.0 | 16.4 | 64.0 | 0 |
| quiche/bbr2 | worse | outage | 3 | none | page-reset | off | client-page | 181 | 11872 | 1438/6911 | 6992 | 6992 | 5922 | 2021 | 137.0 | 46.8 | 119.2 | 0 |
| quiche/bbr2 | worse | outage | 3 | applied64 | page-reset | off | client-page | 181 | 14196 | 2136/7505 | 6992 | 6992 | 8246 | 4986 | 137.0 | 30.7 | 64.0 | 0 |
| quiche/bbr2 | worse | fanout | 3 | none | page-reset | unbounded | client-page | 181 | 7757 | 2115/7199† | — | — | — | — | 137.0 | 645.9 | 647.0 | 4 |
| quiche/bbr2 | worse | fanout | 3 | applied64 | page-reset | unbounded | client-page | 181 | 7570 | 2105/7993† | — | — | — | — | 137.0 | 64.0 | 64.0 | 4 |
| quiche/bbr2 | capped | mid-rate | 3 | none | page-reset | off | client-page | 29 | 1401 | 27/271 | 18816 | 137000 | 0 | 46 | 137.0 | 14.0 | 30.9 | 0 |
| quiche/bbr2 | capped | mid-rate | 3 | applied64 | page-reset | off | client-page | 29 | 1409 | 27/278 | 18815 | 137000 | 0 | 46 | 137.0 | 14.0 | 30.9 | 0 |
| quiche/bbr2 | capped | mid-outage | 3 | none | page-reset | off | client-page | 29 | 5436 | 1448/5104 | 18815 | 18815 | 306 | 182 | 137.0 | 25.8 | 66.1 | 0 |
| quiche/bbr2 | capped | mid-outage | 3 | applied64 | page-reset | off | client-page | 29 | 5463 | 1448/5104 | 18819 | 18819 | 333 | 182 | 137.0 | 25.5 | 48.1 | 0 |
| quiche/bbr2 | capped | heavy-cluster | 3 | none | page-reset | off | client-page | 29 | 357 | 26/79 | — | — | — | — | 411.0 | 14.5 | 90.1 | 0 |
| quiche/bbr2 | capped | heavy-cluster | 3 | applied64 | page-reset | off | client-page | 29 | 372 | 26/65 | — | — | — | — | 411.0 | 32.0 | 41.9 | 0 |
| quiche/bbr2 | phone | mid-rate | 3 | none | page-reset | off | client-page | 29 | 72853 | 16833/41774 | 20025 | 74075 | 66953 | 3585 | 137.0 | 47.9 | 69.4 | 0 |
| quiche/bbr2 | phone | mid-rate | 3 | applied64 | page-reset | off | client-page | 29 | 101542 | 28044/66095 | 20028 | 72425 | 95642 | 3105 | 137.0 | 48.1 | 59.9 | 0 |
| quiche/bbr2 | phone | mid-outage | 3 | none | page-reset | off | client-page | 29 | 11369 | 3079/9277 | 20025 | 20025 | 5469 | 4186 | 137.0 | 31.0 | 87.9 | 0 |
| quiche/bbr2 | phone | mid-outage | 3 | applied64 | page-reset | off | client-page | 29 | 12418 | 3428/10074 | 20026 | 20026 | 6518 | 5114 | 137.0 | 25.6 | 64.0 | 0 |
| quiche/bbr2 | phone | heavy-cluster | 3 | none | page-reset | off | client-page | 29 | 2550 | 274/796 | — | — | — | — | 411.0 | 33.1 | 200.3 | 0 |
| quiche/bbr2 | phone | heavy-cluster | 3 | applied64 | page-reset | off | client-page | 29 | 2432 | 193/824 | — | — | — | — | 411.0 | 32.0 | 64.0 | 0 |
| quiche/bbr2 | worse | mid-rate | 3 | none | page-reset | off | client-page | 29 | — | 11509/90805† | 3483 | 28614 | — | 12063 | 37.6 | 51.5 | 67.4 | 0 |
| quiche/bbr2 | worse | mid-rate | 3 | applied64 | page-reset | off | client-page | 29 | — | 10853/88062† | 3483 | 20694 | — | 9352 | 36.8 | 45.9 | 64.0 | 0 |
| quiche/bbr2 | worse | mid-outage | 3 | none | page-reset | off | client-page | 29 | — | 18189/83337† | 3483 | 3483 | — | 16604 | 8.9 | 20.4 | 25.8 | 0 |
| quiche/bbr2 | worse | mid-outage | 3 | applied64 | page-reset | off | client-page | 29 | — | 18985/57146† | 3483 | 3483 | — | 16935 | 8.9 | 20.4 | 25.8 | 0 |
| quiche/bbr2 | worse | heavy-cluster | 3 | none | page-reset | off | client-page | 29 | 46268 | 4015/15202† | — | — | — | — | 364.1 | 161.5 | 174.6 | 0 |
| quiche/bbr2 | worse | heavy-cluster | 3 | applied64 | page-reset | off | client-page | 29 | 43836 | 3631/14122† | — | — | — | — | 334.7 | 63.9 | 64.0 | 0 |

## Fill units

| Engine/CC | Link | Gesture | K | Budget | Layout | Background | Wire unit | Seed | Moves/gestures | Edge p50/max | First full page | First near-edge record | Live p50/p99 | Unused kB | Debt KiB | Request messages |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quinn/cubic | capped | heavy | 3 | none | page-reset | off | client-page | 29 | 1/1 | 270/270 | 270 | 270 | 26/44 | 0.0 | 133.8 | 1 |
| quinn/cubic | phone | heavy | 3 | none | page-reset | off | client-page | 29 | 1/1 | 1709/1709 | 1709 | 1709 | 195/605 | 0.0 | 133.8 | 1 |
| quinn/cubic | worse | heavy | 3 | none | page-reset | off | client-page | 29 | 1/1 | 64048/64048 | 64048 | 64048 | 12349/28973 | 0.0 | 133.8 | 1 |
| quinn/cubic | capped | read | 3 | none | page-reset | off | client-page | 29 | 7/7 | 0/0 | 204 | 204 | 26/44 | 113.5 | 88.5 | 10 |
| quinn/cubic | capped | read | 3 | none | page-reset | off | chunk16 | 29 | 7/7 | 0/0 | 170 | 166 | 26/44 | 113.5 | 45.7 | 25 |
| quinn/cubic | capped | read | 3 | none | page-reset | off | message | 29 | 7/7 | 0/0 | 392 | 392 | 26/27 | 113.5 | 6.9 | 200 |
| quinn/cubic | capped | held | 3 | none | page-reset | off | chunk16 | 29 | 58/84 | 30/177 | 170 | 166 | 26/42 | 41.3 | 44.4 | 166 |
| quinn/cubic | capped | held | 3 | none | page-reset | off | message | 29 | 11/84 | 327/361 | 392 | 392 | 26/27 | 7.8 | 6.9 | 225 |
| quinn/cubic | capped | home-end | 3 | none | page-reset | off | chunk16 | 29 | 0/1 | —/— | 648 | 648 | 26/42 | 1491.1 | 48.0 | 92 |
| quinn/cubic | capped | home-end | 3 | none | page-reset | off | message | 29 | 0/1 | —/— | — | — | 26/27 | 196.3 | 6.4 | 123 |
| quinn/cubic | capped | heavy | 1 | none | page-reset | off | client-page | 29 | 1/1 | 270/270 | 270 | 270 | 26/44 | 0.0 | 133.8 | 1 |
| quinn/cubic | capped | heavy | 10 | none | page-reset | off | client-page | 29 | 1/1 | 270/270 | 270 | 270 | 26/44 | 0.0 | 133.8 | 1 |
| quinn/cubic | capped | heavy | 1 | none | page-reset | off | chunk16 | 29 | 1/1 | 682/682 | 682 | 682 | 26/41 | 0.0 | 16.0 | 9 |
| quinn/cubic | capped | heavy | 3 | none | page-reset | off | chunk16 | 29 | 1/1 | 369/369 | 369 | 369 | 26/41 | 0.0 | 48.0 | 9 |
| quinn/cubic | capped | heavy | 10 | none | page-reset | off | chunk16 | 29 | 1/1 | 270/270 | 270 | 188 | 26/44 | 0.0 | 133.9 | 9 |
| quinn/cubic | capped | heavy | 1 | none | page-reset | off | message | 29 | 1/1 | 1160/1160 | 1160 | 1160 | 26/29 | 0.0 | 6.7 | 20 |
| quinn/cubic | capped | heavy | 3 | none | page-reset | off | message | 29 | 1/1 | 467/467 | 467 | 467 | 26/50 | 0.0 | 20.1 | 20 |
| quinn/cubic | capped | heavy | 10 | none | page-reset | off | message | 29 | 1/1 | 308/308 | 308 | 308 | 26/43 | 0.0 | 67.0 | 20 |
| quinn/cubic | phone | read | 3 | none | page-reset | off | client-page | 29 | 6/7 | 0/848 | 1348 | 1348 | 151/827 | 78.8 | 88.5 | 9 |
| quinn/cubic | phone | read | 3 | none | page-reset | off | chunk16 | 29 | 5/7 | 121/951 | 1274 | 973 | 164/810 | 24.0 | 44.4 | 15 |
| quinn/cubic | phone | read | 3 | none | page-reset | off | message | 29 | 1/7 | 1735/1735 | 2235 | 2235 | 151/830 | 10.0 | 5.9 | 26 |
| quinn/cubic | phone | held | 3 | none | page-reset | off | chunk16 | 29 | 5/84 | 369/1645 | 1274 | 973 | 164/810 | 24.0 | 44.4 | 15 |
| quinn/cubic | phone | held | 3 | none | page-reset | off | message | 29 | 1/84 | 1735/1735 | 2235 | 2235 | 151/830 | 10.0 | 5.9 | 26 |
| quinn/cubic | phone | home-end | 3 | none | page-reset | off | chunk16 | 29 | 0/1 | —/— | — | — | 151/806 | 114.7 | 48.0 | 7 |
| quinn/cubic | phone | home-end | 3 | none | page-reset | off | message | 29 | 0/1 | —/— | — | — | 167/961 | 31.1 | 4.8 | 21 |
| quinn/cubic | phone | heavy | 1 | none | page-reset | off | client-page | 29 | 1/1 | 1709/1709 | 1709 | 1709 | 195/605 | 0.0 | 133.8 | 1 |
| quinn/cubic | phone | heavy | 10 | none | page-reset | off | client-page | 29 | 1/1 | 1709/1709 | 1709 | 1709 | 195/605 | 0.0 | 133.8 | 1 |
| quinn/cubic | phone | heavy | 1 | none | page-reset | off | chunk16 | 29 | 1/1 | 5780/5780 | 5780 | 5780 | 153/813 | 0.0 | 16.0 | 9 |
| quinn/cubic | phone | heavy | 3 | none | page-reset | off | chunk16 | 29 | 1/1 | 2980/2980 | 2980 | 2706 | 196/831 | 0.0 | 48.0 | 9 |
| quinn/cubic | phone | heavy | 10 | none | page-reset | off | chunk16 | 29 | 1/1 | 1709/1709 | 1709 | 1046 | 195/605 | 0.0 | 133.9 | 9 |
| quinn/cubic | phone | heavy | 1 | none | page-reset | off | message | 29 | 1/1 | 11339/11339 | 11339 | 11339 | 151/869 | 0.0 | 6.7 | 20 |
| quinn/cubic | phone | heavy | 3 | none | page-reset | off | message | 29 | 1/1 | 4629/4629 | 4629 | 4629 | 199/832 | 0.0 | 20.1 | 20 |
| quinn/cubic | phone | heavy | 10 | none | page-reset | off | message | 29 | 1/1 | 2761/2761 | 2761 | 2126 | 208/831 | 0.0 | 67.0 | 20 |
| quinn/cubic | worse | read | 3 | none | page-reset | off | client-page | 29 | 0/7 | —/— | — | — | 511/1291 | 65.6 | 88.5 | 3 |
| quinn/cubic | worse | read | 3 | none | page-reset | off | chunk16 | 29 | 1/7 | 3324/3324 | 3824 | 3375 | 454/1525 | 46.0 | 44.4 | 6 |
| quinn/cubic | worse | read | 3 | none | page-reset | off | message | 29 | 0/7 | —/— | — | — | 935/2636 | 26.0 | 4.3 | 18 |
| quinn/cubic | worse | held | 3 | none | page-reset | off | chunk16 | 29 | 1/84 | 3324/3324 | 3824 | 3375 | 454/1525 | 46.0 | 44.4 | 6 |
| quinn/cubic | worse | held | 3 | none | page-reset | off | message | 29 | 0/84 | —/— | — | — | 935/2636 | 26.0 | 4.3 | 18 |
| quinn/cubic | worse | home-end | 3 | none | page-reset | off | chunk16 | 29 | 0/1 | —/— | — | — | 543/1653 | 23.8 | 48.0 | 3 |
| quinn/cubic | worse | home-end | 3 | none | page-reset | off | message | 29 | 0/1 | —/— | — | — | 655/1941 | 13.1 | 4.3 | 9 |
| quinn/cubic | worse | heavy | 1 | none | page-reset | off | client-page | 29 | 1/1 | 64048/64048 | 64048 | 64048 | 12349/28973 | 0.0 | 133.8 | 1 |
| quinn/cubic | worse | heavy | 10 | none | page-reset | off | client-page | 29 | 1/1 | 64048/64048 | 64048 | 64048 | 12349/28973 | 0.0 | 133.8 | 1 |
| quinn/cubic | worse | heavy | 1 | none | page-reset | off | chunk16 | 29 | 1/1 | 23574/23574 | 23574 | 23574 | 484/2090 | 0.0 | 16.0 | 9 |
| quinn/cubic | worse | heavy | 3 | none | page-reset | off | chunk16 | 29 | 1/1 | 23013/23013 | 23013 | 22874 | 1287/9126 | 0.0 | 48.0 | 9 |
| quinn/cubic | worse | heavy | 10 | none | page-reset | off | chunk16 | 29 | 1/1 | 64048/64048 | 64048 | 4329 | 12349/28973 | 0.0 | 133.9 | 9 |
| quinn/cubic | worse | heavy | 1 | none | page-reset | off | message | 29 | 1/1 | 30684/30684 | 30684 | 30684 | 540/4497 | 0.0 | 6.7 | 20 |
| quinn/cubic | worse | heavy | 3 | none | page-reset | off | message | 29 | 1/1 | 32568/32568 | 32568 | 32503 | 746/7204 | 0.0 | 20.1 | 20 |
| quinn/cubic | worse | heavy | 10 | none | page-reset | off | message | 29 | 1/1 | 42992/42992 | 42992 | 41651 | 3141/17076 | 0.0 | 67.0 | 20 |
| quinn/cubic | capped | read | 3 | none | page-reset | off | newest-first | 29 | 7/7 | 0/0 | 204 | 57 | 26/44 | 113.5 | 88.5 | 10 |
| quinn/cubic | capped | held | 3 | none | page-reset | off | newest-first | 29 | 80/84 | 0/71 | 204 | 57 | 26/136 | 111.8 | 160.9 | 83 |
| quinn/cubic | capped | home-end | 3 | none | page-reset | off | newest-first | 29 | 0/1 | —/— | 1192 | 57 | 26/425 | 2449.1 | 1108.5 | 7 |
| quinn/cubic | capped | heavy | 3 | none | page-reset | off | newest-first | 29 | 1/1 | 270/270 | 270 | 59 | 26/44 | 0.0 | 133.8 | 1 |
| quinn/cubic | capped | read | 3 | none | page-reset | window | chunk16 | 29 | 7/7 | 0/0 | 170 | 166 | 26/56 | 113.5 | 108.4 | 30 |
| quinn/cubic | capped | read | 10 | none | page-reset | window | chunk16 | 29 | 7/7 | 0/0 | 268 | 238 | 26/150 | 447.0 | 200.2 | 54 |
| quinn/cubic | capped | read | 3 | none | page-reset | idle | chunk16 | 29 | 7/7 | 0/0 | 170 | 166 | 26/76 | 113.5 | 133.2 | 30 |
| quinn/cubic | capped | read | 10 | none | page-reset | idle | chunk16 | 29 | 7/7 | 0/0 | 268 | 238 | 26/94 | 447.0 | 136.2 | 54 |
| quinn/cubic | capped | held | 3 | none | page-reset | window | chunk16 | 29 | 55/84 | 30/181 | 170 | 166 | 26/67 | 54.8 | 108.4 | 165 |
| quinn/cubic | capped | held | 10 | none | page-reset | window | chunk16 | 29 | 82/84 | 0/86 | 268 | 238 | 35/176 | 338.9 | 200.2 | 261 |
| quinn/cubic | capped | held | 3 | none | page-reset | idle | chunk16 | 29 | 58/84 | 30/177 | 170 | 166 | 26/62 | 41.3 | 97.7 | 171 |
| quinn/cubic | capped | held | 10 | none | page-reset | idle | chunk16 | 29 | 84/84 | 0/0 | 268 | 238 | 28/129 | 434.3 | 143.4 | 273 |
| quinn/cubic | capped | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 10/1 | 5746/5746 | 843 | 843 | 27/74 | 0.0 | 112.0 | 240 |
| quinn/cubic | capped | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 10/1 | 4432/4432 | 591 | 591 | 124/198 | 0.0 | 224.1 | 240 |
| quinn/cubic | capped | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 10/1 | 5473/5473 | 648 | 648 | 27/67 | 0.0 | 97.7 | 240 |
| quinn/cubic | capped | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 10/1 | 3984/3984 | 524 | 524 | 83/136 | 0.0 | 160.1 | 240 |
| quinn/cubic | phone | read | 3 | none | page-reset | off | newest-first | 29 | 6/7 | 0/848 | 1348 | 324 | 151/827 | 78.8 | 88.5 | 9 |
| quinn/cubic | phone | held | 3 | none | page-reset | off | newest-first | 29 | 7/84 | 0/963 | 1348 | 324 | 161/666 | 42.1 | 110.9 | 10 |
| quinn/cubic | phone | home-end | 3 | none | page-reset | off | newest-first | 29 | 0/1 | —/— | — | 324 | 157/806 | 194.6 | 1072.9 | 3 |
| quinn/cubic | phone | heavy | 3 | none | page-reset | off | newest-first | 29 | 1/1 | 1709/1709 | 1709 | 330 | 195/605 | 0.0 | 133.8 | 1 |
| quinn/cubic | phone | read | 3 | none | page-reset | window | chunk16 | 29 | 6/7 | 0/842 | 1342 | 973 | 207/649 | 29.8 | 108.4 | 22 |
| quinn/cubic | phone | read | 10 | none | page-reset | window | chunk16 | 29 | 5/7 | 0/1206 | 1706 | 1393 | 193/603 | 112.3 | 200.2 | 30 |
| quinn/cubic | phone | read | 3 | none | page-reset | idle | chunk16 | 29 | 5/7 | 121/951 | 1274 | 973 | 215/638 | 23.9 | 97.7 | 20 |
| quinn/cubic | phone | read | 10 | none | page-reset | idle | chunk16 | 29 | 5/7 | 0/1206 | 1706 | 1393 | 209/637 | 127.5 | 136.2 | 30 |
| quinn/cubic | phone | held | 3 | none | page-reset | window | chunk16 | 29 | 6/84 | 277/1077 | 1342 | 973 | 207/649 | 29.8 | 108.4 | 22 |
| quinn/cubic | phone | held | 10 | none | page-reset | window | chunk16 | 29 | 6/84 | 71/1206 | 1706 | 1393 | 193/603 | 87.7 | 200.2 | 30 |
| quinn/cubic | phone | held | 3 | none | page-reset | idle | chunk16 | 29 | 5/84 | 369/1645 | 1274 | 973 | 215/638 | 23.9 | 97.7 | 20 |
| quinn/cubic | phone | held | 10 | none | page-reset | idle | chunk16 | 29 | 6/84 | 71/1206 | 1706 | 1393 | 209/637 | 103.0 | 136.2 | 30 |
| quinn/cubic | phone | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 10/1 | 100794/100794 | 8107 | 8107 | 219/2522 | 0.0 | 112.0 | 240 |
| quinn/cubic | phone | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 10/1 | 94796/94796 | 7651 | 7651 | 237/5158 | 0.0 | 224.1 | 240 |
| quinn/cubic | phone | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 10/1 | 101212/101212 | 10017 | 10017 | 218/2460 | 0.0 | 137.4 | 240 |
| quinn/cubic | phone | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 10/1 | 96876/96876 | 6692 | 5288 | 232/5662 | 0.0 | 160.1 | 240 |
| quinn/cubic | worse | read | 3 | none | page-reset | off | newest-first | 29 | 0/7 | —/— | — | 1414 | 511/1291 | 65.6 | 88.5 | 3 |
| quinn/cubic | worse | held | 3 | none | page-reset | off | newest-first | 29 | 0/84 | —/— | — | 1414 | 511/1291 | 65.6 | 88.5 | 3 |
| quinn/cubic | worse | home-end | 3 | none | page-reset | off | newest-first | 29 | 0/1 | —/— | — | 1414 | 543/1653 | 23.8 | 1072.9 | 3 |
| quinn/cubic | worse | heavy | 3 | none | page-reset | off | newest-first | 29 | 1/1 | 64048/64048 | 64048 | 1425 | 12349/28973 | 0.0 | 133.8 | 1 |
| quinn/cubic | worse | read | 3 | none | page-reset | window | chunk16 | 29 | 1/7 | 3334/3334 | 3834 | 3375 | 450/1169 | 56.6 | 108.4 | 11 |
| quinn/cubic | worse | read | 10 | none | page-reset | window | chunk16 | 29 | 0/7 | —/— | — | — | 452/1179 | 65.5 | 200.2 | 16 |
| quinn/cubic | worse | read | 3 | none | page-reset | idle | chunk16 | 29 | 1/7 | 3324/3324 | 3824 | 3375 | 443/1601 | 46.0 | 97.7 | 11 |
| quinn/cubic | worse | read | 10 | none | page-reset | idle | chunk16 | 29 | 0/7 | —/— | — | — | 418/1167 | 65.5 | 136.2 | 16 |
| quinn/cubic | worse | held | 3 | none | page-reset | window | chunk16 | 29 | 1/84 | 3334/3334 | 3834 | 3375 | 450/1169 | 56.6 | 108.4 | 11 |
| quinn/cubic | worse | held | 10 | none | page-reset | window | chunk16 | 29 | 0/84 | —/— | — | — | 452/1179 | 65.5 | 200.2 | 16 |
| quinn/cubic | worse | held | 3 | none | page-reset | idle | chunk16 | 29 | 1/84 | 3324/3324 | 3824 | 3375 | 443/1601 | 46.0 | 97.7 | 11 |
| quinn/cubic | worse | held | 10 | none | page-reset | idle | chunk16 | 29 | 0/84 | —/— | — | — | 418/1167 | 65.5 | 136.2 | 16 |
| quinn/cubic | worse | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 0/1 | —/— | 34344 | 34321 | 512/2704† | 997.7 | 112.0 | 69 |
| quinn/cubic | worse | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 0/1 | —/— | 72649 | 72649 | 1162/28459 | 917.0 | 224.1 | 66 |
| quinn/cubic | worse | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 0/1 | —/— | 40040 | 40040 | 593/8212 | 1087.5 | 122.0 | 73 |
| quinn/cubic | worse | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 0/1 | —/— | 72649 | 72649 | 1162/28459 | 917.0 | 160.1 | 66 |
| quiche/cubic | capped | heavy | 3 | none | page-reset | off | client-page | 29 | 1/1 | 267/267 | 267 | 267 | 26/42 | 0.0 | 54.9 | 1 |
| quiche/cubic | phone | heavy | 3 | none | page-reset | off | client-page | 29 | 1/1 | 2799/2799 | 2799 | 2799 | 166/617 | 0.0 | 48.9 | 1 |
| quiche/cubic | worse | heavy | 3 | none | page-reset | off | client-page | 29 | 1/1 | 20543/20543 | 20543 | 20543 | 460/1780 | 0.0 | 50.5 | 1 |
| quiche/cubic | capped | read | 3 | none | page-reset | off | client-page | 29 | 7/7 | 0/0 | 125 | 125 | 26/45 | 113.5 | 48.1 | 10 |
| quiche/cubic | capped | read | 3 | none | page-reset | off | chunk16 | 29 | 7/7 | 0/0 | 125 | 125 | 26/40 | 113.5 | 42.0 | 25 |
| quiche/cubic | capped | read | 3 | none | page-reset | off | message | 29 | 7/7 | 0/0 | 377 | 377 | 26/27 | 113.5 | 6.9 | 200 |
| quiche/cubic | capped | held | 3 | none | page-reset | off | chunk16 | 29 | 57/84 | 29/180 | 125 | 125 | 26/48 | 64.2 | 43.3 | 165 |
| quiche/cubic | capped | held | 3 | none | page-reset | off | message | 29 | 11/84 | 329/369 | 377 | 377 | 26/27 | 9.3 | 6.9 | 226 |
| quiche/cubic | capped | home-end | 3 | none | page-reset | off | chunk16 | 29 | 0/1 | —/— | 578 | 578 | 26/41 | 1538.5 | 39.8 | 95 |
| quiche/cubic | capped | home-end | 3 | none | page-reset | off | message | 29 | 0/1 | —/— | — | — | 26/26 | 201.7 | 6.4 | 126 |
| quiche/cubic | capped | heavy | 1 | none | page-reset | off | client-page | 29 | 1/1 | 267/267 | 267 | 267 | 26/42 | 0.0 | 54.9 | 1 |
| quiche/cubic | capped | heavy | 10 | none | page-reset | off | client-page | 29 | 1/1 | 267/267 | 267 | 267 | 26/42 | 0.0 | 54.9 | 1 |
| quiche/cubic | capped | heavy | 1 | none | page-reset | off | chunk16 | 29 | 1/1 | 719/719 | 719 | 719 | 26/34 | 0.0 | 16.0 | 9 |
| quiche/cubic | capped | heavy | 3 | none | page-reset | off | chunk16 | 29 | 1/1 | 300/300 | 300 | 300 | 26/36 | 0.0 | 39.8 | 9 |
| quiche/cubic | capped | heavy | 10 | none | page-reset | off | chunk16 | 29 | 1/1 | 268/268 | 268 | 268 | 26/43 | 0.0 | 55.2 | 9 |
| quiche/cubic | capped | heavy | 1 | none | page-reset | off | message | 29 | 1/1 | 1166/1166 | 1166 | 1166 | 26/26 | 0.0 | 6.7 | 20 |
| quiche/cubic | capped | heavy | 3 | none | page-reset | off | message | 29 | 1/1 | 461/461 | 461 | 461 | 26/30 | 0.0 | 20.1 | 20 |
| quiche/cubic | capped | heavy | 10 | none | page-reset | off | message | 29 | 1/1 | 269/269 | 269 | 269 | 26/44 | 0.0 | 48.0 | 20 |
| quiche/cubic | phone | read | 3 | none | page-reset | off | client-page | 29 | 5/7 | 470/868 | 996 | 996 | 183/765 | 47.5 | 41.2 | 8 |
| quiche/cubic | phone | read | 3 | none | page-reset | off | chunk16 | 29 | 4/7 | 495/969 | 995 | 995 | 175/855 | 43.5 | 38.7 | 13 |
| quiche/cubic | phone | read | 3 | none | page-reset | off | message | 29 | 1/7 | 2655/2655 | 3155 | 2861 | 151/569 | 4.7 | 4.7 | 24 |
| quiche/cubic | phone | held | 3 | none | page-reset | off | chunk16 | 29 | 4/84 | 495/1166 | 995 | 995 | 163/855 | 43.5 | 38.7 | 13 |
| quiche/cubic | phone | held | 3 | none | page-reset | off | message | 29 | 1/84 | 3264/3264 | 3764 | 2861 | 151/555 | 6.0 | 4.3 | 25 |
| quiche/cubic | phone | home-end | 3 | none | page-reset | off | chunk16 | 29 | 0/1 | —/— | — | — | 151/536 | 116.8 | 41.7 | 8 |
| quiche/cubic | phone | home-end | 3 | none | page-reset | off | message | 29 | 0/1 | —/— | — | — | 151/503 | 21.8 | 4.3 | 18 |
| quiche/cubic | phone | heavy | 1 | none | page-reset | off | client-page | 29 | 1/1 | 2562/2562 | 2562 | 2562 | 153/593 | 0.0 | 53.4 | 1 |
| quiche/cubic | phone | heavy | 10 | none | page-reset | off | client-page | 29 | 1/1 | 2799/2799 | 2799 | 2799 | 166/617 | 0.0 | 48.9 | 1 |
| quiche/cubic | phone | heavy | 1 | none | page-reset | off | chunk16 | 29 | 1/1 | 9580/9580 | 9580 | 9580 | 155/580 | 0.0 | 13.2 | 9 |
| quiche/cubic | phone | heavy | 3 | none | page-reset | off | chunk16 | 29 | 1/1 | 3090/3090 | 3090 | 3090 | 185/536 | 0.0 | 41.7 | 9 |
| quiche/cubic | phone | heavy | 10 | none | page-reset | off | chunk16 | 29 | 1/1 | 2577/2577 | 2577 | 2537 | 155/540 | 0.0 | 51.2 | 9 |
| quiche/cubic | phone | heavy | 1 | none | page-reset | off | message | 29 | 1/1 | 14760/14760 | 14760 | 14760 | 153/559 | 0.0 | 6.7 | 20 |
| quiche/cubic | phone | heavy | 3 | none | page-reset | off | message | 29 | 1/1 | 6754/6754 | 6754 | 6754 | 193/526 | 0.0 | 15.7 | 20 |
| quiche/cubic | phone | heavy | 10 | none | page-reset | off | message | 29 | 1/1 | 2820/2820 | 2820 | 2820 | 160/561 | 0.0 | 47.2 | 20 |
| quiche/cubic | worse | read | 3 | none | page-reset | off | client-page | 29 | 0/7 | —/— | — | — | 620/1905 | 10.2 | 23.6 | 3 |
| quiche/cubic | worse | read | 3 | none | page-reset | off | chunk16 | 29 | 0/7 | —/— | — | — | 544/1291 | 18.0 | 23.4 | 3 |
| quiche/cubic | worse | read | 3 | none | page-reset | off | message | 29 | 0/7 | —/— | — | — | 677/1408 | 6.6 | 4.3 | 7 |
| quiche/cubic | worse | held | 3 | none | page-reset | off | chunk16 | 29 | 0/84 | —/— | — | — | 542/1291 | 18.0 | 23.4 | 3 |
| quiche/cubic | worse | held | 3 | none | page-reset | off | message | 29 | 0/84 | —/— | — | — | 671/1408 | 6.6 | 4.3 | 7 |
| quiche/cubic | worse | home-end | 3 | none | page-reset | off | chunk16 | 29 | 0/1 | —/— | — | — | 607/1291 | 9.3 | 18.8 | 3 |
| quiche/cubic | worse | home-end | 3 | none | page-reset | off | message | 29 | 0/1 | —/— | — | — | 648/1856 | 7.3 | 4.3 | 6 |
| quiche/cubic | worse | heavy | 1 | none | page-reset | off | client-page | 29 | 1/1 | 23879/23879 | 23879 | 23879 | 470/1755 | 0.0 | 56.1 | 1 |
| quiche/cubic | worse | heavy | 10 | none | page-reset | off | client-page | 29 | 1/1 | 23733/23733 | 23733 | 23733 | 538/4679 | 0.0 | 53.7 | 1 |
| quiche/cubic | worse | heavy | 1 | none | page-reset | off | chunk16 | 29 | 1/1 | 61608/61608 | 61608 | 61608 | 1026/16785 | 0.0 | 16.0 | 9 |
| quiche/cubic | worse | heavy | 3 | none | page-reset | off | chunk16 | 29 | 1/1 | 23208/23208 | 23208 | 22771 | 529/1821 | 0.0 | 28.9 | 9 |
| quiche/cubic | worse | heavy | 10 | none | page-reset | off | chunk16 | 29 | 1/1 | 23970/23970 | 23970 | 21598 | 485/1241 | 0.0 | 47.3 | 9 |
| quiche/cubic | worse | heavy | 1 | none | page-reset | off | message | 29 | 1/1 | 63990/63990 | 63990 | 63990 | 719/4597 | 0.0 | 6.7 | 20 |
| quiche/cubic | worse | heavy | 3 | none | page-reset | off | message | 29 | 1/1 | 24408/24408 | 24408 | 24408 | 498/1755 | 0.0 | 15.1 | 20 |
| quiche/cubic | worse | heavy | 10 | none | page-reset | off | message | 29 | 1/1 | 26063/26063 | 26063 | 26062 | 511/1730 | 0.0 | 41.8 | 20 |
| quiche/cubic | capped | read | 3 | none | page-reset | off | newest-first | 29 | 7/7 | 0/0 | 125 | 54 | 26/45 | 113.5 | 48.1 | 10 |
| quiche/cubic | capped | held | 3 | none | page-reset | off | newest-first | 29 | 80/84 | 0/73 | 125 | 54 | 26/142 | 112.8 | 150.5 | 83 |
| quiche/cubic | capped | home-end | 3 | none | page-reset | off | newest-first | 29 | 0/1 | —/— | 484 | 54 | 26/722 | 2244.4 | 983.4 | 7 |
| quiche/cubic | capped | heavy | 3 | none | page-reset | off | newest-first | 29 | 1/1 | 267/267 | 267 | 59 | 26/42 | 0.0 | 54.9 | 1 |
| quiche/cubic | capped | read | 3 | none | page-reset | window | chunk16 | 29 | 7/7 | 0/0 | 125 | 125 | 26/52 | 113.5 | 70.8 | 30 |
| quiche/cubic | capped | read | 10 | none | page-reset | window | chunk16 | 29 | 7/7 | 0/0 | 125 | 125 | 26/142 | 447.0 | 163.3 | 54 |
| quiche/cubic | capped | read | 3 | none | page-reset | idle | chunk16 | 29 | 7/7 | 0/0 | 125 | 125 | 26/81 | 113.5 | 97.7 | 30 |
| quiche/cubic | capped | read | 10 | none | page-reset | idle | chunk16 | 29 | 7/7 | 0/0 | 125 | 125 | 26/105 | 447.0 | 133.9 | 54 |
| quiche/cubic | capped | held | 3 | none | page-reset | window | chunk16 | 29 | 55/84 | 37/197 | 125 | 125 | 26/67 | 39.2 | 83.4 | 164 |
| quiche/cubic | capped | held | 10 | none | page-reset | window | chunk16 | 29 | 82/84 | 0/113 | 125 | 125 | 29/177 | 293.4 | 182.5 | 257 |
| quiche/cubic | capped | held | 3 | none | page-reset | idle | chunk16 | 29 | 57/84 | 30/185 | 125 | 125 | 26/86 | 62.9 | 97.7 | 170 |
| quiche/cubic | capped | held | 10 | none | page-reset | idle | chunk16 | 29 | 84/84 | 0/0 | 125 | 125 | 28/131 | 434.2 | 138.7 | 273 |
| quiche/cubic | capped | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 10/1 | 5731/5731 | 780 | 780 | 28/74 | 0.0 | 88.2 | 240 |
| quiche/cubic | capped | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 10/1 | 4496/4496 | 528 | 528 | 125/204 | 0.0 | 200.1 | 240 |
| quiche/cubic | capped | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 10/1 | 5402/5402 | 578 | 578 | 26/82 | 0.0 | 97.7 | 240 |
| quiche/cubic | capped | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 10/1 | 3980/3980 | 474 | 474 | 116/139 | 0.0 | 136.1 | 240 |
| quiche/cubic | phone | read | 3 | none | page-reset | off | newest-first | 29 | 5/7 | 470/868 | 996 | 311 | 183/765 | 47.5 | 41.2 | 8 |
| quiche/cubic | phone | held | 3 | none | page-reset | off | newest-first | 29 | 5/84 | 496/912 | 996 | 311 | 183/765 | 47.5 | 41.2 | 8 |
| quiche/cubic | phone | home-end | 3 | none | page-reset | off | newest-first | 29 | 0/1 | —/— | — | 311 | 151/592 | 122.4 | 48.9 | 3 |
| quiche/cubic | phone | heavy | 3 | none | page-reset | off | newest-first | 29 | 1/1 | 2562/2562 | 2562 | 330 | 153/593 | 0.0 | 53.4 | 1 |
| quiche/cubic | phone | read | 3 | none | page-reset | window | chunk16 | 29 | 5/7 | 495/899 | 995 | 995 | 244/564 | 9.9 | 54.5 | 20 |
| quiche/cubic | phone | read | 10 | none | page-reset | window | chunk16 | 29 | 5/7 | 495/842 | 995 | 995 | 239/713 | 42.0 | 50.0 | 28 |
| quiche/cubic | phone | read | 3 | none | page-reset | idle | chunk16 | 29 | 4/7 | 495/969 | 995 | 995 | 194/855 | 43.5 | 38.7 | 18 |
| quiche/cubic | phone | read | 10 | none | page-reset | idle | chunk16 | 29 | 5/7 | 495/842 | 995 | 995 | 230/713 | 42.0 | 50.0 | 28 |
| quiche/cubic | phone | held | 3 | none | page-reset | window | chunk16 | 29 | 4/84 | 495/843 | 995 | 995 | 248/585 | 59.6 | 55.5 | 19 |
| quiche/cubic | phone | held | 10 | none | page-reset | window | chunk16 | 29 | 4/84 | 495/837 | 995 | 995 | 213/711 | 79.4 | 48.1 | 27 |
| quiche/cubic | phone | held | 3 | none | page-reset | idle | chunk16 | 29 | 4/84 | 495/1166 | 995 | 995 | 198/855 | 43.5 | 38.7 | 18 |
| quiche/cubic | phone | held | 10 | none | page-reset | idle | chunk16 | 29 | 4/84 | 495/837 | 995 | 995 | 233/711 | 80.7 | 48.1 | 26 |
| quiche/cubic | phone | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 0/1 | —/— | 12491 | 12491 | 250/729 | 2836.4 | 100.8 | 182 |
| quiche/cubic | phone | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 0/1 | —/— | 15066 | 11067 | 261/803 | 3050.1 | 155.7 | 200 |
| quiche/cubic | phone | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 0/1 | —/— | 14096 | 14083 | 241/884 | 2917.1 | 58.8 | 188 |
| quiche/cubic | phone | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 0/1 | —/— | 16877 | 14389 | 254/977 | 3003.0 | 92.6 | 197 |
| quiche/cubic | worse | read | 3 | none | page-reset | off | newest-first | 29 | 0/7 | —/— | — | 2173 | 619/1905 | 10.2 | 23.6 | 3 |
| quiche/cubic | worse | held | 3 | none | page-reset | off | newest-first | 29 | 0/84 | —/— | — | 2173 | 619/1905 | 10.2 | 23.6 | 3 |
| quiche/cubic | worse | home-end | 3 | none | page-reset | off | newest-first | 29 | 0/1 | —/— | — | 2173 | 607/1291 | 8.2 | 18.8 | 3 |
| quiche/cubic | worse | heavy | 3 | none | page-reset | off | newest-first | 29 | 1/1 | 23390/23390 | 23390 | 2308 | 472/1930 | 0.0 | 56.7 | 1 |
| quiche/cubic | worse | read | 3 | none | page-reset | window | chunk16 | 29 | 0/7 | —/— | — | — | 470/1291 | 18.0 | 23.4 | 8 |
| quiche/cubic | worse | read | 10 | none | page-reset | window | chunk16 | 29 | 0/7 | —/— | — | — | 516/1291 | 18.0 | 28.8 | 15 |
| quiche/cubic | worse | read | 3 | none | page-reset | idle | chunk16 | 29 | 0/7 | —/— | — | — | 472/1291 | 18.0 | 23.4 | 8 |
| quiche/cubic | worse | read | 10 | none | page-reset | idle | chunk16 | 29 | 0/7 | —/— | — | — | 557/1291 | 18.0 | 23.4 | 15 |
| quiche/cubic | worse | held | 3 | none | page-reset | window | chunk16 | 29 | 0/84 | —/— | — | — | 471/1291 | 18.0 | 23.4 | 8 |
| quiche/cubic | worse | held | 10 | none | page-reset | window | chunk16 | 29 | 0/84 | —/— | — | — | 613/1533 | 18.0 | 23.4 | 15 |
| quiche/cubic | worse | held | 3 | none | page-reset | idle | chunk16 | 29 | 0/84 | —/— | — | — | 521/1314 | 18.0 | 23.4 | 8 |
| quiche/cubic | worse | held | 10 | none | page-reset | idle | chunk16 | 29 | 0/84 | —/— | — | — | 557/1291 | 18.0 | 23.4 | 15 |
| quiche/cubic | worse | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 0/1 | —/— | 88240 | 88240 | 588/2410 | 533.2 | 101.5 | 39 |
| quiche/cubic | worse | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 0/1 | —/— | — | 111488 | 956/17752 | 384.7 | 155.9 | 34 |
| quiche/cubic | worse | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 0/1 | —/— | 71231 | 71231 | 608/3805 | 607.2 | 36.5 | 44 |
| quiche/cubic | worse | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 0/1 | —/— | 109379 | 102292 | 646/4146 | 479.0 | 101.3 | 41 |
| quinn/bbr | capped | heavy | 3 | none | page-reset | off | client-page | 29 | 1/1 | 188/188 | 188 | 188 | 26/88 | 0.0 | 133.8 | 1 |
| quinn/bbr | phone | heavy | 3 | none | page-reset | off | client-page | 29 | 1/1 | 1150/1150 | 1150 | 1150 | 234/831 | 0.0 | 133.8 | 1 |
| quinn/bbr | worse | heavy | 3 | none | page-reset | off | client-page | 29 | 1/1 | 4115/4115 | 4115 | 4115 | 605/1287 | 0.0 | 133.8 | 1 |
| quinn/bbr | capped | read | 3 | none | page-reset | off | client-page | 29 | 7/7 | 0/0 | 132 | 132 | 26/45 | 113.5 | 88.5 | 10 |
| quinn/bbr | capped | read | 3 | none | page-reset | off | chunk16 | 29 | 7/7 | 0/0 | 95 | 88 | 26/45 | 113.5 | 45.7 | 25 |
| quinn/bbr | capped | read | 3 | none | page-reset | off | message | 29 | 7/7 | 0/0 | 392 | 392 | 26/27 | 113.5 | 6.9 | 200 |
| quinn/bbr | capped | held | 3 | none | page-reset | off | chunk16 | 29 | 58/84 | 31/177 | 95 | 88 | 26/43 | 41.3 | 44.4 | 166 |
| quinn/bbr | capped | held | 3 | none | page-reset | off | message | 29 | 11/84 | 327/361 | 392 | 392 | 26/27 | 7.8 | 6.9 | 225 |
| quinn/bbr | capped | home-end | 3 | none | page-reset | off | chunk16 | 29 | 0/1 | —/— | 688 | 688 | 26/46 | 1458.3 | 48.0 | 90 |
| quinn/bbr | capped | home-end | 3 | none | page-reset | off | message | 29 | 0/1 | —/— | — | — | 26/27 | 196.3 | 6.4 | 123 |
| quinn/bbr | capped | heavy | 1 | none | page-reset | off | client-page | 29 | 1/1 | 188/188 | 188 | 188 | 26/88 | 0.0 | 133.8 | 1 |
| quinn/bbr | capped | heavy | 10 | none | page-reset | off | client-page | 29 | 1/1 | 188/188 | 188 | 188 | 26/88 | 0.0 | 133.8 | 1 |
| quinn/bbr | capped | heavy | 1 | none | page-reset | off | chunk16 | 29 | 1/1 | 601/601 | 601 | 601 | 26/33 | 0.0 | 16.0 | 9 |
| quinn/bbr | capped | heavy | 3 | none | page-reset | off | chunk16 | 29 | 1/1 | 383/383 | 383 | 374 | 26/51 | 0.0 | 48.0 | 9 |
| quinn/bbr | capped | heavy | 10 | none | page-reset | off | chunk16 | 29 | 1/1 | 188/188 | 188 | 115 | 26/88 | 0.0 | 133.9 | 9 |
| quinn/bbr | capped | heavy | 1 | none | page-reset | off | message | 29 | 1/1 | 1160/1160 | 1160 | 1160 | 26/29 | 0.0 | 6.7 | 20 |
| quinn/bbr | capped | heavy | 3 | none | page-reset | off | message | 29 | 1/1 | 425/425 | 425 | 425 | 26/26 | 0.0 | 20.1 | 20 |
| quinn/bbr | capped | heavy | 10 | none | page-reset | off | message | 29 | 1/1 | 257/257 | 257 | 257 | 26/70 | 0.0 | 67.0 | 20 |
| quinn/bbr | phone | read | 3 | none | page-reset | off | client-page | 29 | 7/7 | 0/284 | 784 | 784 | 151/534 | 113.5 | 88.5 | 10 |
| quinn/bbr | phone | read | 3 | none | page-reset | off | chunk16 | 29 | 7/7 | 0/0 | 477 | 448 | 151/575 | 113.5 | 47.6 | 25 |
| quinn/bbr | phone | read | 3 | none | page-reset | off | message | 29 | 1/7 | 1735/1735 | 2235 | 2235 | 151/807 | 14.9 | 5.9 | 29 |
| quinn/bbr | phone | held | 3 | none | page-reset | off | chunk16 | 29 | 10/84 | 309/679 | 477 | 448 | 151/575 | 51.1 | 47.6 | 29 |
| quinn/bbr | phone | held | 3 | none | page-reset | off | message | 29 | 1/84 | 1735/1735 | 2235 | 2235 | 151/807 | 14.9 | 5.9 | 29 |
| quinn/bbr | phone | home-end | 3 | none | page-reset | off | chunk16 | 29 | 0/1 | —/— | — | — | 151/781 | 198.0 | 48.0 | 13 |
| quinn/bbr | phone | home-end | 3 | none | page-reset | off | message | 29 | 0/1 | —/— | — | — | 151/806 | 31.1 | 4.8 | 21 |
| quinn/bbr | phone | heavy | 1 | none | page-reset | off | client-page | 29 | 1/1 | 1150/1150 | 1150 | 1150 | 234/831 | 0.0 | 133.8 | 1 |
| quinn/bbr | phone | heavy | 10 | none | page-reset | off | client-page | 29 | 1/1 | 1150/1150 | 1150 | 1150 | 234/831 | 0.0 | 133.8 | 1 |
| quinn/bbr | phone | heavy | 1 | none | page-reset | off | chunk16 | 29 | 1/1 | 4517/4517 | 4517 | 4517 | 151/579 | 0.0 | 16.0 | 9 |
| quinn/bbr | phone | heavy | 3 | none | page-reset | off | chunk16 | 29 | 1/1 | 1930/1930 | 1930 | 1930 | 233/831 | 0.0 | 48.0 | 9 |
| quinn/bbr | phone | heavy | 10 | none | page-reset | off | chunk16 | 29 | 1/1 | 1150/1150 | 1150 | 556 | 303/875 | 0.0 | 133.9 | 9 |
| quinn/bbr | phone | heavy | 1 | none | page-reset | off | message | 29 | 1/1 | 8289/8289 | 8289 | 8289 | 151/579 | 0.0 | 6.7 | 20 |
| quinn/bbr | phone | heavy | 3 | none | page-reset | off | message | 29 | 1/1 | 3135/3135 | 3135 | 3135 | 151/834 | 0.0 | 20.1 | 20 |
| quinn/bbr | phone | heavy | 10 | none | page-reset | off | message | 29 | 1/1 | 1987/1987 | 1987 | 1986 | 278/868 | 0.0 | 67.0 | 20 |
| quinn/bbr | worse | read | 3 | none | page-reset | off | client-page | 29 | 2/7 | 719/2187 | 2687 | 2687 | 608/1420 | 34.1 | 88.5 | 5 |
| quinn/bbr | worse | read | 3 | none | page-reset | off | chunk16 | 29 | 2/7 | 886/1230 | 1730 | 1696 | 570/1380 | 21.3 | 44.4 | 9 |
| quinn/bbr | worse | read | 3 | none | page-reset | off | message | 29 | 0/7 | —/— | — | — | 606/1998 | 20.4 | 4.3 | 15 |
| quinn/bbr | worse | held | 3 | none | page-reset | off | chunk16 | 29 | 2/84 | 1126/1230 | 1730 | 1696 | 570/1380 | 21.3 | 44.4 | 9 |
| quinn/bbr | worse | held | 3 | none | page-reset | off | message | 29 | 0/84 | —/— | — | — | 606/1998 | 20.4 | 4.3 | 15 |
| quinn/bbr | worse | home-end | 3 | none | page-reset | off | chunk16 | 29 | 0/1 | —/— | — | — | 628/1447 | 59.1 | 48.0 | 6 |
| quinn/bbr | worse | home-end | 3 | none | page-reset | off | message | 29 | 0/1 | —/— | — | — | 598/1250 | 13.1 | 4.3 | 9 |
| quinn/bbr | worse | heavy | 1 | none | page-reset | off | client-page | 29 | 1/1 | 4115/4115 | 4115 | 4115 | 605/1287 | 0.0 | 133.8 | 1 |
| quinn/bbr | worse | heavy | 10 | none | page-reset | off | client-page | 29 | 1/1 | 4115/4115 | 4115 | 4115 | 605/1287 | 0.0 | 133.8 | 1 |
| quinn/bbr | worse | heavy | 1 | none | page-reset | off | chunk16 | 29 | 1/1 | 8238/8238 | 8238 | 8238 | 455/1431 | 0.0 | 16.0 | 9 |
| quinn/bbr | worse | heavy | 3 | none | page-reset | off | chunk16 | 29 | 1/1 | 5546/5546 | 5546 | 5546 | 645/1369 | 0.0 | 48.0 | 9 |
| quinn/bbr | worse | heavy | 10 | none | page-reset | off | chunk16 | 29 | 1/1 | 4130/4130 | 4130 | 2214 | 633/1470 | 0.0 | 133.9 | 9 |
| quinn/bbr | worse | heavy | 1 | none | page-reset | off | message | 29 | 1/1 | 16573/16573 | 16573 | 16573 | 462/1557 | 0.0 | 6.7 | 20 |
| quinn/bbr | worse | heavy | 3 | none | page-reset | off | message | 29 | 1/1 | 8803/8803 | 8803 | 8803 | 531/1425 | 0.0 | 20.1 | 20 |
| quinn/bbr | worse | heavy | 10 | none | page-reset | off | message | 29 | 1/1 | 4237/4237 | 4237 | 3765 | 720/1847 | 0.0 | 67.0 | 20 |
| quinn/bbr | capped | read | 3 | none | page-reset | off | newest-first | 29 | 7/7 | 0/0 | 132 | 57 | 26/45 | 113.5 | 88.5 | 10 |
| quinn/bbr | capped | held | 3 | none | page-reset | off | newest-first | 29 | 80/84 | 0/65 | 132 | 57 | 26/146 | 111.2 | 161.6 | 83 |
| quinn/bbr | capped | home-end | 3 | none | page-reset | off | newest-first | 29 | 0/1 | —/— | 1224 | 57 | 26/426 | 2043.0 | 1100.3 | 7 |
| quinn/bbr | capped | heavy | 3 | none | page-reset | off | newest-first | 29 | 1/1 | 188/188 | 188 | 59 | 26/88 | 0.0 | 133.8 | 1 |
| quinn/bbr | capped | read | 3 | none | page-reset | window | chunk16 | 29 | 7/7 | 0/0 | 95 | 88 | 26/64 | 113.5 | 108.4 | 30 |
| quinn/bbr | capped | read | 10 | none | page-reset | window | chunk16 | 29 | 7/7 | 0/0 | 184 | 156 | 26/112 | 447.0 | 200.2 | 54 |
| quinn/bbr | capped | read | 3 | none | page-reset | idle | chunk16 | 29 | 7/7 | 0/0 | 95 | 88 | 26/102 | 113.5 | 121.7 | 30 |
| quinn/bbr | capped | read | 10 | none | page-reset | idle | chunk16 | 29 | 7/7 | 0/0 | 184 | 156 | 26/102 | 447.0 | 136.2 | 54 |
| quinn/bbr | capped | held | 3 | none | page-reset | window | chunk16 | 29 | 56/84 | 31/190 | 95 | 88 | 26/68 | 35.9 | 108.4 | 167 |
| quinn/bbr | capped | held | 10 | none | page-reset | window | chunk16 | 29 | 83/84 | 0/45 | 184 | 156 | 27/124 | 327.7 | 200.2 | 263 |
| quinn/bbr | capped | held | 3 | none | page-reset | idle | chunk16 | 29 | 56/84 | 32/179 | 95 | 88 | 26/82 | 35.9 | 111.9 | 167 |
| quinn/bbr | capped | held | 10 | none | page-reset | idle | chunk16 | 29 | 84/84 | 0/0 | 184 | 156 | 26/121 | 429.1 | 143.4 | 273 |
| quinn/bbr | capped | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 10/1 | 5645/5645 | 677 | 677 | 27/80 | 0.0 | 112.0 | 240 |
| quinn/bbr | capped | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 10/1 | 4487/4487 | 620 | 620 | 121/154 | 0.0 | 224.1 | 240 |
| quinn/bbr | capped | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 10/1 | 5509/5509 | 688 | 688 | 27/101 | 0.0 | 97.7 | 240 |
| quinn/bbr | capped | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 10/1 | 3919/3919 | 463 | 452 | 91/139 | 0.0 | 160.1 | 240 |
| quinn/bbr | phone | read | 3 | none | page-reset | off | newest-first | 29 | 7/7 | 0/284 | 784 | 324 | 151/534 | 113.5 | 88.5 | 10 |
| quinn/bbr | phone | held | 3 | none | page-reset | off | newest-first | 29 | 15/84 | 142/673 | 784 | 324 | 236/786 | 63.9 | 215.0 | 18 |
| quinn/bbr | phone | home-end | 3 | none | page-reset | off | newest-first | 29 | 0/1 | —/— | — | 324 | 166/1727 | 342.5 | 1072.9 | 3 |
| quinn/bbr | phone | heavy | 3 | none | page-reset | off | newest-first | 29 | 1/1 | 1150/1150 | 1150 | 330 | 234/831 | 0.0 | 133.8 | 1 |
| quinn/bbr | phone | read | 3 | none | page-reset | window | chunk16 | 29 | 6/7 | 0/868 | 477 | 448 | 158/757 | 84.8 | 109.7 | 26 |
| quinn/bbr | phone | read | 10 | none | page-reset | window | chunk16 | 29 | 6/7 | 0/692 | 1192 | 719 | 325/2154 | 345.7 | 200.2 | 45 |
| quinn/bbr | phone | read | 3 | none | page-reset | idle | chunk16 | 29 | 7/7 | 0/0 | 477 | 448 | 260/829 | 107.9 | 135.7 | 30 |
| quinn/bbr | phone | read | 10 | none | page-reset | idle | chunk16 | 29 | 6/7 | 0/672 | 1172 | 719 | 350/884 | 325.8 | 174.1 | 45 |
| quinn/bbr | phone | held | 3 | none | page-reset | window | chunk16 | 29 | 7/84 | 331/1490 | 477 | 448 | 158/757 | 49.2 | 109.7 | 26 |
| quinn/bbr | phone | held | 10 | none | page-reset | window | chunk16 | 29 | 13/84 | 80/768 | 1192 | 719 | 335/2154 | 117.4 | 200.2 | 50 |
| quinn/bbr | phone | held | 3 | none | page-reset | idle | chunk16 | 29 | 10/84 | 309/679 | 477 | 448 | 251/933 | 51.1 | 97.7 | 34 |
| quinn/bbr | phone | held | 10 | none | page-reset | idle | chunk16 | 29 | 18/84 | 0/829 | 1172 | 719 | 315/834 | 81.4 | 136.2 | 69 |
| quinn/bbr | phone | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 10/1 | 40847/40847 | 5246 | 5246 | 179/804 | 0.0 | 112.0 | 240 |
| quinn/bbr | phone | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 10/1 | 22890/22890 | 2679 | 2498 | 474/1469 | 0.0 | 224.1 | 240 |
| quinn/bbr | phone | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 10/1 | 41893/41893 | 3937 | 3937 | 181/1044 | 0.0 | 145.7 | 240 |
| quinn/bbr | phone | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 10/1 | 21842/21842 | 2598 | 2490 | 340/1022 | 0.0 | 160.1 | 240 |
| quinn/bbr | worse | read | 3 | none | page-reset | off | newest-first | 29 | 2/7 | 719/2187 | 2687 | 1414 | 608/1420 | 34.1 | 88.5 | 5 |
| quinn/bbr | worse | held | 3 | none | page-reset | off | newest-first | 29 | 3/84 | 993/2187 | 2687 | 1414 | 684/1395 | 24.0 | 98.1 | 6 |
| quinn/bbr | worse | home-end | 3 | none | page-reset | off | newest-first | 29 | 0/1 | —/— | — | 1414 | 623/1241 | 90.0 | 1072.9 | 3 |
| quinn/bbr | worse | heavy | 3 | none | page-reset | off | newest-first | 29 | 1/1 | 4115/4115 | 4115 | 1425 | 605/1287 | 0.0 | 133.8 | 1 |
| quinn/bbr | worse | read | 3 | none | page-reset | window | chunk16 | 29 | 3/7 | 1182/1230 | 1730 | 1696 | 621/1470 | 40.7 | 108.4 | 16 |
| quinn/bbr | worse | read | 10 | none | page-reset | window | chunk16 | 29 | 0/7 | —/— | 4801 | 4801 | 632/1782 | 166.4 | 200.2 | 23 |
| quinn/bbr | worse | read | 3 | none | page-reset | idle | chunk16 | 29 | 2/7 | 886/1230 | 1730 | 1696 | 721/1455 | 21.3 | 97.7 | 14 |
| quinn/bbr | worse | read | 10 | none | page-reset | idle | chunk16 | 29 | 0/7 | —/— | 4261 | 3566 | 675/1585 | 182.8 | 136.2 | 23 |
| quinn/bbr | worse | held | 3 | none | page-reset | window | chunk16 | 29 | 3/84 | 1230/1250 | 1730 | 1696 | 621/1470 | 40.7 | 108.4 | 16 |
| quinn/bbr | worse | held | 10 | none | page-reset | window | chunk16 | 29 | 0/84 | —/— | 4801 | 4801 | 632/1782 | 166.4 | 200.2 | 23 |
| quinn/bbr | worse | held | 3 | none | page-reset | idle | chunk16 | 29 | 2/84 | 1126/1230 | 1730 | 1696 | 721/1455 | 21.3 | 97.7 | 14 |
| quinn/bbr | worse | held | 10 | none | page-reset | idle | chunk16 | 29 | 0/84 | —/— | 4261 | 3566 | 675/1585 | 182.8 | 136.2 | 23 |
| quinn/bbr | worse | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 0/1 | —/— | 11186 | 11186 | 712/15693 | 3497.4 | 112.0 | 224 |
| quinn/bbr | worse | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 10/1 | 56486/56486 | 7832 | 7211 | 1053/2696 | 0.0 | 224.1 | 240 |
| quinn/bbr | worse | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 10/1 | 104374/104374 | 11563 | 11563 | 655/2355 | 0.0 | 145.7 | 240 |
| quinn/bbr | worse | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 10/1 | 52088/52088 | 6542 | 6479 | 965/2486 | 0.0 | 257.8 | 240 |
| quiche/bbr2 | capped | heavy | 3 | none | page-reset | off | client-page | 29 | 1/1 | 352/352 | 352 | 352 | 26/65 | 0.0 | 35.4 | 1 |
| quiche/bbr2 | phone | heavy | 3 | none | page-reset | off | client-page | 29 | 1/1 | 2522/2522 | 2522 | 2522 | 158/796 | 0.0 | 76.8 | 1 |
| quiche/bbr2 | worse | heavy | 3 | none | page-reset | off | client-page | 29 | 1/1 | 55477/55477 | 55477 | 55477 | 7080/22838 | 0.0 | 78.8 | 1 |
| quiche/bbr2 | capped | read | 3 | none | page-reset | off | client-page | 29 | 7/7 | 0/0 | 175 | 175 | 26/68 | 113.5 | 45.7 | 10 |
| quiche/bbr2 | capped | read | 3 | none | page-reset | off | chunk16 | 29 | 7/7 | 0/0 | 175 | 175 | 26/76 | 113.5 | 45.7 | 25 |
| quiche/bbr2 | capped | read | 3 | none | page-reset | off | message | 29 | 7/7 | 0/0 | 418 | 418 | 27/44 | 85.5 | 6.9 | 186 |
| quiche/bbr2 | capped | held | 3 | none | page-reset | off | chunk16 | 29 | 51/84 | 35/224 | 175 | 175 | 26/63 | 40.0 | 42.8 | 149 |
| quiche/bbr2 | capped | held | 3 | none | page-reset | off | message | 29 | 9/84 | 382/468 | 418 | 418 | 27/44 | 10.9 | 6.9 | 186 |
| quiche/bbr2 | capped | home-end | 3 | none | page-reset | off | chunk16 | 29 | 0/1 | —/— | 650 | 650 | 26/51 | 1425.1 | 40.1 | 88 |
| quiche/bbr2 | capped | home-end | 3 | none | page-reset | off | message | 29 | 0/1 | —/— | — | — | 27/41 | 168.9 | 5.9 | 102 |
| quiche/bbr2 | capped | heavy | 1 | none | page-reset | off | client-page | 29 | 1/1 | 352/352 | 352 | 352 | 26/65 | 0.0 | 35.4 | 1 |
| quiche/bbr2 | capped | heavy | 10 | none | page-reset | off | client-page | 29 | 1/1 | 352/352 | 352 | 352 | 26/65 | 0.0 | 35.4 | 1 |
| quiche/bbr2 | capped | heavy | 1 | none | page-reset | off | chunk16 | 29 | 1/1 | 823/823 | 823 | 823 | 26/62 | 0.0 | 16.0 | 9 |
| quiche/bbr2 | capped | heavy | 3 | none | page-reset | off | chunk16 | 29 | 1/1 | 362/362 | 362 | 362 | 26/63 | 0.0 | 32.0 | 9 |
| quiche/bbr2 | capped | heavy | 10 | none | page-reset | off | chunk16 | 29 | 1/1 | 352/352 | 352 | 352 | 26/63 | 0.0 | 35.8 | 9 |
| quiche/bbr2 | capped | heavy | 1 | none | page-reset | off | message | 29 | 1/1 | 2077/2077 | 2077 | 2077 | 27/82 | 0.0 | 6.7 | 20 |
| quiche/bbr2 | capped | heavy | 3 | none | page-reset | off | message | 29 | 1/1 | 499/499 | 499 | 499 | 26/35 | 0.0 | 20.1 | 20 |
| quiche/bbr2 | capped | heavy | 10 | none | page-reset | off | message | 29 | 1/1 | 359/359 | 359 | 359 | 26/65 | 0.0 | 36.5 | 20 |
| quiche/bbr2 | phone | read | 3 | none | page-reset | off | client-page | 29 | 5/7 | 29/789 | 1289 | 1289 | 172/771 | 107.0 | 64.8 | 8 |
| quiche/bbr2 | phone | read | 3 | none | page-reset | off | chunk16 | 29 | 6/7 | 279/790 | 1290 | 1290 | 184/797 | 110.2 | 42.5 | 22 |
| quiche/bbr2 | phone | read | 3 | none | page-reset | off | message | 29 | 1/7 | 2595/2595 | 3095 | 3095 | 160/1086 | 12.1 | 5.9 | 27 |
| quiche/bbr2 | phone | held | 3 | none | page-reset | off | chunk16 | 29 | 7/84 | 303/790 | 1290 | 1290 | 194/772 | 63.1 | 45.7 | 21 |
| quiche/bbr2 | phone | held | 3 | none | page-reset | off | message | 29 | 1/84 | 2595/2595 | 3095 | 3095 | 160/1086 | 12.1 | 5.9 | 27 |
| quiche/bbr2 | phone | home-end | 3 | none | page-reset | off | chunk16 | 29 | 0/1 | —/— | — | — | 152/772 | 98.3 | 38.1 | 7 |
| quiche/bbr2 | phone | home-end | 3 | none | page-reset | off | message | 29 | 0/1 | —/— | — | — | 167/593 | 26.2 | 4.3 | 19 |
| quiche/bbr2 | phone | heavy | 1 | none | page-reset | off | client-page | 29 | 1/1 | 2505/2505 | 2505 | 2505 | 158/796 | 0.0 | 75.5 | 1 |
| quiche/bbr2 | phone | heavy | 10 | none | page-reset | off | client-page | 29 | 1/1 | 2522/2522 | 2522 | 2522 | 158/796 | 0.0 | 76.8 | 1 |
| quiche/bbr2 | phone | heavy | 1 | none | page-reset | off | chunk16 | 29 | 1/1 | 4962/4962 | 4962 | 4962 | 154/577 | 0.0 | 16.0 | 9 |
| quiche/bbr2 | phone | heavy | 3 | none | page-reset | off | chunk16 | 29 | 1/1 | 2724/2724 | 2724 | 2658 | 222/845 | 0.0 | 31.3 | 9 |
| quiche/bbr2 | phone | heavy | 10 | none | page-reset | off | chunk16 | 29 | 1/1 | 2450/2450 | 2450 | 2220 | 152/797 | 0.0 | 65.7 | 9 |
| quiche/bbr2 | phone | heavy | 1 | none | page-reset | off | message | 29 | 1/1 | 11691/11691 | 11691 | 11691 | 226/987 | 0.0 | 6.7 | 20 |
| quiche/bbr2 | phone | heavy | 3 | none | page-reset | off | message | 29 | 1/1 | 3797/3797 | 3797 | 3797 | 187/692 | 0.0 | 20.1 | 20 |
| quiche/bbr2 | phone | heavy | 10 | none | page-reset | off | message | 29 | 1/1 | 2404/2404 | 2404 | 2390 | 155/799 | 0.0 | 53.5 | 20 |
| quiche/bbr2 | worse | read | 3 | none | page-reset | off | client-page | 29 | 0/7 | —/— | — | — | 959/3112 | 37.1 | 61.4 | 3 |
| quiche/bbr2 | worse | read | 3 | none | page-reset | off | chunk16 | 29 | 1/7 | 3293/3293 | 3793 | 3678 | 476/1520 | 16.4 | 24.1 | 5 |
| quiche/bbr2 | worse | read | 3 | none | page-reset | off | message | 29 | 0/7 | —/— | — | — | 551/1713 | 8.7 | 4.3 | 9 |
| quiche/bbr2 | worse | held | 3 | none | page-reset | off | chunk16 | 29 | 1/84 | 3293/3293 | 3793 | 3678 | 476/1520 | 16.4 | 24.1 | 5 |
| quiche/bbr2 | worse | held | 3 | none | page-reset | off | message | 29 | 0/84 | —/— | — | — | 552/1713 | 8.7 | 4.3 | 9 |
| quiche/bbr2 | worse | home-end | 3 | none | page-reset | off | chunk16 | 29 | 0/1 | —/— | — | — | 579/1695 | 15.0 | 21.5 | 3 |
| quiche/bbr2 | worse | home-end | 3 | none | page-reset | off | message | 29 | 0/1 | —/— | — | — | 551/1726 | 4.4 | 4.3 | 3 |
| quiche/bbr2 | worse | heavy | 1 | none | page-reset | off | client-page | 29 | 1/1 | 81243/81243 | 81243 | 81243 | 11182/27577 | 0.0 | 68.0 | 1 |
| quiche/bbr2 | worse | heavy | 10 | none | page-reset | off | client-page | 29 | 1/1 | 94022/94022 | 94022 | 94022 | 13509/35463 | 0.0 | 68.0 | 1 |
| quiche/bbr2 | worse | heavy | 1 | none | page-reset | off | chunk16 | 29 | 1/1 | 11285/11285 | 11285 | 11285 | 484/1327 | 0.0 | 16.0 | 9 |
| quiche/bbr2 | worse | heavy | 3 | none | page-reset | off | chunk16 | 29 | 1/1 | 9615/9615 | 9615 | 9555 | 607/1993 | 0.0 | 24.5 | 9 |
| quiche/bbr2 | worse | heavy | 10 | none | page-reset | off | chunk16 | 29 | 1/1 | 69354/69354 | 69354 | 67612 | 12883/31215 | 0.0 | 61.9 | 9 |
| quiche/bbr2 | worse | heavy | 1 | none | page-reset | off | message | 29 | 0/1 | —/— | — | — | 10236/34691† | 60.6 | 6.7 | 9 |
| quiche/bbr2 | worse | heavy | 3 | none | page-reset | off | message | 29 | 1/1 | 9873/9873 | 9873 | 9067 | 520/1232 | 0.0 | 20.1 | 20 |
| quiche/bbr2 | worse | heavy | 10 | none | page-reset | off | message | 29 | 1/1 | 40767/40767 | 40767 | 40547 | 6196/18409 | 0.0 | 38.0 | 20 |
| quiche/bbr2 | capped | read | 3 | none | page-reset | off | newest-first | 29 | 7/7 | 0/0 | 175 | 54 | 26/68 | 113.5 | 45.7 | 10 |
| quiche/bbr2 | capped | held | 3 | none | page-reset | off | newest-first | 29 | 29/84 | 93/470 | 175 | 54 | 26/292 | 91.0 | 84.6 | 32 |
| quiche/bbr2 | capped | home-end | 3 | none | page-reset | off | newest-first | 29 | 0/1 | —/— | 560 | 54 | 26/279 | 1225.7 | 139.7 | 5 |
| quiche/bbr2 | capped | heavy | 3 | none | page-reset | off | newest-first | 29 | 1/1 | 352/352 | 352 | 69 | 26/65 | 0.0 | 35.4 | 1 |
| quiche/bbr2 | capped | read | 3 | none | page-reset | window | chunk16 | 29 | 7/7 | 0/0 | 175 | 175 | 26/63 | 113.5 | 72.8 | 30 |
| quiche/bbr2 | capped | read | 10 | none | page-reset | window | chunk16 | 29 | 7/7 | 0/0 | 175 | 175 | 26/80 | 447.0 | 106.4 | 54 |
| quiche/bbr2 | capped | read | 3 | none | page-reset | idle | chunk16 | 29 | 7/7 | 0/0 | 175 | 175 | 26/109 | 113.5 | 75.5 | 30 |
| quiche/bbr2 | capped | read | 10 | none | page-reset | idle | chunk16 | 29 | 7/7 | 0/0 | 175 | 175 | 26/104 | 447.0 | 119.5 | 54 |
| quiche/bbr2 | capped | held | 3 | none | page-reset | window | chunk16 | 29 | 53/84 | 32/191 | 175 | 175 | 26/71 | 73.9 | 79.1 | 161 |
| quiche/bbr2 | capped | held | 10 | none | page-reset | window | chunk16 | 29 | 41/84 | 43/436 | 175 | 175 | 79/280 | 142.9 | 158.1 | 132 |
| quiche/bbr2 | capped | held | 3 | none | page-reset | idle | chunk16 | 29 | 51/84 | 35/224 | 175 | 175 | 26/102 | 40.0 | 97.7 | 154 |
| quiche/bbr2 | capped | held | 10 | none | page-reset | idle | chunk16 | 29 | 60/84 | 0/413 | 175 | 175 | 51/280 | 133.1 | 104.1 | 185 |
| quiche/bbr2 | capped | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 10/1 | 5855/5855 | 779 | 779 | 28/71 | 0.0 | 78.5 | 240 |
| quiche/bbr2 | capped | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 10/1 | 10218/10218 | 563 | 558 | 275/280 | 0.0 | 181.6 | 240 |
| quiche/bbr2 | capped | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 10/1 | 5643/5643 | 652 | 652 | 28/111 | 0.0 | 97.7 | 240 |
| quiche/bbr2 | capped | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 10/1 | 10183/10183 | 562 | 562 | 275/280 | 0.0 | 116.2 | 240 |
| quiche/bbr2 | phone | read | 3 | none | page-reset | off | newest-first | 29 | 5/7 | 0/793 | 1289 | 371 | 194/771 | 107.0 | 60.8 | 8 |
| quiche/bbr2 | phone | held | 3 | none | page-reset | off | newest-first | 29 | 11/84 | 189/789 | 1289 | 371 | 243/771 | 87.1 | 94.0 | 14 |
| quiche/bbr2 | phone | home-end | 3 | none | page-reset | off | newest-first | 29 | 0/1 | —/— | — | 371 | 160/771 | 119.6 | 106.1 | 3 |
| quiche/bbr2 | phone | heavy | 3 | none | page-reset | off | newest-first | 29 | 1/1 | 2505/2505 | 2505 | 495 | 158/796 | 0.0 | 75.5 | 1 |
| quiche/bbr2 | phone | read | 3 | none | page-reset | window | chunk16 | 29 | 5/7 | 480/810 | 1290 | 1290 | 247/772 | 56.6 | 98.5 | 22 |
| quiche/bbr2 | phone | read | 10 | none | page-reset | window | chunk16 | 29 | 5/7 | 0/790 | 1290 | 1290 | 310/1061 | 276.3 | 183.5 | 39 |
| quiche/bbr2 | phone | read | 3 | none | page-reset | idle | chunk16 | 29 | 6/7 | 278/790 | 1290 | 1290 | 210/772 | 98.8 | 97.7 | 26 |
| quiche/bbr2 | phone | read | 10 | none | page-reset | idle | chunk16 | 29 | 5/7 | 0/801 | 1290 | 1290 | 304/839 | 324.8 | 118.8 | 42 |
| quiche/bbr2 | phone | held | 3 | none | page-reset | window | chunk16 | 29 | 6/84 | 614/832 | 1290 | 1290 | 247/772 | 32.1 | 98.5 | 22 |
| quiche/bbr2 | phone | held | 10 | none | page-reset | window | chunk16 | 29 | 9/84 | 133/1003 | 1290 | 1290 | 302/1093 | 137.1 | 163.5 | 40 |
| quiche/bbr2 | phone | held | 3 | none | page-reset | idle | chunk16 | 29 | 7/84 | 419/980 | 1290 | 1290 | 223/812 | 32.8 | 97.7 | 26 |
| quiche/bbr2 | phone | held | 10 | none | page-reset | idle | chunk16 | 29 | 14/84 | 72/790 | 1290 | 1290 | 307/909 | 194.6 | 119.0 | 52 |
| quiche/bbr2 | phone | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 10/1 | 55450/55450 | 6047 | 6047 | 232/844 | 0.0 | 106.3 | 240 |
| quiche/bbr2 | phone | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 10/1 | 25860/25860 | 4222 | 3830 | 448/2839 | 0.0 | 191.9 | 240 |
| quiche/bbr2 | phone | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 10/1 | 56187/56187 | 4314 | 4314 | 213/920 | 0.0 | 48.0 | 240 |
| quiche/bbr2 | phone | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 10/1 | 23306/23306 | 4152 | 3810 | 319/1072 | 0.0 | 158.4 | 240 |
| quiche/bbr2 | worse | read | 3 | none | page-reset | off | newest-first | 29 | 1/7 | 3227/3227 | 3727 | 2268 | 1483/4791 | 18.4 | 70.6 | 4 |
| quiche/bbr2 | worse | held | 3 | none | page-reset | off | newest-first | 29 | 1/84 | 3227/3227 | 3727 | 2268 | 1476/4790 | 18.4 | 70.6 | 4 |
| quiche/bbr2 | worse | home-end | 3 | none | page-reset | off | newest-first | 29 | 0/1 | —/— | — | 2268 | 580/1666 | 14.3 | 21.5 | 3 |
| quiche/bbr2 | worse | heavy | 3 | none | page-reset | off | newest-first | 29 | 1/1 | 58074/58074 | 58074 | 2368 | 8121/28103 | 0.0 | 68.0 | 1 |
| quiche/bbr2 | worse | read | 3 | none | page-reset | window | chunk16 | 29 | 0/7 | —/— | 5825 | 5825 | 2777/5634 | 46.7 | 64.0 | 9 |
| quiche/bbr2 | worse | read | 10 | none | page-reset | window | chunk16 | 29 | 1/7 | 3307/3307 | 3807 | 3728 | 2244/4559 | 24.6 | 56.8 | 17 |
| quiche/bbr2 | worse | read | 3 | none | page-reset | idle | chunk16 | 29 | 0/7 | —/— | 4204 | 4204 | 639/1524 | 60.3 | 43.4 | 9 |
| quiche/bbr2 | worse | read | 10 | none | page-reset | idle | chunk16 | 29 | 0/7 | —/— | 5820 | 5820 | 2649/5932 | 58.0 | 65.6 | 16 |
| quiche/bbr2 | worse | held | 3 | none | page-reset | window | chunk16 | 29 | 0/84 | —/— | 5825 | 5825 | 2377/5898 | 46.7 | 64.0 | 9 |
| quiche/bbr2 | worse | held | 10 | none | page-reset | window | chunk16 | 29 | 0/84 | —/— | 7993 | 7993 | 2186/4436 | 69.5 | 64.0 | 16 |
| quiche/bbr2 | worse | held | 3 | none | page-reset | idle | chunk16 | 29 | 0/84 | —/— | 4203 | 4203 | 701/1592 | 45.5 | 39.3 | 9 |
| quiche/bbr2 | worse | held | 10 | none | page-reset | idle | chunk16 | 29 | 0/84 | —/— | 5820 | 5820 | 2649/5932 | 58.0 | 65.6 | 16 |
| quiche/bbr2 | worse | home-stay | 3 | none | page-reset | window | chunk16 | 29 | 0/1 | —/— | — | — | 4285/26590† | 142.2 | 105.7 | 15 |
| quiche/bbr2 | worse | home-stay | 10 | none | page-reset | window | chunk16 | 29 | 0/1 | —/— | — | — | 3807/16135† | 328.3 | 160.4 | 31 |
| quiche/bbr2 | worse | home-stay | 3 | none | page-reset | idle | chunk16 | 29 | 0/1 | —/— | 30428 | 29915 | 2739/15203† | 434.2 | 46.7 | 34 |
| quiche/bbr2 | worse | home-stay | 10 | none | page-reset | idle | chunk16 | 29 | 0/1 | —/— | — | — | 4152/22820† | 347.3 | 118.4 | 30 |

## Fresh association after a known partial page

| Engine/CC | Policy | Staged cut | Request offset | New payload | Duplicate | Page after warmup |
| --- | --- | --- | --- | --- | --- | --- |
| quinn/cubic | restart | 34089 | 0 | 137000 | 34089 | 1463 |
| quinn/cubic | resume | 34089 | 34089 | 102911 | 0 | 1328 |
| quiche/cubic | restart | 33828 | 0 | 137000 | 33828 | 1442 |
| quiche/cubic | resume | 33828 | 33828 | 103172 | 0 | 1306 |
| quinn/bbr | restart | 33424 | 0 | 137000 | 33424 | 1536 |
| quinn/bbr | resume | 33424 | 33424 | 103576 | 0 | 714 |
| quiche/bbr2 | restart | 32809 | 0 | 137000 | 32809 | 1881 |
| quiche/bbr2 | resume | 32809 | 32809 | 104191 | 0 | 1726 |
