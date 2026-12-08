# Ninth-requirement and oversized-item measurements

OBSERVED — Values are virtual milliseconds unless noted. Times in the recovery tables start at End. Zero for an action cut means it was already observed when End occurred. A dash means the target was pending at cutoff. Replay and anchor are separate policies. Cases that were already current made no recovery attempt. [Definitions](FINDINGS.md)

## Accepted binary replays

| Case | Compare | Three pages | Focus B | Home | Bottom | Both logs | Raw |
| --- | --- | --- | --- | --- | --- | --- | --- |
| quinn-29 | identical | 4119 → 4119 | focus_window_needs_retry → focus_window_needs_retry | 72351 → 72351 | 576 → 576 | 0 → 0 | [CSV](results/replay/quinn-29.csv) |
| quinn-83 | identical | 4577 → 4577 | focus_window_needs_retry → focus_window_needs_retry | home_needs_coverage → home_needs_coverage | 315 → 315 | 0 → 0 | [CSV](results/replay/quinn-83.csv) |
| quiche-29 | varied | reading_needs_coverage → reading_needs_coverage | 5508 → focus_window_needs_retry | 32005 → 39936 | tail_needs_replay → tail_needs_replay | action_log_needs_replay → action_log_needs_replay | [CSV](results/replay/quiche-29.csv) |
| quiche-83 | varied | reading_needs_coverage → reading_needs_coverage | focus_window_needs_retry → focus_window_needs_retry | home_needs_coverage → home_needs_coverage | 392 → tail_needs_replay | 0 → action_log_needs_replay | [CSV](results/replay/quiche-83.csv) |
| quiche-181 | varied | reading_needs_coverage → reading_needs_coverage | focus_window_needs_retry → focus_window_needs_retry | home_needs_coverage → 88503 | tail_needs_replay → tail_needs_replay | action_log_needs_replay → action_log_needs_replay | [CSV](results/replay/quiche-181.csv) |

## Natural five-case policy comparison

| Case | First attempt | Retry | Terminal | Fresh | Phone action | Laptop action | First stale | Elapsed | Trace |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quiche-181-auto | replacement | stale | stale_read_only | — | 16104 | 0 | 27000 | 39050 | [trace](results/ninth/quiche-181-auto.trace) |
| quiche-181-off | none | none | current | 347 | 0 | 0 | — | 347 | [trace](results/ninth/quiche-181-off.trace) |
| quiche-181-replace | none | none | current | 706 | 0 | 0 | — | 706 | [trace](results/ninth/quiche-181-replace.trace) |
| quiche-181-scope | none | none | current | 455 | 0 | 0 | — | 455 | [trace](results/ninth/quiche-181-scope.trace) |
| quiche-29-auto | none | none | current | 383 | 0 | 0 | — | 383 | [trace](results/ninth/quiche-29-auto.trace) |
| quiche-29-off | none | none | current | 683 | 0 | 0 | — | 683 | [trace](results/ninth/quiche-29-off.trace) |
| quiche-29-replace | none | none | current | 363 | 0 | 0 | — | 363 | [trace](results/ninth/quiche-29-replace.trace) |
| quiche-29-scope | scoped | current | current | 28630 | 16422 | 0 | 27000 | 28630 | [trace](results/ninth/quiche-29-scope.trace) |
| quiche-83-auto | none | none | current | 574 | 0 | 0 | — | 574 | [trace](results/ninth/quiche-83-auto.trace) |
| quiche-83-off | none | none | current | 408 | 0 | 0 | — | 408 | [trace](results/ninth/quiche-83-off.trace) |
| quiche-83-replace | replacement | stale | stale_read_only | — | 16121 | 0 | 27000 | 39050 | [trace](results/ninth/quiche-83-replace.trace) |
| quiche-83-scope | scoped | stale | stale_read_only | — | 16427 | 0 | 27000 | 39050 | [trace](results/ninth/quiche-83-scope.trace) |
| quinn-29-auto | none | none | current | 576 | 0 | 0 | — | 576 | [trace](results/ninth/quinn-29-auto.trace) |
| quinn-29-off | none | none | current | 576 | 0 | 0 | — | 576 | [trace](results/ninth/quinn-29-off.trace) |
| quinn-29-replace | none | none | current | 576 | 0 | 0 | — | 576 | [trace](results/ninth/quinn-29-replace.trace) |
| quinn-29-scope | none | none | current | 576 | 0 | 0 | — | 576 | [trace](results/ninth/quinn-29-scope.trace) |
| quinn-83-auto | none | none | current | 315 | 0 | 0 | — | 315 | [trace](results/ninth/quinn-83-auto.trace) |
| quinn-83-off | none | none | current | 315 | 0 | 0 | — | 315 | [trace](results/ninth/quinn-83-off.trace) |
| quinn-83-replace | none | none | current | 315 | 0 | 0 | — | 315 | [trace](results/ninth/quinn-83-replace.trace) |
| quinn-83-scope | none | none | current | 315 | 0 | 0 | — | 315 | [trace](results/ninth/quinn-83-scope.trace) |

