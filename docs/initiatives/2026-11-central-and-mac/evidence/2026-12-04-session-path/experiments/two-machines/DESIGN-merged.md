# Two machines, one phone link: the merged test

Merged by the Lead on 4 Dec 2026 at 18:54 ET from two designs written without sight of each other: `DESIGN-lead.md` in this folder and section 2 of the challenger's `ROUND-4.md` (tmp/practices-research/2026-12-04-breadth/challenger/). Where they differed, this file says which was taken and why. Nothing has been run.

## Question
A phone is connected directly to two machines over one access link. It switches its view from a session on machine A to a session on machine B. Can the two ends keep stale work for A from delaying B, or does that take a node that owns the queue in front of the phone?

## Arrangement (challenger's, taken whole)
- Two machine processes, one phone process with one gateway, one shaper, an optional forwarding relay. Two warmed end-to-end QUIC connections, A to phone and B to phone, BBR, pinned quinn 0.11.12.
- The shaper puts both connections' downlink packets into ONE queue served by ONE byte-rate clock. Prove this with a two-flow backlogged smoke test before any measured run.
- Live text uses the reliable short-stream preview arm from round 2 first, so the carrier is held constant. Repeat the deciding cells with datagram previews afterwards.
- Round 2's admission ceilings stay (64/72/88/96 KiB). Its fixed 64 KiB/s background pace is replaced by each arm's own policy.

## Controls
- B-ONLY: machine A absent, B's own bulk and the phone's whole script kept. This replaces my ALONE, which was matched to the wrong machine for the switch I scripted.
- ORACLE: a scheduler at the shaper that knows the phone's focus at once and the true rate. Labelled as an oracle. If even this cannot protect B, the fault is in the workload or the instruments, not the routes.

## Arms
| Arm | From | What it is |
|---|---|---|
| D0 FOCUS | both (my FOCUS, its D0) | Each machine knows what is in view on it and paces the rest as background. No shared budget |
| D1 RATE | both (my BUDGET, its D1) | Every 50 ms the phone grants each machine a rate with a 200 ms lease: 85% to the view, 15% to background. The phone estimates the total itself from delay; it is never told the link's rate. Exact estimator as in ROUND-4.md |
| D2 CREDIT | challenger | The phone keeps a ledger of useful bytes authorised and not yet applied: 48 KiB for the view, 16 KiB for the other machine, 32 KiB kept back for the next focus |
| STATUS | Lead | A machine with nothing in view sends states only. Scored with its price: the later switch to it is a cold open |
| F0, F1 | challenger | A forwarding relay before the shaper, same pacing as D1. F0 first in first out; F1 serves the route in view first with a 15% background share. Sealed packets, classified by route only |
| NONE | Lead | No focus information at all. One diagnostic cell on the primary link only, to show the size of the problem |

Two settings of how much a machine hands to QUIC ahead, on D1 and D2 only: the round 2 ceilings, and a shallow ceiling of 16 KiB per connection. The challenger asked that "50 ms of data" be stated in bytes; this does.

## Links
- Primary (challenger's, sourced): 20 ms each way, no loss, one 2 MiB first-in-first-out queue, 2,560 KiB/s falling to 256 KiB/s over half a second at 7.0 s, back up at 18 s, run to 28 s. The tenfold swing within a second is Sprout's relative scale; the absolute numbers are chosen.
- Lossy: the phone-grade link used all day (300 ms, about 5% burst loss, 256 KiB/s, 64 KB queue).
- Sensitivities, run only on B-ONLY, D1 and D2: my repeating dips at 100 ms round trip; machines at unequal delay (300 ms and 80 ms); the switch placed during the fall.

## Workload (challenger's, with my scroll added)
- Both machines produce 20 ms versioned text updates from a fixed made-up trace. At 5 s each releases 4 MiB of older content in 32 KiB pages to its scheduler.
- At 8 s the phone switches from A to B: a higher focus generation, a read of B's current 32 KiB window at a known cut, then the watch. At 8.1 s a small read of an action outcome on B.
- A stale "focus is A" message is injected after B's generation is admitted.
- Warm B (a stale held window, shown at once and marked stale) and cold B (nothing held) are both run.
- From me: after the switch the phone scrolls B through ten 50 KB pages, for the page-wait gate.

## Measured on the phone
As in ROUND-4.md: focus intent to first fresh correct B window, kept apart from the stale paint; time more than 250 ms behind in the ten seconds after the switch; the outcome read; page waits; background progress; bytes of A admitted after A's controller learned of the switch, apart from earlier grants and what was already queued; every queue's depth and dwell. First pass ends at "gateway applied"; the deciding cells are repeated through the plugin and the unchanged client before anything is called paint.

## Gates, against B-ONLY on the same seeds (challenger's, plus my page gate)
- At most 100 ms extra at the 95th percentile of intent to fresh B.
- At most 1 s extra time more than 250 ms behind per ten-second window, at the median of paired differences.
- At most 100 ms extra on the outcome read, reported as the worst pair with all pairs shown.
- At most 2 more of the ten pages waiting over 100 ms.
- Background still served: at least half of B-ONLY's bulk rate on the clean link, and the 15% share after a 500 ms grace, or an explicit suspension charged as a cost.
- Any wrong target, stale apply, invented outcome or overflow of the 2 MiB queue is a failure kept in the record.

"The tested direct policies cannot protect the view in this workload" is said only if D1 and D2 both fail on the same required link, ORACLE passes, and the best direct result still fails after the instruments are re-checked. If F1 passes where they fail, that supports trying a forwarding relay that orders by route. If only ORACLE passes, the finding is about who owns the queue, and it proves nothing yet about any relay we could build.

## Size of the run (Lead's call, reversible)
First pass: 10 paired trials per cell on the primary and the lossy link. Second pass: 30 trials for every arm within the margin of a gate, and for D1, D2 and B-ONLY regardless. The challenger asked for 30 throughout; that is about four hours on a machine other agents are using, so the wide pass comes first and the deciding cells get the full count.

## Predictions, both kept
- Lead: D0 fails. D1 protects the steady view on both links measured against B-ONLY. The switch is late by what machine A already sent: about a quarter second on the lossy link, more on the deep queue, and the shallow ceiling fixes most of it on the lossy link only. STATUS equals B-ONLY. F1 matches D1 on steady text and beats it on the switch. A relay that ends connections is not needed for this.
- Challenger: D0 misses the delay gate in the fall even with no loss; each 64 KiB ahead of B costs about 250 ms at the floor. D1 improves steady sharing but may lose the first switch to its slow first reaction and A's unexpired lease. D2 beats D1 on the first switch and may fail on recovery or background service, most on a long reverse path. F1 beats F0 only if a backlog forms in the relay before the shared queue. It disagrees with the Lead that D1 broadly passes on the deep queue.
