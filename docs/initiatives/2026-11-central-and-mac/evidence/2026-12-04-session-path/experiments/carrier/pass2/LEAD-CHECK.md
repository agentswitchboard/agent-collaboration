# Lead check: carrier comparison, second pass on the spare Mac (parts A and B)

Checked 2026-12-05 01:29 by the M3/M4 Lead. The helper (exp-carrier, a Claude helper) reported its tables as text; the per-run summaries it mirrored are beside this file (`p2-main.jsonl`, 360 runs; `p2-hist.jsonl`, 100 runs, one of which failed to start and is set aside). Raw rows are on the spare Mac in the helper's scratch folder and mirrored on this Mac under the session's research folder; they are not copied here.

## The arms, in plain words

- **R / D**: the same live update sent on a short reliable stream (R) or as a datagram (D), in the challenger's specified form: the difference from what the device applied, and nothing if it does not fit one packet.
- **NEW**: the same, but putting the newest text first when it does not fit.
- **HIST**: the plain scheme: a small repeat of the newest text, beside one stream that carries everything, with no confirmations.
- Cells: one session in view (fg); six sessions (six); six sessions with a 5 s outage (outage); first and last copy of each part dropped on purpose (lossmark); another app's bulk transfer through the same deep queue (deep-x). No stop-on-silence rule in any of them.

## What I did myself

1. **Recomputed every table in parts A and B from the per-run summaries** with my own script: medians of typical, slow one in ten and slow one in a hundred, the ranges, and every paired gap with its count of seeds. All equal to the helper's figures.
2. **Recomputed six runs from their raw send and receive rows** with my own definition of delay (time from the machine producing a revision of the text in view to the device having applied at least that much): outage R and D seed 0, outage R-NEW and D-NEW seed 3, fg R and D seed 4. Typical equal within 1 ms, slow one in a hundred within 16 ms, worst sample equal. The helper leaves out a warm-up (363 revisions a run), which is the difference.

| Cell | Arm | Slow one in a hundred, ms (median of 20 seeds, range) | Paired gap streams minus datagrams, ms | Streams worse in |
|---|---|---|---|---|
| fg | R / D | 461 (312-1038) / 464 (284-1280) | -41 | 6 of 20 |
| fg | R-NEW / D-NEW | 254 / 268 | -5 | 7 of 20 |
| fg | R-HIST / D-HIST | 205 / 206 | -1 | 8 of 20 |
| six | R / D | 668 / 566 | +82 | 12 of 20 |
| six | R-NEW / D-NEW | 236 / 239 | -2 | 6 of 20 |
| six | R-HIST / D-HIST | 234 / 233 | +3 | 11 of 20 |
| outage | R / D | 4949 / 4377 | **+456** | 16 of 20 |
| outage | R-NEW / D-NEW | 5009 / 4368 | **+547** | 20 of 20 |
| outage | R-HIST / D-HIST | 4447 / 4336 | **+111** | 17 of 20 |
| lossmark | R-HIST / D-HIST | 207 / 208 | -0.8 | 9 of 20 |
| deep-x | R-HIST / D-HIST | 1058 (903-4953) / 1044 (918-5015) | -18 (per seed -4,033 to +3,892) | 9 of 20 |

Form against form on the same carrier (fg, six): newest-first is better than the specified form by 216 and 431 ms on streams and 210 and 300 ms as datagrams, in 20 of 20 seeds each.

## What I accept

- With one or six sessions and no outage, the carrier makes no measurable difference for the plain scheme or the newest-first form. Datagrams are not needed for that.
- After a 5 s outage with no stop-on-silence rule, the stream forms are later than the datagram forms, by 0.1 s (plain scheme) to 0.5 s (the other two), in 16 to 20 of 20 seeds.
- The form of the update matters far more than the carrier.
- When another app fills the queue, the tail is set by that app: about 1 s in most runs, about 5 s in roughly a third.

## Not checked by me

