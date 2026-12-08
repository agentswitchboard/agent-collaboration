# Composed QUIC journeys

OBSERVED — All times are injected-clock milliseconds. Live samples are assigned to the interval in which the new append is presented. Latency runs from original fragment creation. A missing sample is shown as a dash. A named error is the outcome at the explicit phase deadline. Large catch-up ages include time spent off the link or before the device attached. Stock disables replacement after the first outage and skips migration repair. [Definitions](FINDINGS.md#what-ran)

## Every run

| Build/profile | Arm | Seed | Wake / selected | Three pages | Mid-page recovery | Home | Bottom |
| --- | --- | --- | --- | --- | --- | --- | --- |
| quinn/cubic capped | race-retry | 29 | 1296 fresh | 233 | 1922 | 5864 | 58 |
| quinn/cubic capped | race-retry | 83 | 1296 fresh | 233 | 1922 | 5864 | 58 |
| quinn/cubic capped | race-retry | 181 | 1296 fresh | 233 | 1922 | 5864 | 58 |
| quinn/cubic capped | stock | 29 | 1842 old | 233 | 1854 | 5864 | 54 |
| quinn/cubic phone | race-retry | 29 | 5603 old | 4119 | 18000 migrated_page_needs_retry → 18000 replacement_page_needs_retry → 1075 | 72351 | 576 |
| quinn/cubic phone | race-retry | 83 | 4547 old | 4577 | 18000 migrated_page_needs_retry → 18000 replacement_page_needs_retry → 3183 | 120000 home_needs_coverage | 315 |
| quinn/cubic phone | race-retry | 181 | 3696 fresh | 4040 | 5883 | 113225 | 398 |
| quinn/cubic phone | stock | 29 | 5580 old | 4119 | 18000 migrated_page_needs_retry | 120000 home_needs_coverage | 1327 |
| quiche/cubic capped | race-retry | 29 | 1296 fresh | 228 | 18000 migrated_page_needs_retry → 307 | 5861 | 56 |
| quiche/cubic capped | race-retry | 83 | 1296 fresh | 228 | 18000 migrated_page_needs_retry → 307 | 5861 | 56 |
| quiche/cubic capped | race-retry | 181 | 1296 fresh | 228 | 18000 migrated_page_needs_retry → 307 | 5861 | 56 |
| quiche/cubic capped | stock | 29 | 2655 old | 228 | 18000 migrated_page_needs_retry | 6681 | 8000 tail_needs_replay |
| quiche/cubic phone | race-retry | 29 | 3885 fresh | 7951 reading_needs_coverage | 18000 migrated_page_needs_retry → 2444 | 32005 | 8000 tail_needs_replay |
| quiche/cubic phone | race-retry | 83 | 6487 old | 7951 reading_needs_coverage | 18000 migrated_page_needs_retry → 10740 | 120000 home_needs_coverage | 392 |
| quiche/cubic phone | race-retry | 181 | 3451 old | 7951 reading_needs_coverage | 18000 migrated_page_needs_retry → 8387 | 120000 home_needs_coverage | 8000 tail_needs_replay |
| quiche/cubic phone | stock | 29 | 8653 old | 7951 reading_needs_coverage | 18000 migrated_page_needs_retry | 120000 home_needs_coverage | 8000 tail_needs_replay |
| quinn/bbr capped | race-retry | 29 | 912 old | 205 | 1924 | 5865 | 55 |
| quinn/bbr capped | race-retry | 83 | 912 old | 205 | 1924 | 5865 | 55 |
| quinn/bbr capped | race-retry | 181 | 912 old | 205 | 1924 | 5865 | 55 |
| quinn/bbr capped | stock | 29 | 912 old | 205 | 1924 | 5865 | 55 |
| quinn/bbr phone | race-retry | 29 | 2299 old | 1377 | 2302 | 34666 | 608 |
| quinn/bbr phone | race-retry | 83 | 3956 fresh | 1624 | 2809 | 38312 | 305 |
| quinn/bbr phone | race-retry | 181 | 3628 fresh | 1047 | 2348 | 32510 | 516 |
| quinn/bbr phone | stock | 29 | 2299 old | 1377 | 2302 | 34666 | 608 |
| quiche/bbr2 capped | race-retry | 29 | 1459 old | 331 | 18000 migrated_page_needs_retry → 383 | 5857 | 55 |
| quiche/bbr2 capped | race-retry | 83 | 1424 old | 331 | 18000 migrated_page_needs_retry → 392 | 5867 | 55 |
| quiche/bbr2 capped | race-retry | 181 | 1459 old | 331 | 18000 migrated_page_needs_retry → 383 | 5857 | 55 |
| quiche/bbr2 capped | stock | 29 | 1419 old | 331 | 18000 migrated_page_needs_retry | 6745 | 8000 tail_needs_replay |
| quiche/bbr2 phone | race-retry | 29 | 2999 old | 1934 | 18000 migrated_page_needs_retry → 2596 | 38011 | 513 |
| quiche/bbr2 phone | race-retry | 83 | 3932 fresh | 2184 | 18000 migrated_page_needs_retry → 2393 | 40346 | 569 |
| quiche/bbr2 phone | race-retry | 181 | 4225 old | 1906 | 18000 migrated_page_needs_retry → 2850 | 41250 | 314 |
| quiche/bbr2 phone | stock | 29 | 4794 old | 1833 | 18000 migrated_page_needs_retry | 35748 | 8000 tail_needs_replay |

## Late live-lane repair

| Stack | Link | Seed | Bottom | Scoped read | Fresh association |
| --- | --- | --- | --- | --- | --- |
| quiche/cubic | phone | 29 | 437 | — | — |
| quiche/cubic | phone | 181 | 571 | — | — |
| quiche/cubic | phone | 83 | 8000 tail_needs_replay | 12000 scoped_tail_needs_retry | 12000 tail_attachment_needs_retry |
| quiche/bbr2 | phone | 29 | 8000 tail_needs_replay | 12000 scoped_tail_needs_retry | 927 |
| quinn/bbr | capped | 29 | 55 | — | — |

## Every phase

OBSERVED — Live values list **presented records · p50 / p99 / worst ms**. The two applied numbers are the running session A log/event cut and the live fragment cut. Bulk is per-device debt at the phase boundary. The raw receipts preserve each checked phase.

### quinn/cubic capped race-retry seed 29

[CSV](results/main/quinn-cubic-capped-race-retry-29.csv) · [Trace](results/main/quinn-cubic-capped-race-retry-29.trace) · [End state](results/main/quinn-cubic-capped-race-retry-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–160 | ok | — | — | 0/27 | 0/0 | 0/0 |
| live-before-pages | 160–170 | ok | 21 · 50/80/80 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–403 | ok | 76 · 33/58/58 | — | 1/124 | 0/0 | 41887/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–21296 | ok | 3358 · 5960/10586/10679 | — | 85/6682 | 0/0 | 2204/0 |
| resume-partial-page | 21296–21875 | ok | 594 · 421/1238/1253 | — | 87/7276 | 0/0 | 48697/0 |
| page-before-focus | 21875–21932 | ok | 24 · 29/45/45 | — | 87/7300 | 0/0 | 65536/0 |
| focus-B-existing-stream | 21932–22244 | ok | 5 · 278/284/284 | — | 88/7382 | 0/0 | 739/0 |
| focus-A-existing-stream | 22244–22298 | ok | 1 · 26/26/26 | — | 89/7424 | 0/0 | 564/0 |
| interrupt-retry | 22298–22450 | ok | 50 · 29/35/35 | — | 90/7474 | 0/0 | 564/0 |
| migration-page-started | 22450–22507 | ok | 18 · 26/29/29 | — | 90/7492 | 0/0 | 65536/0 |
| address-change | 22507–22507 | ok | — | — | 90/7492 | 0/0 | 65536/0 |
| second-device-window | 22507–22667 | ok | — | — | 90/7492 | 0/7529 | 65536/0 |
| second-device-prompt | 22667–22721 | ok | — | — | 90/7492 | 9/7529 | 65536/29389 |
| second-device-page | 22721–22793 | ok | — | — | 90/7492 | 19/7529 | 65536/21123 |
| second-device-first-live | 22793–23234 | ok | — | 32 · 596/644/644 | 90/7492 | 94/7561 | 65536/370 |
| independent-device-focus | 23234–23287 | ok | — | — | 90/7492 | 95/7752 | 65536/457 |
| migrated-page-finish | 23287–25209 | ok | 688 · 1589/2510/2528 | 623 · 29/35/35 | 102/8180 | 102/8394 | 27343/1728 |
| home-demand-fence | 25209–25262 | ok | — | 18 · 26/29/29 | 102/8412 | 102/8412 | 7418/705 |
| home-full-coverage | 25262–31126 | ok | 1954 · 34/59/71 | 1954 · 29/35/35 | 126/10366 | 126/10366 | 24473/376 |
| return-to-bottom | 31126–31184 | ok | 2 · 26/29/29 | 20 · 26/29/29 | 126/10386 | 126/10386 | 185/470 |
| shared-action-log | 31184–31184 | ok | — | — | 126/10386 | 126/10386 | 185/470 |

### quinn/cubic capped race-retry seed 83

[CSV](results/main/quinn-cubic-capped-race-retry-83.csv) · [Trace](results/main/quinn-cubic-capped-race-retry-83.trace) · [End state](results/main/quinn-cubic-capped-race-retry-83.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–160 | ok | — | — | 0/27 | 0/0 | 0/0 |
| live-before-pages | 160–170 | ok | 21 · 50/80/80 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–403 | ok | 76 · 33/58/58 | — | 1/124 | 0/0 | 41887/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–21296 | ok | 3358 · 5960/10586/10679 | — | 85/6682 | 0/0 | 2204/0 |
| resume-partial-page | 21296–21875 | ok | 594 · 421/1238/1253 | — | 87/7276 | 0/0 | 48697/0 |
| page-before-focus | 21875–21932 | ok | 24 · 29/45/45 | — | 87/7300 | 0/0 | 65536/0 |
| focus-B-existing-stream | 21932–22244 | ok | 5 · 278/284/284 | — | 88/7382 | 0/0 | 739/0 |
| focus-A-existing-stream | 22244–22298 | ok | 1 · 26/26/26 | — | 89/7424 | 0/0 | 564/0 |
| interrupt-retry | 22298–22450 | ok | 50 · 29/35/35 | — | 90/7474 | 0/0 | 564/0 |
| migration-page-started | 22450–22507 | ok | 18 · 26/29/29 | — | 90/7492 | 0/0 | 65536/0 |
| address-change | 22507–22507 | ok | — | — | 90/7492 | 0/0 | 65536/0 |
| second-device-window | 22507–22667 | ok | — | — | 90/7492 | 0/7529 | 65536/0 |
| second-device-prompt | 22667–22721 | ok | — | — | 90/7492 | 9/7529 | 65536/29389 |
| second-device-page | 22721–22793 | ok | — | — | 90/7492 | 19/7529 | 65536/21123 |
| second-device-first-live | 22793–23234 | ok | — | 32 · 596/644/644 | 90/7492 | 94/7561 | 65536/370 |
| independent-device-focus | 23234–23287 | ok | — | — | 90/7492 | 95/7752 | 65536/457 |
| migrated-page-finish | 23287–25209 | ok | 688 · 1589/2510/2528 | 623 · 29/35/35 | 102/8180 | 102/8394 | 27343/1728 |
| home-demand-fence | 25209–25262 | ok | — | 18 · 26/29/29 | 102/8412 | 102/8412 | 7418/705 |
| home-full-coverage | 25262–31126 | ok | 1954 · 34/59/71 | 1954 · 29/35/35 | 126/10366 | 126/10366 | 24473/376 |
| return-to-bottom | 31126–31184 | ok | 2 · 26/29/29 | 20 · 26/29/29 | 126/10386 | 126/10386 | 185/470 |
| shared-action-log | 31184–31184 | ok | — | — | 126/10386 | 126/10386 | 185/470 |

### quinn/cubic capped race-retry seed 181

[CSV](results/main/quinn-cubic-capped-race-retry-181.csv) · [Trace](results/main/quinn-cubic-capped-race-retry-181.trace) · [End state](results/main/quinn-cubic-capped-race-retry-181.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–160 | ok | — | — | 0/27 | 0/0 | 0/0 |
| live-before-pages | 160–170 | ok | 21 · 50/80/80 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–403 | ok | 76 · 33/58/58 | — | 1/124 | 0/0 | 41887/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–21296 | ok | 3358 · 5960/10586/10679 | — | 85/6682 | 0/0 | 2204/0 |
| resume-partial-page | 21296–21875 | ok | 594 · 421/1238/1253 | — | 87/7276 | 0/0 | 48697/0 |
| page-before-focus | 21875–21932 | ok | 24 · 29/45/45 | — | 87/7300 | 0/0 | 65536/0 |
| focus-B-existing-stream | 21932–22244 | ok | 5 · 278/284/284 | — | 88/7382 | 0/0 | 739/0 |
| focus-A-existing-stream | 22244–22298 | ok | 1 · 26/26/26 | — | 89/7424 | 0/0 | 564/0 |
| interrupt-retry | 22298–22450 | ok | 50 · 29/35/35 | — | 90/7474 | 0/0 | 564/0 |
| migration-page-started | 22450–22507 | ok | 18 · 26/29/29 | — | 90/7492 | 0/0 | 65536/0 |
| address-change | 22507–22507 | ok | — | — | 90/7492 | 0/0 | 65536/0 |
| second-device-window | 22507–22667 | ok | — | — | 90/7492 | 0/7529 | 65536/0 |
| second-device-prompt | 22667–22721 | ok | — | — | 90/7492 | 9/7529 | 65536/29389 |
| second-device-page | 22721–22793 | ok | — | — | 90/7492 | 19/7529 | 65536/21123 |
| second-device-first-live | 22793–23234 | ok | — | 32 · 596/644/644 | 90/7492 | 94/7561 | 65536/370 |
| independent-device-focus | 23234–23287 | ok | — | — | 90/7492 | 95/7752 | 65536/457 |
| migrated-page-finish | 23287–25209 | ok | 688 · 1589/2510/2528 | 623 · 29/35/35 | 102/8180 | 102/8394 | 27343/1728 |
| home-demand-fence | 25209–25262 | ok | — | 18 · 26/29/29 | 102/8412 | 102/8412 | 7418/705 |
| home-full-coverage | 25262–31126 | ok | 1954 · 34/59/71 | 1954 · 29/35/35 | 126/10366 | 126/10366 | 24473/376 |
| return-to-bottom | 31126–31184 | ok | 2 · 26/29/29 | 20 · 26/29/29 | 126/10386 | 126/10386 | 185/470 |
| shared-action-log | 31184–31184 | ok | — | — | 126/10386 | 126/10386 | 185/470 |

### quinn/cubic capped stock seed 29

[CSV](results/main/quinn-cubic-capped-stock-29.csv) · [Trace](results/main/quinn-cubic-capped-stock-29.trace) · [End state](results/main/quinn-cubic-capped-stock-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–160 | ok | — | — | 0/27 | 0/0 | 0/0 |
| live-before-pages | 160–170 | ok | 21 · 50/80/80 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–403 | ok | 76 · 33/58/58 | — | 1/124 | 0/0 | 41887/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–21842 | ok | 3362 · 6495/10859/10954 | — | 87/6686 | 0/0 | 65536/0 |
| resume-partial-page | 21842–22217 | ok | 706 · 794/1764/1785 | — | 88/7392 | 0/0 | 36446/0 |
| page-before-focus | 22217–22274 | ok | 22 · 29/39/39 | — | 88/7414 | 0/0 | 65536/0 |
| focus-B-existing-stream | 22274–23432 | ok | 21 · 1100/1130/1130 | — | 93/7802 | 0/0 | 470/0 |
| focus-A-existing-stream | 23432–23487 | ok | 1 · 27/27/27 | — | 93/7820 | 0/0 | 1010/0 |
| interrupt-retry | 23487–23639 | ok | 50 · 29/36/36 | — | 95/7870 | 0/0 | 470/0 |
| migration-page-started | 23639–23696 | ok | 18 · 27/30/30 | — | 95/7888 | 0/0 | 65536/0 |
| address-change | 23696–23696 | ok | — | — | 95/7888 | 0/0 | 65536/0 |
| second-device-window | 23696–23856 | ok | — | — | 95/7888 | 0/7926 | 65536/0 |
| second-device-prompt | 23856–23910 | ok | — | — | 95/7888 | 9/7926 | 65536/29389 |
| second-device-page | 23910–23982 | ok | — | — | 95/7888 | 19/7926 | 65536/21123 |
| second-device-first-live | 23982–24452 | ok | — | 32 · 623/671/671 | 95/7888 | 99/7958 | 65536/481 |
| independent-device-focus | 24452–24505 | ok | — | — | 95/7888 | 99/8158 | 65536/558 |
| migrated-page-finish | 24505–26359 | ok | 676 · 1599/2511/2529 | 599 · 29/35/35 | 107/8564 | 107/8776 | 27588/2758 |
| home-demand-fence | 26359–26412 | ok | — | 18 · 26/29/29 | 107/8794 | 107/8794 | 7700/2955 |
| home-full-coverage | 26412–32276 | ok | 1951 · 36/62/69 | 1954 · 29/35/35 | 130/10746 | 131/10748 | 24473/423 |
| return-to-bottom | 32276–32330 | ok | 1 · 26/26/26 | 20 · 29/35/35 | 131/10768 | 131/10768 | 185/423 |
| shared-action-log | 32330–32330 | ok | — | — | 131/10768 | 131/10768 | 185/423 |

### quinn/cubic phone race-retry seed 29

[CSV](results/main/quinn-cubic-phone-race-retry-29.csv) · [Trace](results/main/quinn-cubic-phone-race-retry-29.trace) · [End state](results/main/quinn-cubic-phone-race-retry-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–915 | ok | — | — | 0/153 | 0/0 | 2445/0 |
| live-before-pages | 915–938 | ok | 32 · 428/476/476 | — | 3/185 | 0/0 | 2633/0 |
| read-three | 938–5057 | ok | 1447 · 294/1033/1075 | — | 19/1632 | 0/0 | 10349/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3256 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–25603 | ok | 3432 · 9461/12251/12302 | — | 99/6688 | 0/0 | 65536/0 |
| resume-partial-page | 25603–47603 | page_prefix_needs_retry | 8942 · 775/5297/5553 | — | 187/15630 | 0/0 | 65536/0 |
| page-before-focus | 47603–50603 | page_start_needs_retry | 876 · 776/1548/1572 | — | 198/16506 | 0/0 | 65536/0 |
| focus-B-existing-stream | 50603–58603 | focus_window_needs_retry | — | — | 207/17236 | 0/0 | 3576/0 |
| focus-A-existing-stream | 58603–61855 | ok | 583 · 2224/3082/3097 | — | 245/20168 | 0/0 | 1798/0 |
| interrupt-retry | 61855–62447 | ok | 406 · 914/1342/1354 | — | 249/20574 | 0/0 | 2919/0 |
| migration-page-started | 62447–65324 | ok | 1144 · 317/695/728 | — | 261/21718 | 0/0 | 65536/0 |
| address-change | 65324–65324 | ok | — | — | 261/21718 | 0/0 | 65536/0 |
| second-device-window | 65324–65484 | ok | — | — | 261/21718 | 0/21802 | 65536/0 |
| second-device-prompt | 65484–65538 | ok | — | — | 261/21718 | 9/21802 | 65536/29389 |
| second-device-page | 65538–65611 | ok | — | — | 261/21718 | 19/21802 | 65536/21123 |
| second-device-first-live | 65611–67106 | ok | — | 32 · 1649/1697/1697 | 261/21718 | 270/21834 | 65536/518 |
| independent-device-focus | 67106–67159 | ok | — | — | 261/21718 | 270/22090 | 65536/1318 |
| migrated-page-finish | 67159–85159 | migrated_page_needs_retry | 6202 · 3938/8766/8945 | 5981 · 29/35/35 | 337/27920 | 342/28376 | 65536/658 |
| retry-on-existing-association | 85159–103159 | replacement_page_needs_retry | 6350 · 505/1653/1833 | 6000 · 29/35/35 | 413/34270 | 414/34376 | 65536/658 |
| migration-fresh-attachment | 103159–104074 | ok | 238 · 373/485/491 | 306 · 29/35/35 | 416/34508 | 418/34682 | 0/752 |
| migration-fresh-page | 104074–105149 | ok | 476 · 191/562/574 | 358 · 29/35/35 | 421/34984 | 422/35040 | 43347/564 |
| home-demand-fence | 105149–105552 | ok | — | 134 · 29/35/35 | 422/35078 | 424/35174 | 15304/611 |
| home-full-coverage | 105552–177903 | ok | 24115 · 206/756/1161 | 24118 · 29/35/35 | 713/59248 | 713/59292 | 4899/611 |
| return-to-bottom | 177903–178479 | ok | 7 · 414/423/423 | 192 · 29/35/35 | 714/59358 | 715/59484 | 2479/423 |
| shared-action-log | 178479–178479 | ok | — | — | 714/59358 | 715/59484 | 2479/423 |

### quinn/cubic phone race-retry seed 83

[CSV](results/main/quinn-cubic-phone-race-retry-83.csv) · [Trace](results/main/quinn-cubic-phone-race-retry-83.trace) · [End state](results/main/quinn-cubic-phone-race-retry-83.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–915 | ok | — | — | 0/153 | 0/0 | 2445/0 |
| live-before-pages | 915–938 | ok | 32 · 428/476/476 | — | 3/185 | 0/0 | 2633/0 |
| read-three | 938–5515 | ok | 1593 · 258/671/708 | — | 21/1778 | 0/0 | 8396/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3266 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–24547 | ok | 3424 · 8670/12383/12464 | — | 96/6690 | 0/0 | 65536/0 |
| resume-partial-page | 24547–46547 | page_prefix_needs_retry | 8568 · 1234/4279/4484 | — | 183/15258 | 0/0 | 65536/0 |
| page-before-focus | 46547–49547 | page_start_needs_retry | 826 · 1257/1553/1573 | — | 193/16084 | 0/0 | 65536/0 |
| focus-B-existing-stream | 49547–57547 | focus_window_needs_retry | — | — | 203/16566 | 0/0 | 407/0 |
| focus-A-existing-stream | 57547–59787 | ok | 21 · 2055/2085/2085 | — | 236/19254 | 0/0 | 1010/0 |
| interrupt-retry | 59787–60907 | ok | 934 · 1100/2191/2218 | — | 243/20188 | 0/0 | 10503/0 |
| migration-page-started | 60907–62284 | ok | 518 · 268/345/360 | — | 249/20706 | 0/0 | 65536/0 |
| address-change | 62284–62284 | ok | — | — | 249/20706 | 0/0 | 65536/0 |
| second-device-window | 62284–62444 | ok | — | — | 249/20706 | 1/20788 | 65536/0 |
| second-device-prompt | 62444–62498 | ok | — | — | 249/20706 | 9/20788 | 65536/29389 |
| second-device-page | 62498–62570 | ok | — | — | 249/20706 | 20/20788 | 65536/29389 |
| second-device-first-live | 62570–63986 | ok | — | 32 · 1571/1619/1619 | 249/20706 | 257/20820 | 65536/370 |
| independent-device-focus | 63986–64039 | ok | — | — | 249/20706 | 258/21044 | 65536/1207 |
| migrated-page-finish | 64039–82039 | migrated_page_needs_retry | 6444 · 746/2471/2663 | 5981 · 29/35/35 | 327/27150 | 330/27336 | 65536/517 |
| retry-on-existing-association | 82039–100039 | replacement_page_needs_retry | 6112 · 329/1144/1214 | 6000 · 29/35/35 | 401/33262 | 402/33336 | 65536/517 |
| migration-fresh-attachment | 100039–100954 | ok | 204 · 267/394/397 | 306 · 29/32/35 | 403/33466 | 405/33642 | 0/611 |
| migration-fresh-page | 100954–104137 | ok | 1160 · 236/636/669 | 1060 · 29/35/35 | 417/34626 | 418/34702 | 2746/517 |
| home-demand-fence | 104137–104441 | ok | — | 102 · 29/32/35 | 418/34742 | 419/34804 | 2746/517 |
| home-full-coverage | 104441–224441 | home_needs_coverage | 39971 · 258/1334/2123 | 40000 · 29/35/35 | 898/74734 | 899/74804 | 65536/517 |
| return-to-bottom | 224441–224756 | ok | 4 · 155/161/161 | 106 · 29/32/35 | 900/74868 | 900/74910 | 52794/648 |
| shared-action-log | 224756–224756 | ok | — | — | 900/74868 | 900/74910 | 52794/648 |

### quinn/cubic phone race-retry seed 181

[CSV](results/main/quinn-cubic-phone-race-retry-181.csv) · [Trace](results/main/quinn-cubic-phone-race-retry-181.trace) · [End state](results/main/quinn-cubic-phone-race-retry-181.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–915 | ok | — | — | 0/153 | 0/0 | 2445/0 |
| live-before-pages | 915–938 | ok | 32 · 428/476/476 | — | 3/185 | 0/0 | 2633/0 |
| read-three | 938–4978 | ok | 1285 · 183/362/577 | — | 17/1470 | 0/0 | 5645/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 38/3216 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–23696 | ok | 3454 · 8003/12467/12569 | — | 94/6670 | 0/0 | 3497/0 |
| resume-partial-page | 23696–41887 | ok | 7240 · 354/3485/3688 | — | 166/13910 | 0/0 | 11332/0 |
| page-before-focus | 41887–42206 | ok | 102 · 284/434/437 | — | 168/14012 | 0/0 | 65536/0 |
| focus-B-existing-stream | 42206–47107 | ok | 1 · 4747/4747/4747 | — | 185/15154 | 0/0 | 0/0 |
| focus-A-existing-stream | 47107–47743 | ok | 91 · 346/481/481 | — | 190/15844 | 0/0 | 2992/0 |
| interrupt-retry | 47743–48145 | ok | 150 · 155/210/213 | — | 192/15994 | 0/0 | 6378/0 |
| migration-page-started | 48145–48464 | ok | — | — | 192/15994 | 0/0 | 65536/0 |
| address-change | 48464–48464 | ok | — | — | 192/15994 | 0/0 | 65536/0 |
| second-device-window | 48464–48624 | ok | — | — | 192/15994 | 0/16182 | 65536/0 |
| second-device-prompt | 48624–48678 | ok | — | — | 192/15994 | 9/16182 | 65536/29389 |
| second-device-page | 48678–48751 | ok | — | — | 192/15994 | 19/16182 | 65536/21123 |
| second-device-first-live | 48751–49832 | ok | — | 32 · 1235/1283/1283 | 192/15994 | 201/16214 | 65536/370 |
| independent-device-focus | 49832–49885 | ok | — | — | 192/15994 | 201/16470 | 65536/1160 |
| migrated-page-finish | 49885–55768 | ok | 2544 · 447/2904/2979 | 1943 · 29/35/35 | 224/18538 | 224/18580 | 7260/705 |
| home-demand-fence | 55768–56072 | ok | — | 102 · 29/35/35 | 224/18566 | 226/18682 | 925/752 |
| home-full-coverage | 56072–169297 | ok | 37740 · 271/1334/1962 | 37740 · 29/35/35 | 678/56380 | 679/56422 | 18613/564 |
| return-to-bottom | 169297–169695 | ok | 13 · 225/243/243 | 134 · 29/32/35 | 679/56496 | 680/56556 | 1480/564 |
| shared-action-log | 169695–169695 | ok | — | — | 679/56496 | 680/56556 | 1480/564 |

### quinn/cubic phone stock seed 29

[CSV](results/main/quinn-cubic-phone-stock-29.csv) · [Trace](results/main/quinn-cubic-phone-stock-29.trace) · [End state](results/main/quinn-cubic-phone-stock-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–915 | ok | — | — | 0/153 | 0/0 | 2445/0 |
| live-before-pages | 915–938 | ok | 32 · 428/476/476 | — | 3/185 | 0/0 | 2633/0 |
| read-three | 938–5057 | ok | 1447 · 294/1033/1075 | — | 19/1632 | 0/0 | 10349/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3256 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–25580 | ok | 3432 · 9344/12251/12302 | — | 99/6688 | 0/0 | 65536/0 |
| resume-partial-page | 25580–47580 | page_prefix_needs_retry | 8930 · 750/5257/5519 | — | 187/15618 | 0/0 | 65536/0 |
| page-before-focus | 47580–50580 | page_start_needs_retry | 774 · 742/1482/1503 | — | 196/16392 | 0/0 | 65536/0 |
| focus-B-existing-stream | 50580–58580 | focus_window_needs_retry | — | — | 207/17006 | 0/0 | 3510/0 |
| focus-A-existing-stream | 58580–61756 | ok | 21 · 2992/3022/3022 | — | 243/19598 | 0/0 | 850/0 |
| interrupt-retry | 61756–62381 | ok | 924 · 1579/2938/2965 | — | 246/20522 | 0/0 | 5800/0 |
| migration-page-started | 62381–65270 | ok | 1180 · 328/790/818 | — | 261/21702 | 0/0 | 65536/0 |
| address-change | 65270–65270 | ok | — | — | 261/21702 | 0/0 | 65536/0 |
| second-device-window | 65270–65430 | ok | — | — | 261/21702 | 0/21784 | 65536/0 |
| second-device-prompt | 65430–65484 | ok | — | — | 261/21702 | 9/21784 | 65536/29389 |
| second-device-page | 65484–65556 | ok | — | — | 261/21702 | 19/21784 | 65536/21123 |
| second-device-first-live | 65556–67052 | ok | — | 32 · 1649/1697/1697 | 261/21702 | 270/21816 | 65536/481 |
| independent-device-focus | 67052–67105 | ok | — | — | 261/21702 | 270/22072 | 65536/1318 |
| migrated-page-finish | 67105–85105 | migrated_page_needs_retry | 6204 · 4028/8827/8930 | 5981 · 29/35/35 | 337/27906 | 342/28358 | 65536/658 |
| home-demand-fence | 85105–85627 | ok | — | 174 · 29/35/35 | 339/28102 | 344/28532 | 65536/423 |
| home-full-coverage | 85627–205627 | home_needs_coverage | 39603 · 391/2436/2740 | 40000 · 29/35/35 | 818/68022 | 824/68532 | 65536/423 |
| return-to-bottom | 205627–206954 | ok | 41 · 1112/1172/1172 | 444 · 29/35/35 | 825/68634 | 829/68976 | 5800/611 |
| shared-action-log | 206954–206954 | ok | — | — | 825/68634 | 829/68976 | 5800/611 |

### quiche/cubic capped race-retry seed 29

[CSV](results/main/quiche-cubic-capped-race-retry-29.csv) · [Trace](results/main/quiche-cubic-capped-race-retry-29.trace) · [End state](results/main/quiche-cubic-capped-race-retry-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–162 | ok | — | — | 0/28 | 0/0 | 0/0 |
| live-before-pages | 162–170 | ok | 20 · 47/77/77 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–398 | ok | 76 · 33/45/45 | — | 1/124 | 0/0 | 41392/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–21296 | ok | 3358 · 5960/10586/10679 | — | 85/6682 | 0/0 | 2204/0 |
| resume-partial-page | 21296–21876 | ok | 600 · 411/1235/1253 | — | 87/7282 | 0/0 | 23862/0 |
| page-before-focus | 21876–21933 | ok | 18 · 26/29/29 | — | 87/7300 | 0/0 | 65536/0 |
| focus-B-existing-stream | 21933–22244 | ok | 4 · 275/281/281 | — | 88/7382 | 0/0 | 3936/0 |
| focus-A-existing-stream | 22244–22298 | ok | 1 · 26/26/26 | — | 89/7424 | 0/0 | 3761/0 |
| interrupt-retry | 22298–22450 | ok | 50 · 29/35/35 | — | 90/7474 | 0/0 | 3761/0 |
| migration-page-started | 22450–22507 | ok | 18 · 26/29/29 | — | 90/7492 | 0/0 | 65536/0 |
| address-change | 22507–22507 | ok | — | — | 90/7492 | 0/0 | 65536/0 |
| second-device-window | 22507–22669 | ok | — | — | 90/7492 | 0/7530 | 65536/0 |
| second-device-prompt | 22669–22722 | ok | — | — | 90/7492 | 9/7530 | 65536/12399 |
| second-device-page | 22722–22828 | ok | — | — | 90/7492 | 26/7530 | 65536/4591 |
| second-device-first-live | 22828–23240 | ok | — | 32 · 599/647/647 | 90/7492 | 94/7562 | 65536/407 |
| independent-device-focus | 23240–23293 | ok | — | — | 90/7492 | 95/7754 | 65536/494 |
| migrated-page-finish | 23293–41293 | migrated_page_needs_retry | — | 5981 · 29/35/35 | 90/7492 | 167/13754 | 65536/564 |
| migration-fresh-attachment | 41293–41455 | ok | — | 54 · 26/29/29 | 90/7492 | 167/13808 | 0/658 |
| migration-fresh-page | 41455–41762 | ok | — | 104 · 29/32/35 | 139/7492 | 168/13912 | 43199/705 |
| home-demand-fence | 41762–41815 | ok | — | 16 · 29/35/35 | 148/7492 | 169/13928 | 10912/705 |
| home-full-coverage | 41815–47676 | ok | 1947 · 42/1337/1394 | 1954 · 29/35/35 | 192/15876 | 192/15882 | 24510/423 |
| return-to-bottom | 47676–47732 | ok | 1 · 26/26/26 | 20 · 26/29/29 | 192/15902 | 192/15902 | 185/470 |
| shared-action-log | 47732–47732 | ok | — | — | 192/15902 | 192/15902 | 185/470 |

### quiche/cubic capped race-retry seed 83

[CSV](results/main/quiche-cubic-capped-race-retry-83.csv) · [Trace](results/main/quiche-cubic-capped-race-retry-83.trace) · [End state](results/main/quiche-cubic-capped-race-retry-83.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–162 | ok | — | — | 0/28 | 0/0 | 0/0 |
| live-before-pages | 162–170 | ok | 20 · 47/77/77 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–398 | ok | 76 · 33/45/45 | — | 1/124 | 0/0 | 41392/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–21296 | ok | 3358 · 5960/10586/10679 | — | 85/6682 | 0/0 | 2204/0 |
| resume-partial-page | 21296–21876 | ok | 600 · 411/1235/1253 | — | 87/7282 | 0/0 | 23862/0 |
| page-before-focus | 21876–21933 | ok | 18 · 26/29/29 | — | 87/7300 | 0/0 | 65536/0 |
| focus-B-existing-stream | 21933–22244 | ok | 4 · 275/281/281 | — | 88/7382 | 0/0 | 3936/0 |
| focus-A-existing-stream | 22244–22298 | ok | 1 · 26/26/26 | — | 89/7424 | 0/0 | 3761/0 |
| interrupt-retry | 22298–22450 | ok | 50 · 29/35/35 | — | 90/7474 | 0/0 | 3761/0 |
| migration-page-started | 22450–22507 | ok | 18 · 26/29/29 | — | 90/7492 | 0/0 | 65536/0 |
| address-change | 22507–22507 | ok | — | — | 90/7492 | 0/0 | 65536/0 |
| second-device-window | 22507–22669 | ok | — | — | 90/7492 | 0/7530 | 65536/0 |
| second-device-prompt | 22669–22722 | ok | — | — | 90/7492 | 9/7530 | 65536/12399 |
| second-device-page | 22722–22828 | ok | — | — | 90/7492 | 26/7530 | 65536/4591 |
| second-device-first-live | 22828–23240 | ok | — | 32 · 599/647/647 | 90/7492 | 94/7562 | 65536/407 |
| independent-device-focus | 23240–23293 | ok | — | — | 90/7492 | 95/7754 | 65536/494 |
| migrated-page-finish | 23293–41293 | migrated_page_needs_retry | — | 5981 · 29/35/35 | 90/7492 | 167/13754 | 65536/564 |
| migration-fresh-attachment | 41293–41455 | ok | — | 54 · 26/29/29 | 90/7492 | 167/13808 | 0/658 |
| migration-fresh-page | 41455–41762 | ok | — | 104 · 29/32/35 | 139/7492 | 168/13912 | 43199/705 |
| home-demand-fence | 41762–41815 | ok | — | 16 · 29/35/35 | 148/7492 | 169/13928 | 10912/705 |
| home-full-coverage | 41815–47676 | ok | 1947 · 42/1337/1394 | 1954 · 29/35/35 | 192/15876 | 192/15882 | 24510/423 |
| return-to-bottom | 47676–47732 | ok | 1 · 26/26/26 | 20 · 26/29/29 | 192/15902 | 192/15902 | 185/470 |
| shared-action-log | 47732–47732 | ok | — | — | 192/15902 | 192/15902 | 185/470 |

### quiche/cubic capped race-retry seed 181

[CSV](results/main/quiche-cubic-capped-race-retry-181.csv) · [Trace](results/main/quiche-cubic-capped-race-retry-181.trace) · [End state](results/main/quiche-cubic-capped-race-retry-181.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–162 | ok | — | — | 0/28 | 0/0 | 0/0 |
| live-before-pages | 162–170 | ok | 20 · 47/77/77 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–398 | ok | 76 · 33/45/45 | — | 1/124 | 0/0 | 41392/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–21296 | ok | 3358 · 5960/10586/10679 | — | 85/6682 | 0/0 | 2204/0 |
| resume-partial-page | 21296–21876 | ok | 600 · 411/1235/1253 | — | 87/7282 | 0/0 | 23862/0 |
| page-before-focus | 21876–21933 | ok | 18 · 26/29/29 | — | 87/7300 | 0/0 | 65536/0 |
| focus-B-existing-stream | 21933–22244 | ok | 4 · 275/281/281 | — | 88/7382 | 0/0 | 3936/0 |
| focus-A-existing-stream | 22244–22298 | ok | 1 · 26/26/26 | — | 89/7424 | 0/0 | 3761/0 |
| interrupt-retry | 22298–22450 | ok | 50 · 29/35/35 | — | 90/7474 | 0/0 | 3761/0 |
| migration-page-started | 22450–22507 | ok | 18 · 26/29/29 | — | 90/7492 | 0/0 | 65536/0 |
| address-change | 22507–22507 | ok | — | — | 90/7492 | 0/0 | 65536/0 |
| second-device-window | 22507–22669 | ok | — | — | 90/7492 | 0/7530 | 65536/0 |
| second-device-prompt | 22669–22722 | ok | — | — | 90/7492 | 9/7530 | 65536/12399 |
| second-device-page | 22722–22828 | ok | — | — | 90/7492 | 26/7530 | 65536/4591 |
| second-device-first-live | 22828–23240 | ok | — | 32 · 599/647/647 | 90/7492 | 94/7562 | 65536/407 |
| independent-device-focus | 23240–23293 | ok | — | — | 90/7492 | 95/7754 | 65536/494 |
| migrated-page-finish | 23293–41293 | migrated_page_needs_retry | — | 5981 · 29/35/35 | 90/7492 | 167/13754 | 65536/564 |
| migration-fresh-attachment | 41293–41455 | ok | — | 54 · 26/29/29 | 90/7492 | 167/13808 | 0/658 |
| migration-fresh-page | 41455–41762 | ok | — | 104 · 29/32/35 | 139/7492 | 168/13912 | 43199/705 |
| home-demand-fence | 41762–41815 | ok | — | 16 · 29/35/35 | 148/7492 | 169/13928 | 10912/705 |
| home-full-coverage | 41815–47676 | ok | 1947 · 42/1337/1394 | 1954 · 29/35/35 | 192/15876 | 192/15882 | 24510/423 |
| return-to-bottom | 47676–47732 | ok | 1 · 26/26/26 | 20 · 26/29/29 | 192/15902 | 192/15902 | 185/470 |
| shared-action-log | 47732–47732 | ok | — | — | 192/15902 | 192/15902 | 185/470 |

### quiche/cubic capped stock seed 29

[CSV](results/main/quiche-cubic-capped-stock-29.csv) · [Trace](results/main/quiche-cubic-capped-stock-29.trace) · [End state](results/main/quiche-cubic-capped-stock-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–162 | ok | — | — | 0/28 | 0/0 | 0/0 |
| live-before-pages | 162–170 | ok | 20 · 47/77/77 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–398 | ok | 76 · 33/45/45 | — | 1/124 | 0/0 | 41392/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–22655 | ok | 3362 · 7316/11691/11790 | — | 90/6686 | 0/0 | 65536/0 |
| resume-partial-page | 22655–22917 | ok | 940 · 1265/2574/2601 | — | 91/7626 | 0/0 | 48845/0 |
| page-before-focus | 22917–22974 | ok | 22 · 29/38/38 | — | 91/7648 | 0/0 | 65536/0 |
| focus-B-existing-stream | 22974–24194 | ok | 11 · 1175/1190/1190 | — | 96/8056 | 0/0 | 564/0 |
| focus-A-existing-stream | 24194–24248 | ok | 1 · 26/26/26 | — | 96/8074 | 0/0 | 1254/0 |
| interrupt-retry | 24248–24400 | ok | 50 · 29/35/35 | — | 98/8124 | 0/0 | 564/0 |
| migration-page-started | 24400–24457 | ok | 18 · 27/30/30 | — | 98/8142 | 0/0 | 65536/0 |
| address-change | 24457–24457 | ok | — | — | 98/8142 | 0/0 | 65536/0 |
| second-device-window | 24457–24619 | ok | — | — | 98/8142 | 0/8180 | 65536/0 |
| second-device-prompt | 24619–24672 | ok | — | — | 98/8142 | 9/8180 | 65536/12399 |
| second-device-page | 24672–24778 | ok | — | — | 98/8142 | 26/8180 | 65536/4591 |
| second-device-first-live | 24778–25238 | ok | — | 32 · 647/695/695 | 98/8142 | 102/8212 | 65536/407 |
| independent-device-focus | 25238–25291 | ok | — | — | 98/8142 | 103/8420 | 65536/457 |
| migrated-page-finish | 25291–43291 | migrated_page_needs_retry | — | 5981 · 29/35/35 | 98/8142 | 175/14420 | 65536/517 |
| home-demand-fence | 43291–43345 | ok | — | 18 · 26/29/29 | 98/8142 | 175/14438 | 65536/564 |
| home-full-coverage | 43345–50026 | ok | — | 2228 · 29/35/35 | 98/8142 | 201/16666 | 50770/376 |
| return-to-bottom | 50026–58026 | tail_needs_replay | — | 2666 · 29/35/35 | 98/8142 | 233/19332 | 0/423 |
| shared-action-log | 58026–65026 | action_log_needs_replay | — | 2334 · 29/35/35 | 98/8142 | 261/21666 | 0/376 |

### quiche/cubic phone race-retry seed 29

[CSV](results/main/quiche-cubic-phone-race-retry-29.csv) · [Trace](results/main/quiche-cubic-phone-race-retry-29.trace) · [End state](results/main/quiche-cubic-phone-race-retry-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–926 | ok | — | — | 0/156 | 0/0 | 2465/0 |
| live-before-pages | 926–949 | ok | 32 · 430/478/478 | — | 3/188 | 0/0 | 2653/0 |
| read-three | 949–8900 | reading_needs_coverage | 2462 · 320/973/1044 | — | 32/2650 | 0/0 | 43066/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 38/3220 | 0/0 | 30667/0 |
| recover-wake-cut | 20000–23885 | ok | 3902 · 7667/12179/12254 | — | 94/7122 | 0/0 | 0/0 |
| resume-partial-page | 23885–23885 | no_partial_page_to_resume | — | — | 94/7122 | 0/0 | 0/0 |
| page-before-focus | 23885–24797 | ok | 384 · 2101/2513/2522 | — | 96/7506 | 0/0 | 12399/0 |
| focus-B-existing-stream | 24797–30305 | ok | 298 · 4907/5348/5354 | — | 118/9880 | 0/0 | 2352/0 |
| focus-A-existing-stream | 30305–31321 | ok | 147 · 544/760/763 | — | 123/10332 | 0/0 | 4962/0 |
| interrupt-retry | 31321–31723 | ok | 192 · 220/379/382 | — | 127/10524 | 0/0 | 4999/0 |
| migration-page-started | 31723–32068 | ok | 114 · 156/300/303 | — | 128/10638 | 0/0 | 10096/0 |
| address-change | 32068–32068 | ok | — | — | 128/10638 | 0/0 | 10096/0 |
| second-device-window | 32068–32230 | ok | — | — | 128/10638 | 0/10717 | 28931/0 |
| second-device-prompt | 32230–32283 | ok | — | — | 128/10638 | 9/10717 | 28931/12399 |
| second-device-page | 32283–32387 | ok | — | — | 128/10638 | 26/10717 | 28931/4591 |
| second-device-first-live | 32387–33038 | ok | — | 32 · 836/884/884 | 128/10638 | 134/10749 | 65536/407 |
| independent-device-focus | 33038–33091 | ok | — | — | 128/10638 | 134/11005 | 65536/532 |
| migrated-page-finish | 33091–51091 | migrated_page_needs_retry | 2 · 2648/2651/2651 | 5981 · 29/35/35 | 128/10640 | 206/17020 | 65536/517 |
| retry-on-existing-association | 51091–53535 | ok | — | 816 · 29/35/35 | 128/10640 | 216/17836 | 31392/470 |
| home-demand-fence | 53535–53857 | ok | — | 106 · 29/32/35 | 128/10640 | 217/17942 | 18993/658 |
| home-full-coverage | 53857–85862 | ok | — | 10670 · 29/35/35 | 128/10640 | 345/28612 | 35301/705 |
| return-to-bottom | 85862–93862 | tail_needs_replay | — | 2666 · 29/35/35 | 128/10640 | 377/31278 | 0/658 |
| shared-action-log | 93862–100862 | action_log_needs_replay | — | 2334 · 29/35/35 | 128/10640 | 405/33612 | 0/705 |

### quiche/cubic phone race-retry seed 83

[CSV](results/main/quiche-cubic-phone-race-retry-83.csv) · [Trace](results/main/quiche-cubic-phone-race-retry-83.trace) · [End state](results/main/quiche-cubic-phone-race-retry-83.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–926 | ok | — | — | 0/156 | 0/0 | 2465/0 |
| live-before-pages | 926–949 | ok | 32 · 430/478/478 | — | 3/188 | 0/0 | 2653/0 |
| read-three | 949–8900 | reading_needs_coverage | 2644 · 411/882/960 | — | 33/2832 | 0/0 | 54290/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 38/3242 | 0/0 | 41891/0 |
| recover-wake-cut | 20000–26487 | ok | 3714 · 10007/13419/13530 | — | 104/6956 | 0/0 | 37/0 |
| resume-partial-page | 26487–26487 | no_partial_page_to_resume | — | — | 104/6956 | 0/0 | 37/0 |
| page-before-focus | 26487–27727 | ok | 1536 · 3976/5663/5708 | — | 110/8492 | 0/0 | 33064/0 |
| focus-B-existing-stream | 27727–35727 | focus_window_needs_retry | — | — | 142/11852 | 0/0 | 927/0 |
| focus-A-existing-stream | 35727–36283 | ok | 1 · 403/403/403 | — | 144/11960 | 0/0 | 1613/0 |
| interrupt-retry | 36283–36894 | ok | 210 · 276/396/402 | — | 147/12170 | 0/0 | 3657/0 |
| migration-page-started | 36894–38413 | ok | 430 · 329/787/795 | — | 153/12600 | 0/0 | 21453/0 |
| address-change | 38413–38413 | ok | — | — | 153/12600 | 0/0 | 21453/0 |
| second-device-window | 38413–38575 | ok | — | — | 153/12600 | 0/12832 | 42118/0 |
| second-device-prompt | 38575–38628 | ok | — | — | 153/12600 | 9/12832 | 50384/12399 |
| second-device-page | 38628–38734 | ok | — | — | 153/12600 | 26/12832 | 50384/4591 |
| second-device-first-live | 38734–39542 | ok | — | 32 · 995/1043/1043 | 153/12600 | 160/12864 | 65536/407 |
| independent-device-focus | 39542–39595 | ok | — | — | 153/12600 | 160/13120 | 65536/834 |
| migrated-page-finish | 39595–57595 | migrated_page_needs_retry | — | 5981 · 29/35/35 | 154/12600 | 232/19188 | 65536/564 |
| migration-fresh-attachment | 57595–58521 | ok | — | 310 · 29/32/35 | 154/12600 | 235/19498 | 37/752 |
| migration-fresh-page | 58521–69261 | ok | 10392 · 10248/21541/21808 | 3580 · 29/35/35 | 277/22992 | 278/23078 | 6002/658 |
| home-demand-fence | 69261–69953 | ok | — | 230 · 29/35/35 | 279/23150 | 281/23308 | 666/611 |
| home-full-coverage | 69953–189953 | home_needs_coverage | 40016 · 301/864/1078 | 40000 · 29/35/35 | 759/63166 | 761/63308 | 61392/611 |
| return-to-bottom | 189953–190345 | ok | 28 · 196/238/238 | 130 · 29/35/35 | 762/63396 | 763/63438 | 57962/564 |
| shared-action-log | 190345–190345 | ok | — | — | 762/63396 | 763/63438 | 57962/564 |

### quiche/cubic phone race-retry seed 181

[CSV](results/main/quiche-cubic-phone-race-retry-181.csv) · [Trace](results/main/quiche-cubic-phone-race-retry-181.trace) · [End state](results/main/quiche-cubic-phone-race-retry-181.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–926 | ok | — | — | 0/156 | 0/0 | 2465/0 |
| live-before-pages | 926–949 | ok | 32 · 430/478/478 | — | 3/188 | 0/0 | 2653/0 |
| read-three | 949–8900 | reading_needs_coverage | 2724 · 307/924/1005 | — | 34/2912 | 0/0 | 17694/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 38/3240 | 0/0 | 7904/0 |
| recover-wake-cut | 20000–23451 | ok | 3436 · 7861/11339/11441 | — | 93/6676 | 0/0 | 518/0 |
| resume-partial-page | 23451–23451 | no_partial_page_to_resume | — | — | 93/6676 | 0/0 | 518/0 |
| page-before-focus | 23451–24398 | ok | 768 · 2462/3401/3422 | — | 94/7444 | 0/0 | 20665/0 |
| focus-B-existing-stream | 24398–32398 | focus_window_needs_retry | — | — | 127/10608 | 0/0 | 1452/0 |
| focus-A-existing-stream | 32398–32897 | ok | 64 · 248/344/344 | — | 130/10914 | 0/0 | 1744/0 |
| interrupt-retry | 32897–34045 | ok | 308 · 331/665/674 | — | 135/11222 | 0/0 | 4445/0 |
| migration-page-started | 34045–34968 | ok | 220 · 392/624/630 | — | 138/11442 | 0/0 | 18342/0 |
| address-change | 34968–34968 | ok | — | — | 138/11442 | 0/0 | 18342/0 |
| second-device-window | 34968–35130 | ok | — | — | 138/11442 | 0/11684 | 30741/0 |
| second-device-prompt | 35130–35183 | ok | — | — | 138/11442 | 9/11684 | 47273/12399 |
| second-device-page | 35183–35289 | ok | — | — | 138/11442 | 27/11684 | 47273/4591 |
| second-device-first-live | 35289–36002 | ok | — | 32 · 899/947/947 | 138/11442 | 145/11716 | 65536/481 |
| independent-device-focus | 36002–36055 | ok | — | — | 138/11442 | 146/11940 | 65536/908 |
| migrated-page-finish | 36055–54055 | migrated_page_needs_retry | 132 · 2941/3136/3139 | 5981 · 29/35/35 | 140/11574 | 218/18008 | 65536/658 |
| retry-on-existing-association | 54055–62442 | ok | — | 2796 · 29/35/35 | 140/11574 | 251/20804 | 6594/564 |
| home-demand-fence | 62442–62753 | ok | — | 104 · 29/32/35 | 140/11574 | 252/20908 | 0/611 |
| home-full-coverage | 62753–182753 | home_needs_coverage | — | 40000 · 29/35/35 | 140/11574 | 732/60908 | 65536/611 |
| return-to-bottom | 182753–190753 | tail_needs_replay | — | 2666 · 29/35/35 | 140/11574 | 764/63574 | 0/601 |
| shared-action-log | 190753–197753 | action_log_needs_replay | — | 2334 · 29/35/35 | 140/11574 | 792/65908 | 0/611 |

### quiche/cubic phone stock seed 29

[CSV](results/main/quiche-cubic-phone-stock-29.csv) · [Trace](results/main/quiche-cubic-phone-stock-29.trace) · [End state](results/main/quiche-cubic-phone-stock-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–926 | ok | — | — | 0/156 | 0/0 | 2465/0 |
| live-before-pages | 926–949 | ok | 32 · 430/478/478 | — | 3/188 | 0/0 | 2653/0 |
| read-three | 949–8900 | reading_needs_coverage | 2708 · 360/968/1039 | — | 34/2896 | 0/0 | 38933/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 38/3158 | 0/0 | 26534/0 |
| recover-wake-cut | 20000–28653 | ok | 3536 · 11955/14956/15061 | — | 114/6694 | 0/0 | 185/0 |
| resume-partial-page | 28653–28653 | no_partial_page_to_resume | — | — | 114/6694 | 0/0 | 185/0 |
| page-before-focus | 28653–29848 | ok | 1024 · 7617/8545/8575 | — | 117/7718 | 0/0 | 24983/0 |
| focus-B-existing-stream | 29848–37848 | focus_window_needs_retry | — | — | 150/12554 | 0/0 | 1575/0 |
| focus-A-existing-stream | 37848–38412 | ok | 26 · 372/411/411 | — | 153/12692 | 0/0 | 1350/0 |
| interrupt-retry | 38412–38997 | ok | 162 · 405/645/648 | — | 155/12854 | 0/0 | 3226/0 |
| migration-page-started | 38997–39672 | ok | 308 · 289/438/447 | — | 159/13162 | 0/0 | 14012/0 |
| address-change | 39672–39672 | ok | — | — | 159/13162 | 0/0 | 14012/0 |
| second-device-window | 39672–39834 | ok | — | — | 159/13162 | 0/13252 | 42943/0 |
| second-device-prompt | 39834–39887 | ok | — | — | 159/13162 | 9/13252 | 47076/12399 |
| second-device-page | 39887–39993 | ok | — | — | 159/13162 | 27/13252 | 47076/8724 |
| second-device-first-live | 39993–40826 | ok | — | 32 · 1019/1067/1067 | 159/13162 | 165/13284 | 65536/333 |
| independent-device-focus | 40826–40879 | ok | — | — | 159/13162 | 165/13540 | 65536/763 |
| migrated-page-finish | 40879–58879 | migrated_page_needs_retry | 12 · 2665/2683/2683 | 5981 · 29/35/35 | 159/13174 | 237/19616 | 65536/423 |
| home-demand-fence | 58879–59197 | ok | — | 106 · 29/32/35 | 159/13174 | 238/19722 | 65536/564 |
| home-full-coverage | 59197–179197 | home_needs_coverage | — | 40000 · 29/35/35 | 159/13174 | 718/59722 | 65536/564 |
| return-to-bottom | 179197–187197 | tail_needs_replay | — | 2668 · 29/35/35 | 159/13174 | 750/62390 | 0/564 |
| shared-action-log | 187197–194197 | action_log_needs_replay | — | 2332 · 29/35/35 | 159/13174 | 778/64722 | 0/564 |

### quinn/bbr capped race-retry seed 29

[CSV](results/main/quinn-bbr-capped-race-retry-29.csv) · [Trace](results/main/quinn-bbr-capped-race-retry-29.trace) · [End state](results/main/quinn-bbr-capped-race-retry-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–160 | ok | — | — | 0/27 | 0/0 | 0/0 |
| live-before-pages | 160–170 | ok | 21 · 50/80/80 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–375 | ok | 68 · 32/108/108 | — | 1/116 | 0/0 | 37754/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–20912 | ok | 3362 · 5576/10006/10105 | — | 83/6686 | 0/0 | 555/0 |
| resume-partial-page | 20912–20912 | ok | — | — | 83/6686 | 0/0 | 555/0 |
| page-before-focus | 20912–20969 | ok | 256 · 494/851/857 | — | 83/6942 | 0/0 | 65536/0 |
| focus-B-existing-stream | 20969–21848 | ok | 8 · 839/851/851 | — | 87/7274 | 0/0 | 564/0 |
| focus-A-existing-stream | 21848–21902 | ok | 1 · 26/26/26 | — | 87/7292 | 0/0 | 751/0 |
| interrupt-retry | 21902–22054 | ok | 50 · 29/35/35 | — | 89/7342 | 0/0 | 611/0 |
| migration-page-started | 22054–22111 | ok | 18 · 27/30/30 | — | 89/7360 | 0/0 | 65536/0 |
| address-change | 22111–22111 | ok | — | — | 89/7360 | 0/0 | 65536/0 |
| second-device-window | 22111–22271 | ok | — | — | 89/7360 | 0/7397 | 65536/0 |
| second-device-prompt | 22271–22325 | ok | — | — | 89/7360 | 9/7397 | 65536/29389 |
| second-device-page | 22325–22355 | ok | — | — | 89/7360 | 14/7397 | 65536/29389 |
| second-device-first-live | 22355–22832 | ok | — | 32 · 590/638/638 | 89/7360 | 93/7429 | 65536/370 |
| independent-device-focus | 22832–22885 | ok | — | — | 89/7360 | 93/7618 | 65536/420 |
| migrated-page-finish | 22885–24809 | ok | 656 · 1613/2510/2528 | 623 · 29/35/35 | 101/8016 | 101/8260 | 27343/898 |
| home-demand-fence | 24809–24862 | ok | — | 18 · 26/29/29 | 101/8278 | 101/8278 | 7418/658 |
| home-full-coverage | 24862–30727 | ok | 1952 · 36/59/78 | 1954 · 29/35/35 | 124/10230 | 124/10232 | 24584/423 |
| return-to-bottom | 30727–30782 | ok | 1 · 26/26/26 | 20 · 29/35/35 | 125/10252 | 125/10252 | 185/470 |
| shared-action-log | 30782–30782 | ok | — | — | 125/10252 | 125/10252 | 185/470 |

### quinn/bbr capped race-retry seed 83

[CSV](results/main/quinn-bbr-capped-race-retry-83.csv) · [Trace](results/main/quinn-bbr-capped-race-retry-83.trace) · [End state](results/main/quinn-bbr-capped-race-retry-83.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–160 | ok | — | — | 0/27 | 0/0 | 0/0 |
| live-before-pages | 160–170 | ok | 21 · 50/80/80 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–375 | ok | 68 · 32/108/108 | — | 1/116 | 0/0 | 37754/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–20912 | ok | 3362 · 5576/10006/10105 | — | 83/6686 | 0/0 | 555/0 |
| resume-partial-page | 20912–20912 | ok | — | — | 83/6686 | 0/0 | 555/0 |
| page-before-focus | 20912–20969 | ok | 256 · 494/851/857 | — | 83/6942 | 0/0 | 65536/0 |
| focus-B-existing-stream | 20969–21848 | ok | 8 · 839/851/851 | — | 87/7274 | 0/0 | 564/0 |
| focus-A-existing-stream | 21848–21902 | ok | 1 · 26/26/26 | — | 87/7292 | 0/0 | 751/0 |
| interrupt-retry | 21902–22054 | ok | 50 · 29/35/35 | — | 89/7342 | 0/0 | 611/0 |
| migration-page-started | 22054–22111 | ok | 18 · 27/30/30 | — | 89/7360 | 0/0 | 65536/0 |
| address-change | 22111–22111 | ok | — | — | 89/7360 | 0/0 | 65536/0 |
| second-device-window | 22111–22271 | ok | — | — | 89/7360 | 0/7397 | 65536/0 |
| second-device-prompt | 22271–22325 | ok | — | — | 89/7360 | 9/7397 | 65536/29389 |
| second-device-page | 22325–22355 | ok | — | — | 89/7360 | 14/7397 | 65536/29389 |
| second-device-first-live | 22355–22832 | ok | — | 32 · 590/638/638 | 89/7360 | 93/7429 | 65536/370 |
| independent-device-focus | 22832–22885 | ok | — | — | 89/7360 | 93/7618 | 65536/420 |
| migrated-page-finish | 22885–24809 | ok | 656 · 1613/2510/2528 | 623 · 29/35/35 | 101/8016 | 101/8260 | 27343/898 |
| home-demand-fence | 24809–24862 | ok | — | 18 · 26/29/29 | 101/8278 | 101/8278 | 7418/658 |
| home-full-coverage | 24862–30727 | ok | 1952 · 36/59/78 | 1954 · 29/35/35 | 124/10230 | 124/10232 | 24584/423 |
| return-to-bottom | 30727–30782 | ok | 1 · 26/26/26 | 20 · 29/35/35 | 125/10252 | 125/10252 | 185/470 |
| shared-action-log | 30782–30782 | ok | — | — | 125/10252 | 125/10252 | 185/470 |

### quinn/bbr capped race-retry seed 181

[CSV](results/main/quinn-bbr-capped-race-retry-181.csv) · [Trace](results/main/quinn-bbr-capped-race-retry-181.trace) · [End state](results/main/quinn-bbr-capped-race-retry-181.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–160 | ok | — | — | 0/27 | 0/0 | 0/0 |
| live-before-pages | 160–170 | ok | 21 · 50/80/80 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–375 | ok | 68 · 32/108/108 | — | 1/116 | 0/0 | 37754/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–20912 | ok | 3362 · 5576/10006/10105 | — | 83/6686 | 0/0 | 555/0 |
| resume-partial-page | 20912–20912 | ok | — | — | 83/6686 | 0/0 | 555/0 |
| page-before-focus | 20912–20969 | ok | 256 · 494/851/857 | — | 83/6942 | 0/0 | 65536/0 |
| focus-B-existing-stream | 20969–21848 | ok | 8 · 839/851/851 | — | 87/7274 | 0/0 | 564/0 |
| focus-A-existing-stream | 21848–21902 | ok | 1 · 26/26/26 | — | 87/7292 | 0/0 | 751/0 |
| interrupt-retry | 21902–22054 | ok | 50 · 29/35/35 | — | 89/7342 | 0/0 | 611/0 |
| migration-page-started | 22054–22111 | ok | 18 · 27/30/30 | — | 89/7360 | 0/0 | 65536/0 |
| address-change | 22111–22111 | ok | — | — | 89/7360 | 0/0 | 65536/0 |
| second-device-window | 22111–22271 | ok | — | — | 89/7360 | 0/7397 | 65536/0 |
| second-device-prompt | 22271–22325 | ok | — | — | 89/7360 | 9/7397 | 65536/29389 |
| second-device-page | 22325–22355 | ok | — | — | 89/7360 | 14/7397 | 65536/29389 |
| second-device-first-live | 22355–22832 | ok | — | 32 · 590/638/638 | 89/7360 | 93/7429 | 65536/370 |
| independent-device-focus | 22832–22885 | ok | — | — | 89/7360 | 93/7618 | 65536/420 |
| migrated-page-finish | 22885–24809 | ok | 656 · 1613/2510/2528 | 623 · 29/35/35 | 101/8016 | 101/8260 | 27343/898 |
| home-demand-fence | 24809–24862 | ok | — | 18 · 26/29/29 | 101/8278 | 101/8278 | 7418/658 |
| home-full-coverage | 24862–30727 | ok | 1952 · 36/59/78 | 1954 · 29/35/35 | 124/10230 | 124/10232 | 24584/423 |
| return-to-bottom | 30727–30782 | ok | 1 · 26/26/26 | 20 · 29/35/35 | 125/10252 | 125/10252 | 185/470 |
| shared-action-log | 30782–30782 | ok | — | — | 125/10252 | 125/10252 | 185/470 |

### quinn/bbr capped stock seed 29

[CSV](results/main/quinn-bbr-capped-stock-29.csv) · [Trace](results/main/quinn-bbr-capped-stock-29.trace) · [End state](results/main/quinn-bbr-capped-stock-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–160 | ok | — | — | 0/27 | 0/0 | 0/0 |
| live-before-pages | 160–170 | ok | 21 · 50/80/80 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–375 | ok | 68 · 32/108/108 | — | 1/116 | 0/0 | 37754/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–20912 | ok | 3362 · 5576/10006/10105 | — | 83/6686 | 0/0 | 555/0 |
| resume-partial-page | 20912–20912 | ok | — | — | 83/6686 | 0/0 | 555/0 |
| page-before-focus | 20912–20969 | ok | 256 · 494/851/857 | — | 83/6942 | 0/0 | 65536/0 |
| focus-B-existing-stream | 20969–21848 | ok | 8 · 839/851/851 | — | 87/7274 | 0/0 | 564/0 |
| focus-A-existing-stream | 21848–21902 | ok | 1 · 26/26/26 | — | 87/7292 | 0/0 | 751/0 |
| interrupt-retry | 21902–22054 | ok | 50 · 29/35/35 | — | 89/7342 | 0/0 | 611/0 |
| migration-page-started | 22054–22111 | ok | 18 · 27/30/30 | — | 89/7360 | 0/0 | 65536/0 |
| address-change | 22111–22111 | ok | — | — | 89/7360 | 0/0 | 65536/0 |
| second-device-window | 22111–22271 | ok | — | — | 89/7360 | 0/7397 | 65536/0 |
| second-device-prompt | 22271–22325 | ok | — | — | 89/7360 | 9/7397 | 65536/29389 |
| second-device-page | 22325–22355 | ok | — | — | 89/7360 | 14/7397 | 65536/29389 |
| second-device-first-live | 22355–22832 | ok | — | 32 · 590/638/638 | 89/7360 | 93/7429 | 65536/370 |
| independent-device-focus | 22832–22885 | ok | — | — | 89/7360 | 93/7618 | 65536/420 |
| migrated-page-finish | 22885–24809 | ok | 656 · 1613/2510/2528 | 623 · 29/35/35 | 101/8016 | 101/8260 | 27343/898 |
| home-demand-fence | 24809–24862 | ok | — | 18 · 26/29/29 | 101/8278 | 101/8278 | 7418/658 |
| home-full-coverage | 24862–30727 | ok | 1952 · 36/59/78 | 1954 · 29/35/35 | 124/10230 | 124/10232 | 24584/423 |
| return-to-bottom | 30727–30782 | ok | 1 · 26/26/26 | 20 · 29/35/35 | 125/10252 | 125/10252 | 185/470 |
| shared-action-log | 30782–30782 | ok | — | — | 125/10252 | 125/10252 | 185/470 |

### quinn/bbr phone race-retry seed 29

[CSV](results/main/quinn-bbr-phone-race-retry-29.csv) · [Trace](results/main/quinn-bbr-phone-race-retry-29.trace) · [End state](results/main/quinn-bbr-phone-race-retry-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–915 | ok | — | — | 0/153 | 0/0 | 2445/0 |
| live-before-pages | 915–938 | ok | 32 · 428/476/476 | — | 3/185 | 0/0 | 2633/0 |
| read-three | 938–2315 | ok | 453 · 427/736/748 | — | 7/638 | 0/0 | 41924/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 38/3176 | 0/0 | 4010/0 |
| recover-wake-cut | 20000–22299 | ok | 3498 · 6624/10883/10935 | — | 88/6674 | 0/0 | 65536/0 |
| resume-partial-page | 22299–24269 | ok | 1344 · 827/2290/2329 | — | 96/8018 | 0/0 | 31997/0 |
| page-before-focus | 24269–24780 | ok | 144 · 154/214/217 | — | 97/8162 | 0/0 | 65536/0 |
| focus-B-existing-stream | 24780–27290 | ok | 26 · 2318/2357/2357 | — | 108/8850 | 0/0 | 3251/0 |
| focus-A-existing-stream | 27290–28298 | ok | 235 · 503/848/854 | — | 112/9382 | 0/0 | 2417/0 |
| interrupt-retry | 28298–28700 | ok | 134 · 293/477/480 | — | 115/9516 | 0/0 | 2754/0 |
| migration-page-started | 28700–29019 | ok | 54 · 154/159/159 | — | 115/9570 | 0/0 | 65536/0 |
| address-change | 29019–29019 | ok | — | — | 115/9570 | 0/0 | 65536/0 |
| second-device-window | 29019–29179 | ok | — | — | 115/9570 | 0/9700 | 65536/0 |
| second-device-prompt | 29179–29233 | ok | — | — | 115/9570 | 9/9700 | 65536/29389 |
| second-device-page | 29233–29263 | ok | — | — | 115/9570 | 14/9700 | 65536/29389 |
| second-device-first-live | 29263–29906 | ok | — | 32 · 755/803/803 | 115/9570 | 121/9732 | 65536/518 |
| independent-device-focus | 29906–29959 | ok | — | — | 115/9570 | 121/9976 | 65536/568 |
| migrated-page-finish | 29959–32261 | ok | 1116 · 1757/2773/2806 | 749 · 29/35/35 | 130/10686 | 130/10744 | 15149/2598 |
| home-demand-fence | 32261–32565 | ok | — | 102 · 29/35/35 | 131/10804 | 132/10846 | 5707/705 |
| home-full-coverage | 32565–67231 | ok | 11462 · 361/865/968 | 11554 · 29/35/35 | 269/22266 | 270/22400 | 538/470 |
| return-to-bottom | 67231–67839 | ok | 101 · 303/450/453 | 204 · 29/35/35 | 272/22562 | 273/22604 | 481/517 |
| shared-action-log | 67839–67839 | ok | — | — | 272/22562 | 273/22604 | 481/517 |

### quinn/bbr phone race-retry seed 83

[CSV](results/main/quinn-bbr-phone-race-retry-83.csv) · [Trace](results/main/quinn-bbr-phone-race-retry-83.trace) · [End state](results/main/quinn-bbr-phone-race-retry-83.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–915 | ok | — | — | 0/153 | 0/0 | 2445/0 |
| live-before-pages | 915–938 | ok | 32 · 428/476/476 | — | 3/185 | 0/0 | 2633/0 |
| read-three | 938–2562 | ok | 441 · 464/1112/1124 | — | 8/626 | 0/0 | 2962/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 37/3142 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–23956 | ok | 4766 · 6745/12536/12671 | — | 95/7908 | 0/0 | 0/0 |
| resume-partial-page | 23956–27753 | ok | 1198 · 343/761/794 | — | 109/9106 | 0/0 | 10703/0 |
| page-before-focus | 27753–28072 | ok | 194 · 189/477/480 | — | 111/9300 | 0/0 | 65536/0 |
| focus-B-existing-stream | 28072–30863 | ok | 484 · 1910/2624/2636 | — | 121/10146 | 0/0 | 1430/0 |
| focus-A-existing-stream | 30863–31262 | ok | 32 · 197/245/245 | — | 124/10370 | 0/0 | 3455/0 |
| interrupt-retry | 31262–31664 | ok | 134 · 154/160/160 | — | 127/10504 | 0/0 | 2491/0 |
| migration-page-started | 31664–31983 | ok | 32 · 151/154/154 | — | 127/10536 | 0/0 | 65536/0 |
| address-change | 31983–31983 | ok | — | — | 127/10536 | 0/0 | 65536/0 |
| second-device-window | 31983–32143 | ok | — | — | 127/10536 | 0/10688 | 65536/0 |
| second-device-prompt | 32143–32197 | ok | — | — | 127/10536 | 9/10688 | 65536/29389 |
| second-device-page | 32197–32227 | ok | — | — | 127/10536 | 14/10688 | 65536/25256 |
| second-device-first-live | 32227–32942 | ok | — | 32 · 827/875/875 | 127/10536 | 133/10720 | 65536/407 |
| independent-device-focus | 32942–32995 | ok | — | — | 127/10536 | 133/10976 | 65536/554 |
| migrated-page-finish | 32995–35804 | ok | 1346 · 1446/2833/2872 | 919 · 29/35/35 | 144/11882 | 145/11926 | 4799/611 |
| home-demand-fence | 35804–36108 | ok | — | 100 · 29/32/35 | 145/11974 | 146/12026 | 2402/658 |
| home-full-coverage | 36108–74420 | ok | 12653 · 394/900/1054 | 12772 · 29/35/35 | 297/24638 | 299/24798 | 38933/752 |
| return-to-bottom | 74420–74725 | ok | 1 · 151/151/151 | 100 · 29/32/35 | 300/24858 | 300/24898 | 0/799 |
| shared-action-log | 74725–74725 | ok | — | — | 300/24858 | 300/24898 | 0/799 |

### quinn/bbr phone race-retry seed 181

[CSV](results/main/quinn-bbr-phone-race-retry-181.csv) · [Trace](results/main/quinn-bbr-phone-race-retry-181.trace) · [End state](results/main/quinn-bbr-phone-race-retry-181.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–915 | ok | — | — | 0/153 | 0/0 | 2445/0 |
| live-before-pages | 915–938 | ok | 32 · 428/476/476 | — | 3/185 | 0/0 | 2633/0 |
| read-three | 938–1985 | ok | 401 · 206/454/463 | — | 7/586 | 0/0 | 37976/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 37/3128 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–23628 | ok | 3550 · 7885/12639/12744 | — | 92/6678 | 0/0 | 0/0 |
| resume-partial-page | 23628–28324 | ok | 2602 · 488/3550/3628 | — | 111/9280 | 0/0 | 3029/0 |
| page-before-focus | 28324–28643 | ok | 114 · 396/480/482 | — | 112/9394 | 0/0 | 65536/0 |
| focus-B-existing-stream | 28643–33085 | ok | 920 · 2908/4261/4288 | — | 130/10462 | 0/0 | 2955/0 |
| focus-A-existing-stream | 33085–33536 | ok | 23 · 263/296/296 | — | 133/11102 | 0/0 | 3911/0 |
| interrupt-retry | 33536–33938 | ok | 82 · 154/233/233 | — | 134/11184 | 0/0 | 2686/0 |
| migration-page-started | 33938–34257 | ok | 140 · 270/477/480 | — | 136/11324 | 0/0 | 65536/0 |
| address-change | 34257–34257 | ok | — | — | 136/11324 | 0/0 | 65536/0 |
| second-device-window | 34257–34417 | ok | — | — | 136/11324 | 0/11446 | 65536/0 |
| second-device-prompt | 34417–34471 | ok | — | — | 136/11324 | 9/11446 | 65536/29389 |
| second-device-page | 34471–34501 | ok | — | — | 136/11324 | 14/11446 | 65536/29389 |
| second-device-first-live | 34501–35270 | ok | — | 32 · 881/929/929 | 136/11324 | 142/11478 | 65536/592 |
| independent-device-focus | 35270–35323 | ok | — | — | 136/11324 | 143/11702 | 65536/989 |
| migrated-page-finish | 35323–37671 | ok | 378 · 2215/2773/2782 | 765 · 29/35/35 | 148/11702 | 152/12548 | 11610/3152 |
| home-demand-fence | 37671–37975 | ok | — | 100 · 29/32/35 | 152/12528 | 153/12648 | 1737/3349 |
| home-full-coverage | 37975–70485 | ok | 10827 · 364/1047/1205 | 10838 · 29/35/35 | 283/23434 | 283/23486 | 63588/470 |
| return-to-bottom | 70485–71001 | ok | 33 · 315/363/363 | 172 · 29/35/35 | 284/23578 | 285/23658 | 1850/611 |
| shared-action-log | 71001–71001 | ok | — | — | 284/23578 | 285/23658 | 1850/611 |

### quinn/bbr phone stock seed 29

[CSV](results/main/quinn-bbr-phone-stock-29.csv) · [Trace](results/main/quinn-bbr-phone-stock-29.trace) · [End state](results/main/quinn-bbr-phone-stock-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–915 | ok | — | — | 0/153 | 0/0 | 2445/0 |
| live-before-pages | 915–938 | ok | 32 · 428/476/476 | — | 3/185 | 0/0 | 2633/0 |
| read-three | 938–2315 | ok | 453 · 427/736/748 | — | 7/638 | 0/0 | 41924/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 38/3176 | 0/0 | 4010/0 |
| recover-wake-cut | 20000–22299 | ok | 3498 · 6624/10883/10935 | — | 88/6674 | 0/0 | 65536/0 |
| resume-partial-page | 22299–24269 | ok | 1344 · 827/2290/2329 | — | 96/8018 | 0/0 | 31997/0 |
| page-before-focus | 24269–24780 | ok | 144 · 154/214/217 | — | 97/8162 | 0/0 | 65536/0 |
| focus-B-existing-stream | 24780–27290 | ok | 26 · 2318/2357/2357 | — | 108/8850 | 0/0 | 3251/0 |
| focus-A-existing-stream | 27290–28298 | ok | 235 · 503/848/854 | — | 112/9382 | 0/0 | 2417/0 |
| interrupt-retry | 28298–28700 | ok | 134 · 293/477/480 | — | 115/9516 | 0/0 | 2754/0 |
| migration-page-started | 28700–29019 | ok | 54 · 154/159/159 | — | 115/9570 | 0/0 | 65536/0 |
| address-change | 29019–29019 | ok | — | — | 115/9570 | 0/0 | 65536/0 |
| second-device-window | 29019–29179 | ok | — | — | 115/9570 | 0/9700 | 65536/0 |
| second-device-prompt | 29179–29233 | ok | — | — | 115/9570 | 9/9700 | 65536/29389 |
| second-device-page | 29233–29263 | ok | — | — | 115/9570 | 14/9700 | 65536/29389 |
| second-device-first-live | 29263–29906 | ok | — | 32 · 755/803/803 | 115/9570 | 121/9732 | 65536/518 |
| independent-device-focus | 29906–29959 | ok | — | — | 115/9570 | 121/9976 | 65536/568 |
| migrated-page-finish | 29959–32261 | ok | 1116 · 1757/2773/2806 | 749 · 29/35/35 | 130/10686 | 130/10744 | 15149/2598 |
| home-demand-fence | 32261–32565 | ok | — | 102 · 29/35/35 | 131/10804 | 132/10846 | 5707/705 |
| home-full-coverage | 32565–67231 | ok | 11462 · 361/865/968 | 11554 · 29/35/35 | 269/22266 | 270/22400 | 538/470 |
| return-to-bottom | 67231–67839 | ok | 101 · 303/450/453 | 204 · 29/35/35 | 272/22562 | 273/22604 | 481/517 |
| shared-action-log | 67839–67839 | ok | — | — | 272/22562 | 273/22604 | 481/517 |

### quiche/bbr2 capped race-retry seed 29

[CSV](results/main/quiche-bbr2-capped-race-retry-29.csv) · [Trace](results/main/quiche-bbr2-capped-race-retry-29.trace) · [End state](results/main/quiche-bbr2-capped-race-retry-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–162 | ok | — | — | 0/28 | 0/0 | 0/0 |
| live-before-pages | 162–170 | ok | 20 · 47/77/77 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–501 | ok | 110 · 43/86/88 | — | 1/158 | 0/0 | 33126/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–21459 | ok | 3362 · 5865/10148/10247 | — | 84/6686 | 0/0 | 65536/0 |
| resume-partial-page | 21459–22119 | ok | 626 · 520/1387/1405 | — | 87/7312 | 0/0 | 19820/0 |
| page-before-focus | 22119–22177 | ok | 70 · 94/184/184 | — | 88/7382 | 0/0 | 62248/0 |
| focus-B-existing-stream | 22177–23348 | ok | 21 · 1112/1142/1142 | — | 93/7774 | 0/0 | 564/0 |
| focus-A-existing-stream | 23348–23402 | ok | 1 · 26/26/26 | — | 93/7792 | 0/0 | 1171/0 |
| interrupt-retry | 23402–23554 | ok | 50 · 29/35/35 | — | 95/7842 | 0/0 | 611/0 |
| migration-page-started | 23554–23612 | ok | 18 · 28/31/31 | — | 95/7860 | 0/0 | 65536/0 |
| address-change | 23612–23612 | ok | — | — | 95/7860 | 0/0 | 65536/0 |
| second-device-window | 23612–23774 | ok | — | — | 95/7860 | 1/7898 | 65536/0 |
| second-device-prompt | 23774–23827 | ok | — | — | 95/7860 | 9/7898 | 65536/16532 |
| second-device-page | 23827–23967 | ok | — | — | 95/7860 | 26/7898 | 65536/16990 |
| second-device-first-live | 23967–24368 | ok | — | 32 · 623/671/671 | 95/7860 | 99/7930 | 65536/592 |
| independent-device-focus | 24368–24422 | ok | — | — | 95/7860 | 99/8130 | 65536/642 |
| migrated-page-finish | 24422–42422 | migrated_page_needs_retry | — | 5983 · 29/35/35 | 95/7860 | 171/14132 | 65536/752 |
| migration-fresh-attachment | 42422–42584 | ok | — | 54 · 29/35/35 | 95/7860 | 172/14186 | 0/470 |
| migration-fresh-page | 42584–42967 | ok | — | 126 · 29/32/35 | 150/7860 | 173/14312 | 47332/752 |
| home-demand-fence | 42967–43020 | ok | — | 18 · 26/29/29 | 159/7860 | 173/14330 | 15045/752 |
| home-full-coverage | 43020–48877 | ok | 1947 · 42/1314/1370 | 1952 · 29/35/35 | 197/16278 | 197/16282 | 24510/423 |
| return-to-bottom | 48877–48932 | ok | 1 · 26/26/26 | 20 · 26/29/29 | 197/16302 | 197/16302 | 185/470 |
| shared-action-log | 48932–48932 | ok | — | — | 197/16302 | 197/16302 | 185/470 |

### quiche/bbr2 capped race-retry seed 83

[CSV](results/main/quiche-bbr2-capped-race-retry-83.csv) · [Trace](results/main/quiche-bbr2-capped-race-retry-83.trace) · [End state](results/main/quiche-bbr2-capped-race-retry-83.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–162 | ok | — | — | 0/28 | 0/0 | 0/0 |
| live-before-pages | 162–170 | ok | 20 · 47/77/77 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–501 | ok | 110 · 43/86/88 | — | 1/158 | 0/0 | 33126/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–21424 | ok | 3362 · 5874/10168/10267 | — | 84/6686 | 0/0 | 65536/0 |
| resume-partial-page | 21424–22146 | ok | 626 · 514/1392/1410 | — | 87/7312 | 0/0 | 11611/0 |
| page-before-focus | 22146–22204 | ok | 78 · 115/211/211 | — | 88/7390 | 0/0 | 65536/0 |
| focus-B-existing-stream | 22204–23378 | ok | 12 · 1127/1145/1145 | — | 93/7784 | 0/0 | 423/0 |
| focus-A-existing-stream | 23378–23432 | ok | 1 · 26/26/26 | — | 93/7802 | 0/0 | 1080/0 |
| interrupt-retry | 23432–23584 | ok | 50 · 29/35/35 | — | 95/7852 | 0/0 | 470/0 |
| migration-page-started | 23584–23642 | ok | 18 · 28/31/31 | — | 95/7870 | 0/0 | 65536/0 |
| address-change | 23642–23642 | ok | — | — | 95/7870 | 0/0 | 65536/0 |
| second-device-window | 23642–23804 | ok | — | — | 95/7870 | 1/7908 | 65536/0 |
| second-device-prompt | 23804–23857 | ok | — | — | 95/7870 | 9/7908 | 65536/16532 |
| second-device-page | 23857–23997 | ok | — | — | 95/7870 | 26/7908 | 65536/12857 |
| second-device-first-live | 23997–24398 | ok | — | 32 · 623/671/671 | 95/7870 | 99/7940 | 65536/444 |
| independent-device-focus | 24398–24451 | ok | — | — | 95/7870 | 99/8140 | 65536/531 |
| migrated-page-finish | 24451–42451 | migrated_page_needs_retry | — | 5981 · 29/35/35 | 95/7870 | 171/14140 | 65536/611 |
| migration-fresh-attachment | 42451–42613 | ok | — | 54 · 29/35/35 | 95/7870 | 172/14194 | 0/705 |
| migration-fresh-page | 42613–43005 | ok | — | 132 · 29/32/35 | 152/7870 | 173/14326 | 39066/601 |
| home-demand-fence | 43005–43058 | ok | — | 18 · 29/35/35 | 161/7870 | 174/14344 | 2609/658 |
| home-full-coverage | 43058–48925 | ok | 1950 · 42/1295/1349 | 1954 · 29/35/35 | 197/16294 | 197/16298 | 50851/799 |
| return-to-bottom | 48925–48980 | ok | 1 · 26/26/26 | 20 · 26/29/29 | 197/16318 | 197/16318 | 185/423 |
| shared-action-log | 48980–48980 | ok | — | — | 197/16318 | 197/16318 | 185/423 |

### quiche/bbr2 capped race-retry seed 181

[CSV](results/main/quiche-bbr2-capped-race-retry-181.csv) · [Trace](results/main/quiche-bbr2-capped-race-retry-181.trace) · [End state](results/main/quiche-bbr2-capped-race-retry-181.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–162 | ok | — | — | 0/28 | 0/0 | 0/0 |
| live-before-pages | 162–170 | ok | 20 · 47/77/77 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–501 | ok | 110 · 43/86/88 | — | 1/158 | 0/0 | 33126/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–21459 | ok | 3362 · 5865/10148/10247 | — | 84/6686 | 0/0 | 65536/0 |
| resume-partial-page | 21459–22119 | ok | 622 · 526/1387/1405 | — | 87/7308 | 0/0 | 19820/0 |
| page-before-focus | 22119–22177 | ok | 74 · 100/193/193 | — | 88/7382 | 0/0 | 62248/0 |
| focus-B-existing-stream | 22177–23348 | ok | 21 · 1112/1142/1142 | — | 93/7774 | 0/0 | 564/0 |
| focus-A-existing-stream | 23348–23402 | ok | 1 · 26/26/26 | — | 93/7792 | 0/0 | 1171/0 |
| interrupt-retry | 23402–23554 | ok | 50 · 29/35/35 | — | 95/7842 | 0/0 | 611/0 |
| migration-page-started | 23554–23612 | ok | 18 · 28/31/31 | — | 95/7860 | 0/0 | 65536/0 |
| address-change | 23612–23612 | ok | — | — | 95/7860 | 0/0 | 65536/0 |
| second-device-window | 23612–23774 | ok | — | — | 95/7860 | 1/7898 | 65536/0 |
| second-device-prompt | 23774–23827 | ok | — | — | 95/7860 | 9/7898 | 65536/16532 |
| second-device-page | 23827–23967 | ok | — | — | 95/7860 | 26/7898 | 65536/16990 |
| second-device-first-live | 23967–24368 | ok | — | 32 · 623/671/671 | 95/7860 | 99/7930 | 65536/592 |
| independent-device-focus | 24368–24422 | ok | — | — | 95/7860 | 99/8130 | 65536/642 |
| migrated-page-finish | 24422–42422 | migrated_page_needs_retry | — | 5983 · 29/35/35 | 95/7860 | 171/14132 | 65536/752 |
| migration-fresh-attachment | 42422–42584 | ok | — | 54 · 29/35/35 | 95/7860 | 172/14186 | 0/470 |
| migration-fresh-page | 42584–42967 | ok | — | 126 · 29/32/35 | 150/7860 | 173/14312 | 47332/752 |
| home-demand-fence | 42967–43020 | ok | — | 18 · 26/29/29 | 159/7860 | 173/14330 | 15045/752 |
| home-full-coverage | 43020–48877 | ok | 1947 · 42/1314/1370 | 1952 · 29/35/35 | 197/16278 | 197/16282 | 24510/423 |
| return-to-bottom | 48877–48932 | ok | 1 · 26/26/26 | 20 · 26/29/29 | 197/16302 | 197/16302 | 185/470 |
| shared-action-log | 48932–48932 | ok | — | — | 197/16302 | 197/16302 | 185/470 |

### quiche/bbr2 capped stock seed 29

[CSV](results/main/quiche-bbr2-capped-stock-29.csv) · [Trace](results/main/quiche-bbr2-capped-stock-29.trace) · [End state](results/main/quiche-bbr2-capped-stock-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–162 | ok | — | — | 0/28 | 0/0 | 0/0 |
| live-before-pages | 162–170 | ok | 20 · 47/77/77 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–501 | ok | 110 · 43/86/88 | — | 1/158 | 0/0 | 33126/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–21419 | ok | 3362 · 5908/10148/10247 | — | 84/6686 | 0/0 | 65536/0 |
| resume-partial-page | 21419–22109 | ok | 626 · 500/1373/1391 | — | 87/7312 | 0/0 | 15687/0 |
| page-before-focus | 22109–22167 | ok | 66 · 87/174/174 | — | 88/7378 | 0/0 | 61150/0 |
| focus-B-existing-stream | 22167–23330 | ok | 24 · 1097/1133/1133 | — | 93/7768 | 0/0 | 423/0 |
| focus-A-existing-stream | 23330–23384 | ok | 1 · 26/26/26 | — | 93/7786 | 0/0 | 1000/0 |
| interrupt-retry | 23384–23536 | ok | 50 · 29/35/35 | — | 95/7836 | 0/0 | 470/0 |
| migration-page-started | 23536–23594 | ok | 18 · 28/31/31 | — | 95/7854 | 0/0 | 65536/0 |
| address-change | 23594–23594 | ok | — | — | 95/7854 | 0/0 | 65536/0 |
| second-device-window | 23594–23756 | ok | — | — | 95/7854 | 1/7892 | 65536/0 |
| second-device-prompt | 23756–23809 | ok | — | — | 95/7854 | 9/7892 | 65536/16532 |
| second-device-page | 23809–23949 | ok | — | — | 95/7854 | 26/7892 | 65536/12857 |
| second-device-first-live | 23949–24350 | ok | — | 32 · 623/671/671 | 95/7854 | 99/7924 | 65536/481 |
| independent-device-focus | 24350–24404 | ok | — | — | 95/7854 | 99/8124 | 65536/531 |
| migrated-page-finish | 24404–42404 | migrated_page_needs_retry | — | 5983 · 29/35/35 | 95/7854 | 171/14126 | 65536/611 |
| home-demand-fence | 42404–42463 | ok | — | 18 · 26/29/29 | 95/7854 | 171/14144 | 65536/705 |
| home-full-coverage | 42463–49208 | ok | — | 2250 · 29/35/35 | 95/7854 | 198/16394 | 34208/658 |
| return-to-bottom | 49208–57208 | tail_needs_replay | — | 2666 · 29/35/35 | 95/7854 | 230/19060 | 0/658 |
| shared-action-log | 57208–64208 | action_log_needs_replay | — | 2334 · 29/35/35 | 95/7854 | 258/21394 | 0/658 |

### quiche/bbr2 phone race-retry seed 29

[CSV](results/main/quiche-bbr2-phone-race-retry-29.csv) · [Trace](results/main/quiche-bbr2-phone-race-retry-29.trace) · [End state](results/main/quiche-bbr2-phone-race-retry-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–929 | ok | — | — | 0/156 | 0/0 | 2465/0 |
| live-before-pages | 929–955 | ok | 32 · 436/484/484 | — | 3/188 | 0/0 | 2700/0 |
| read-three | 955–2889 | ok | 674 · 317/601/619 | — | 10/862 | 0/0 | 11514/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 38/3224 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–22999 | ok | 3464 · 7264/11181/11283 | — | 90/6688 | 0/0 | 65536/0 |
| resume-partial-page | 22999–26507 | ok | 2078 · 886/3348/3408 | — | 105/8766 | 0/0 | 43175/0 |
| page-before-focus | 26507–27085 | ok | 144 · 413/602/605 | — | 107/8910 | 0/0 | 65536/0 |
| focus-B-existing-stream | 27085–30422 | ok | 7 · 3173/3182/3182 | — | 119/9990 | 0/0 | 0/0 |
| focus-A-existing-stream | 30422–31086 | ok | 119 · 333/507/510 | — | 123/10310 | 0/0 | 1059/0 |
| interrupt-retry | 31086–31489 | ok | 112 · 156/169/172 | — | 126/10422 | 0/0 | 2573/0 |
| migration-page-started | 31489–31898 | ok | 120 · 389/482/485 | — | 127/10542 | 0/0 | 23307/0 |
| address-change | 31898–31898 | ok | — | — | 127/10542 | 0/0 | 23307/0 |
| second-device-window | 31898–32060 | ok | — | — | 127/10542 | 1/10660 | 47766/0 |
| second-device-prompt | 32060–32113 | ok | — | — | 127/10542 | 9/10660 | 51899/16532 |
| second-device-page | 32113–32253 | ok | — | — | 127/10542 | 26/10660 | 51899/12857 |
| second-device-first-live | 32253–32859 | ok | — | 32 · 828/876/876 | 127/10542 | 133/10692 | 65536/518 |
| independent-device-focus | 32859–32913 | ok | — | — | 127/10542 | 133/10948 | 65536/628 |
| migrated-page-finish | 32913–50913 | migrated_page_needs_retry | — | 5982 · 29/35/35 | 127/10542 | 205/16962 | 65536/705 |
| migration-fresh-attachment | 50913–51843 | ok | — | 310 · 29/35/35 | 127/10542 | 209/17272 | 37/517 |
| migration-fresh-page | 51843–54439 | ok | 2078 · 18976/21640/21700 | 864 · 29/35/35 | 217/12620 | 219/18136 | 18993/517 |
| home-demand-fence | 54439–54745 | ok | — | 102 · 29/32/35 | 219/13036 | 220/18238 | 0/564 |
| home-full-coverage | 54745–92756 | ok | 12559 · 389/2344/2658 | 12672 · 29/35/35 | 371/30756 | 372/30910 | 8529/648 |
| return-to-bottom | 92756–93269 | ok | 2 · 353/356/356 | 170 · 29/35/35 | 373/30972 | 374/31080 | 666/705 |
| shared-action-log | 93269–93269 | ok | — | — | 373/30972 | 374/31080 | 666/705 |

### quiche/bbr2 phone race-retry seed 83

[CSV](results/main/quiche-bbr2-phone-race-retry-83.csv) · [Trace](results/main/quiche-bbr2-phone-race-retry-83.trace) · [End state](results/main/quiche-bbr2-phone-race-retry-83.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–929 | ok | — | — | 0/156 | 0/0 | 2465/0 |
| live-before-pages | 929–955 | ok | 32 · 436/484/484 | — | 3/188 | 0/0 | 2700/0 |
| read-three | 955–3139 | ok | 798 · 594/863/884 | — | 11/986 | 0/0 | 46952/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 37/3140 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–23932 | ok | 3536 · 8735/12238/12335 | — | 95/6676 | 0/0 | 185/0 |
| resume-partial-page | 23932–28040 | ok | 2620 · 639/3829/3907 | — | 111/9296 | 0/0 | 43878/0 |
| page-before-focus | 28040–28577 | ok | 106 · 327/474/474 | — | 112/9402 | 0/0 | 65536/0 |
| focus-B-existing-stream | 28577–32120 | ok | 590 · 2504/3374/3389 | — | 126/10380 | 0/0 | 0/0 |
| focus-A-existing-stream | 32120–32850 | ok | 49 · 504/576/576 | — | 129/10806 | 0/0 | 4592/0 |
| interrupt-retry | 32850–33253 | ok | 188 · 342/468/468 | — | 131/10994 | 0/0 | 1097/0 |
| migration-page-started | 33253–33576 | ok | 88 · 342/474/474 | — | 134/11082 | 0/0 | 65536/0 |
| address-change | 33576–33576 | ok | — | — | 134/11082 | 0/0 | 65536/0 |
| second-device-window | 33576–33738 | ok | — | — | 134/11082 | 0/11220 | 65536/0 |
| second-device-prompt | 33738–33791 | ok | — | — | 134/11082 | 9/11220 | 65536/16532 |
| second-device-page | 33791–33931 | ok | — | — | 134/11082 | 27/11220 | 65536/8724 |
| second-device-first-live | 33931–34581 | ok | — | 32 · 870/918/918 | 134/11082 | 140/11252 | 65536/333 |
| independent-device-focus | 34581–34635 | ok | — | — | 134/11082 | 140/11508 | 65536/513 |
| migrated-page-finish | 34635–52635 | migrated_page_needs_retry | — | 5982 · 29/35/35 | 134/11082 | 212/17536 | 65536/470 |
| migration-fresh-attachment | 52635–53561 | ok | — | 308 · 29/35/35 | 134/11082 | 216/17844 | 925/658 |
| migration-fresh-page | 53561–55954 | ok | 2494 · 18228/21341/21413 | 798 · 29/35/35 | 223/13576 | 225/18642 | 59731/611 |
| home-demand-fence | 55954–56260 | ok | — | 102 · 29/32/35 | 224/13704 | 226/18744 | 0/658 |
| home-full-coverage | 56260–96606 | ok | 13448 · 373/2153/2540 | 13448 · 29/35/35 | 387/32150 | 388/32192 | 40070/658 |
| return-to-bottom | 96606–97175 | ok | 19 · 386/413/413 | 190 · 29/35/35 | 389/32272 | 390/32382 | 1406/752 |
| shared-action-log | 97175–97175 | ok | — | — | 389/32272 | 390/32382 | 1406/752 |

### quiche/bbr2 phone race-retry seed 181

[CSV](results/main/quiche-bbr2-phone-race-retry-181.csv) · [Trace](results/main/quiche-bbr2-phone-race-retry-181.trace) · [End state](results/main/quiche-bbr2-phone-race-retry-181.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–929 | ok | — | — | 0/156 | 0/0 | 2465/0 |
| live-before-pages | 929–955 | ok | 32 · 436/484/484 | — | 3/188 | 0/0 | 2700/0 |
| read-three | 955–2861 | ok | 714 · 330/734/745 | — | 10/902 | 0/0 | 12811/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 38/3224 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–24225 | ok | 3562 · 8368/11314/11404 | — | 94/6786 | 0/0 | 65536/0 |
| resume-partial-page | 24225–28212 | ok | 2566 · 1243/3808/3883 | — | 112/9352 | 0/0 | 2659/0 |
| page-before-focus | 28212–28534 | ok | 14 · 154/160/160 | — | 112/9366 | 0/0 | 65536/0 |
| focus-B-existing-stream | 28534–32162 | ok | 32 · 3425/3473/3473 | — | 128/10288 | 0/0 | 3851/0 |
| focus-A-existing-stream | 32162–32485 | ok | 7 · 160/169/169 | — | 129/10778 | 0/0 | 985/0 |
| interrupt-retry | 32485–32888 | ok | 134 · 154/160/161 | — | 131/10912 | 0/0 | 2679/0 |
| migration-page-started | 32888–33214 | ok | 48 · 154/166/166 | — | 132/10960 | 0/0 | 65536/0 |
| address-change | 33214–33214 | ok | — | — | 132/10960 | 0/0 | 65536/0 |
| second-device-window | 33214–33376 | ok | — | — | 132/10960 | 0/11099 | 65536/0 |
| second-device-prompt | 33376–33429 | ok | — | — | 132/10960 | 9/11099 | 65536/16532 |
| second-device-page | 33429–33569 | ok | — | — | 132/10960 | 26/11099 | 65536/16990 |
| second-device-first-live | 33569–34209 | ok | — | 32 · 861/909/909 | 132/10960 | 138/11131 | 65536/518 |
| independent-device-focus | 34209–34263 | ok | — | — | 132/10960 | 138/11387 | 65536/683 |
| migrated-page-finish | 34263–52263 | migrated_page_needs_retry | — | 5982 · 29/35/35 | 132/10960 | 210/17412 | 65536/705 |
| migration-fresh-attachment | 52263–53190 | ok | — | 308 · 29/35/35 | 132/10960 | 214/17720 | 37/517 |
| migration-fresh-page | 53190–56040 | ok | 2686 · 18418/21778/21856 | 950 · 29/35/35 | 224/13646 | 226/18670 | 6594/517 |
| home-demand-fence | 56040–56346 | ok | — | 102 · 29/32/35 | 225/14702 | 227/18772 | 6594/564 |
| home-full-coverage | 56346–97596 | ok | 13599 · 430/1601/1987 | 13750 · 29/35/35 | 389/32330 | 392/32522 | 37621/564 |
| return-to-bottom | 97596–97910 | ok | 3 · 155/158/158 | 106 · 29/32/35 | 393/32586 | 393/32628 | 0/658 |
| shared-action-log | 97910–97910 | ok | — | — | 393/32586 | 393/32628 | 0/658 |

### quiche/bbr2 phone stock seed 29

[CSV](results/main/quiche-bbr2-phone-stock-29.csv) · [Trace](results/main/quiche-bbr2-phone-stock-29.trace) · [End state](results/main/quiche-bbr2-phone-stock-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–929 | ok | — | — | 0/156 | 0/0 | 2465/0 |
| live-before-pages | 929–955 | ok | 32 · 436/484/484 | — | 3/188 | 0/0 | 2700/0 |
| read-three | 955–2788 | ok | 604 · 336/601/619 | — | 9/792 | 0/0 | 20764/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 37/3142 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–24794 | ok | 4018 · 7812/11642/11762 | — | 95/7160 | 0/0 | 65536/0 |
| resume-partial-page | 24794–26702 | ok | 1572 · 1513/3543/3573 | — | 104/8732 | 0/0 | 45637/0 |
| page-before-focus | 26702–27490 | ok | 338 · 160/533/542 | — | 108/9070 | 0/0 | 65536/0 |
| focus-B-existing-stream | 27490–30926 | ok | 22 · 3248/3281/3281 | — | 121/9304 | 0/0 | 0/0 |
| focus-A-existing-stream | 31356–31836 | ok | 47 · 255/324/324 | — | 126/10550 | 0/0 | 10008/0 |
| interrupt-retry | 31836–32247 | ok | 50 · 161/184/184 | — | 127/10600 | 0/0 | 2170/0 |
| migration-page-started | 32247–32579 | ok | 144 · 392/485/488 | — | 129/10744 | 0/0 | 25503/0 |
| address-change | 32579–32579 | ok | — | — | 129/10744 | 0/0 | 25503/0 |
| second-device-window | 32579–32741 | ok | — | — | 129/10744 | 0/10887 | 41330/0 |
| second-device-prompt | 32741–32794 | ok | — | — | 129/10744 | 9/10887 | 53729/16532 |
| second-device-page | 32794–32934 | ok | — | — | 129/10744 | 26/10887 | 65536/8724 |
| second-device-first-live | 32934–33561 | ok | — | 32 · 849/897/897 | 129/10744 | 136/10919 | 65536/518 |
| independent-device-focus | 33561–33615 | ok | — | — | 129/10744 | 136/11175 | 65536/663 |
| migrated-page-finish | 33615–51615 | migrated_page_needs_retry | — | 5982 · 29/35/35 | 129/10744 | 208/17196 | 65536/705 |
| home-demand-fence | 51615–51926 | ok | — | 104 · 29/32/35 | 129/10744 | 209/17300 | 65536/423 |
| home-full-coverage | 51926–87674 | ok | — | 11916 · 29/35/35 | 129/10744 | 352/29216 | 14032/799 |
| return-to-bottom | 87674–95674 | tail_needs_replay | — | 2666 · 29/35/35 | 129/10744 | 384/31882 | 0/752 |
| shared-action-log | 95674–102674 | action_log_needs_replay | — | 2334 · 29/35/35 | 129/10744 | 412/34216 | 0/799 |

### quinn/cubic capped lease-probe seed 29

[CSV](results/proof/quinn-cubic-lease-probe.csv) · [Trace](results/proof/quinn-cubic-lease-probe.trace) · [End state](results/proof/quinn-cubic-lease-probe.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–160 | ok | — | — | 0/27 | 0/0 | 0/0 |
| live-before-pages | 160–170 | ok | 21 · 50/80/80 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–403 | ok | 76 · 33/58/58 | — | 1/124 | 0/0 | 41887/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–23114 | ok | 3358 · 7784/12411/12509 | — | 92/6682 | 0/0 | 2155/0 |
| resume-partial-page | 23114–23114 | ok | — | — | 92/6682 | 0/0 | 2155/0 |
| page-before-focus | 23114–23171 | ok | 256 · 2708/3065/3071 | — | 92/6938 | 0/0 | 65536/0 |
| focus-B-existing-stream | 23171–23996 | ok | 8 · 785/797/797 | — | 95/7990 | 0/0 | 564/0 |
| focus-A-existing-stream | 23996–24050 | ok | 1 · 26/26/26 | — | 96/8008 | 0/0 | 821/0 |
| interrupt-retry | 24050–24202 | ok | 50 · 29/35/35 | — | 97/8058 | 0/0 | 611/0 |
| migration-page-started | 24202–24259 | ok | 18 · 26/29/29 | — | 97/8076 | 0/0 | 65536/0 |
| address-change | 24259–24259 | ok | — | — | 97/8076 | 0/0 | 65536/0 |
| second-device-window | 24259–24419 | ok | — | — | 97/8076 | 0/8113 | 65536/0 |
| second-device-prompt | 24419–24473 | ok | — | — | 97/8076 | 9/8113 | 65536/29389 |
| second-device-page | 24473–24546 | ok | — | — | 97/8076 | 19/8113 | 65536/21123 |
| second-device-first-live | 24546–25034 | ok | — | 32 · 644/692/692 | 97/8076 | 102/8145 | 65536/370 |
| independent-device-focus | 25034–25087 | ok | — | — | 97/8076 | 102/8352 | 65536/457 |
| migrated-page-finish | 25087–26959 | ok | 688 · 1588/2510/2528 | 605 · 29/35/35 | 109/8764 | 109/8976 | 27343/2758 |
| home-demand-fence | 26959–27012 | ok | — | 18 · 26/29/29 | 109/8994 | 109/8994 | 7455/2795 |
| home-full-coverage | 27012–32876 | ok | 1955 · 34/59/67 | 1956 · 29/35/35 | 133/10950 | 133/10950 | 24473/423 |
| return-to-bottom | 32876–32930 | ok | 1 · 26/26/26 | 18 · 26/29/29 | 133/10968 | 133/10968 | 185/423 |
| shared-action-log | 32930–32930 | ok | — | — | 133/10968 | 133/10968 | 185/423 |

### quinn/cubic capped missing-home seed 29

[CSV](results/recoverable/quinn-cubic-guarded.csv) · [Trace](results/recoverable/quinn-cubic-guarded.trace) · [End state](results/recoverable/quinn-cubic-guarded.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–160 | ok | — | — | 0/27 | 0/0 | 0/0 |
| live-before-pages | 160–170 | ok | 21 · 50/80/80 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–403 | ok | 76 · 33/58/58 | — | 1/124 | 0/0 | 41887/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–21296 | ok | 3358 · 5960/10586/10679 | — | 85/6682 | 0/0 | 2204/0 |
| resume-partial-page | 21296–21875 | ok | 594 · 421/1238/1253 | — | 87/7276 | 0/0 | 48697/0 |
| page-before-focus | 21875–21932 | ok | 24 · 29/45/45 | — | 87/7300 | 0/0 | 65536/0 |
| focus-B-existing-stream | 21932–22244 | ok | 5 · 278/284/284 | — | 88/7382 | 0/0 | 739/0 |
| focus-A-existing-stream | 22244–22298 | ok | 1 · 26/26/26 | — | 89/7424 | 0/0 | 564/0 |
| interrupt-retry | 22298–22450 | ok | 50 · 29/35/35 | — | 90/7474 | 0/0 | 564/0 |
| migration-page-started | 22450–22507 | ok | 18 · 26/29/29 | — | 90/7492 | 0/0 | 65536/0 |
| address-change | 22507–22507 | ok | — | — | 90/7492 | 0/0 | 65536/0 |
| second-device-window | 22507–22667 | ok | — | — | 90/7492 | 0/7529 | 65536/0 |
| second-device-prompt | 22667–22721 | ok | — | — | 90/7492 | 9/7529 | 65536/29389 |
| second-device-page | 22721–22793 | ok | — | — | 90/7492 | 19/7529 | 65536/21123 |
| second-device-first-live | 22793–23234 | ok | — | 32 · 596/644/644 | 90/7492 | 94/7561 | 65536/370 |
| independent-device-focus | 23234–23287 | ok | — | — | 90/7492 | 95/7752 | 65536/457 |
| migrated-page-finish | 23287–25209 | ok | 688 · 1589/2510/2528 | 623 · 29/35/35 | 102/8180 | 102/8394 | 27343/1728 |
| home-demand-fence | 25209–25262 | ok | — | 18 · 26/29/29 | 102/8412 | 102/8412 | 7418/705 |
| home-full-coverage | 25262–30262 | home_needs_coverage | 1666 · 29/41/71 | 1666 · 29/35/35 | 122/10078 | 122/10078 | 65536/658 |
| return-to-bottom | 30262–30320 | ok | 2 · 26/29/29 | 20 · 29/35/35 | 123/10098 | 123/10098 | 65536/752 |
| shared-action-log | 30320–30320 | ok | — | — | 123/10098 | 123/10098 | 65536/752 |

### quiche/cubic capped lease-probe seed 29

[CSV](results/proof/quiche-cubic-lease-probe.csv) · [Trace](results/proof/quiche-cubic-lease-probe.trace) · [End state](results/proof/quiche-cubic-lease-probe.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–162 | ok | — | — | 0/28 | 0/0 | 0/0 |
| live-before-pages | 162–170 | ok | 20 · 47/77/77 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–398 | ok | 76 · 33/45/45 | — | 1/124 | 0/0 | 41392/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–23234 | ok | 3358 · 7904/12536/12623 | — | 92/6682 | 0/0 | 1970/0 |
| resume-partial-page | 23234–23234 | ok | — | — | 92/6682 | 0/0 | 1970/0 |
| page-before-focus | 23234–23291 | ok | 256 · 2828/3185/3191 | — | 93/6938 | 0/0 | 65536/0 |
| focus-B-existing-stream | 23291–24062 | ok | 32 · 695/743/743 | — | 96/8012 | 0/0 | 705/0 |
| focus-A-existing-stream | 24062–24116 | ok | 1 · 26/26/26 | — | 96/8030 | 0/0 | 705/0 |
| interrupt-retry | 24116–24268 | ok | 50 · 29/35/35 | — | 97/8080 | 0/0 | 705/0 |
| migration-page-started | 24268–24325 | ok | 18 · 29/35/35 | — | 98/8098 | 0/0 | 65536/0 |
| address-change | 24325–24325 | ok | — | — | 98/8098 | 0/0 | 65536/0 |
| second-device-window | 24325–24487 | ok | — | — | 98/8098 | 0/8136 | 65536/0 |
| second-device-prompt | 24487–24540 | ok | — | — | 98/8098 | 9/8136 | 65536/12399 |
| second-device-page | 24540–24646 | ok | — | — | 98/8098 | 26/8136 | 65536/12857 |
| second-device-first-live | 24646–25106 | ok | — | 32 · 647/695/695 | 98/8098 | 102/8168 | 65536/518 |
| independent-device-focus | 25106–25159 | ok | — | — | 98/8098 | 102/8376 | 65536/568 |
| migrated-page-finish | 25159–43159 | migrated_page_needs_retry | — | 5981 · 29/35/35 | 98/8098 | 174/14376 | 65536/658 |
| home-demand-fence | 43159–43213 | ok | — | 18 · 26/29/29 | 98/8098 | 174/14394 | 65536/705 |
| home-full-coverage | 43213–49875 | ok | — | 2222 · 29/35/35 | 98/8098 | 201/16616 | 63176/799 |
| return-to-bottom | 49875–57875 | tail_needs_replay | — | 2666 · 29/35/35 | 98/8098 | 233/19282 | 0/752 |
| shared-action-log | 57875–64875 | action_log_needs_replay | — | 2334 · 29/35/35 | 98/8098 | 261/21616 | 0/799 |

### quiche/cubic capped missing-home seed 29

[CSV](results/recoverable/quiche-cubic-guarded.csv) · [Trace](results/recoverable/quiche-cubic-guarded.trace) · [End state](results/recoverable/quiche-cubic-guarded.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–162 | ok | — | — | 0/28 | 0/0 | 0/0 |
| live-before-pages | 162–170 | ok | 20 · 47/77/77 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–398 | ok | 76 · 33/45/45 | — | 1/124 | 0/0 | 41392/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–21296 | ok | 3358 · 5960/10586/10679 | — | 85/6682 | 0/0 | 2204/0 |
| resume-partial-page | 21296–21876 | ok | 600 · 411/1235/1253 | — | 87/7282 | 0/0 | 23862/0 |
| page-before-focus | 21876–21933 | ok | 18 · 26/29/29 | — | 87/7300 | 0/0 | 65536/0 |
| focus-B-existing-stream | 21933–22244 | ok | 4 · 275/281/281 | — | 88/7382 | 0/0 | 3936/0 |
| focus-A-existing-stream | 22244–22298 | ok | 1 · 26/26/26 | — | 89/7424 | 0/0 | 3761/0 |
| interrupt-retry | 22298–22450 | ok | 50 · 29/35/35 | — | 90/7474 | 0/0 | 3761/0 |
| migration-page-started | 22450–22507 | ok | 18 · 26/29/29 | — | 90/7492 | 0/0 | 65536/0 |
| address-change | 22507–22507 | ok | — | — | 90/7492 | 0/0 | 65536/0 |
| second-device-window | 22507–22669 | ok | — | — | 90/7492 | 0/7530 | 65536/0 |
| second-device-prompt | 22669–22722 | ok | — | — | 90/7492 | 9/7530 | 65536/12399 |
| second-device-page | 22722–22828 | ok | — | — | 90/7492 | 26/7530 | 65536/4591 |
| second-device-first-live | 22828–23240 | ok | — | 32 · 599/647/647 | 90/7492 | 94/7562 | 65536/407 |
| independent-device-focus | 23240–23293 | ok | — | — | 90/7492 | 95/7754 | 65536/494 |
| migrated-page-finish | 23293–41293 | migrated_page_needs_retry | — | 5981 · 29/35/35 | 90/7492 | 167/13754 | 65536/564 |
| migration-fresh-attachment | 41293–41455 | ok | — | 54 · 26/29/29 | 90/7492 | 167/13808 | 0/658 |
| migration-fresh-page | 41455–41762 | ok | — | 104 · 29/32/35 | 139/7492 | 168/13912 | 43199/705 |
| home-demand-fence | 41762–41815 | ok | — | 16 · 29/35/35 | 148/7492 | 169/13928 | 10912/705 |
| home-full-coverage | 41815–46815 | home_needs_coverage | 1667 · 29/1346/1394 | 1668 · 29/35/35 | 189/15596 | 189/15596 | 65536/705 |
| return-to-bottom | 46815–46874 | ok | 2 · 26/29/29 | 20 · 26/29/29 | 189/15616 | 189/15616 | 65536/799 |
| shared-action-log | 46874–46874 | ok | — | — | 189/15616 | 189/15616 | 65536/799 |

### quinn/bbr capped lease-probe seed 29

[CSV](results/proof/quinn-bbr-lease-probe.csv) · [Trace](results/proof/quinn-bbr-lease-probe.trace) · [End state](results/proof/quinn-bbr-lease-probe.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–160 | ok | — | — | 0/27 | 0/0 | 0/0 |
| live-before-pages | 160–170 | ok | 21 · 50/80/80 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–375 | ok | 68 · 32/108/108 | — | 1/116 | 0/0 | 37754/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–23114 | ok | 3358 · 7784/12415/12514 | — | 92/6682 | 0/0 | 2955/0 |
| resume-partial-page | 23114–23114 | ok | — | — | 92/6682 | 0/0 | 2955/0 |
| page-before-focus | 23114–23171 | ok | 256 · 2708/3065/3071 | — | 92/6938 | 0/0 | 65536/0 |
| focus-B-existing-stream | 23171–23948 | ok | 8 · 737/749/749 | — | 95/7974 | 0/0 | 564/0 |
| focus-A-existing-stream | 23948–24002 | ok | 1 · 26/26/26 | — | 95/7992 | 0/0 | 601/0 |
| interrupt-retry | 24002–24154 | ok | 50 · 29/35/35 | — | 97/8042 | 0/0 | 611/0 |
| migration-page-started | 24154–24211 | ok | 18 · 26/29/29 | — | 97/8060 | 0/0 | 65536/0 |
| address-change | 24211–24211 | ok | — | — | 97/8060 | 0/0 | 65536/0 |
| second-device-window | 24211–24371 | ok | — | — | 97/8060 | 0/8097 | 65536/0 |
| second-device-prompt | 24371–24425 | ok | — | — | 97/8060 | 9/8097 | 65536/29389 |
| second-device-page | 24425–24455 | ok | — | — | 97/8060 | 14/8097 | 65536/29389 |
| second-device-first-live | 24455–24980 | ok | — | 32 · 638/686/686 | 97/8060 | 101/8129 | 65536/333 |
| independent-device-focus | 24980–25033 | ok | — | — | 97/8060 | 102/8332 | 65536/430 |
| migrated-page-finish | 25033–26909 | ok | 688 · 1587/2510/2528 | 607 · 29/35/35 | 109/8748 | 109/8960 | 27343/2758 |
| home-demand-fence | 26909–26962 | ok | — | 18 · 26/29/29 | 109/8978 | 109/8978 | 7418/2758 |
| home-full-coverage | 26962–32826 | ok | 1954 · 34/58/87 | 1954 · 29/35/35 | 133/10932 | 133/10932 | 24473/423 |
| return-to-bottom | 32826–32882 | ok | 1 · 26/26/26 | 20 · 26/29/29 | 133/10952 | 133/10952 | 185/470 |
| shared-action-log | 32882–32882 | ok | — | — | 133/10952 | 133/10952 | 185/470 |

### quinn/bbr capped missing-home seed 29

[CSV](results/recoverable/quinn-bbr-guarded.csv) · [Trace](results/recoverable/quinn-bbr-guarded.trace) · [End state](results/recoverable/quinn-bbr-guarded.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–160 | ok | — | — | 0/27 | 0/0 | 0/0 |
| live-before-pages | 160–170 | ok | 21 · 50/80/80 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–375 | ok | 68 · 32/108/108 | — | 1/116 | 0/0 | 37754/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–20912 | ok | 3362 · 5576/10006/10105 | — | 83/6686 | 0/0 | 555/0 |
| resume-partial-page | 20912–20912 | ok | — | — | 83/6686 | 0/0 | 555/0 |
| page-before-focus | 20912–20969 | ok | 256 · 494/851/857 | — | 83/6942 | 0/0 | 65536/0 |
| focus-B-existing-stream | 20969–21848 | ok | 8 · 839/851/851 | — | 87/7274 | 0/0 | 564/0 |
| focus-A-existing-stream | 21848–21902 | ok | 1 · 26/26/26 | — | 87/7292 | 0/0 | 751/0 |
| interrupt-retry | 21902–22054 | ok | 50 · 29/35/35 | — | 89/7342 | 0/0 | 611/0 |
| migration-page-started | 22054–22111 | ok | 18 · 27/30/30 | — | 89/7360 | 0/0 | 65536/0 |
| address-change | 22111–22111 | ok | — | — | 89/7360 | 0/0 | 65536/0 |
| second-device-window | 22111–22271 | ok | — | — | 89/7360 | 0/7397 | 65536/0 |
| second-device-prompt | 22271–22325 | ok | — | — | 89/7360 | 9/7397 | 65536/29389 |
| second-device-page | 22325–22355 | ok | — | — | 89/7360 | 14/7397 | 65536/29389 |
| second-device-first-live | 22355–22832 | ok | — | 32 · 590/638/638 | 89/7360 | 93/7429 | 65536/370 |
| independent-device-focus | 22832–22885 | ok | — | — | 89/7360 | 93/7618 | 65536/420 |
| migrated-page-finish | 22885–24809 | ok | 656 · 1613/2510/2528 | 623 · 29/35/35 | 101/8016 | 101/8260 | 27343/898 |
| home-demand-fence | 24809–24862 | ok | — | 18 · 26/29/29 | 101/8278 | 101/8278 | 7418/658 |
| home-full-coverage | 24862–29862 | home_needs_coverage | 1666 · 29/45/78 | 1666 · 29/35/35 | 121/9944 | 121/9944 | 65536/705 |
| return-to-bottom | 29862–29918 | ok | 1 · 26/26/26 | 20 · 26/29/29 | 121/9964 | 121/9964 | 65536/752 |
| shared-action-log | 29918–29918 | ok | — | — | 121/9964 | 121/9964 | 65536/752 |

### quiche/bbr2 capped lease-probe seed 29

[CSV](results/proof/quiche-bbr2-lease-probe.csv) · [Trace](results/proof/quiche-bbr2-lease-probe.trace) · [End state](results/proof/quiche-bbr2-lease-probe.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–162 | ok | — | — | 0/28 | 0/0 | 0/0 |
| live-before-pages | 162–170 | ok | 20 · 47/77/77 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–501 | ok | 110 · 43/86/88 | — | 1/158 | 0/0 | 33126/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–23168 | ok | 3358 · 7838/12464/12557 | — | 92/6682 | 0/0 | 912/0 |
| resume-partial-page | 23168–23168 | ok | — | — | 92/6682 | 0/0 | 912/0 |
| page-before-focus | 23168–23226 | ok | 256 · 2762/3119/3125 | — | 92/6938 | 0/0 | 65536/0 |
| focus-B-existing-stream | 23226–24110 | ok | 21 · 824/854/854 | — | 96/8028 | 0/0 | 658/0 |
| focus-A-existing-stream | 24110–24164 | ok | 1 · 26/26/26 | — | 96/8046 | 0/0 | 785/0 |
| interrupt-retry | 24164–24316 | ok | 50 · 29/35/35 | — | 98/8096 | 0/0 | 705/0 |
| migration-page-started | 24316–24374 | ok | 18 · 26/29/29 | — | 98/8114 | 0/0 | 65536/0 |
| address-change | 24374–24374 | ok | — | — | 98/8114 | 0/0 | 65536/0 |
| second-device-window | 24374–24536 | ok | — | — | 98/8114 | 1/8152 | 65536/0 |
| second-device-prompt | 24536–24589 | ok | — | — | 98/8114 | 9/8152 | 65536/16532 |
| second-device-page | 24589–24729 | ok | — | — | 98/8114 | 26/8152 | 65536/8724 |
| second-device-first-live | 24729–25149 | ok | — | 32 · 642/690/690 | 98/8114 | 102/8184 | 65536/444 |
| independent-device-focus | 25149–25203 | ok | — | — | 98/8114 | 102/8390 | 65536/494 |
| migrated-page-finish | 25203–43203 | migrated_page_needs_retry | — | 5982 · 29/35/35 | 98/8114 | 174/14392 | 65536/611 |
| home-demand-fence | 43203–43258 | ok | — | 18 · 26/29/29 | 98/8114 | 174/14410 | 65536/648 |
| home-full-coverage | 43258–50085 | ok | — | 2276 · 29/35/35 | 98/8114 | 202/16686 | 25942/470 |
| return-to-bottom | 50085–58085 | tail_needs_replay | — | 2666 · 29/35/35 | 98/8114 | 234/19352 | 0/470 |
| shared-action-log | 58085–65085 | action_log_needs_replay | — | 2334 · 29/35/35 | 98/8114 | 262/21686 | 0/470 |

### quiche/bbr2 capped missing-home seed 29

[CSV](results/recoverable/quiche-bbr2-guarded.csv) · [Trace](results/recoverable/quiche-bbr2-guarded.trace) · [End state](results/recoverable/quiche-bbr2-guarded.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–162 | ok | — | — | 0/28 | 0/0 | 0/0 |
| live-before-pages | 162–170 | ok | 20 · 47/77/77 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–501 | ok | 110 · 43/86/88 | — | 1/158 | 0/0 | 33126/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–21424 | ok | 3362 · 5874/10168/10267 | — | 84/6686 | 0/0 | 65536/0 |
| resume-partial-page | 21424–22144 | ok | 626 · 514/1382/1400 | — | 87/7312 | 0/0 | 11554/0 |
| page-before-focus | 22144–22202 | ok | 78 · 113/209/209 | — | 88/7390 | 0/0 | 65536/0 |
| focus-B-existing-stream | 22202–23378 | ok | 13 · 1130/1148/1148 | — | 93/7784 | 0/0 | 423/0 |
| focus-A-existing-stream | 23378–23432 | ok | 1 · 26/26/26 | — | 93/7802 | 0/0 | 1080/0 |
| interrupt-retry | 23432–23584 | ok | 50 · 29/35/35 | — | 95/7852 | 0/0 | 470/0 |
| migration-page-started | 23584–23642 | ok | 18 · 28/31/31 | — | 95/7870 | 0/0 | 65536/0 |
| address-change | 23642–23642 | ok | — | — | 95/7870 | 0/0 | 65536/0 |
| second-device-window | 23642–23804 | ok | — | — | 95/7870 | 1/7908 | 65536/0 |
| second-device-prompt | 23804–23857 | ok | — | — | 95/7870 | 9/7908 | 65536/16532 |
| second-device-page | 23857–23997 | ok | — | — | 95/7870 | 26/7908 | 65536/12857 |
| second-device-first-live | 23997–24398 | ok | — | 32 · 623/671/671 | 95/7870 | 99/7940 | 65536/444 |
| independent-device-focus | 24398–24451 | ok | — | — | 95/7870 | 99/8140 | 65536/531 |
| migrated-page-finish | 24451–42451 | migrated_page_needs_retry | — | 5981 · 29/35/35 | 95/7870 | 171/14140 | 65536/611 |
| migration-fresh-attachment | 42451–42613 | ok | — | 54 · 29/35/35 | 95/7870 | 172/14194 | 0/705 |
| migration-fresh-page | 42613–43005 | ok | — | 132 · 29/32/35 | 152/7870 | 173/14326 | 39066/601 |
| home-demand-fence | 43005–43058 | ok | — | 18 · 29/35/35 | 161/7870 | 174/14344 | 2609/658 |
| home-full-coverage | 43058–48058 | home_needs_coverage | 1666 · 29/1301/1349 | 1666 · 29/35/35 | 194/16010 | 194/16010 | 65499/658 |
| return-to-bottom | 48058–48116 | ok | 2 · 26/29/29 | 20 · 26/29/29 | 194/16030 | 194/16030 | 65536/705 |
| shared-action-log | 48116–48116 | ok | — | — | 194/16030 | 194/16030 | 65536/705 |

### quiche/cubic phone tail-probe seed 29

[CSV](results/tail/quiche-cubic-phone-29.csv) · [Trace](results/tail/quiche-cubic-phone-29.trace) · [End state](results/tail/quiche-cubic-phone-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–926 | ok | — | — | 0/156 | 0/0 | 2465/0 |
| live-before-pages | 926–949 | ok | 32 · 430/478/478 | — | 3/188 | 0/0 | 2653/0 |
| read-three | 949–8900 | reading_needs_coverage | 2676 · 305/710/788 | — | 34/2864 | 0/0 | 63022/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 38/3234 | 0/0 | 58889/0 |
| recover-wake-cut | 20000–29108 | ok | 3496 · 11357/12934/13008 | — | 115/6730 | 0/0 | 7999/0 |
| resume-partial-page | 29108–29108 | no_partial_page_to_resume | — | — | 115/6730 | 0/0 | 7999/0 |
| page-before-focus | 29108–29721 | ok | 576 · 8347/8903/8918 | — | 118/7306 | 0/0 | 12399/0 |
| focus-B-existing-stream | 29721–37721 | focus_window_needs_retry | — | — | 147/12252 | 0/0 | 1803/0 |
| focus-A-existing-stream | 37721–38236 | ok | 12 · 343/361/361 | — | 151/12636 | 0/0 | 1810/0 |
| interrupt-retry | 38236–38690 | ok | 108 · 279/374/377 | — | 152/12744 | 0/0 | 2475/0 |
| migration-page-started | 38690–39626 | ok | 404 · 339/595/607 | — | 158/13148 | 0/0 | 12990/0 |
| address-change | 39626–39626 | ok | — | — | 158/13148 | 0/0 | 12990/0 |
| second-device-window | 39626–39788 | ok | — | — | 158/13148 | 1/13236 | 29522/0 |
| second-device-prompt | 39788–39841 | ok | — | — | 158/13148 | 9/13236 | 41921/12399 |
| second-device-page | 39841–39947 | ok | — | — | 158/13148 | 26/13236 | 41921/12857 |
| second-device-first-live | 39947–40784 | ok | — | 32 · 1025/1073/1073 | 158/13148 | 165/13268 | 65536/370 |
| independent-device-focus | 40784–40837 | ok | — | — | 158/13148 | 165/13524 | 65536/847 |
| migrated-page-finish | 40837–58837 | migrated_page_needs_retry | — | 5981 · 29/35/35 | 158/13148 | 237/19602 | 65536/517 |
| migration-fresh-attachment | 58837–59763 | ok | — | 310 · 29/32/35 | 158/13148 | 240/19912 | 37/705 |
| migration-fresh-page | 59763–71027 | ok | 10472 · 10292/21425/21608 | 3754 · 29/35/35 | 285/23620 | 285/23666 | 1869/376 |
| home-demand-fence | 71027–71331 | ok | — | 102 · 29/35/35 | 286/23726 | 287/23768 | 518/423 |
| home-full-coverage | 71331–191331 | home_needs_coverage | 39944 · 299/799/1048 | 40000 · 29/35/35 | 766/63670 | 767/63768 | 65536/423 |
| return-to-bottom | 191331–191768 | ok | 21 · 254/284/284 | 146 · 29/32/35 | 768/63848 | 768/63914 | 65536/752 |
| shared-action-log | 191768–191768 | ok | — | — | 768/63848 | 768/63914 | 65536/752 |

### quiche/cubic phone tail-probe seed 181

[CSV](results/tail/quiche-cubic-phone-181.csv) · [Trace](results/tail/quiche-cubic-phone-181.trace) · [End state](results/tail/quiche-cubic-phone-181.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–926 | ok | — | — | 0/156 | 0/0 | 2465/0 |
| live-before-pages | 926–949 | ok | 32 · 430/478/478 | — | 3/188 | 0/0 | 2653/0 |
| read-three | 949–8900 | reading_needs_coverage | 2724 · 388/941/983 | — | 34/2912 | 0/0 | 38817/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 38/3248 | 0/0 | 24894/0 |
| recover-wake-cut | 20000–24227 | ok | 3430 · 8608/12666/12768 | — | 95/6678 | 0/0 | 851/0 |
| resume-partial-page | 24227–24227 | no_partial_page_to_resume | — | — | 95/6678 | 0/0 | 851/0 |
| page-before-focus | 24227–25542 | ok | 1280 · 2625/4158/4194 | — | 101/7958 | 0/0 | 8266/0 |
| focus-B-existing-stream | 25542–32365 | ok | 18 · 6643/6670/6670 | — | 128/10716 | 0/0 | 1186/0 |
| focus-A-existing-stream | 32365–33571 | ok | 32 · 538/586/586 | — | 133/11026 | 0/0 | 4876/0 |
| interrupt-retry | 33571–34195 | ok | 214 · 281/490/496 | — | 134/11240 | 0/0 | 6894/0 |
| migration-page-started | 34195–35448 | ok | 392 · 468/765/774 | — | 140/11632 | 0/0 | 11094/0 |
| address-change | 35448–35448 | ok | — | — | 140/11632 | 0/0 | 11094/0 |
| second-device-window | 35448–35610 | ok | — | — | 140/11632 | 0/11844 | 27626/0 |
| second-device-prompt | 35610–35663 | ok | — | — | 140/11632 | 9/11844 | 35892/12399 |
| second-device-page | 35663–35769 | ok | — | — | 140/11632 | 27/11844 | 35892/21123 |
| second-device-first-live | 35769–36494 | ok | — | 32 · 911/959/959 | 140/11632 | 147/11876 | 65536/444 |
| independent-device-focus | 36494–36547 | ok | — | — | 140/11632 | 148/12100 | 65536/854 |
| migrated-page-finish | 36547–54547 | migrated_page_needs_retry | — | 5981 · 29/35/35 | 140/11632 | 220/18172 | 65536/564 |
| migration-fresh-attachment | 54547–55473 | ok | — | 310 · 29/32/35 | 140/11632 | 223/18482 | 925/752 |
| migration-fresh-page | 55473–65083 | ok | 9918 · 10632/21202/21406 | 3202 · 29/35/35 | 261/21550 | 262/21684 | 10616/470 |
| home-demand-fence | 65083–65387 | ok | — | 102 · 29/32/35 | 262/21684 | 263/21786 | 851/470 |
| home-full-coverage | 65387–185387 | home_needs_coverage | 39999 · 306/1460/1894 | 40000 · 29/35/35 | 742/61744 | 743/61786 | 65536/470 |
| return-to-bottom | 185387–185958 | ok | 8 · 405/417/417 | 190 · 29/35/35 | 744/61854 | 745/61976 | 54839/658 |
| shared-action-log | 185958–185958 | ok | — | — | 744/61854 | 745/61976 | 54839/658 |

### quiche/cubic phone tail-probe seed 83

[CSV](results/tail/quiche-cubic-phone-83.csv) · [Trace](results/tail/quiche-cubic-phone-83.trace) · [End state](results/tail/quiche-cubic-phone-83.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–926 | ok | — | — | 0/156 | 0/0 | 2465/0 |
| live-before-pages | 926–949 | ok | 32 · 430/478/478 | — | 3/188 | 0/0 | 2653/0 |
| read-three | 949–8900 | reading_needs_coverage | 2538 · 467/953/990 | — | 33/2726 | 0/0 | 65536/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 38/3240 | 0/0 | 49560/0 |
| recover-wake-cut | 20000–23390 | ok | 4158 · 6499/12115/12232 | — | 91/7398 | 0/0 | 0/0 |
| resume-partial-page | 23390–23390 | no_partial_page_to_resume | — | — | 91/7398 | 0/0 | 0/0 |
| page-before-focus | 23390–23709 | ok | 160 · 1150/1375/1378 | — | 93/7558 | 0/0 | 12399/0 |
| focus-B-existing-stream | 23709–29134 | ok | 335 · 4771/5263/5272 | — | 115/9470 | 0/0 | 1059/0 |
| focus-A-existing-stream | 29134–29617 | ok | 28 · 286/328/328 | — | 117/9790 | 0/0 | 1613/0 |
| interrupt-retry | 29617–30023 | ok | 166 · 166/286/287 | — | 120/9956 | 0/0 | 3189/0 |
| migration-page-started | 30023–30618 | ok | 182 · 170/283/286 | — | 122/10138 | 0/0 | 9251/0 |
| address-change | 30618–30618 | ok | — | — | 122/10138 | 0/0 | 9251/0 |
| second-device-window | 30618–30780 | ok | — | — | 122/10138 | 0/10234 | 25783/0 |
| second-device-prompt | 30780–30833 | ok | — | — | 122/10138 | 9/10234 | 25783/12399 |
| second-device-page | 30833–30939 | ok | — | — | 122/10138 | 27/10234 | 25783/4591 |
| second-device-first-live | 30939–31550 | ok | — | 32 · 797/845/845 | 122/10138 | 128/10266 | 54517/481 |
| independent-device-focus | 31550–31603 | ok | — | — | 122/10138 | 128/10522 | 54517/541 |
| migrated-page-finish | 31603–49603 | migrated_page_needs_retry | 18 · 2674/2701/2701 | 5981 · 29/35/35 | 122/10156 | 200/16524 | 65536/611 |
| retry-on-existing-association | 49603–54131 | ok | — | 1510 · 29/35/35 | 122/10156 | 218/18034 | 14268/423 |
| home-demand-fence | 54131–54436 | ok | — | 102 · 29/32/35 | 122/10156 | 219/18136 | 0/470 |
| home-full-coverage | 54436–174436 | home_needs_coverage | — | 40000 · 29/35/35 | 122/10156 | 699/58136 | 65536/470 |
| return-to-bottom | 174436–182436 | tail_needs_replay | — | 2666 · 29/35/35 | 122/10156 | 731/60802 | 0/517 |
| tail-scoped-read | 182436–194436 | scoped_tail_needs_retry | — | 4000 · 29/35/35 | 778/14922 | 779/64802 | 3066/517 |
| tail-fresh-association | 194436–206436 | tail_attachment_needs_retry | — | 4000 · 29/35/35 | 825/35880 | 827/68802 | 3226/517 |
| shared-action-log | 206436–206436 | ok | — | — | 825/35880 | 827/68802 | 3226/517 |

### quiche/bbr2 phone tail-probe seed 29

[CSV](results/tail/quiche-bbr2-phone-29.csv) · [Trace](results/tail/quiche-bbr2-phone-29.trace) · [End state](results/tail/quiche-bbr2-phone-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–929 | ok | — | — | 0/156 | 0/0 | 2465/0 |
| live-before-pages | 929–955 | ok | 32 · 436/484/484 | — | 3/188 | 0/0 | 2700/0 |
| read-three | 955–2885 | ok | 672 · 286/602/620 | — | 10/860 | 0/0 | 24897/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 36/3040 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–24340 | ok | 3632 · 9058/12011/12119 | — | 96/6672 | 0/0 | 0/0 |
| resume-partial-page | 24340–28281 | ok | 2704 · 1277/4730/4811 | — | 112/9376 | 0/0 | 25019/0 |
| page-before-focus | 28281–28604 | ok | 102 · 154/157/160 | — | 113/9478 | 0/0 | 65536/0 |
| focus-B-existing-stream | 28604–31664 | ok | 29 · 2864/2906/2906 | — | 123/10264 | 0/0 | 74/0 |
| focus-A-existing-stream | 31664–32330 | ok | 11 · 497/512/512 | — | 128/10616 | 0/0 | 665/0 |
| interrupt-retry | 32330–32733 | ok | 216 · 215/479/485 | — | 130/10832 | 0/0 | 2632/0 |
| migration-page-started | 32733–33962 | ok | 432 · 345/535/547 | — | 136/11264 | 0/0 | 65536/0 |
| address-change | 33962–33962 | ok | — | — | 136/11264 | 0/0 | 65536/0 |
| second-device-window | 33962–34124 | ok | — | — | 136/11264 | 1/11348 | 65536/0 |
| second-device-prompt | 34124–34177 | ok | — | — | 136/11264 | 9/11348 | 65536/16532 |
| second-device-page | 34177–34317 | ok | — | — | 136/11264 | 26/11348 | 65536/16990 |
| second-device-first-live | 34317–34971 | ok | — | 32 · 876/924/924 | 136/11264 | 141/11380 | 65536/592 |
| independent-device-focus | 34971–35025 | ok | — | — | 136/11264 | 141/11636 | 65536/782 |
| migrated-page-finish | 35025–53025 | migrated_page_needs_retry | 2 · 2664/2667/2667 | 5982 · 29/35/35 | 136/11266 | 213/17666 | 65536/799 |
| retry-on-existing-association | 53025–57249 | ok | — | 1408 · 29/35/35 | 136/11266 | 230/19074 | 10727/564 |
| home-demand-fence | 57249–57572 | ok | — | 108 · 29/35/35 | 136/11266 | 232/19182 | 0/752 |
| home-full-coverage | 57572–95524 | ok | — | 12650 · 29/35/35 | 136/11266 | 383/31832 | 60260/752 |
| return-to-bottom | 95524–103524 | tail_needs_replay | — | 2666 · 29/35/35 | 136/11266 | 415/34498 | 0/799 |
| tail-scoped-read | 103524–115524 | scoped_tail_needs_retry | — | 4000 · 29/35/35 | 463/30432 | 463/38498 | 0/799 |
| tail-fresh-association | 115524–116451 | ok | 454 · 19678/20347/20359 | 310 · 29/35/35 | 465/32352 | 467/38808 | 2045/611 |
| shared-action-log | 116451–116451 | ok | — | — | 465/32352 | 467/38808 | 2045/611 |

### quinn/bbr capped tail-probe seed 29

[CSV](results/tail/quinn-bbr-capped-29.csv) · [Trace](results/tail/quinn-bbr-capped-29.trace) · [End state](results/tail/quinn-bbr-capped-29.state)

| Phase | From–to | Result | Phone live | Laptop live | Phone cut | Laptop cut | Bulk phone/laptop, B |
| --- | --- | --- | --- | --- | --- | --- | --- |
| open-window | 0–160 | ok | — | — | 0/27 | 0/0 | 0/0 |
| live-before-pages | 160–170 | ok | 21 · 50/80/80 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–375 | ok | 68 · 32/108/108 | — | 1/116 | 0/0 | 37754/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3324 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–20912 | ok | 3362 · 5576/10006/10105 | — | 83/6686 | 0/0 | 555/0 |
| resume-partial-page | 20912–20912 | ok | — | — | 83/6686 | 0/0 | 555/0 |
| page-before-focus | 20912–20969 | ok | 256 · 494/851/857 | — | 83/6942 | 0/0 | 65536/0 |
| focus-B-existing-stream | 20969–21848 | ok | 8 · 839/851/851 | — | 87/7274 | 0/0 | 564/0 |
| focus-A-existing-stream | 21848–21902 | ok | 1 · 26/26/26 | — | 87/7292 | 0/0 | 751/0 |
| interrupt-retry | 21902–22054 | ok | 50 · 29/35/35 | — | 89/7342 | 0/0 | 611/0 |
| migration-page-started | 22054–22111 | ok | 18 · 27/30/30 | — | 89/7360 | 0/0 | 65536/0 |
| address-change | 22111–22111 | ok | — | — | 89/7360 | 0/0 | 65536/0 |
| second-device-window | 22111–22271 | ok | — | — | 89/7360 | 0/7397 | 65536/0 |
| second-device-prompt | 22271–22325 | ok | — | — | 89/7360 | 9/7397 | 65536/29389 |
| second-device-page | 22325–22355 | ok | — | — | 89/7360 | 14/7397 | 65536/29389 |
| second-device-first-live | 22355–22832 | ok | — | 32 · 590/638/638 | 89/7360 | 93/7429 | 65536/370 |
| independent-device-focus | 22832–22885 | ok | — | — | 89/7360 | 93/7618 | 65536/420 |
| migrated-page-finish | 22885–24809 | ok | 656 · 1613/2510/2528 | 623 · 29/35/35 | 101/8016 | 101/8260 | 27343/898 |
| home-demand-fence | 24809–24862 | ok | — | 18 · 26/29/29 | 101/8278 | 101/8278 | 7418/658 |
| home-full-coverage | 24862–30727 | ok | 1952 · 36/59/78 | 1954 · 29/35/35 | 124/10230 | 124/10232 | 24584/423 |
| return-to-bottom | 30727–30782 | ok | 1 · 26/26/26 | 20 · 29/35/35 | 125/10252 | 125/10252 | 185/470 |
| shared-action-log | 30782–30782 | ok | — | — | 125/10252 | 125/10252 | 185/470 |

## Removed-guard receipts

| Stack | Guard removed | Failure |
| --- | --- | --- |
| quinn-cubic | log | 1: progress_cut_outside_source |
| quinn-cubic | live | Error: live_overlap_or_gap |
| quinn-cubic | action | 1: effect_or_original_outcome |
| quinn-cubic | attachment | Error: late_attachment_changed_view |
| quinn-cubic | page | Error: late_reset_page_changed_store |
| quinn-cubic | focus | Error: delayed_focus_reversed_latest_intent |
| quinn-cubic | window | Error: shared_device_window_exceeded: device=0 charged=69669 |
| quinn-cubic | device | Error: laptop_waited_on_phone |
| quinn-cubic | deadline | Error: unbounded_pending_step |
| quinn-cubic | projection | Error: staged_history_was_presented_as_fresh_live |
| quiche-cubic | log | 1: progress_cut_outside_source |
| quiche-cubic | live | Error: live_overlap_or_gap |
| quiche-cubic | action | 1: effect_or_original_outcome |
| quiche-cubic | attachment | Error: late_attachment_changed_view |
| quiche-cubic | page | Error: late_reset_page_changed_store |
| quiche-cubic | focus | Error: delayed_focus_reversed_latest_intent |
| quiche-cubic | window | Error: shared_device_window_exceeded: device=0 charged=69669 |
| quiche-cubic | device | Error: laptop_waited_on_phone |
| quiche-cubic | deadline | Error: unbounded_pending_step |
| quiche-cubic | projection | Error: staged_history_was_presented_as_fresh_live |
| quinn-bbr | window | Error: shared_device_window_exceeded: device=0 charged=69669 |
| quinn-bbr | deadline | Error: unbounded_pending_step |
| quiche-bbr2 | window | Error: shared_device_window_exceeded: device=0 charged=69669 |
| quiche-bbr2 | deadline | Error: unbounded_pending_step |
