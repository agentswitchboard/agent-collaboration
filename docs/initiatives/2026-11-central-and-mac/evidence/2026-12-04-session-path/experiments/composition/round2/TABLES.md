# Round 6 — raw-receipt views

OBSERVED — Times below are simulated milliseconds. Absent means the step was not reached. The migration result target is an OR: the existing migrated page, existing-association retry, or fresh-association retry can satisfy it. A later repair does not retroactively pass a scored target.

## Target counts

| Link | QUIC / controller | Round 3 archived | Round 6 copy, additions off | Round 6 composed |
|---|---|---:|---:|---:|
| capped | quinn / cubic | 3/3 | 3/3 | 3/3 |
| capped | quiche / cubic | 3/3 | 3/3 | 3/3 |
| capped | quinn / bbr | 3/3 | 3/3 | 3/3 |
| capped | quiche / bbr2 | 3/3 | 3/3 | 3/3 |
| phone | quinn / cubic | 1/3 | 1/3 | 1/3 |
| phone | quiche / cubic | 0/3 | 0/3 | 0/3 |
| phone | quinn / bbr | 3/3 | 3/3 | 3/3 |
| phone | quiche / bbr2 | 3/3 | 3/3 | 3/3 |
| worse | quinn / cubic | — | 0/3 | 0/3 |
| worse | quiche / cubic | — | 0/3 | 0/3 |
| worse | quinn / bbr | — | 0/3 | 0/3 |
| worse | quiche / bbr2 | — | 0/3 | 0/3 |

## First unmet target on every composed journey

| Cell | First unmet target | All unmet targets | End episode |
|---|---|---|---|
| [quinn-cubic-capped-full-29](results/main/quinn-cubic-capped-full-29.csv) | none | none | current 70 ms; dial none |
| [quinn-cubic-capped-full-83](results/main/quinn-cubic-capped-full-83.csv) | none | none | current 70 ms; dial none |
| [quinn-cubic-capped-full-181](results/main/quinn-cubic-capped-full-181.csv) | none | none | current 70 ms; dial none |
| [quiche-cubic-capped-full-29](results/main/quiche-cubic-capped-full-29.csv) | none | none | current 68 ms; dial none |
| [quiche-cubic-capped-full-83](results/main/quiche-cubic-capped-full-83.csv) | none | none | current 68 ms; dial none |
| [quiche-cubic-capped-full-181](results/main/quiche-cubic-capped-full-181.csv) | none | none | current 68 ms; dial none |
| [quinn-bbr-capped-full-29](results/main/quinn-bbr-capped-full-29.csv) | none | none | current 73 ms; dial none |
| [quinn-bbr-capped-full-83](results/main/quinn-bbr-capped-full-83.csv) | none | none | current 73 ms; dial none |
| [quinn-bbr-capped-full-181](results/main/quinn-bbr-capped-full-181.csv) | none | none | current 73 ms; dial none |
| [quiche-bbr2-capped-full-29](results/main/quiche-bbr2-capped-full-29.csv) | none | none | current 67 ms; dial none |
| [quiche-bbr2-capped-full-83](results/main/quiche-bbr2-capped-full-83.csv) | none | none | current 67 ms; dial none |
| [quiche-bbr2-capped-full-181](results/main/quiche-bbr2-capped-full-181.csv) | none | none | current 67 ms; dial none |
| [quinn-cubic-phone-full-29](results/main/quinn-cubic-phone-full-29.csv) | resume-partial-page: page_prefix_needs_retry | resume-partial-page, page-before-focus, focus-B-existing-stream | current 322 ms; dial none |
| [quinn-cubic-phone-full-83](results/main/quinn-cubic-phone-full-83.csv) | resume-partial-page: page_prefix_needs_retry | resume-partial-page, page-before-focus, focus-B-existing-stream, home-full-coverage | current 332 ms; dial none |
| [quinn-cubic-phone-full-181](results/main/quinn-cubic-phone-full-181.csv) | none | none | current 324 ms; dial none |
| [quiche-cubic-phone-full-29](results/main/quiche-cubic-phone-full-29.csv) | read-three: reading_needs_coverage | read-three, resume-partial-page, focus-B-existing-stream, home-full-coverage | current 328 ms; dial none |
| [quiche-cubic-phone-full-83](results/main/quiche-cubic-phone-full-83.csv) | read-three: reading_needs_coverage | read-three, resume-partial-page, home-full-coverage | current 439 ms; dial none |
| [quiche-cubic-phone-full-181](results/main/quiche-cubic-phone-full-181.csv) | read-three: reading_needs_coverage | read-three, resume-partial-page, focus-B-existing-stream, home-full-coverage | current 483 ms; dial none |
| [quinn-bbr-phone-full-29](results/main/quinn-bbr-phone-full-29.csv) | none | none | current 330 ms; dial none |
| [quinn-bbr-phone-full-83](results/main/quinn-bbr-phone-full-83.csv) | none | none | current 335 ms; dial none |
| [quinn-bbr-phone-full-181](results/main/quinn-bbr-phone-full-181.csv) | none | none | current 322 ms; dial none |
| [quiche-bbr2-phone-full-29](results/main/quiche-bbr2-phone-full-29.csv) | none | none | current 329 ms; dial none |
| [quiche-bbr2-phone-full-83](results/main/quiche-bbr2-phone-full-83.csv) | none | none | current 337 ms; dial none |
| [quiche-bbr2-phone-full-181](results/main/quiche-bbr2-phone-full-181.csv) | none | none | current 3016 ms; dial none |
| [quinn-cubic-worse-full-29](results/main/quinn-cubic-worse-full-29.csv) | open-window: window_needs_retry | open-window, live-before-pages, read-three, resume-partial-page, home-full-coverage | current 1939 ms; dial none |
| [quinn-cubic-worse-full-83](results/main/quinn-cubic-worse-full-83.csv) | read-three: reading_needs_coverage | read-three, resume-partial-page, focus-B-existing-stream, home-full-coverage | current 678 ms; dial none |
| [quinn-cubic-worse-full-181](results/main/quinn-cubic-worse-full-181.csv) | read-three: reading_needs_coverage | read-three, resume-partial-page, focus-B-existing-stream, focus-A-existing-stream, interrupt-retry, migration-page-started, address-change, migrated-page-result, home-full-coverage | current 917 ms; dial none |
| [quiche-cubic-worse-full-29](results/main/quiche-cubic-worse-full-29.csv) | open-window: window_needs_retry | open-window, live-before-pages, read-three, resume-partial-page, focus-B-existing-stream, focus-A-existing-stream, migration-page-started, address-change, migrated-page-result, home-full-coverage | current 1503 ms; dial none |
| [quiche-cubic-worse-full-83](results/main/quiche-cubic-worse-full-83.csv) | open-window: window_needs_retry | open-window, live-before-pages, read-three, resume-partial-page, focus-B-existing-stream, home-full-coverage, return-to-bottom | stale_end_recovery_deadline 12000 ms; dial 4000 |
| [quiche-cubic-worse-full-181](results/main/quiche-cubic-worse-full-181.csv) | read-three: reading_needs_coverage | read-three, resume-partial-page, focus-B-existing-stream, home-full-coverage, return-to-bottom | current 11546 ms; dial 4000 |
| [quinn-bbr-worse-full-29](results/main/quinn-bbr-worse-full-29.csv) | open-window: window_needs_retry | open-window, live-before-pages, read-three, resume-partial-page | current 516 ms; dial none |
| [quinn-bbr-worse-full-83](results/main/quinn-bbr-worse-full-83.csv) | focus-B-existing-stream: focus_window_needs_retry | focus-B-existing-stream, home-full-coverage, return-to-bottom | current 9201 ms; dial 4584 |
| [quinn-bbr-worse-full-181](results/main/quinn-bbr-worse-full-181.csv) | focus-B-existing-stream: focus_window_needs_retry | focus-B-existing-stream | current 986 ms; dial none |
| [quiche-bbr2-worse-full-29](results/main/quiche-bbr2-worse-full-29.csv) | open-window: window_needs_retry | open-window, live-before-pages, read-three, resume-partial-page, focus-B-existing-stream, home-full-coverage, return-to-bottom | current 8117 ms; dial 8000 |
| [quiche-bbr2-worse-full-83](results/main/quiche-bbr2-worse-full-83.csv) | read-three: reading_needs_coverage | read-three, resume-partial-page, focus-B-existing-stream, home-full-coverage | current 5160 ms; dial none |
| [quiche-bbr2-worse-full-181](results/main/quiche-bbr2-worse-full-181.csv) | read-three: reading_needs_coverage | read-three, resume-partial-page, focus-B-existing-stream, migrated-page-result, home-full-coverage | current 1064 ms; dial none |

## Prior five failures: target by target

For each case, a cell shows outcome and time spent in that step (not absolute time). The OR row reports the winning migration attempt, or all failed attempts if none passed.

### quinn-cubic-phone-29

[Round 3 CSV](../round3/results/main/quinn-cubic-phone-race-retry-29.csv) · [Round 6 CSV](results/main/quinn-cubic-phone-full-29.csv) · [Round 6 trace](results/main/quinn-cubic-phone-full-29.trace)

| Step | Round 3 | Round 6 |
|---|---|---|
| open-window | ok · 915 ms | ok · 915 ms |
| live-before-pages | ok · 23 ms | ok · 23 ms |
| read-three | ok · 4119 ms | ok · 4119 ms |
| ten-second-outage | ok · 10000 ms | ok · 10000 ms |
| recover-wake-cut | ok · 5603 ms | ok · 5603 ms |
| resume-partial-page | page_prefix_needs_retry · 22000 ms | page_prefix_needs_retry · 22000 ms |
| page-before-focus | page_start_needs_retry · 3000 ms | page_start_needs_retry · 3000 ms |
| focus-B-existing-stream | focus_window_needs_retry · 8000 ms | focus_window_needs_retry · 8000 ms |
| focus-A-existing-stream | ok · 3252 ms | ok · 3252 ms |
| interrupt-retry | ok · 592 ms | ok · 592 ms |
| migration-page-started | ok · 2877 ms | ok · 2877 ms |
| address-change | ok · 0 ms | ok · 0 ms |
| second-device-window | ok · 160 ms | ok · 160 ms |
| second-device-prompt | ok · 54 ms | ok · 54 ms |
| second-device-page | ok · 73 ms | ok · 73 ms |
| second-device-first-live | ok · 1495 ms | ok · 1495 ms |
| independent-device-focus | ok · 53 ms | ok · 53 ms |
| migrated-page-result | migrated-page-finish: migrated_page_needs_retry · 18000 ms; retry-on-existing-association: replacement_page_needs_retry · 18000 ms; migration-fresh-page: ok · 1075 ms | migrated-page-finish: migrated_page_needs_retry · 18000 ms; retry-on-existing-association: replacement_page_needs_retry · 18000 ms; migration-fresh-page: ok · 1075 ms |
| home-demand-fence | ok · 403 ms | ok · 403 ms |
| home-full-coverage | ok · 72351 ms | ok · 72351 ms |
| return-to-bottom | ok · 576 ms | ok · 322 ms |
| shared-action-log | ok · 0 ms | ok · 0 ms |

End episode: current at 322 ms.

### quinn-cubic-phone-83

[Round 3 CSV](../round3/results/main/quinn-cubic-phone-race-retry-83.csv) · [Round 6 CSV](results/main/quinn-cubic-phone-full-83.csv) · [Round 6 trace](results/main/quinn-cubic-phone-full-83.trace)