- The helper's reading of why streams are later after an outage (streams opened into the dead link, 17 to 22 KB still to deliver on return). It is labelled inferred, and the series that tests it (with and without the challenger's stop rule) is still running.
- The helper's split of the deep-queue delay into the relay's queue wait plus the one-way delay (beyond-the-queue difference +0.2 ms).
- The bootstrap intervals.

## Limits

- The spare Mac's load reached 142 during seeds 5 to 9 of the main series (other helpers' builds). The helper reports tick lateness at the slow one in a hundred under 5 ms in every run; the summaries show one run whose single worst tick was 47 ms.
- Measured to "the device's gateway applied it", not to a screen. A software relay, not a radio.
- One run (R-HIST with 256 stream credits, seed 7) failed to start with "Address already in use" and is set aside; its files are kept.

## Part C, added 01:31: newest-first on streams with a rule that cancels streams the device no longer needs

40 runs, 10 seeds (`p2-newexp.jsonl`), load 16 to 19. Recomputed by me from the per-run summaries; equal to the helper's figures.

| Cell | Streams with the cancel rule | Datagrams | Paired gap | Streams worse in |
|---|---|---|---|---|
| Phone link, six sessions, slow one in a hundred | 237 ms (229-244) | 237 ms (230-250) | -0.2 ms | 5 of 10 |
| Another app filling a deep queue | 1,499 ms (1,079-6,810) | 1,381 ms (1,085-6,368) | +122 ms | 6 of 10 |

- Accepted: on the phone link the cancel rule makes streams equal to datagrams for this form, and keeps streams open at once to a typical 7 (the helper reports 22 to 24 without it; that earlier figure is not in this file).
- Accepted: under a deep queue the cancel rule removed the stalls at the library's cap on open streams (0 in these runs) but stalls at the 48-stream allowance appeared instead (a typical 59 a run).
- Not checked by me: the helper's "time beyond the queue wait" (streams worse by a typical 150 ms in 9 of 10), which needs the relay's own records, and its reading of why.

## Part D, added 02:18: four stop-on-silence settings, a screen only (5 seeds)

80 runs (`p2-gates.jsonl`). Medians recomputed by me from the per-run summaries; equal to the helper's. With 5 seeds the ranges overlap almost everywhere (for example one session on streams: no rule 416 ms (379-521), the challenger's rule 673 ms (402-908)). The helper's own reading is that no setting helps when there is no outage and that this is not a basis for a decision. **Not put on the report.** The comparison that matters, the outage cell with and without the rule, is queued.

## Part E, added 03:14: the 5 s outage with and without the challenger's stop rule

160 runs, 20 seeds, four arms by two rules (`p2-outgate.jsonl`), load 11 to 34. Recomputed by me from the per-run summaries; equal to the helper's.

| Arm | Slow one in a hundred, whole run, no rule | with the rule | Rule's effect, paired | Link back to earlier text covered, no rule / with |
|---|---|---|---|---|
| Streams, the challenger's form | 4,951 ms | 5,005 ms | +3 ms, worse in 10 of 20 | 1,163 / 1,146 ms |
| Datagrams, same form | 4,371 | 4,375 | -8, 9 of 20 | 747 / 763 |
| Streams, newest first | 4,989 | 5,013 | +10, 10 of 20 | 1,173 / 1,163 |
| Datagrams, newest first | 4,349 | 4,358 | +2, 10 of 20 | 759 / 764 |

Streams against datagrams, paired, slow one in a hundred: +488 ms with no rule (worse in 18 of 20) and +320 with it (16 of 20); newest-first +612 (20 of 20) and +637 (19 of 20). Time from the link's return to the earlier text being covered: streams about 330 to 410 ms later, in 18 to 20 of 20.

- Accepted: **the stop rule changed nothing measurable after a 5 s outage**, for any arm, and it paused sending for about 6 s a run. Streams stayed 0.3 to 0.6 s behind datagrams after the outage with or without it.
- Not checked by me: the helper's reading of why (the rule stops admitting new previews but cannot take back the 16 to 24 KB already handed to QUIC, which is resent after the return ahead of the repair).
- Limits as above; one run's worst timer tick was 52 ms late.