## Home abandoned after an earlier page replacement

| Case | First attempt | Retry | Terminal | Fresh | Phone action | Laptop action | First stale | Elapsed | Trace |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quiche-association-auto | replacement | none | current | 9660 | 0 | 0 | — | 9660 | [trace](results/combo/quiche-association-auto.trace) |
| quiche-association-legacy | none | none | original_named_stop | — | 0 | 0 | — | 20000 | [trace](results/combo/quiche-association-legacy.trace) |
| quiche-association-off | none | none | original_named_stop | — | 0 | 0 | — | 8000 | [trace](results/combo/quiche-association-off.trace) |
| quiche-association-replace | replacement | none | current | 9660 | 0 | 0 | — | 9660 | [trace](results/combo/quiche-association-replace.trace) |
| quiche-association-scope | scoped | current | current | 22006 | 0 | 0 | 20000 | 22006 | [trace](results/combo/quiche-association-scope.trace) |
| quiche-lane-auto | replacement | none | current | 9660 | 0 | 0 | — | 9660 | [trace](results/combo/quiche-lane-auto.trace) |
| quiche-lane-legacy | none | none | current | 10420 | 0 | 0 | — | 10420 | [trace](results/combo/quiche-lane-legacy.trace) |
| quiche-lane-off | none | none | original_named_stop | — | 0 | 0 | — | 8000 | [trace](results/combo/quiche-lane-off.trace) |
| quiche-lane-replace | replacement | none | current | 9660 | 0 | 0 | — | 9660 | [trace](results/combo/quiche-lane-replace.trace) |
| quiche-lane-scope | scoped | none | current | 10420 | 0 | 0 | — | 10420 | [trace](results/combo/quiche-lane-scope.trace) |
| quinn-association-auto | replacement | none | current | 9170 | 0 | 0 | — | 9170 | [trace](results/combo/quinn-association-auto.trace) |
| quinn-association-legacy | none | none | original_named_stop | — | 0 | 0 | — | 20000 | [trace](results/combo/quinn-association-legacy.trace) |
| quinn-association-off | none | none | original_named_stop | — | 0 | 0 | — | 8000 | [trace](results/combo/quinn-association-off.trace) |
| quinn-association-replace | replacement | none | current | 9170 | 0 | 0 | — | 9170 | [trace](results/combo/quinn-association-replace.trace) |
| quinn-association-scope | scoped | current | current | 21524 | 0 | 0 | 20000 | 21524 | [trace](results/combo/quinn-association-scope.trace) |
| quinn-lane-auto | replacement | none | current | 9170 | 0 | 0 | — | 9170 | [trace](results/combo/quinn-lane-auto.trace) |
| quinn-lane-legacy | none | none | current | 9668 | 0 | 0 | — | 9668 | [trace](results/combo/quinn-lane-legacy.trace) |
| quinn-lane-off | none | none | original_named_stop | — | 0 | 0 | — | 8000 | [trace](results/combo/quinn-lane-off.trace) |
| quinn-lane-replace | replacement | none | current | 9170 | 0 | 0 | — | 9170 | [trace](results/combo/quinn-lane-replace.trace) |
| quinn-lane-scope | scoped | none | current | 9668 | 0 | 0 | — | 9668 | [trace](results/combo/quinn-lane-scope.trace) |

## First attempt and retry under fades

