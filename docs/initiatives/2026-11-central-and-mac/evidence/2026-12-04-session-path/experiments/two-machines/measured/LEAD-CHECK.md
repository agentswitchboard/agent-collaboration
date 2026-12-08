# Lead check: two machines on one phone link, first measured pass (primary link, seeds 1 to 9)

Checked 2026-12-05 02:20 by the M3/M4 Lead. The helper (exp-two-machines, a Claude helper) reported its tables as text; its per-run summaries (162 runs) and its own table file are beside this file, with the merged test design. Raw rows are on the spare Mac in the helper's scratch folder and mirrored on this Mac under the session's research folder.

## The test, in plain words

A test phone is connected directly to two test machines over one link. At 7 s the link's speed falls tenfold (2,560 to 256 KiB/s; 20 ms each way, no loss, one deep queue). At 8 s the phone switches its view from a session on machine A to one on machine B. Both machines are also sending 4 MiB of older history. The question: can the two ends keep A's stale work from delaying B, with nothing in the middle that knows what is in view?

- **B alone**: no machine A (the yardstick). Variants of it apply each arm's own rule to B alone, so an arm is compared with the right control.
- **Focus only**: each machine knows whether it is in view and paces the rest as background. No shared budget.
- **Rate from the phone**: every 50 ms the phone grants each machine a rate, 85% to the view and 15% to the rest. (My proposal.)
- **Credit from the phone**: the phone keeps a ledger of bytes it has authorised and not yet applied: 48 KiB for the view, 16 KiB for the other machine, 32 KiB held back for the next switch. (The challenger's proposal.)
- **States only**: a machine with nothing in view sends states and no history.
- **A scheduler at the queue itself** that knows the view and the true rate: not something the decided topology has; a yardstick.
- "Shallow": at most 16 KiB handed to QUIC ahead per connection.

## What I did myself

1. **Recomputed every gate from the 162 per-run summaries** with my own script. All equal to the helper's, except the 95th-percentile figure for focus-only (838 ms by my percentile rule on nine samples, 636 by the helper's); it fails the gate either way.
2. **Recomputed five runs from their raw phone rows** (the time from the switch to the first applied window of B, and the action-outcome read): equal to the summaries to 0.1 ms in all five.
3. No run timed out; none showed a wrong target, a stale view applied or a queue overflow. Load 6 to 14; the shaper's lateness at the slow one in a hundred at most 4.1 ms.

| Arrangement | Switch to a fresh view of B, typical (ms) | Against its matched control | Time more than 250 ms behind in the next 10 s, against control (ms) | Background history, as a share of B alone's rate |
|---|---|---|---|---|
| B alone | 384 | | | 100% |
| Focus only | 682 | +299 | +7,414 | 165% |
| Rate from the phone | 728 | +539 (against B alone under the same rule: 186) | +469 | 47% |
| Rate from the phone, shallow | 570 | +384 | +311 | 31% |
| **Credit from the phone** | **208** | **+13** (control 196) | -60 | **26%** |
| Credit from the phone, shallow | 284 | +82 | +26 | 26% |
| States only | 409 | +26 | +1,411 | 101% |
| Scheduler at the queue | 479 | +94 | +7,414 | 164% |
| Scheduler at the queue, B's own history held to 16 KiB | 479 | +93 | +719 | 123% |

## What I accept

- **Credit from the phone protected the switch.** With machine A present it cost 13 ms at the typical case and 43 ms at worst over the same rule with A absent, and it met all four delay gates. It was quicker than "B alone" in absolute terms because the same rule also holds back B's own history.
- **Its price is slow background history:** about a quarter of the rate B alone gets, failing the "background still served" gate (half).
- **A rate from the phone, which I proposed and predicted would protect the view, did worst on the switch** (+343 to +539 ms) and starved the background too. My prediction lost; the challenger's (the rate reacts too slowly and A's lease has not expired; credit beats it on the first switch and may fail on background service) held on this link.
- **Focus only fails every delay gate.**
- Even a scheduler sitting at the queue missed the outcome gate by 2 to 12 ms, so the gates are tight.

