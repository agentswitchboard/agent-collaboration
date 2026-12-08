# Lead check: is quiche's hard-cut stall known, and fixable from our side?

Written 2026-12-05 01:06 EST by the Lead. Two Sol sessions worked on this and neither could hold a turn for more than a few minutes; the second ended in a broken state after running its arms and before writing them all up. So this note is the write-up. Their partial reports are beside it; the runs are in `tmp/2026-12-04-experiments/sol-quiche-b/runs/` (12 cells per arm: capped and phone links, Cubic and BBR v2, seeds 29, 83, 181) and the binaries in `.../sol-quiche-b/bin/`.

## Upstream, read by me from the project's own records as fetched (`tmp/.../sol-quiche/round3/upstream/`)

- Issue 2452, "Control frames not marked as lost on old path after migration": open, created 2026-04-27, last updated 2026-11-24.
- Pull request 2454, "Fix control frames not marked as lost on old path after migration": open, not merged. It changes six files; the recovery change is about 45 lines in two files.
- Pull request 2826, "path: release connection IDs after migration": open, not merged, created 2026-10-12.
- Main branch head 499e8a28, 2026-11-27: the commit our earlier source reading used. The newest release is 0.30.1 (the Sol's reading of the release list; I did not open that file).

## Every arm, summarised by me from the 84 run logs (the last "result" line of each)

| Arm on a hard cut | Page finished | Time to finish | Bytes sent again |
| --- | --- | --- | --- |
| quiche 0.30.1 as it is | 0 of 12 | never (18 s limit) | 2.3 to 16 KB |
| Ask quiche to check the old path again | 0 of 12 | never | 2.3 to 16 KB |
| Retire the old path's connection id, at the device, at the machine, or at both | 0 of 12 each | never | 2.3 to 16 KB |
| Ask for the missing part on a fresh stream of the same connection | 12 of 12 | 1.7 to 7.1 s | 132 to 156 KB (about the whole page) |
| quiche with a local patch (43 lines added, 44 removed, two files, taken from pull request 2454's recovery change) | 12 of 12 | 0.3 to 4.6 s | 7 to 23 KB |

## What I reran myself with those binaries (all exit 0, simulated clock)

| Cell | Mine | The Sol's log |
| --- | --- | --- |
| patched, capped, Cubic, 29 | finished 302 ms, 7,008 B resent | 302, 7,008 |
| patched, phone, Cubic, 29 | 2,326 ms, 16,148 B | 2,326, 16,148 |
| patched, phone, BBR v2, 83 | 2,538 ms, 23,475 B | 2,538, 23,478 |
| fresh stream, phone, Cubic, 29 | 5,598 ms, 148,739 B | 5,598, 148,739 |
| fresh stream, capped, BBR v2, 181 | 1,684 ms, 132,327 B | 1,684, 132,327 |
| check the old path again, phone, Cubic, 29 | never | never |
| retire at both ends, capped, Cubic, 29 | never | never |
| unpatched control, phone, Cubic, 29 | never | never |

For comparison, quinn on the same hard cut (round 2, rerun by me): 303 ms capped and 2,279 ms phone with Cubic.

## Not done

- I did not read the patch line by line against the pull request, or build it myself; I ran the binary the Sol built and saw the patch file names and sizes.
- The four attempts to break quinn the same way (three cuts in a row, a cut during a loss burst, a cut with traffic the other way, a cut during the handshake) never ran.
- Whether the fresh-stream request could ask only for what the device lacks, instead of about the whole page.

## What it means

- No sequence of quiche's public calls gets the stranded data resent. That half of the bet lost.
- An application can still finish the page by asking for it again on a new stream, at the cost of sending it about twice.
- A small patch along the lines of the project's own open fix makes quiche as quick as quinn on a hard cut in these cells. Carrying it means building quiche from a patched copy until the project merges a fix.