| Case | First attempt | Retry | Terminal | Fresh | Phone action | Laptop action | First stale | Elapsed | Trace |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quiche-both-fade | replacement | stale | stale_read_only | — | 0 | 0 | 20000 | 32050 | [trace](results/final-loss/quiche-both-fade.trace) |
| quiche-first-fade | replacement | current | current | 22014 | 0 | 0 | 20000 | 22014 | [trace](results/final-loss/quiche-first-fade.trace) |
| quinn-both-fade | replacement | stale | stale_read_only | — | 0 | 0 | 20000 | 32050 | [trace](results/final-loss/quinn-both-fade.trace) |
| quinn-first-fade | replacement | current | current | 21524 | 0 | 0 | 20000 | 21524 | [trace](results/final-loss/quinn-first-fade.trace) |

## Same controlled backlog with replay or a validated view anchor

| Case | First attempt | Retry | Terminal | Fresh | Phone action | Laptop action | First stale | Elapsed | Trace |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quiche-anchor | replacement | none | current | 11001 | 0 | 0 | — | 11001 | [trace](results/backlog/quiche-anchor.trace) |
| quiche-replay | replacement | none | current | 18972 | 0 | 0 | — | 18972 | [trace](results/backlog/quiche-replay.trace) |
| quinn-anchor | replacement | none | current | 14022 | 0 | 0 | — | 14022 | [trace](results/backlog/quinn-anchor.trace) |
| quinn-replay | replacement | stale | stale_read_only | — | 0 | 0 | 20000 | 32050 | [trace](results/backlog/quinn-replay.trace) |

## Natural replay and anchor repetitions

| Case | First attempt | Retry | Terminal | Fresh | Phone action | Laptop action | First stale | Elapsed | Trace |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quiche-181-anchor-1 | none | none | current | 860 | 0 | 0 | — | 860 | [trace](results/anchor/quiche-181-anchor-1.trace) |
| quiche-181-anchor-3 | replacement | none | current | 21335 | 16085 | 0 | — | 21335 | [trace](results/anchor/quiche-181-anchor-3.trace) |
| quiche-181-replay-1 | none | none | current | 782 | 0 | 0 | — | 782 | [trace](results/anchor/quiche-181-replay-1.trace) |
| quiche-181-replay-2 | none | none | current | 341 | 0 | 0 | — | 341 | [trace](results/anchor/quiche-181-replay-2.trace) |
| quiche-181-replay-3 | none | none | current | 410 | 0 | 0 | — | 410 | [trace](results/anchor/quiche-181-replay-3.trace) |
| quiche-29-anchor-1 | none | none | current | 453 | 0 | 0 | — | 453 | [trace](results/anchor/quiche-29-anchor-1.trace) |
| quiche-29-anchor-2 | none | none | current | 311 | 0 | 0 | — | 311 | [trace](results/anchor/quiche-29-anchor-2.trace) |
| quiche-29-anchor-3 | none | none | current | 498 | 0 | 0 | — | 498 | [trace](results/anchor/quiche-29-anchor-3.trace) |
| quiche-29-replay-1 | none | none | current | 1247 | 0 | 0 | — | 1247 | [trace](results/anchor/quiche-29-replay-1.trace) |
| quiche-29-replay-2 | none | none | current | 323 | 0 | 0 | — | 323 | [trace](results/anchor/quiche-29-replay-2.trace) |
| quiche-29-replay-3 | none | none | current | 356 | 0 | 0 | — | 356 | [trace](results/anchor/quiche-29-replay-3.trace) |
| quiche-83-anchor-1 | replacement | none | current | 20859 | 16099 | 0 | — | 20859 | [trace](results/anchor/quiche-83-anchor-1.trace) |
| quiche-83-anchor-2 | replacement | none | current | 21177 | 16387 | 0 | — | 21177 | [trace](results/anchor/quiche-83-anchor-2.trace) |
| quiche-83-anchor-3 | none | none | current | 466 | 0 | 0 | — | 466 | [trace](results/anchor/quiche-83-anchor-3.trace) |
| quiche-83-replay-1 | replacement | current | current | 33777 | 16869 | 0 | 27000 | 33777 | [trace](results/anchor/quiche-83-replay-1.trace) |
| quiche-83-replay-2 | replacement | stale | stale_read_only | — | 17634 | 0 | 27000 | 39050 | [trace](results/anchor/quiche-83-replay-2.trace) |
| quiche-83-replay-3 | replacement | stale | stale_read_only | — | 24079 | 0 | 27000 | 39050 | [trace](results/anchor/quiche-83-replay-3.trace) |
| quinn-29-anchor-1 | none | none | current | 576 | 0 | 0 | — | 576 | [trace](results/anchor/quinn-29-anchor-1.trace) |
| quinn-29-anchor-2 | none | none | current | 576 | 0 | 0 | — | 576 | [trace](results/anchor/quinn-29-anchor-2.trace) |
| quinn-29-anchor-3 | none | none | current | 576 | 0 | 0 | — | 576 | [trace](results/anchor/quinn-29-anchor-3.trace) |
| quinn-29-replay-1 | none | none | current | 576 | 0 | 0 | — | 576 | [trace](results/anchor/quinn-29-replay-1.trace) |
| quinn-29-replay-2 | none | none | current | 576 | 0 | 0 | — | 576 | [trace](results/anchor/quinn-29-replay-2.trace) |
| quinn-29-replay-3 | none | none | current | 576 | 0 | 0 | — | 576 | [trace](results/anchor/quinn-29-replay-3.trace) |
| quinn-83-anchor-1 | none | none | current | 315 | 0 | 0 | — | 315 | [trace](results/anchor/quinn-83-anchor-1.trace) |
| quinn-83-anchor-2 | none | none | current | 315 | 0 | 0 | — | 315 | [trace](results/anchor/quinn-83-anchor-2.trace) |
| quinn-83-anchor-3 | none | none | current | 315 | 0 | 0 | — | 315 | [trace](results/anchor/quinn-83-anchor-3.trace) |
| quinn-83-replay-1 | none | none | current | 315 | 0 | 0 | — | 315 | [trace](results/anchor/quinn-83-replay-1.trace) |
| quinn-83-replay-2 | none | none | current | 315 | 0 | 0 | — | 315 | [trace](results/anchor/quinn-83-replay-2.trace) |
| quinn-83-replay-3 | none | none | current | 315 | 0 | 0 | — | 315 | [trace](results/anchor/quinn-83-replay-3.trace) |