## Limits

- Nine seeds, one link (no loss, a tenfold speed fall just before the switch). The lossy phone link is running. The design calls for 30 trials for the deciding arms; this is the first pass.
- Test machines and a test phone, measured to "the gateway applied it", not a screen. The forwarding-relay arms in the design are outside the decided topology and were not run.
- One unreadable line in one raw file (skipped).

## Added 02:21: the helper's timing table and its reading

The helper's timing table (median, slow one in ten, worst per arrangement) arrived after this check; its medians equal the ones I recomputed above. Its reading of why the rate arrangement lost, labelled inferred and not checked by me: B's first byte arrived 455 ms after the switch with 62 KiB of A's bytes in the queue, and the phone's estimate of the link's speed had halved down to its 64 KiB/s floor after the fall, so the view's 85% share was 85% of a low figure; B alone under the same rule opened in 186 ms. That is a finding about this estimator just after a sudden fall, not about every possible rate rule.

## Added 03:15: the lossy phone link, seeds 1 to 6. It does not hold there

108 runs (`p1l-runs.jsonl`) on the phone-grade link used all night (300 ms round trip, about 5% loss in bursts, 256 KiB/s, a 64 KB queue). Recomputed by me from the per-run summaries: medians, the "behind" and outcome gates equal the helper's; the 95th-percentile gate differs by my percentile rule on six samples and fails either way. No timeouts or correctness failures; load 5 to 23.

| Arrangement | Switch to a fresh view of B, typical / worst (ms) | Against its matched control, paired | Worst wait for a page of history, typical (ms) |
|---|---|---|---|
| B alone | 571 / 827 | | 814 |
| Focus only | 781 / 1,108 | +170 | 1,431 |
| Rate from the phone | 1,240 / 1,698 | +245 (against the same rule with A absent: 1,017) | 6,674 |
| **Credit from the phone** | **969 / 1,495** | **+409** (control 478) | 1,264 |
| Credit from the phone, shallow | 1,168 / 1,807 | -77 (control 1,262) | 9,067 |
| States only | 477 / 876 | -25 | 915 |
| Scheduler at the queue, B's own history held | 727 / 906 | +40 against its control, +33 against B alone | 850 |

- **The credit that protected the switch on the link with no loss did not on the lossy one:** 409 ms later than the same rule with machine A absent, and it fails three of the delay gates.
- **Nothing passed against its matched control on this link, the yardstick scheduler included.** The helper's reading (inferred, six seeds, wide spread): with a 64 KB queue the other machine's bytes at the moment of the switch are small, and the delay is dominated by recovering lost packets at 300 ms a round trip plus each rule's own limits. The shallow and credit rules starve history pages (9 to 11 s for the worst page).
- **States only** gave the quickest switch here (477 ms) and the slowest action-outcome read.
- Primary link with seed 10 added: every verdict unchanged (the helper's; `p1p10-runs.jsonl`, not recomputed by me).

So the first-pass conclusion narrows: a byte credit kept by the phone protects a switch between machines when the link is clean and its speed falls; on a lossy link, in six seeds, none of the arrangements tested did, and the test's targets may be tighter than that link allows. Lossy seeds 7 to 10 and the 30-seed pass are still to come.

## Added 03:15: how the design's own rule reads these results

The merged design said, before any run, that "the tested direct policies cannot protect the view" may be claimed only if both phone-side policies fail on a link where the yardstick passes; and that if even the yardstick cannot protect the view, the fault is in the workload or the instruments. By that rule: on the clean link the claim cannot be made (the credit passes every delay gate); on the lossy link there is **no verdict**, because the yardstick itself fails against its matched control. Read strictly, the yardstick also misses one clean-link gate by 2 ms. The helper's own predictions: five held, six failed, two untested (its list is in its message of 03:15).