| Step | Round 3 | Round 6 |
|---|---|---|
| open-window | ok · 915 ms | ok · 915 ms |
| live-before-pages | ok · 23 ms | ok · 23 ms |
| read-three | ok · 4577 ms | ok · 4577 ms |
| ten-second-outage | ok · 10000 ms | ok · 10000 ms |
| recover-wake-cut | ok · 4547 ms | ok · 4547 ms |
| resume-partial-page | page_prefix_needs_retry · 22000 ms | page_prefix_needs_retry · 22000 ms |
| page-before-focus | page_start_needs_retry · 3000 ms | page_start_needs_retry · 3000 ms |
| focus-B-existing-stream | focus_window_needs_retry · 8000 ms | focus_window_needs_retry · 8000 ms |
| focus-A-existing-stream | ok · 2240 ms | ok · 2240 ms |
| interrupt-retry | ok · 1120 ms | ok · 1120 ms |
| migration-page-started | ok · 1377 ms | ok · 1377 ms |
| address-change | ok · 0 ms | ok · 0 ms |
| second-device-window | ok · 160 ms | ok · 160 ms |
| second-device-prompt | ok · 54 ms | ok · 54 ms |
| second-device-page | ok · 72 ms | ok · 72 ms |
| second-device-first-live | ok · 1416 ms | ok · 1416 ms |
| independent-device-focus | ok · 53 ms | ok · 53 ms |
| migrated-page-result | migrated-page-finish: migrated_page_needs_retry · 18000 ms; retry-on-existing-association: replacement_page_needs_retry · 18000 ms; migration-fresh-page: ok · 3183 ms | migrated-page-finish: migrated_page_needs_retry · 18000 ms; retry-on-existing-association: replacement_page_needs_retry · 18000 ms; migration-fresh-page: ok · 3183 ms |
| home-demand-fence | ok · 304 ms | ok · 304 ms |
| home-full-coverage | home_needs_coverage · 120000 ms | home_needs_coverage · 120000 ms |
| return-to-bottom | ok · 315 ms | ok · 332 ms |
| shared-action-log | ok · 0 ms | ok · 0 ms |

End episode: current at 332 ms.

### quiche-cubic-phone-29

[Round 3 CSV](../round3/results/main/quiche-cubic-phone-race-retry-29.csv) · [Round 6 CSV](results/main/quiche-cubic-phone-full-29.csv) · [Round 6 trace](results/main/quiche-cubic-phone-full-29.trace)

| Step | Round 3 | Round 6 |
|---|---|---|
| open-window | ok · 926 ms | ok · 926 ms |
| live-before-pages | ok · 23 ms | ok · 23 ms |
| read-three | reading_needs_coverage · 7951 ms | reading_needs_coverage · 7951 ms |
| ten-second-outage | ok · 10000 ms | ok · 10000 ms |
| recover-wake-cut | ok · 3885 ms | ok · 8178 ms |
| resume-partial-page | no_partial_page_to_resume · 0 ms | no_partial_page_to_resume · 0 ms |
| page-before-focus | ok · 912 ms | ok · 1235 ms |
| focus-B-existing-stream | ok · 5508 ms | focus_window_needs_retry · 8000 ms |
| focus-A-existing-stream | ok · 1016 ms | ok · 890 ms |
| interrupt-retry | ok · 402 ms | ok · 548 ms |
| migration-page-started | ok · 345 ms | ok · 996 ms |
| address-change | ok · 0 ms | ok · 0 ms |
| second-device-window | ok · 162 ms | ok · 162 ms |
| second-device-prompt | ok · 53 ms | ok · 53 ms |
| second-device-page | ok · 104 ms | ok · 106 ms |
| second-device-first-live | ok · 651 ms | ok · 838 ms |
| independent-device-focus | ok · 53 ms | ok · 53 ms |
| migrated-page-result | migrated-page-finish: migrated_page_needs_retry · 18000 ms; retry-on-existing-association: ok · 2444 ms | migrated-page-finish: migrated_page_needs_retry · 18000 ms; migration-fresh-page: ok · 3400 ms |
| home-demand-fence | ok · 322 ms | ok · 304 ms |
| home-full-coverage | ok · 32005 ms | home_needs_coverage · 120000 ms |
| return-to-bottom | tail_needs_replay · 8000 ms | ok · 328 ms |
| shared-action-log | action_log_needs_replay · 7000 ms | ok · 0 ms |

End episode: current at 328 ms.

### quiche-cubic-phone-83

[Round 3 CSV](../round3/results/main/quiche-cubic-phone-race-retry-83.csv) · [Round 6 CSV](results/main/quiche-cubic-phone-full-83.csv) · [Round 6 trace](results/main/quiche-cubic-phone-full-83.trace)

| Step | Round 3 | Round 6 |
|---|---|---|
| open-window | ok · 926 ms | ok · 926 ms |
| live-before-pages | ok · 23 ms | ok · 23 ms |
| read-three | reading_needs_coverage · 7951 ms | reading_needs_coverage · 7951 ms |
| ten-second-outage | ok · 10000 ms | ok · 10000 ms |
| recover-wake-cut | ok · 6487 ms | ok · 3619 ms |
| resume-partial-page | no_partial_page_to_resume · 0 ms | no_partial_page_to_resume · 0 ms |
| page-before-focus | ok · 1240 ms | ok · 319 ms |
| focus-B-existing-stream | focus_window_needs_retry · 8000 ms | ok · 7983 ms |
| focus-A-existing-stream | ok · 556 ms | ok · 823 ms |
| interrupt-retry | ok · 611 ms | ok · 603 ms |
| migration-page-started | ok · 1519 ms | ok · 924 ms |
| address-change | ok · 0 ms | ok · 0 ms |
| second-device-window | ok · 162 ms | ok · 162 ms |
| second-device-prompt | ok · 53 ms | ok · 53 ms |
| second-device-page | ok · 106 ms | ok · 106 ms |
| second-device-first-live | ok · 808 ms | ok · 702 ms |
| independent-device-focus | ok · 53 ms | ok · 53 ms |
| migrated-page-result | migrated-page-finish: migrated_page_needs_retry · 18000 ms; migration-fresh-page: ok · 10740 ms | migrated-page-finish: migrated_page_needs_retry · 18000 ms; migration-fresh-page: ok · 12281 ms |
| home-demand-fence | ok · 692 ms | ok · 304 ms |
| home-full-coverage | home_needs_coverage · 120000 ms | home_needs_coverage · 120000 ms |
| return-to-bottom | ok · 392 ms | ok · 439 ms |
| shared-action-log | ok · 0 ms | ok · 0 ms |

End episode: current at 439 ms.

### quiche-cubic-phone-181

[Round 3 CSV](../round3/results/main/quiche-cubic-phone-race-retry-181.csv) · [Round 6 CSV](results/main/quiche-cubic-phone-full-181.csv) · [Round 6 trace](results/main/quiche-cubic-phone-full-181.trace)

| Step | Round 3 | Round 6 |
|---|---|---|
| open-window | ok · 926 ms | ok · 926 ms |
| live-before-pages | ok · 23 ms | ok · 23 ms |
| read-three | reading_needs_coverage · 7951 ms | reading_needs_coverage · 7951 ms |
| ten-second-outage | ok · 10000 ms | ok · 10000 ms |
| recover-wake-cut | ok · 3451 ms | ok · 5737 ms |
| resume-partial-page | no_partial_page_to_resume · 0 ms | no_partial_page_to_resume · 0 ms |
| page-before-focus | ok · 947 ms | ok · 1174 ms |
| focus-B-existing-stream | focus_window_needs_retry · 8000 ms | focus_window_needs_retry · 8000 ms |
| focus-A-existing-stream | ok · 499 ms | ok · 794 ms |
| interrupt-retry | ok · 1148 ms | ok · 726 ms |
| migration-page-started | ok · 923 ms | ok · 1455 ms |
| address-change | ok · 0 ms | ok · 0 ms |
| second-device-window | ok · 162 ms | ok · 162 ms |
| second-device-prompt | ok · 53 ms | ok · 53 ms |
| second-device-page | ok · 106 ms | ok · 106 ms |
| second-device-first-live | ok · 713 ms | ok · 789 ms |
| independent-device-focus | ok · 53 ms | ok · 53 ms |
| migrated-page-result | migrated-page-finish: migrated_page_needs_retry · 18000 ms; retry-on-existing-association: ok · 8387 ms | migrated-page-finish: migrated_page_needs_retry · 18000 ms; migration-fresh-page: ok · 10671 ms |
| home-demand-fence | ok · 311 ms | ok · 304 ms |
| home-full-coverage | home_needs_coverage · 120000 ms | home_needs_coverage · 120000 ms |
| return-to-bottom | tail_needs_replay · 8000 ms | ok · 483 ms |
| shared-action-log | action_log_needs_replay · 7000 ms | ok · 0 ms |

End episode: current at 483 ms.

## One addition removed at a time

OBSERVED — Regressions/improvements compare the exact seed, stack and link under the original all-target predicate. A pre-End difference cannot follow from an End-only change. Round 6 raw errors are kept outside the denominator for scored runs; all 36 runs were attempted per arm.

| Removed | Capped, phone, worse (pass/scored) | Full pass → fail | Full fail → pass | End episodes | Harness errors |
|---|---|---|---|---|---|
| no-incident | 12/12, 7/12, 0/12 | none | none | current 35, stale_migration_slot_already_used 1 | none |
| no-anchor | 12/12, 6/12, 0/12 | quiche-bbr2-phone-no-anchor-29: return-to-bottom | none | current 29, stale_end_recovery_deadline 7 | none |
| no-reserve | 12/12, 7/12, 0/12 | none | none | current 36 | none |
| no-early | 12/12, 7/11, 0/12 | none | none |  | [quiche-cubic-phone-no-early-181](results/main/quiche-cubic-phone-no-early-181.err) |

## Every phase, every composed journey

OBSERVED — **Live: count · p50/p99/worst in ms**. Log/text are two separate cuts for the same session. These are actual scheduled phases; use the first-unmet table for the migration OR.

### quinn-cubic-capped-full-29