## Additional quiche same-seed reruns

| Case | First attempt | Retry | Terminal | Fresh | Phone action | Laptop action | First stale | Elapsed | Trace |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quiche-181-1 | none | none | current | 809 | 0 | 0 | — | 809 | [trace](results/diagnostic/quiche-181-1.trace) |
| quiche-181-2 | none | none | current | 489 | 0 | 0 | — | 489 | [trace](results/diagnostic/quiche-181-2.trace) |
| quiche-181-3 | none | none | current | 353 | 0 | 0 | — | 353 | [trace](results/diagnostic/quiche-181-3.trace) |

## Withheld retirement receipt and additional urgent allowance

| Case | First attempt | Retry | Terminal | Fresh | Phone action | Laptop action | First stale | Elapsed | Trace |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quinn-base | replacement | current | current | 23608 | 0 | 0 | 20000 | 23608 | [trace](results/reserve/quinn-base.trace) |
| quinn-extra | replacement | none | current | 18565 | 0 | 0 | — | 18565 | [trace](results/reserve/quinn-extra.trace) |
| quiche-base | replacement | current | current | 23217 | 0 | 0 | 20000 | 23217 | [trace](results/reserve/quiche-base.trace) |
| quiche-extra | replacement | none | current | 11001 | 0 | 0 | — | 11001 | [trace](results/reserve/quiche-extra.trace) |

## Tail-scoped removal of the old-debt guard

| Stack | Charged bytes | Virtual time ms | Raw |
| --- | --- | --- | --- |
| quinn | 65573 | 221550 | [red](results/reserve/quinn-red.err) |
| quiche | 65573 | 156384 | [red](results/reserve/quiche-red.err) |

## Producer or consumer command failures
- UNRESOLVED — anchor/quiche-181-anchor-2 · Error: slot=0 at=49100 producer/consumer  Caused by:     InvalidState

## Oversized item staging

