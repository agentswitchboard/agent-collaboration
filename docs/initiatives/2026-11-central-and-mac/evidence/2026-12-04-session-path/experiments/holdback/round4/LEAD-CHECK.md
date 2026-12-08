# Lead check: hold-back Sol round 4 (the way back to live text; items bigger than the window)

Written 2026-12-04 23:50 EST by the Lead. The Sol's report is [FINDINGS.md](FINDINGS.md); its code, binaries and raw rows stay in the working folder `tmp/2026-12-04-experiments/sol-holdback/round4/`.

## What I reran myself

| Case | Command | My result | The Sol's row | Same? |
| --- | --- | --- | --- | --- |
| 2 MB tool result, credit returned only when the whole item is in | `./bin/oversize` quinn tool whole | stopped at 61,440 B staged, never published | 61,440 B, unpublished | yes |
| Same item, credit returned as each block is staged | quinn tool prefix | 2,000,000 B published | full bytes | yes |
| Same item, connection replaced part way | quinn tool resume | resumed at 16,384 B, sent the remaining 1,983,616 B | 16,384 → 1,983,616 | yes |
| 300 KB text with multi-byte characters, cut part way (quiche) | quiche utf8 resume | 4,096 B staged, 4,094 B decodable, 2 bytes carried, completed 300,000 B | same | yes |
| Phone link, quinn Cubic, seed 29, old connection still charged: recovery starts from a checked view position, no extra room | `./bin/compose-reserve quinn cubic phone 'ninth:replace:backlog:clear:anchor:retain' 29` | first attempt gave up at its 12 s limit; the person's retry got fresh text 23.6 s after End | stale, then ok at the same times (rows 27-28 of results/reserve/quinn-base.csv) | identical times |
| Same, plus 1 KiB of urgent room kept for the recovery writer | `...:anchor:retain:reserve` | first attempt fresh 18.6 s after End | ok at 229,459 ms (quinn-extra.csv) | identical |
| Same link, recovery replays the old unsaved backlog instead | `ninth:replace:backlog:clear` | stale after the first attempt and still stale after the retry, 32.1 s after End | stale twice (results/backlog/quinn-replay.csv) | identical |

Times in the last three rows are measured from the End key on a simulated clock. The fixture waits its original 8 s End window before the recovery step starts, and each recovery attempt is limited to 12 s; both are test settings, not design values. So the recovery step itself took 10.6 s with the reserve.

## What I did not rerun

- The five "natural" phone journeys (20 runs) and the three extra Cubic repeats behind "3 of 3 with a checked position, 1 of 3 with replay". Those counts are the Sol's.
- The quiche rows. I read them in its result files (quiche BBR v2: first attempt fresh at 2.9 s with the reserve, stale then fresh without it) but did not run them.
- The remaining 26 oversize cases and the corrupted-block controls.

## What it means

- The Sol's bet that a finite recovery can be a guarantee **lost**: when both attempts lose the route, nothing gets through. The honest end state is a view that says it is stale and read-only, with a retry.
- Three things made recovery work on the first attempt in the reruns: start a new replacement per incident (do not reuse the slot a page repair already used); start live text from a position the device has already checked rather than replaying the unsaved backlog; keep about 1 KiB of urgent room for the recovery writer that history can never use.
- An item bigger than the window never arrives if credit comes back only when the whole item is in. Credit has to come back as each block is staged. The device must keep "bytes staged" and "bytes decodable" as two positions because a cut can land inside a character.
- Not shown: what the unchanged client shows for "stale, read-only, retry"; a real network's knowledge of when an old connection is retired.