[CSV](results/main/quinn-cubic-capped-full-29.csv) · [Trace](results/main/quinn-cubic-capped-full-29.trace) · [State](results/main/quinn-cubic-capped-full-29.state) · [Receipt](results/main/quinn-cubic-capped-full-29.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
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
| return-to-bottom | 31126–31196 | ok | 6 · 32/41/41 | 24 · 26/29/29 | 126/10390 | 126/10390 | 259/564 |
| shared-action-log | 31196–31196 | ok | — | — | 126/10390 | 126/10390 | 259/564 |

### quinn-cubic-capped-full-83

[CSV](results/main/quinn-cubic-capped-full-83.csv) · [Trace](results/main/quinn-cubic-capped-full-83.trace) · [State](results/main/quinn-cubic-capped-full-83.state) · [Receipt](results/main/quinn-cubic-capped-full-83.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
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
| return-to-bottom | 31126–31196 | ok | 6 · 32/41/41 | 24 · 26/29/29 | 126/10390 | 126/10390 | 259/564 |
| shared-action-log | 31196–31196 | ok | — | — | 126/10390 | 126/10390 | 259/564 |

### quinn-cubic-capped-full-181

[CSV](results/main/quinn-cubic-capped-full-181.csv) · [Trace](results/main/quinn-cubic-capped-full-181.trace) · [State](results/main/quinn-cubic-capped-full-181.state) · [Receipt](results/main/quinn-cubic-capped-full-181.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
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
| return-to-bottom | 31126–31196 | ok | 6 · 32/41/41 | 24 · 26/29/29 | 126/10390 | 126/10390 | 259/564 |
| shared-action-log | 31196–31196 | ok | — | — | 126/10390 | 126/10390 | 259/564 |

### quiche-cubic-capped-full-29

[CSV](results/main/quiche-cubic-capped-full-29.csv) · [Trace](results/main/quiche-cubic-capped-full-29.trace) · [State](results/main/quiche-cubic-capped-full-29.state) · [Receipt](results/main/quiche-cubic-capped-full-29.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–162 | ok | — | — | 0/28 | 0/0 | 0/0 |
| live-before-pages | 162–170 | ok | 20 · 47/77/77 | — | 0/48 | 0/0 | 0/0 |
| read-three | 170–398 | ok | 76 · 32/45/45 | — | 1/124 | 0/0 | 41392/0 |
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
| return-to-bottom | 47676–47744 | ok | 5 · 32/38/38 | 24 · 26/29/29 | 192/15906 | 192/15906 | 259/564 |
| shared-action-log | 47744–47744 | ok | — | — | 192/15906 | 192/15906 | 259/564 |

### quiche-cubic-capped-full-83

[CSV](results/main/quiche-cubic-capped-full-83.csv) · [Trace](results/main/quiche-cubic-capped-full-83.trace) · [State](results/main/quiche-cubic-capped-full-83.state) · [Receipt](results/main/quiche-cubic-capped-full-83.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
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
| return-to-bottom | 47676–47744 | ok | 5 · 32/38/38 | 24 · 26/29/29 | 192/15906 | 192/15906 | 259/564 |
| shared-action-log | 47744–47744 | ok | — | — | 192/15906 | 192/15906 | 259/564 |

### quiche-cubic-capped-full-181

[CSV](results/main/quiche-cubic-capped-full-181.csv) · [Trace](results/main/quiche-cubic-capped-full-181.trace) · [State](results/main/quiche-cubic-capped-full-181.state) · [Receipt](results/main/quiche-cubic-capped-full-181.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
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
| return-to-bottom | 47676–47744 | ok | 5 · 32/38/38 | 24 · 26/29/29 | 192/15906 | 192/15906 | 259/564 |
| shared-action-log | 47744–47744 | ok | — | — | 192/15906 | 192/15906 | 259/564 |

### quinn-bbr-capped-full-29

[CSV](results/main/quinn-bbr-capped-full-29.csv) · [Trace](results/main/quinn-bbr-capped-full-29.trace) · [State](results/main/quinn-bbr-capped-full-29.state) · [Receipt](results/main/quinn-bbr-capped-full-29.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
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
| return-to-bottom | 30727–30800 | ok | 7 · 35/44/44 | 26 · 29/35/35 | 125/10258 | 125/10258 | 296/611 |
| shared-action-log | 30800–30800 | ok | — | — | 125/10258 | 125/10258 | 296/611 |

### quinn-bbr-capped-full-83

[CSV](results/main/quinn-bbr-capped-full-83.csv) · [Trace](results/main/quinn-bbr-capped-full-83.trace) · [State](results/main/quinn-bbr-capped-full-83.state) · [Receipt](results/main/quinn-bbr-capped-full-83.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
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
| return-to-bottom | 30727–30800 | ok | 7 · 35/44/44 | 26 · 29/35/35 | 125/10258 | 125/10258 | 296/611 |
| shared-action-log | 30800–30800 | ok | — | — | 125/10258 | 125/10258 | 296/611 |

### quinn-bbr-capped-full-181

[CSV](results/main/quinn-bbr-capped-full-181.csv) · [Trace](results/main/quinn-bbr-capped-full-181.trace) · [State](results/main/quinn-bbr-capped-full-181.state) · [Receipt](results/main/quinn-bbr-capped-full-181.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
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
| return-to-bottom | 30727–30800 | ok | 7 · 35/44/44 | 26 · 29/35/35 | 125/10258 | 125/10258 | 296/611 |
| shared-action-log | 30800–30800 | ok | — | — | 125/10258 | 125/10258 | 296/611 |

### quiche-bbr2-capped-full-29

[CSV](results/main/quiche-bbr2-capped-full-29.csv) · [Trace](results/main/quiche-bbr2-capped-full-29.trace) · [State](results/main/quiche-bbr2-capped-full-29.state) · [Receipt](results/main/quiche-bbr2-capped-full-29.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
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
| return-to-bottom | 48877–48944 | ok | 5 · 32/38/38 | 24 · 26/29/29 | 197/16306 | 197/16306 | 259/564 |
| shared-action-log | 48944–48944 | ok | — | — | 197/16306 | 197/16306 | 259/564 |

### quiche-bbr2-capped-full-83

[CSV](results/main/quiche-bbr2-capped-full-83.csv) · [Trace](results/main/quiche-bbr2-capped-full-83.trace) · [State](results/main/quiche-bbr2-capped-full-83.state) · [Receipt](results/main/quiche-bbr2-capped-full-83.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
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
| return-to-bottom | 48877–48944 | ok | 5 · 32/38/38 | 24 · 26/29/29 | 197/16306 | 197/16306 | 259/564 |
| shared-action-log | 48944–48944 | ok | — | — | 197/16306 | 197/16306 | 259/564 |

### quiche-bbr2-capped-full-181

[CSV](results/main/quiche-bbr2-capped-full-181.csv) · [Trace](results/main/quiche-bbr2-capped-full-181.trace) · [State](results/main/quiche-bbr2-capped-full-181.state) · [Receipt](results/main/quiche-bbr2-capped-full-181.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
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
| return-to-bottom | 48877–48944 | ok | 5 · 32/38/38 | 24 · 26/29/29 | 197/16306 | 197/16306 | 259/564 |
| shared-action-log | 48944–48944 | ok | — | — | 197/16306 | 197/16306 | 259/564 |

### quinn-cubic-phone-full-29

[CSV](results/main/quinn-cubic-phone-full-29.csv) · [Trace](results/main/quinn-cubic-phone-full-29.trace) · [State](results/main/quinn-cubic-phone-full-29.state) · [Receipt](results/main/quinn-cubic-phone-full-29.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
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
| return-to-bottom | 177903–178225 | ok | 7 · 160/169/169 | 106 · 29/32/35 | 714/59358 | 714/59398 | 1073/799 |
| shared-action-log | 178225–178225 | ok | — | — | 714/59358 | 714/59398 | 1073/799 |

### quinn-cubic-phone-full-83

[CSV](results/main/quinn-cubic-phone-full-83.csv) · [Trace](results/main/quinn-cubic-phone-full-83.trace) · [State](results/main/quinn-cubic-phone-full-83.state) · [Receipt](results/main/quinn-cubic-phone-full-83.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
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
| return-to-bottom | 224441–224773 | ok | 10 · 163/178/178 | 110 · 29/32/35 | 900/74874 | 900/74914 | 52905/799 |
| shared-action-log | 224773–224773 | ok | — | — | 900/74874 | 900/74914 | 52905/799 |

### quinn-cubic-phone-full-181

[CSV](results/main/quinn-cubic-phone-full-181.csv) · [Trace](results/main/quinn-cubic-phone-full-181.trace) · [State](results/main/quinn-cubic-phone-full-181.state) · [Receipt](results/main/quinn-cubic-phone-full-181.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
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
| return-to-bottom | 169297–169621 | ok | 7 · 160/169/169 | 108 · 29/32/35 | 679/56490 | 680/56530 | 1073/752 |
| shared-action-log | 169621–169621 | ok | — | — | 679/56490 | 680/56530 | 1073/752 |

### quiche-cubic-phone-full-29

[CSV](results/main/quiche-cubic-phone-full-29.csv) · [Trace](results/main/quiche-cubic-phone-full-29.trace) · [State](results/main/quiche-cubic-phone-full-29.state) · [Receipt](results/main/quiche-cubic-phone-full-29.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–926 | ok | — | — | 0/156 | 0/0 | 2465/0 |
| live-before-pages | 926–949 | ok | 32 · 430/478/478 | — | 3/188 | 0/0 | 2653/0 |
| read-three | 949–8900 | reading_needs_coverage | 2638 · 375/778/838 | — | 33/2826 | 0/0 | 63022/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 37/3132 | 0/0 | 51406/0 |
| recover-wake-cut | 20000–28178 | ok | 3536 · 10899/13081/13138 | — | 112/6668 | 0/0 | 444/0 |
| resume-partial-page | 28178–28178 | no_partial_page_to_resume | — | — | 112/6668 | 0/0 | 444/0 |
| page-before-focus | 28178–29413 | ok | 832 · 7497/8175/8199 | — | 117/7500 | 0/0 | 24983/0 |
| focus-B-existing-stream | 29413–37413 | focus_window_needs_retry | — | — | 147/12218 | 0/0 | 2915/0 |
| focus-A-existing-stream | 37413–38303 | ok | 70 · 533/638/638 | — | 151/12624 | 0/0 | 1469/0 |
| interrupt-retry | 38303–38851 | ok | 198 · 432/726/729 | — | 154/12822 | 0/0 | 2044/0 |
| migration-page-started | 38851–39847 | ok | 408 · 297/536/548 | — | 159/13230 | 0/0 | 25783/0 |
| address-change | 39847–39847 | ok | — | — | 159/13230 | 0/0 | 25783/0 |
| second-device-window | 39847–40009 | ok | — | — | 159/13230 | 0/13310 | 42315/0 |
| second-device-prompt | 40009–40062 | ok | — | — | 159/13230 | 9/13310 | 58847/12399 |
| second-device-page | 40062–40168 | ok | — | — | 159/13230 | 26/13310 | 58847/21123 |
| second-device-first-live | 40168–41006 | ok | — | 32 · 1025/1073/1073 | 159/13230 | 165/13342 | 65536/518 |
| independent-device-focus | 41006–41059 | ok | — | — | 159/13230 | 166/13566 | 65536/1118 |
| migrated-page-finish | 41059–59059 | migrated_page_needs_retry | — | 5981 · 29/35/35 | 159/13230 | 238/19676 | 65536/658 |
| migration-fresh-attachment | 59059–61579 | ok | — | 840 · 29/35/35 | 159/13230 | 248/20516 | 37/423 |
| migration-fresh-page | 61579–64979 | ok | 3550 · 18600/22923/23010 | 1134 · 29/35/35 | 258/16780 | 261/21650 | 18401/423 |
| home-demand-fence | 64979–65283 | ok | — | 102 · 29/35/35 | 261/18060 | 263/21752 | 0/470 |
| home-full-coverage | 65283–185283 | home_needs_coverage | 39978 · 304/1009/1857 | 40000 · 29/35/35 | 742/61688 | 743/61752 | 65536/470 |
| return-to-bottom | 185283–185611 | ok | 9 · 163/175/175 | 108 · 29/32/35 | 743/61820 | 744/61860 | 62106/705 |
| shared-action-log | 185611–185611 | ok | — | — | 743/61820 | 744/61860 | 62106/705 |

### quiche-cubic-phone-full-83

[CSV](results/main/quiche-cubic-phone-full-83.csv) · [Trace](results/main/quiche-cubic-phone-full-83.trace) · [State](results/main/quiche-cubic-phone-full-83.state) · [Receipt](results/main/quiche-cubic-phone-full-83.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–926 | ok | — | — | 0/156 | 0/0 | 2465/0 |
| live-before-pages | 926–949 | ok | 32 · 430/478/478 | — | 3/188 | 0/0 | 2653/0 |
| read-three | 949–8900 | reading_needs_coverage | 2604 · 359/708/762 | — | 33/2792 | 0/0 | 53693/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 38/3194 | 0/0 | 41117/0 |
| recover-wake-cut | 20000–23619 | ok | 3820 · 7564/12412/12520 | — | 92/7014 | 0/0 | 0/0 |
| resume-partial-page | 23619–23619 | no_partial_page_to_resume | — | — | 92/7014 | 0/0 | 0/0 |
| page-before-focus | 23619–23938 | ok | — | — | 92/7014 | 0/0 | 16532/0 |
| focus-B-existing-stream | 23938–31921 | ok | 2 · 7825/7828/7828 | — | 126/10578 | 0/0 | 1290/0 |
| focus-A-existing-stream | 31921–32744 | ok | 2 · 380/383/383 | — | 129/10788 | 0/0 | 2241/0 |
| interrupt-retry | 32744–33347 | ok | 200 · 271/417/423 | — | 132/10988 | 0/0 | 3497/0 |
| migration-page-started | 33347–34271 | ok | 302 · 292/469/478 | — | 137/11290 | 0/0 | 9719/0 |
| address-change | 34271–34271 | ok | — | — | 137/11290 | 0/0 | 9719/0 |
| second-device-window | 34271–34433 | ok | — | — | 137/11290 | 0/11451 | 22118/0 |
| second-device-prompt | 34433–34486 | ok | — | — | 137/11290 | 9/11451 | 22118/12399 |
| second-device-page | 34486–34592 | ok | — | — | 137/11290 | 27/11451 | 30384/8724 |
| second-device-first-live | 34592–35294 | ok | — | 32 · 890/938/938 | 137/11290 | 143/11483 | 63448/444 |
| independent-device-focus | 35294–35347 | ok | — | — | 137/11290 | 143/11739 | 63448/659 |
| migrated-page-finish | 35347–53347 | migrated_page_needs_retry | — | 5981 · 29/35/35 | 137/11290 | 215/17772 | 65536/564 |
| migration-fresh-attachment | 53347–54273 | ok | — | 310 · 29/32/35 | 137/11290 | 218/18082 | 925/752 |
| migration-fresh-page | 54273–66554 | ok | 10842 · 9329/20822/21146 | 4094 · 29/35/35 | 267/22132 | 268/22176 | 6002/611 |
| home-demand-fence | 66554–66858 | ok | — | 100 · 29/32/35 | 268/22234 | 269/22276 | 962/658 |
| home-full-coverage | 66858–186858 | home_needs_coverage | 39973 · 330/1370/1609 | 40000 · 29/35/35 | 748/62208 | 749/62276 | 65536/658 |
| return-to-bottom | 186858–187297 | ok | 32 · 238/286/286 | 146 · 29/35/35 | 750/62368 | 751/62422 | 58195/564 |
| shared-action-log | 187297–187297 | ok | — | — | 750/62368 | 751/62422 | 58195/564 |

### quiche-cubic-phone-full-181

[CSV](results/main/quiche-cubic-phone-full-181.csv) · [Trace](results/main/quiche-cubic-phone-full-181.trace) · [State](results/main/quiche-cubic-phone-full-181.state) · [Receipt](results/main/quiche-cubic-phone-full-181.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–926 | ok | — | — | 0/156 | 0/0 | 2465/0 |
| live-before-pages | 926–949 | ok | 32 · 430/478/478 | — | 3/188 | 0/0 | 2653/0 |
| read-three | 949–8900 | reading_needs_coverage | 2724 · 317/949/1030 | — | 34/2912 | 0/0 | 38129/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 38/3218 | 0/0 | 21827/0 |
| recover-wake-cut | 20000–25737 | ok | 3466 · 9246/12850/12952 | — | 101/6684 | 0/0 | 37/0 |
| resume-partial-page | 25737–25737 | no_partial_page_to_resume | — | — | 101/6684 | 0/0 | 37/0 |
| page-before-focus | 25737–26911 | ok | 1664 · 3631/5854/5902 | — | 107/8348 | 0/0 | 20665/0 |
| focus-B-existing-stream | 26911–34911 | focus_window_needs_retry | — | — | 139/11582 | 0/0 | 1686/0 |
| focus-A-existing-stream | 34911–35705 | ok | 1 · 641/641/641 | — | 141/11688 | 0/0 | 4109/0 |
| interrupt-retry | 35705–36431 | ok | 204 · 668/963/969 | — | 142/11892 | 0/0 | 4125/0 |
| migration-page-started | 36431–37886 | ok | 610 · 396/741/753 | — | 151/12502 | 0/0 | 27236/0 |
| address-change | 37886–37886 | ok | — | — | 151/12502 | 0/0 | 27236/0 |
| second-device-window | 37886–38048 | ok | — | — | 151/12502 | 1/12656 | 47901/0 |
| second-device-prompt | 38048–38101 | ok | — | — | 151/12502 | 9/12656 | 56167/12399 |
| second-device-page | 38101–38207 | ok | — | — | 151/12502 | 26/12656 | 56167/21123 |
| second-device-first-live | 38207–38996 | ok | — | 32 · 977/1025/1025 | 151/12502 | 157/12688 | 65536/444 |
| independent-device-focus | 38996–39049 | ok | — | — | 151/12502 | 158/12912 | 65536/1001 |
| migrated-page-finish | 39049–57049 | migrated_page_needs_retry | — | 5981 · 29/35/35 | 151/12502 | 230/19006 | 65536/611 |
| migration-fresh-attachment | 57049–57975 | ok | — | 310 · 29/32/35 | 151/12502 | 233/19316 | 74/799 |
| migration-fresh-page | 57975–68646 | ok | 8254 · 13563/20890/21124 | 3556 · 29/35/35 | 275/20756 | 276/22872 | 6002/564 |
| home-demand-fence | 68646–68950 | ok | — | 102 · 29/32/35 | 277/20980 | 277/22974 | 518/564 |
| home-full-coverage | 68950–188950 | home_needs_coverage | 39974 · 313/851/1067 | 40000 · 29/35/35 | 756/62906 | 757/62974 | 65536/564 |
| return-to-bottom | 188950–189433 | ok | 32 · 280/328/328 | 160 · 29/35/35 | 759/63066 | 759/63134 | 59563/470 |
| shared-action-log | 189433–189433 | ok | — | — | 759/63066 | 759/63134 | 59563/470 |

### quinn-bbr-phone-full-29

[CSV](results/main/quinn-bbr-phone-full-29.csv) · [Trace](results/main/quinn-bbr-phone-full-29.trace) · [State](results/main/quinn-bbr-phone-full-29.state) · [Receipt](results/main/quinn-bbr-phone-full-29.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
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
| return-to-bottom | 67231–67561 | ok | 9 · 163/175/175 | 110 · 29/35/35 | 271/22470 | 272/22510 | 703/705 |
| shared-action-log | 67561–67561 | ok | — | — | 271/22470 | 272/22510 | 703/705 |

### quinn-bbr-phone-full-83

[CSV](results/main/quinn-bbr-phone-full-83.csv) · [Trace](results/main/quinn-bbr-phone-full-83.trace) · [State](results/main/quinn-bbr-phone-full-83.state) · [Receipt](results/main/quinn-bbr-phone-full-83.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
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
| return-to-bottom | 74420–74755 | ok | 11 · 166/181/181 | 110 · 29/32/35 | 300/24868 | 300/24908 | 0/648 |
| shared-action-log | 74755–74755 | ok | — | — | 300/24868 | 300/24908 | 0/648 |

### quinn-bbr-phone-full-181

[CSV](results/main/quinn-bbr-phone-full-181.csv) · [Trace](results/main/quinn-bbr-phone-full-181.trace) · [State](results/main/quinn-bbr-phone-full-181.state) · [Receipt](results/main/quinn-bbr-phone-full-181.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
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
| return-to-bottom | 70485–70807 | ok | 7 · 160/169/169 | 106 · 29/35/35 | 284/23552 | 285/23592 | 962/658 |
| shared-action-log | 70807–70807 | ok | — | — | 284/23552 | 285/23592 | 962/658 |

### quiche-bbr2-phone-full-29

[CSV](results/main/quiche-bbr2-phone-full-29.csv) · [Trace](results/main/quiche-bbr2-phone-full-29.trace) · [State](results/main/quiche-bbr2-phone-full-29.state) · [Receipt](results/main/quiche-bbr2-phone-full-29.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–929 | ok | — | — | 0/156 | 0/0 | 2465/0 |
| live-before-pages | 929–955 | ok | 32 · 436/484/484 | — | 3/188 | 0/0 | 2700/0 |
| read-three | 955–2887 | ok | 672 · 327/602/620 | — | 10/860 | 0/0 | 16631/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 37/3140 | 0/0 | 65520/0 |
| recover-wake-cut | 20000–24028 | ok | 3550 · 8719/13287/13392 | — | 95/6690 | 0/0 | 3189/0 |
| resume-partial-page | 24028–28671 | ok | 2684 · 800/3883/3961 | — | 112/9374 | 0/0 | 47308/0 |
| page-before-focus | 28671–28994 | ok | 234 · 237/582/588 | — | 115/9608 | 0/0 | 65536/0 |
| focus-B-existing-stream | 28994–30806 | ok | 13 · 1640/1658/1658 | — | 117/9770 | 0/0 | 0/0 |
| focus-A-existing-stream | 30806–31812 | ok | 233 · 504/846/852 | — | 126/10552 | 0/0 | 2011/0 |
| interrupt-retry | 31812–32215 | ok | 136 · 264/462/462 | — | 129/10688 | 0/0 | 1588/0 |
| migration-page-started | 32215–32537 | ok | 100 · 154/175/178 | — | 130/10788 | 0/0 | 65536/0 |
| address-change | 32537–32537 | ok | — | — | 130/10788 | 0/0 | 65536/0 |
| second-device-window | 32537–32699 | ok | — | — | 130/10788 | 0/10873 | 65536/0 |
| second-device-prompt | 32699–32752 | ok | — | — | 130/10788 | 9/10873 | 65536/16532 |
| second-device-page | 32752–32892 | ok | — | — | 130/10788 | 26/10873 | 65536/12857 |
| second-device-first-live | 32892–33513 | ok | — | 32 · 843/891/891 | 130/10788 | 135/10905 | 65536/555 |
| independent-device-focus | 33513–33567 | ok | — | — | 130/10788 | 136/11129 | 65536/813 |
| migrated-page-finish | 33567–51567 | migrated_page_needs_retry | — | 5982 · 29/35/35 | 130/10788 | 208/17180 | 65536/705 |
| migration-fresh-attachment | 51567–52493 | ok | — | 308 · 29/32/35 | 130/10788 | 211/17488 | 925/517 |
| migration-fresh-page | 52493–54694 | ok | 2814 · 17231/20880/20964 | 734 · 29/35/35 | 219/13602 | 220/18222 | 59731/517 |
| home-demand-fence | 54694–55000 | ok | — | 102 · 29/32/35 | 221/14626 | 221/18324 | 444/564 |
| home-full-coverage | 55000–96489 | ok | 13800 · 384/2231/2645 | 13830 · 29/35/35 | 386/32082 | 387/32154 | 29984/517 |
| return-to-bottom | 96489–96818 | ok | 8 · 161/173/173 | 110 · 29/35/35 | 388/32222 | 389/32264 | 740/752 |
| shared-action-log | 96818–96818 | ok | — | — | 388/32222 | 389/32264 | 740/752 |

### quiche-bbr2-phone-full-83

[CSV](results/main/quiche-bbr2-phone-full-83.csv) · [Trace](results/main/quiche-bbr2-phone-full-83.trace) · [State](results/main/quiche-bbr2-phone-full-83.state) · [Receipt](results/main/quiche-bbr2-phone-full-83.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–929 | ok | — | — | 0/156 | 0/0 | 2465/0 |
| live-before-pages | 929–955 | ok | 32 · 436/484/484 | — | 3/188 | 0/0 | 2700/0 |
| read-three | 955–2941 | ok | 638 · 605/866/884 | — | 9/826 | 0/0 | 53430/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 37/3160 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–24061 | ok | 3782 · 7559/11222/11321 | — | 92/6942 | 0/0 | 65536/0 |
| resume-partial-page | 24061–27509 | ok | 2078 · 1528/3387/3447 | — | 108/9020 | 0/0 | 54474/0 |
| page-before-focus | 27509–27836 | ok | 92 · 465/598/598 | — | 109/9112 | 0/0 | 64199/0 |
| focus-B-existing-stream | 27836–31770 | ok | 763 · 2637/3759/3780 | — | 125/9858 | 0/0 | 788/0 |
| focus-A-existing-stream | 31770–32397 | ok | 93 · 333/471/471 | — | 128/10734 | 0/0 | 2453/0 |
| interrupt-retry | 32397–32802 | ok | 148 · 269/488/491 | — | 131/10882 | 0/0 | 1957/0 |
| migration-page-started | 32802–33128 | ok | 102 · 155/178/181 | — | 132/10984 | 0/0 | 37620/0 |
| address-change | 33128–33128 | ok | — | — | 132/10984 | 0/0 | 37620/0 |
| second-device-window | 33128–33290 | ok | — | — | 132/10984 | 1/11070 | 58191/0 |
| second-device-prompt | 33290–33343 | ok | — | — | 132/10984 | 9/11070 | 65536/16532 |
| second-device-page | 33343–33483 | ok | — | — | 132/10984 | 26/11070 | 65536/8724 |
| second-device-first-live | 33483–34119 | ok | — | 32 · 858/906/906 | 132/10984 | 138/11102 | 65536/592 |
| independent-device-focus | 34119–34173 | ok | — | — | 132/10984 | 138/11358 | 65536/715 |
| migrated-page-finish | 34173–52173 | migrated_page_needs_retry | — | 5982 · 29/35/35 | 132/10984 | 210/17382 | 65536/752 |
| migration-fresh-attachment | 52173–53103 | ok | — | 310 · 29/35/35 | 132/10984 | 214/17692 | 37/611 |
| migration-fresh-page | 53103–55710 | ok | 3262 · 17079/21291/21385 | 868 · 29/35/35 | 223/14246 | 224/18560 | 22534/705 |
| home-demand-fence | 55710–56115 | ok | — | 136 · 29/35/35 | 225/14950 | 226/18696 | 22534/705 |
| home-full-coverage | 56115–100705 | ok | 14742 · 370/2109/2545 | 14862 · 29/35/35 | 402/33396 | 404/33558 | 25851/658 |
| return-to-bottom | 100705–101042 | ok | 11 · 167/182/182 | 114 · 29/35/35 | 405/33630 | 406/33672 | 148/517 |
| shared-action-log | 101042–101042 | ok | — | — | 405/33630 | 406/33672 | 148/517 |

### quiche-bbr2-phone-full-181

[CSV](results/main/quiche-bbr2-phone-full-181.csv) · [Trace](results/main/quiche-bbr2-phone-full-181.trace) · [State](results/main/quiche-bbr2-phone-full-181.state) · [Receipt](results/main/quiche-bbr2-phone-full-181.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–929 | ok | — | — | 0/156 | 0/0 | 2465/0 |
| live-before-pages | 929–955 | ok | 32 · 436/484/484 | — | 3/188 | 0/0 | 2700/0 |
| read-three | 955–2753 | ok | 664 · 397/998/1016 | — | 10/852 | 0/0 | 58419/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 39/3282 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–29635 | ok | 3504 · 9907/12331/12415 | — | 112/6786 | 0/0 | 53729/0 |
| resume-partial-page | 29635–37835 | ok | 5736 · 4553/9113/9284 | — | 150/12522 | 0/0 | 31368/0 |
| page-before-focus | 37835–38246 | ok | 152 · 246/274/275 | — | 152/12674 | 0/0 | 61995/0 |
| focus-B-existing-stream | 38246–43405 | ok | 433 · 4357/4993/5005 | — | 170/13254 | 0/0 | 0/0 |
| focus-A-existing-stream | 43405–44206 | ok | 15 · 625/646/646 | — | 175/14534 | 0/0 | 4605/0 |
| interrupt-retry | 44206–44609 | ok | 236 · 485/813/819 | — | 177/14770 | 0/0 | 5598/0 |
| migration-page-started | 44609–44961 | ok | 54 · 392/473/473 | — | 178/14824 | 0/0 | 25601/0 |
| address-change | 44961–44961 | ok | — | — | 178/14824 | 0/0 | 25601/0 |
| second-device-window | 44961–45123 | ok | — | — | 178/14824 | 0/15015 | 38000/0 |
| second-device-prompt | 45123–45176 | ok | — | — | 178/14824 | 9/15015 | 50399/16532 |
| second-device-page | 45176–45316 | ok | — | — | 178/14824 | 25/15015 | 62798/16990 |
| second-device-first-live | 45316–46245 | ok | — | 32 · 1149/1197/1197 | 178/14824 | 186/15047 | 65536/444 |
| independent-device-focus | 46245–46299 | ok | — | — | 178/14824 | 187/15271 | 65536/1084 |
| migrated-page-finish | 46299–64299 | migrated_page_needs_retry | 96 · 2842/2986/2986 | 5982 · 29/35/35 | 180/14920 | 259/21424 | 65536/564 |
| retry-on-existing-association | 64299–66738 | ok | — | 812 · 29/35/35 | 180/14920 | 268/22236 | 39658/517 |
| home-demand-fence | 66738–67048 | ok | — | 104 · 29/35/35 | 180/14920 | 270/22340 | 0/564 |
| home-full-coverage | 67048–101433 | ok | — | 11462 · 29/35/35 | 180/14920 | 407/33802 | 31877/470 |
| return-to-bottom | 101433–104449 | ok | 640 · 1897/2839/2857 | 1004 · 29/35/35 | 419/34503 | 419/34806 | 2072/611 |
| shared-action-log | 104449–104449 | ok | — | — | 419/34503 | 419/34806 | 2072/611 |

### quinn-cubic-worse-full-29

[CSV](results/main/quinn-cubic-worse-full-29.csv) · [Trace](results/main/quinn-cubic-worse-full-29.trace) · [State](results/main/quinn-cubic-worse-full-29.state) · [Receipt](results/main/quinn-cubic-worse-full-29.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–4000 | window_needs_retry | — | — | 0/0 | 0/0 | 0/0 |
| read-three | 4000–4000 | waiting_for_window_retry | — | — | 0/0 | 0/0 | 0/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 34/2878 | 0/0 | 3152/0 |
| recover-wake-cut | 20000–27213 | ok | 3998 · 10063/14498/14615 | — | 104/6876 | 0/0 | 0/0 |
| resume-partial-page | 27213–27213 | no_partial_page_to_resume | — | — | 104/6876 | 0/0 | 0/0 |
| page-before-focus | 27213–27708 | ok | 1056 · 5012/6563/6593 | — | 106/7932 | 0/0 | 65536/0 |
| focus-B-existing-stream | 27708–32795 | ok | 141 · 4643/4850/4853 | — | 124/10298 | 0/0 | 3092/0 |
| focus-A-existing-stream | 32795–35163 | ok | 290 · 1599/2028/2034 | — | 136/11332 | 0/0 | 4765/0 |
| interrupt-retry | 35163–36120 | ok | 530 · 767/1160/1175 | — | 143/11862 | 0/0 | 5237/0 |
| migration-page-started | 36120–36660 | ok | 270 · 417/669/675 | — | 146/12132 | 0/0 | 65536/0 |
| address-change | 36660–36660 | ok | — | — | 146/12132 | 0/0 | 65536/0 |
| second-device-window | 36660–36820 | ok | — | — | 146/12132 | 0/12247 | 65536/0 |
| second-device-prompt | 36820–36874 | ok | — | — | 146/12132 | 9/12247 | 65536/29389 |
| second-device-page | 36874–36947 | ok | — | — | 146/12132 | 19/12247 | 65536/21123 |
| second-device-first-live | 36947–37736 | ok | — | 32 · 944/992/992 | 146/12132 | 152/12279 | 65536/370 |
| independent-device-focus | 37736–37789 | ok | — | — | 146/12132 | 153/12503 | 65536/872 |
| migrated-page-finish | 37789–50495 | ok | 4616 · 608/3250/3388 | 4217 · 29/35/35 | 203/16748 | 203/16822 | 13884/517 |
| home-demand-fence | 50495–50960 | ok | — | 156 · 29/35/35 | 203/16796 | 205/16978 | 666/658 |
| home-full-coverage | 50960–170960 | home_needs_coverage | 39989 · 1404/7321/7984 | 40000 · 29/35/35 | 684/56898 | 685/56978 | 65536/658 |
| return-to-bottom | 170960–172899 | ok | 33 · 747/795/795 | 646 · 29/35/35 | 690/57400 | 693/57624 | 52815/564 |
| shared-action-log | 172899–172899 | ok | — | — | 690/57400 | 693/57624 | 52815/564 |

### quinn-cubic-worse-full-83

[CSV](results/main/quinn-cubic-worse-full-83.csv) · [Trace](results/main/quinn-cubic-worse-full-83.trace) · [State](results/main/quinn-cubic-worse-full-83.state) · [Receipt](results/main/quinn-cubic-worse-full-83.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–3309 | ok | — | — | 0/865 | 0/0 | 5800/0 |
| live-before-pages | 3309–4268 | ok | 331 · 1175/1661/1670 | — | 14/1196 | 0/0 | 8077/0 |
| read-three | 4268–8900 | reading_needs_coverage | 1158 · 1040/2272/2305 | — | 28/2354 | 0/0 | 65536/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 37/3154 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–26308 | ok | 3614 · 10459/14695/14803 | — | 103/6768 | 0/0 | 0/0 |
| resume-partial-page | 26308–26308 | no_partial_page_to_resume | — | — | 103/6768 | 0/0 | 0/0 |
| page-before-focus | 26308–26883 | ok | 1056 · 4537/5976/6006 | — | 106/7824 | 0/0 | 65536/0 |
| focus-B-existing-stream | 26883–34883 | focus_window_needs_retry | — | — | 136/10844 | 0/0 | 2401/0 |
| focus-A-existing-stream | 35473–39977 | ok | 863 · 2978/4247/4271 | — | 157/12764 | 0/0 | 2870/0 |
| interrupt-retry | 39977–41907 | ok | 320 · 1643/2114/2123 | — | 161/13084 | 0/0 | 4285/0 |
| migration-page-started | 41907–46445 | ok | 1288 · 2066/3594/3630 | — | 173/14372 | 0/0 | 65536/0 |
| address-change | 46445–46445 | ok | — | — | 173/14372 | 0/0 | 65536/0 |
| second-device-window | 46445–46605 | ok | — | — | 173/14372 | 0/15509 | 65536/0 |
| second-device-prompt | 46605–46659 | ok | — | — | 173/14372 | 9/15509 | 65536/29389 |
| second-device-page | 46659–46731 | ok | — | — | 173/14372 | 19/15509 | 65536/21123 |
| second-device-first-live | 46731–47762 | ok | — | 32 · 1184/1232/1232 | 173/14372 | 192/15541 | 65536/555 |
| independent-device-focus | 47762–47815 | ok | — | — | 173/14372 | 193/15765 | 65536/1355 |
| migrated-page-finish | 47815–65815 | migrated_page_needs_retry | 6014 · 2982/8053/8222 | 5981 · 29/35/35 | 257/20386 | 265/21928 | 31696/705 |
| retry-on-existing-association | 65815–66541 | ok | 96 · 5213/5357/5357 | 242 · 29/35/35 | 267/20482 | 268/22170 | 17376/517 |
| home-demand-fence | 66541–67006 | ok | — | 156 · 29/32/35 | 267/20482 | 269/22326 | 1379/601 |
| home-full-coverage | 67006–187006 | home_needs_coverage | 39461 · 1338/10694/11435 | 40000 · 29/35/35 | 742/61718 | 749/62326 | 65536/601 |
| return-to-bottom | 187006–187684 | ok | 32 · 397/445/445 | 226 · 29/35/35 | 751/62444 | 752/62552 | 65536/470 |
| shared-action-log | 187684–187684 | ok | — | — | 751/62444 | 752/62552 | 65536/470 |

### quinn-cubic-worse-full-181

[CSV](results/main/quinn-cubic-worse-full-181.csv) · [Trace](results/main/quinn-cubic-worse-full-181.trace) · [State](results/main/quinn-cubic-worse-full-181.state) · [Receipt](results/main/quinn-cubic-worse-full-181.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–1402 | ok | — | — | 0/235 | 0/0 | 3736/0 |
| live-before-pages | 1402–1435 | ok | 32 · 679/727/727 | — | 4/267 | 0/0 | 4018/0 |
| read-three | 1435–8900 | reading_needs_coverage | 2439 · 578/2136/2208 | — | 32/2706 | 0/0 | 65536/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 36/3036 | 0/0 | 63106/0 |
| recover-wake-cut | 20000–25738 | ok | 3774 · 10032/14585/14696 | — | 100/6810 | 0/0 | 0/0 |
| resume-partial-page | 25738–25738 | no_partial_page_to_resume | — | — | 100/6810 | 0/0 | 0/0 |
| page-before-focus | 25738–26707 | ok | 1376 · 3858/5595/5634 | — | 104/8186 | 0/0 | 65536/0 |
| focus-B-existing-stream | 26707–34707 | focus_window_needs_retry | — | — | 131/9618 | 0/0 | 1182/0 |
| focus-A-existing-stream | 34707–42707 | focus_return_needs_retry | — | — | 131/9618 | 0/0 | 1182/0 |
| interrupt-retry | 42707–50707 | original_interrupt_outcome_unknown | 1525 · 3107/4689/4734 | — | 199/16338 | 0/0 | 567/0 |
| address-change | 50707–50707 | path_rebind_needs_new_attachment | — | — | 199/16338 | 0/0 | 567/0 |
| second-device-window | 50707–50867 | ok | — | — | 199/16338 | 0/16929 | 567/0 |
| second-device-prompt | 50867–50921 | ok | — | — | 199/16338 | 9/16929 | 567/29389 |
| second-device-page | 50921–50993 | ok | — | — | 199/16338 | 19/16929 | 567/21123 |
| second-device-first-live | 50993–52130 | ok | — | 32 · 1292/1340/1340 | 199/16338 | 210/16961 | 4433/333 |
| independent-device-focus | 52130–52183 | ok | — | — | 199/16338 | 210/17217 | 4433/1170 |
| home-demand-fence | 52183–53754 | ok | — | 505 · 29/35/35 | 208/16978 | 216/17908 | 4322/2598 |
| home-full-coverage | 53754–173754 | home_needs_coverage | 39579 · 848/6141/7232 | 40000 · 29/35/35 | 689/57050 | 696/57908 | 65536/648 |
| return-to-bottom | 173754–174671 | ok | 35 · 632/683/683 | 306 · 29/35/35 | 698/58030 | 700/58214 | 62550/752 |
| shared-action-log | 174671–174671 | ok | — | — | 698/58030 | 700/58214 | 62550/752 |

### quiche-cubic-worse-full-29

[CSV](results/main/quiche-cubic-worse-full-29.csv) · [Trace](results/main/quiche-cubic-worse-full-29.trace) · [State](results/main/quiche-cubic-worse-full-29.state) · [Receipt](results/main/quiche-cubic-worse-full-29.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–4000 | window_needs_retry | — | — | 0/0 | 0/0 | 0/0 |
| read-three | 4000–4000 | waiting_for_window_retry | — | — | 0/0 | 0/0 | 0/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 37/3136 | 0/0 | 7241/0 |
| recover-wake-cut | 20000–27526 | ok | 3550 · 10783/13996/14101 | — | 109/6686 | 0/0 | 3005/0 |
| resume-partial-page | 27526–27526 | no_partial_page_to_resume | — | — | 109/6686 | 0/0 | 3005/0 |
| page-before-focus | 27526–30298 | ok | 1088 · 7236/7885/7915 | — | 118/7774 | 0/0 | 19130/0 |
| focus-B-existing-stream | 30298–38298 | focus_window_needs_retry | — | — | 152/10942 | 0/0 | 4556/0 |
| focus-A-existing-stream | 38298–46298 | focus_return_needs_retry | — | — | 181/12638 | 0/0 | 2549/0 |
| interrupt-retry | 46298–47060 | ok | 115 · 7918/8086/8089 | — | 185/12958 | 0/0 | 1847/0 |
| address-change | 47060–47060 | path_rebind_needs_new_attachment | — | — | 185/12958 | 0/0 | 1847/0 |
| second-device-window | 47060–47222 | ok | — | — | 185/12958 | 1/15714 | 1847/0 |
| second-device-prompt | 47222–47275 | ok | — | — | 185/12958 | 9/15714 | 1847/12399 |
| second-device-page | 47275–47381 | ok | — | — | 185/12958 | 26/15714 | 2906/4591 |
| second-device-first-live | 47381–48398 | ok | — | 32 · 1205/1253/1253 | 185/12958 | 195/15746 | 3645/444 |
| independent-device-focus | 48398–48451 | ok | — | — | 185/12958 | 195/16002 | 3645/1221 |
| home-demand-fence | 48451–49560 | ok | — | 351 · 29/35/35 | 197/14206 | 200/16510 | 3645/2795 |
| home-full-coverage | 49560–169560 | home_needs_coverage | 38939 · 7449/15414/15792 | 40000 · 29/35/35 | 677/55166 | 680/56510 | 65536/705 |
| return-to-bottom | 169560–171063 | ok | 107 · 1110/1266/1269 | 502 · 29/35/35 | 682/56704 | 686/57012 | 0/705 |
| shared-action-log | 171063–171063 | ok | — | — | 682/56704 | 686/57012 | 0/705 |

### quiche-cubic-worse-full-83

[CSV](results/main/quiche-cubic-worse-full-83.csv) · [Trace](results/main/quiche-cubic-worse-full-83.trace) · [State](results/main/quiche-cubic-worse-full-83.state) · [Receipt](results/main/quiche-cubic-worse-full-83.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–4000 | window_needs_retry | — | — | 0/0 | 0/0 | 6945/0 |
| read-three | 4000–4000 | waiting_for_window_retry | — | — | 0/0 | 0/0 | 6945/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 22/1850 | 0/0 | 3399/0 |
| recover-wake-cut | 20000–30304 | ok | 4926 · 14286/17825/17972 | — | 118/6776 | 0/0 | 1527/0 |
| resume-partial-page | 30304–30304 | no_partial_page_to_resume | — | — | 118/6776 | 0/0 | 1527/0 |
| page-before-focus | 30304–30820 | ok | 1056 · 8450/9988/10018 | — | 120/7832 | 0/0 | 8266/0 |
| focus-B-existing-stream | 30820–38820 | focus_window_needs_retry | — | — | 152/11704 | 0/0 | 5504/0 |
| focus-A-existing-stream | 39410–43453 | ok | 26 · 3769/3808/3808 | — | 172/13240 | 0/0 | 3670/0 |
| interrupt-retry | 43453–45322 | ok | 736 · 3748/4351/4372 | — | 179/13976 | 0/0 | 1884/0 |
| migration-page-started | 45322–46311 | ok | 896 · 2126/3425/3449 | — | 185/14872 | 0/0 | 10150/0 |
| address-change | 46311–46311 | ok | — | — | 185/14872 | 0/0 | 10150/0 |
| second-device-window | 46311–46473 | ok | — | — | 185/14872 | 0/15465 | 10150/0 |
| second-device-prompt | 46473–46526 | ok | — | — | 185/14872 | 9/15465 | 10150/12399 |
| second-device-page | 46526–46630 | ok | — | — | 185/14872 | 26/15465 | 26682/4591 |
| second-device-first-live | 46630–47630 | ok | — | 32 · 1184/1232/1232 | 185/14872 | 192/15497 | 63879/333 |
| independent-device-focus | 47630–47683 | ok | — | — | 185/14872 | 192/15753 | 63879/1075 |
| migrated-page-finish | 47683–65683 | migrated_page_needs_retry | 64 · 4096/4192/4192 | 5981 · 29/35/35 | 185/14936 | 264/21884 | 65536/470 |
| retry-on-existing-association | 65683–76670 | ok | — | 3664 · 29/35/35 | 185/14936 | 308/25548 | 10135/752 |
| home-demand-fence | 76670–77136 | ok | — | 154 · 29/35/35 | 185/14936 | 310/25702 | 6002/517 |
| home-full-coverage | 77136–197136 | home_needs_coverage | — | 40000 · 29/35/35 | 185/14936 | 790/65702 | 65536/517 |
| return-to-bottom | 197136–205136 | tail_needs_replay | — | 2668 · 29/35/35 | 484/65968 | 822/68370 | 1961/470 |
| shared-action-log | 205136–205136 | ok | — | — | 484/65968 | 822/68370 | 1961/470 |
| bounded-tail-after-original-targets | 205136–209136 | ok | — | 1332 · 29/35/35 | 669/69101 | 838/69702 | 2664/517 |

### quiche-cubic-worse-full-181

[CSV](results/main/quiche-cubic-worse-full-181.csv) · [Trace](results/main/quiche-cubic-worse-full-181.trace) · [State](results/main/quiche-cubic-worse-full-181.state) · [Receipt](results/main/quiche-cubic-worse-full-181.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–1423 | ok | — | — | 0/241 | 0/0 | 3766/0 |
| live-before-pages | 1423–1450 | ok | 32 · 676/724/724 | — | 4/273 | 0/0 | 3890/0 |
| read-three | 1450–8900 | reading_needs_coverage | 2003 · 1214/2761/2821 | — | 29/2276 | 0/0 | 65536/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 33/2688 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–28959 | ok | 3998 · 11701/15528/15645 | — | 114/6686 | 0/0 | 887/0 |
| resume-partial-page | 28959–28959 | no_partial_page_to_resume | — | — | 114/6686 | 0/0 | 887/0 |
| page-before-focus | 28959–30414 | ok | 544 · 8731/9342/9357 | — | 119/7230 | 0/0 | 8266/0 |
| focus-B-existing-stream | 30414–38414 | focus_window_needs_retry | — | — | 148/11262 | 0/0 | 4950/0 |
| focus-A-existing-stream | 38414–42460 | ok | 332 · 3313/3802/3811 | — | 163/13214 | 0/0 | 0/0 |
| interrupt-retry | 42460–43434 | ok | 704 · 1770/2805/2826 | — | 168/13918 | 0/0 | 961/0 |
| migration-page-started | 43434–44895 | ok | 448 · 1243/1952/1964 | — | 177/14366 | 0/0 | 17493/0 |
| address-change | 44895–44895 | ok | — | — | 177/14366 | 0/0 | 17493/0 |
| second-device-window | 44895–45057 | ok | — | — | 177/14366 | 0/14993 | 17493/0 |
| second-device-prompt | 45057–45110 | ok | — | — | 177/14366 | 9/14993 | 17493/12399 |
| second-device-page | 45110–45214 | ok | — | — | 177/14366 | 26/14993 | 29892/21123 |
| second-device-first-live | 45214–46178 | ok | — | 32 · 1148/1196/1196 | 177/14366 | 186/15025 | 54690/333 |
| independent-device-focus | 46178–46231 | ok | — | — | 177/14366 | 186/15281 | 54690/1015 |
| migrated-page-finish | 46231–64231 | migrated_page_needs_retry | 64 · 4198/4294/4294 | 5981 · 29/35/35 | 177/14430 | 258/21400 | 65536/470 |
| retry-on-existing-association | 64231–76331 | ok | — | 4034 · 29/35/35 | 177/14430 | 307/25434 | 6002/423 |
| home-demand-fence | 76331–76797 | ok | — | 156 · 29/35/35 | 177/14430 | 309/25590 | 0/564 |
| home-full-coverage | 76797–196797 | home_needs_coverage | — | 40000 · 29/35/35 | 177/14430 | 789/65590 | 65536/564 |
| return-to-bottom | 196797–204797 | tail_needs_replay | — | 2666 · 29/35/35 | 658/65676 | 821/68256 | 2923/564 |
| shared-action-log | 204797–204797 | ok | — | — | 658/65676 | 821/68256 | 2923/564 |
| bounded-tail-after-original-targets | 204797–208343 | ok | 222 · 6485/6812/6818 | 1182 · 29/35/35 | 832/67396 | 835/69438 | 0/517 |

### quinn-bbr-worse-full-29

[CSV](results/main/quinn-bbr-worse-full-29.csv) · [Trace](results/main/quinn-bbr-worse-full-29.trace) · [State](results/main/quinn-bbr-worse-full-29.state) · [Receipt](results/main/quinn-bbr-worse-full-29.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–4000 | window_needs_retry | — | — | 0/0 | 0/0 | 0/0 |
| read-three | 4000–4000 | waiting_for_window_retry | — | — | 0/0 | 0/0 | 0/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 36/3050 | 0/0 | 0/0 |
| recover-wake-cut | 20000–26549 | ok | 3998 · 10066/14121/14238 | — | 104/7048 | 0/0 | 1527/0 |
| resume-partial-page | 26549–26549 | no_partial_page_to_resume | — | — | 104/7048 | 0/0 | 1527/0 |
| page-before-focus | 26549–27044 | ok | 608 · 4891/5692/5710 | — | 107/7656 | 0/0 | 65536/0 |
| focus-B-existing-stream | 27044–32781 | ok | 642 · 4539/5484/5502 | — | 128/9768 | 0/0 | 985/0 |
| focus-A-existing-stream | 32781–35715 | ok | 448 · 2028/2688/2700 | — | 137/11452 | 0/0 | 0/0 |
| interrupt-retry | 35715–36772 | ok | 226 · 1876/2209/2215 | — | 145/11678 | 0/0 | 1601/0 |
| migration-page-started | 36772–37267 | ok | — | — | 145/11678 | 0/0 | 65536/0 |
| address-change | 37267–37267 | ok | — | — | 145/11678 | 0/0 | 65536/0 |
| second-device-window | 37267–37427 | ok | — | — | 145/11678 | 0/12449 | 65536/0 |
| second-device-prompt | 37427–37481 | ok | — | — | 145/11678 | 9/12449 | 65536/29389 |
| second-device-page | 37481–37511 | ok | — | — | 145/11678 | 14/12449 | 65536/29389 |
| second-device-first-live | 37511–38360 | ok | — | 32 · 962/1010/1010 | 145/11678 | 155/12481 | 65536/518 |
| independent-device-focus | 38360–38413 | ok | — | — | 145/11678 | 155/12737 | 65536/890 |
| migrated-page-finish | 38413–44965 | ok | 2850 · 3110/4646/4730 | 2165 · 29/35/35 | 178/14528 | 181/14978 | 10018/705 |
| home-demand-fence | 44965–45529 | ok | — | 188 · 29/35/35 | 180/14832 | 183/15166 | 10018/423 |
| home-full-coverage | 45529–130516 | ok | 27972 · 1087/4692/5343 | 28330 · 29/35/35 | 519/43070 | 523/43496 | 19361/705 |
| return-to-bottom | 130516–131032 | ok | 18 · 256/283/283 | 170 · 29/35/35 | 525/43600 | 526/43666 | 2829/423 |
| shared-action-log | 131032–131032 | ok | — | — | 525/43600 | 526/43666 | 2829/423 |

### quinn-bbr-worse-full-83

[CSV](results/main/quinn-bbr-worse-full-83.csv) · [Trace](results/main/quinn-bbr-worse-full-83.trace) · [State](results/main/quinn-bbr-worse-full-83.state) · [Receipt](results/main/quinn-bbr-worse-full-83.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–3309 | ok | — | — | 0/865 | 0/0 | 5800/0 |
| live-before-pages | 3309–3853 | ok | 217 · 931/1249/1255 | — | 12/1082 | 0/0 | 8077/0 |
| read-three | 3853–6087 | ok | 680 · 792/1490/1508 | — | 21/1762 | 0/0 | 25555/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 33/2746 | 0/0 | 65499/0 |
| recover-wake-cut | 20000–25510 | ok | 3934 · 10321/15005/15122 | — | 101/6680 | 0/0 | 74/0 |
| resume-partial-page | 25510–35544 | ok | 4990 · 1584/5978/6125 | — | 140/11670 | 0/0 | 10740/0 |
| page-before-focus | 35544–37156 | ok | 452 · 457/742/754 | — | 145/12122 | 0/0 | 65536/0 |
| focus-B-existing-stream | 37156–45156 | focus_window_needs_retry | — | — | 173/14158 | 0/0 | 0/0 |
| focus-A-existing-stream | 45156–47236 | ok | 341 · 1336/1837/1846 | — | 186/15470 | 0/0 | 3620/0 |
| interrupt-retry | 47236–48078 | ok | 376 · 586/932/941 | — | 191/15846 | 0/0 | 11500/0 |
| migration-page-started | 48078–48574 | ok | 88 · 662/720/720 | — | 192/15934 | 0/0 | 65536/0 |
| address-change | 48574–48574 | ok | — | — | 192/15934 | 0/0 | 65536/0 |
| second-device-window | 48574–48734 | ok | — | — | 192/15934 | 1/16218 | 65536/0 |
| second-device-prompt | 48734–48788 | ok | — | — | 192/15934 | 9/16218 | 65536/29389 |
| second-device-page | 48788–48818 | ok | — | — | 192/15934 | 15/16218 | 65536/29389 |
| second-device-first-live | 48818–49940 | ok | — | 32 · 1235/1283/1283 | 192/15934 | 201/16250 | 65536/407 |
| independent-device-focus | 49940–49993 | ok | — | — | 192/15934 | 201/16506 | 65536/1234 |
| migrated-page-finish | 49993–53843 | ok | 1368 · 2508/3759/3798 | 1265 · 29/35/35 | 209/17302 | 217/17938 | 39342/517 |
| home-demand-fence | 53843–54308 | ok | — | 156 · 29/35/35 | 209/17302 | 219/18094 | 39342/658 |
| home-full-coverage | 54308–174308 | home_needs_coverage | 6925 · 1556/3355/3562 | 40000 · 29/35/35 | 301/24950 | 699/58094 | 65536/658 |
| return-to-bottom | 174308–182308 | tail_needs_replay | — | 2666 · 29/35/35 | 558/59865 | 731/60760 | 333/658 |
| shared-action-log | 182308–182308 | ok | — | — | 558/59865 | 731/60760 | 333/658 |
| bounded-tail-after-original-targets | 182308–183509 | ok | 94 · 3770/3911/3911 | 400 · 29/32/35 | 733/59959 | 735/61160 | 925/648 |

### quinn-bbr-worse-full-181

[CSV](results/main/quinn-bbr-worse-full-181.csv) · [Trace](results/main/quinn-bbr-worse-full-181.trace) · [State](results/main/quinn-bbr-worse-full-181.state) · [Receipt](results/main/quinn-bbr-worse-full-181.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–1402 | ok | — | — | 0/235 | 0/0 | 3736/0 |
| live-before-pages | 1402–1435 | ok | 32 · 679/727/727 | — | 4/267 | 0/0 | 4018/0 |
| read-three | 1435–4751 | ok | 853 · 733/1374/1398 | — | 13/1120 | 0/0 | 6427/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 37/3150 | 0/0 | 65536/0 |
| recover-wake-cut | 20000–26079 | ok | 3774 · 9984/13879/13990 | — | 102/6924 | 0/0 | 3546/0 |
| resume-partial-page | 26079–37262 | ok | 5312 · 1632/5619/5778 | — | 146/12236 | 0/0 | 35501/0 |
| page-before-focus | 37262–38298 | ok | 178 · 448/712/715 | — | 148/12414 | 0/0 | 65536/0 |
| focus-B-existing-stream | 38298–46298 | focus_window_needs_retry | — | — | 172/14158 | 0/0 | 924/0 |
| focus-A-existing-stream | 46298–48590 | ok | 24 · 2021/2057/2057 | — | 191/15534 | 0/0 | 0/0 |
| interrupt-retry | 48590–49152 | ok | 160 · 1843/2068/2071 | — | 193/15694 | 0/0 | 0/0 |
| migration-page-started | 49152–49647 | ok | 632 · 1154/2084/2102 | — | 196/16326 | 0/0 | 65536/0 |
| address-change | 49647–49647 | ok | — | — | 196/16326 | 0/0 | 65536/0 |
| second-device-window | 49647–49807 | ok | — | — | 196/16326 | 0/16576 | 65536/0 |
| second-device-prompt | 49807–49861 | ok | — | — | 196/16326 | 9/16576 | 65536/29389 |
| second-device-page | 49861–49891 | ok | — | — | 196/16326 | 14/16576 | 65536/29389 |
| second-device-first-live | 49891–51044 | ok | — | 32 · 1265/1313/1313 | 196/16326 | 206/16608 | 65536/444 |
| independent-device-focus | 51044–51097 | ok | — | — | 196/16326 | 206/16864 | 65536/1244 |
| migrated-page-finish | 51097–54197 | ok | 1316 · 2153/3127/3166 | 1015 · 29/35/35 | 213/17642 | 218/18056 | 64456/2364 |
| home-demand-fence | 54197–54662 | ok | — | 156 · 29/35/35 | 219/17898 | 220/18212 | 814/2955 |
| home-full-coverage | 54662–148971 | ok | 31113 · 1096/4263/4939 | 31436 · 29/35/35 | 594/49256 | 597/49648 | 13680/752 |
| return-to-bottom | 148971–149957 | ok | 21 · 683/713/713 | 328 · 29/35/35 | 599/49768 | 601/49976 | 2072/611 |
| shared-action-log | 149957–149957 | ok | — | — | 599/49768 | 601/49976 | 2072/611 |

### quiche-bbr2-worse-full-29

[CSV](results/main/quiche-bbr2-worse-full-29.csv) · [Trace](results/main/quiche-bbr2-worse-full-29.trace) · [State](results/main/quiche-bbr2-worse-full-29.state) · [Receipt](results/main/quiche-bbr2-worse-full-29.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–4000 | window_needs_retry | — | — | 0/0 | 0/0 | 0/0 |
| read-three | 4000–4000 | waiting_for_window_retry | — | — | 0/0 | 0/0 | 0/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 38/3194 | 0/0 | 0/0 |
| recover-wake-cut | 20000–26050 | ok | 3554 · 10056/12793/12898 | — | 101/6748 | 0/0 | 444/0 |
| resume-partial-page | 26050–26050 | no_partial_page_to_resume | — | — | 101/6748 | 0/0 | 444/0 |
| page-before-focus | 26050–26769 | ok | 224 · 5814/6114/6120 | — | 104/6972 | 0/0 | 49596/0 |
| focus-B-existing-stream | 26769–34769 | focus_window_needs_retry | — | — | 110/8220 | 0/0 | 1159/0 |
| focus-A-existing-stream | 34769–39485 | ok | 457 · 3797/4469/4481 | — | 155/12124 | 0/0 | 2512/0 |
| interrupt-retry | 39485–41410 | ok | 1448 · 1902/3504/3537 | — | 165/13572 | 0/0 | 3214/0 |
| migration-page-started | 41410–41918 | ok | 160 · 468/690/693 | — | 165/13732 | 0/0 | 65536/0 |
| address-change | 41918–41918 | ok | — | — | 165/13732 | 0/0 | 65536/0 |
| second-device-window | 41918–42080 | ok | — | — | 165/13732 | 1/14000 | 65536/0 |
| second-device-prompt | 42080–42133 | ok | — | — | 165/13732 | 9/14000 | 65536/16532 |
| second-device-page | 42133–42273 | ok | — | — | 165/13732 | 26/14000 | 65536/16990 |
| second-device-first-live | 42273–43125 | ok | — | 32 · 1074/1122/1122 | 165/13732 | 174/14032 | 65536/629 |
| independent-device-focus | 43125–43179 | ok | — | — | 165/13732 | 174/14288 | 65536/816 |
| migrated-page-finish | 43179–61179 | migrated_page_needs_retry | — | 5982 · 29/35/35 | 165/13732 | 246/20384 | 65536/423 |
| migration-fresh-attachment | 61179–70744 | ok | — | 3188 · 29/35/35 | 165/13732 | 284/23572 | 0/517 |
| migration-fresh-page | 70744–81326 | ok | 2014 · 34115/35833/35893 | 3528 · 29/35/35 | 316/15746 | 327/27100 | 53759/423 |
| home-demand-fence | 81326–82535 | ok | — | 402 · 29/35/35 | 316/15746 | 332/27502 | 1036/470 |
| home-full-coverage | 82535–202535 | home_needs_coverage | 21840 · 19735/50977/54548 | 40000 · 29/35/35 | 783/49026 | 812/67502 | 65536/470 |
| return-to-bottom | 202535–210535 | tail_needs_replay | — | 2664 · 29/35/35 | 817/67589 | 844/70166 | 1073/470 |
| shared-action-log | 210535–210535 | ok | — | — | 817/67589 | 844/70166 | 1073/470 |
| bounded-tail-after-original-targets | 210535–210652 | ok | 864 · 6586/7858/7882 | 42 · 29/35/35 | 824/68453 | 844/70208 | 1073/611 |

### quiche-bbr2-worse-full-83

[CSV](results/main/quiche-bbr2-worse-full-83.csv) · [Trace](results/main/quiche-bbr2-worse-full-83.trace) · [State](results/main/quiche-bbr2-worse-full-83.state) · [Receipt](results/main/quiche-bbr2-worse-full-83.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–3875 | ok | 304 · 1256/1703/1712 | — | 12/1024 | 0/0 | 7689/0 |
| live-before-pages | 3875–3875 | ok | — | — | 12/1024 | 0/0 | 7689/0 |
| read-three | 3875–8900 | reading_needs_coverage | 884 · 965/3433/3448 | — | 22/1908 | 0/0 | 65536/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 22/1908 | 0/0 | 41887/0 |
| recover-wake-cut | 20000–43369 | ok | 5214 · 13229/24532/24688 | — | 171/7122 | 0/0 | 2453/0 |
| resume-partial-page | 43369–43369 | no_partial_page_to_resume | — | — | 171/7122 | 0/0 | 2453/0 |
| page-before-focus | 43369–43894 | ok | 352 · 21775/22100/22109 | — | 174/7474 | 0/0 | 24798/0 |
| focus-B-existing-stream | 43894–51894 | focus_window_needs_retry | — | — | 202/9266 | 0/0 | 111/0 |
| focus-A-existing-stream | 52484–60110 | ok | 14 · 7370/7391/7391 | — | 239/17586 | 0/0 | 0/0 |
| interrupt-retry | 60110–60714 | ok | 672 · 6475/7341/7359 | — | 240/18258 | 0/0 | 0/0 |
| migration-page-started | 60714–61438 | ok | 736 · 5181/6119/6140 | — | 242/18994 | 0/0 | 12399/0 |
| address-change | 61438–61438 | ok | — | — | 242/18994 | 0/0 | 12399/0 |
| second-device-window | 61438–61600 | ok | — | — | 242/18994 | 0/20507 | 16532/0 |
| second-device-prompt | 61600–61653 | ok | — | — | 242/18994 | 9/20507 | 16532/16532 |
| second-device-page | 61653–61793 | ok | — | — | 242/18994 | 26/20507 | 28931/12857 |
| second-device-first-live | 61793–63129 | ok | — | 32 · 1557/1605/1605 | 242/18994 | 254/20539 | 65536/333 |
| independent-device-focus | 63129–63183 | ok | — | — | 242/18994 | 254/20795 | 65536/973 |
| migrated-page-finish | 63183–81183 | migrated_page_needs_retry | — | 5982 · 29/35/35 | 242/18994 | 326/27052 | 65536/470 |
| migration-fresh-attachment | 81183–82606 | ok | — | 474 · 29/35/35 | 242/18994 | 332/27526 | 1406/611 |
| migration-fresh-page | 82606–94836 | ok | 3294 · 27740/30816/30912 | 4076 · 29/35/35 | 365/22288 | 381/31602 | 10764/517 |
| home-demand-fence | 94836–95313 | ok | — | 160 · 29/35/35 | 380/22544 | 383/31762 | 0/705 |
| home-full-coverage | 95313–215313 | home_needs_coverage | 18534 · 27605/61378/61933 | 40000 · 29/35/35 | 818/50224 | 863/71762 | 61403/705 |
| return-to-bottom | 215313–220473 | ok | 32 · 4875/4923/4923 | 1720 · 29/35/35 | 867/71881 | 883/73482 | 481/752 |
| shared-action-log | 220473–220473 | ok | — | — | 867/71881 | 883/73482 | 481/752 |

### quiche-bbr2-worse-full-181

[CSV](results/main/quiche-bbr2-worse-full-181.csv) · [Trace](results/main/quiche-bbr2-worse-full-181.trace) · [State](results/main/quiche-bbr2-worse-full-181.state) · [Receipt](results/main/quiche-bbr2-worse-full-181.receipt)

| Step | Start–end ms | Outcome | Phone live | Laptop live | Phone log/text | Laptop log/text | Bulk phone/laptop B |
|---|---|---|---|---|---|---|---|
| open-window | 0–1427 | ok | — | — | 0/241 | 0/0 | 3776/0 |
| live-before-pages | 1427–1457 | ok | 32 · 683/731/731 | — | 4/273 | 0/0 | 4011/0 |
| read-three | 1457–8900 | reading_needs_coverage | 1229 · 2829/5190/5226 | — | 23/1502 | 0/0 | 62332/0 |
| ten-second-outage | 10000–20000 | ok | — | — | 23/1502 | 0/0 | 62332/0 |
| recover-wake-cut | 20000–29114 | ok | 5182 · 14662/20517/20670 | — | 113/6684 | 0/0 | 1847/0 |
| resume-partial-page | 29114–29114 | no_partial_page_to_resume | — | — | 113/6684 | 0/0 | 1847/0 |
| page-before-focus | 29114–30684 | ok | 704 · 8042/9044/9065 | — | 117/7388 | 0/0 | 45463/0 |
| focus-B-existing-stream | 30684–38684 | focus_window_needs_retry | — | — | 140/8796 | 0/0 | 0/0 |
| focus-A-existing-stream | 38684–45300 | ok | 47 · 5253/5322/5322 | — | 178/13372 | 0/0 | 579/0 |
| interrupt-retry | 45300–45908 | ok | 1504 · 3294/5159/5204 | — | 183/14876 | 0/0 | 591/0 |
| migration-page-started | 45908–47576 | ok | 192 · 1082/1282/1285 | — | 184/15068 | 0/0 | 12399/0 |
| address-change | 47576–47576 | ok | — | — | 184/15068 | 0/0 | 12399/0 |
| second-device-window | 47576–47738 | ok | — | — | 184/15068 | 1/15886 | 12399/0 |
| second-device-prompt | 47738–47791 | ok | — | — | 184/15068 | 9/15886 | 16532/16532 |
| second-device-page | 47791–47931 | ok | — | — | 184/15068 | 26/15886 | 33064/8724 |
| second-device-first-live | 47931–48921 | ok | — | 32 · 1212/1260/1260 | 184/15068 | 197/15918 | 65536/592 |
| independent-device-focus | 48921–48975 | ok | — | — | 184/15068 | 197/16174 | 65536/1232 |
| migrated-page-finish | 48975–66975 | migrated_page_needs_retry | — | 5982 · 29/35/35 | 184/15068 | 269/22316 | 65536/799 |
| migration-fresh-attachment | 66975–78975 | migration_attachment_needs_retry | — | 4000 · 29/35/35 | 184/15068 | 317/26316 | 65536/799 |
| home-demand-fence | 78975–79477 | ok | — | 166 · 29/35/35 | 184/15068 | 319/26482 | 65536/423 |
| home-full-coverage | 79477–199477 | home_needs_coverage | 13613 · 84806/97459/97867 | 40000 · 29/35/35 | 798/40026 | 799/66482 | 259/423 |
| return-to-bottom | 199477–200541 | ok | 15 · 258/279/279 | 356 · 29/35/35 | 803/66768 | 804/66838 | 37/517 |
| shared-action-log | 200541–200541 | ok | — | — | 803/66768 | 804/66838 | 37/517 |