| Stack/link | Item | Policy | Total | Staged first | UTF-8 complete first | Carry | First ms | Resume offset | Resume body | Resume ms | Published | CSV |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quiche/bbr2 capped | message | prefix | 300000 | 300000 | 300000 | 0 | 616 | 0 | 0 | 0 | true | [CSV](results/items/quiche-bbr2-capped-message-prefix.csv) |
| quiche/bbr2 capped | message | resume | 300000 | 16384 | 16384 | 0 | 122 | 16384 | 283616 | 582 | true | [CSV](results/items/quiche-bbr2-capped-message-resume.csv) |
| quiche/bbr2 capped | message | whole | 300000 | 61440 | 61440 | 0 | 7000 | 0 | 0 | 0 | false | [CSV](results/items/quiche-bbr2-capped-message-whole.csv) |
| quiche/bbr2 capped | tool | prefix | 2000000 | 2000000 | 2000000 | 0 | 3378 | 0 | 0 | 0 | true | [CSV](results/items/quiche-bbr2-capped-tool-prefix.csv) |
| quiche/bbr2 capped | tool | resume | 2000000 | 16384 | 16384 | 0 | 122 | 16384 | 1983616 | 3362 | true | [CSV](results/items/quiche-bbr2-capped-tool-resume.csv) |
| quiche/bbr2 capped | tool | whole | 2000000 | 61440 | 61440 | 0 | 7000 | 0 | 0 | 0 | false | [CSV](results/items/quiche-bbr2-capped-tool-whole.csv) |
| quiche/bbr2 capped | utf8 | prefix | 300000 | 300000 | 300000 | 0 | 616 | 0 | 0 | 0 | true | [CSV](results/items/quiche-bbr2-capped-utf8-prefix.csv) |
| quiche/bbr2 capped | utf8 | resume | 300000 | 4096 | 4094 | 2 | 56 | 4096 | 295904 | 611 | true | [CSV](results/items/quiche-bbr2-capped-utf8-resume.csv) |
| quiche/bbr2 capped | utf8 | whole | 300000 | 61440 | 61440 | 0 | 7000 | 0 | 0 | 0 | false | [CSV](results/items/quiche-bbr2-capped-utf8-whole.csv) |
| quiche/bbr2 phone | message | resume | 300000 | 16384 | 16384 | 0 | 705 | 16384 | 283616 | 3442 | true | [CSV](results/items/quiche-bbr2-phone-message-resume.csv) |
| quiche/bbr2 phone | tool | resume | 2000000 | 16384 | 16384 | 0 | 705 | 16384 | 1983616 | 25844 | true | [CSV](results/items/quiche-bbr2-phone-tool-resume.csv) |
| quiche/bbr2 phone | utf8 | resume | 300000 | 4096 | 4094 | 2 | 318 | 4096 | 295904 | 3526 | true | [CSV](results/items/quiche-bbr2-phone-utf8-resume.csv) |
| quiche/cubic capped | message | prefix | 300000 | 300000 | 300000 | 0 | 578 | 0 | 0 | 0 | true | [CSV](results/items/quiche-cubic-capped-message-prefix.csv) |
| quiche/cubic capped | message | resume | 300000 | 16384 | 16384 | 0 | 110 | 16384 | 283616 | 561 | true | [CSV](results/items/quiche-cubic-capped-message-resume.csv) |
| quiche/cubic capped | message | whole | 300000 | 61440 | 61440 | 0 | 7000 | 0 | 0 | 0 | false | [CSV](results/items/quiche-cubic-capped-message-whole.csv) |
| quiche/cubic capped | tool | prefix | 2000000 | 2000000 | 2000000 | 0 | 3357 | 0 | 0 | 0 | true | [CSV](results/items/quiche-cubic-capped-tool-prefix.csv) |
| quiche/cubic capped | tool | resume | 2000000 | 16384 | 16384 | 0 | 110 | 16384 | 1983616 | 3319 | true | [CSV](results/items/quiche-cubic-capped-tool-resume.csv) |
| quiche/cubic capped | tool | whole | 2000000 | 61440 | 61440 | 0 | 7000 | 0 | 0 | 0 | false | [CSV](results/items/quiche-cubic-capped-tool-whole.csv) |
| quiche/cubic capped | utf8 | prefix | 300000 | 300000 | 300000 | 0 | 578 | 0 | 0 | 0 | true | [CSV](results/items/quiche-cubic-capped-utf8-prefix.csv) |
| quiche/cubic capped | utf8 | resume | 300000 | 4096 | 4094 | 2 | 56 | 4096 | 295904 | 573 | true | [CSV](results/items/quiche-cubic-capped-utf8-resume.csv) |
| quiche/cubic capped | utf8 | whole | 300000 | 61440 | 61440 | 0 | 7000 | 0 | 0 | 0 | false | [CSV](results/items/quiche-cubic-capped-utf8-whole.csv) |
| quinn/bbr capped | message | prefix | 300000 | 300000 | 300000 | 0 | 511 | 0 | 0 | 0 | true | [CSV](results/items/quinn-bbr-capped-message-prefix.csv) |
| quinn/bbr capped | message | resume | 300000 | 16384 | 16384 | 0 | 68 | 16384 | 283616 | 490 | true | [CSV](results/items/quinn-bbr-capped-message-resume.csv) |
| quinn/bbr capped | message | whole | 300000 | 61440 | 61440 | 0 | 7000 | 0 | 0 | 0 | false | [CSV](results/items/quinn-bbr-capped-message-whole.csv) |
| quinn/bbr capped | tool | prefix | 2000000 | 2000000 | 2000000 | 0 | 3286 | 0 | 0 | 0 | true | [CSV](results/items/quinn-bbr-capped-tool-prefix.csv) |
| quinn/bbr capped | tool | resume | 2000000 | 16384 | 16384 | 0 | 68 | 16384 | 1983616 | 3269 | true | [CSV](results/items/quinn-bbr-capped-tool-resume.csv) |
| quinn/bbr capped | tool | whole | 2000000 | 61440 | 61440 | 0 | 7000 | 0 | 0 | 0 | false | [CSV](results/items/quinn-bbr-capped-tool-whole.csv) |
| quinn/bbr capped | utf8 | prefix | 300000 | 300000 | 300000 | 0 | 511 | 0 | 0 | 0 | true | [CSV](results/items/quinn-bbr-capped-utf8-prefix.csv) |
| quinn/bbr capped | utf8 | resume | 300000 | 4096 | 4094 | 2 | 56 | 4096 | 295904 | 507 | true | [CSV](results/items/quinn-bbr-capped-utf8-resume.csv) |
| quinn/bbr capped | utf8 | whole | 300000 | 61440 | 61440 | 0 | 7000 | 0 | 0 | 0 | false | [CSV](results/items/quinn-bbr-capped-utf8-whole.csv) |
| quinn/bbr phone | message | resume | 300000 | 16384 | 16384 | 0 | 367 | 16384 | 283616 | 3079 | true | [CSV](results/items/quinn-bbr-phone-message-resume.csv) |
| quinn/bbr phone | tool | resume | 2000000 | 16384 | 16384 | 0 | 367 | 16384 | 1983616 | 18188 | true | [CSV](results/items/quinn-bbr-phone-tool-resume.csv) |
| quinn/bbr phone | utf8 | resume | 300000 | 4096 | 4094 | 2 | 318 | 4096 | 295904 | 3079 | true | [CSV](results/items/quinn-bbr-phone-utf8-resume.csv) |
| quinn/cubic capped | message | prefix | 300000 | 300000 | 300000 | 0 | 573 | 0 | 0 | 0 | true | [CSV](results/items/quinn-cubic-capped-message-prefix.csv) |
| quinn/cubic capped | message | resume | 300000 | 16384 | 16384 | 0 | 111 | 16384 | 283616 | 557 | true | [CSV](results/items/quinn-cubic-capped-message-resume.csv) |
| quinn/cubic capped | message | whole | 300000 | 61440 | 61440 | 0 | 7000 | 0 | 0 | 0 | false | [CSV](results/items/quinn-cubic-capped-message-whole.csv) |
| quinn/cubic capped | tool | prefix | 2000000 | 2000000 | 2000000 | 0 | 3327 | 0 | 0 | 0 | true | [CSV](results/items/quinn-cubic-capped-tool-prefix.csv) |
| quinn/cubic capped | tool | resume | 2000000 | 16384 | 16384 | 0 | 111 | 16384 | 1983616 | 3311 | true | [CSV](results/items/quinn-cubic-capped-tool-resume.csv) |
| quinn/cubic capped | tool | whole | 2000000 | 61440 | 61440 | 0 | 7000 | 0 | 0 | 0 | false | [CSV](results/items/quinn-cubic-capped-tool-whole.csv) |
| quinn/cubic capped | utf8 | prefix | 300000 | 300000 | 300000 | 0 | 573 | 0 | 0 | 0 | true | [CSV](results/items/quinn-cubic-capped-utf8-prefix.csv) |
| quinn/cubic capped | utf8 | resume | 300000 | 4096 | 4094 | 2 | 56 | 4096 | 295904 | 569 | true | [CSV](results/items/quinn-cubic-capped-utf8-resume.csv) |
| quinn/cubic capped | utf8 | whole | 300000 | 61440 | 61440 | 0 | 7000 | 0 | 0 | 0 | false | [CSV](results/items/quinn-cubic-capped-utf8-whole.csv) |
