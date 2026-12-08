# Checker's ledger: every check, its verdict, and what is still open

Kept by the checker (claude-local `e69c260f-028a-45be-8d9b-f7e1a5d3570b`). Started 24 November 2026, 05:55 EST, from the checker's trail. One row per thing the Lead sent. "Open" means a condition or question the checker raised that the checker has not yet seen closed in code or on a page; the Lead may already have closed it.

The checker and the Lead talk by direct messages, not on a board thread. This file is the one place the checks are collected. The full text of each verdict is in the checker's trail: `~/dev/memory-logs/work-trails/codex-router/2026-11-19-central-and-mac-cleanup/LEAD-SPACE.md` (search "Checker:").

## Checks

| # | What | Verdict | Merged | Still open from this check |
| --- | --- | --- | --- | --- |
| 1 | The plan and the map | Holds, four changes | n/a | none (applied at 75c94ea2d) |
| 2 | Delivery 1 design (a Mac joins) | Holds, one change | n/a | none (built in 413) |
| 3 | Delivery 2 design (outbox row machine) | Holds | n/a | none |
| 4 | PR 413 Supervisor owns start and stop; PR 414 outbox row machine | Hold | both | none |
| 5 | PR 415 a person connects, central's half | Holds | yes | Before staging: sign-in's real signer against central's real verifier; the eighth setting on staging; nothing reconnects a person after five minutes; no clock tolerance on token issue time (owner decision M3) |
| 6 | PR 416 "not sent" means it never left | Holds | yes | none |
| 7 | PR 417 an agent sends | Holds, one wording change | yes | The self-reported caller is the named limit until delivery 8; the admitted-session constructor is public (one place by name only) |
| 8 | PR 418 the other agent receives | Did NOT hold, then held after the fix | yes | none (inbox no longer hides messages past the delivery window) |
| 9 | Delivery 10 design (who this Mac is) | Holds | n/a | The three standards for proving an ending are still a decision, not made |
| 10 | PR 419 outbox under one driver, schedule machine | Holds | yes | The Lead's survey found a hand-written phase beside it (ClaimRecovery) |
| 11 | PR 420 enrollment row machine | Holds, two additions | yes | none |
| 12 | Sign-in's forward route (switchboard PR 25, draft) | Holds against the contract | no | Independent security review done (one low finding being fixed); audience made optional; not merged; no deploy before the owner sees delivery 5 |
| 13 | Turn-settling design | Fix A right; unbounded Settling raised | n/a | closed in the design, see 19 and 21 |
| 14 | PR 329 four session defects | No fault found; NOT a sufficient review | no | Notice tests added by the Lead (not re-read by the checker); one live run on the signed debug Router; lands back to back with 424 after the owner's run |
| 15 | PR 421 device sign-in and approved save machines | Holds | yes | none |
| 16 | PR 422 remove the engine relay | Holds after one change | yes | The four permission rules must be carried into the person calls (written in delivery 6's design; not read by the checker) |
| 17 | PR 423 commit 1, retirement machine | Holds | yes | none |
| 18 | PR 423 commit 2, renewal machine | Holds | yes | Three kept differences in renewal are still decisions, not made |
| 19 | Draft PR 424 turn settling (machine and deadline path only) | Built as ruled | no | A fence that never lifts is a named limit (start a new session; a Router restart clears it) |
| 20 | PR 425 enrollment worker machine | Holds | yes | none |
| 21 | SETTLING-2 on draft 424 | Fix holds; one residual | no | SETTLING-3 owed: a refused settle deadline ends the owner task; the hook becomes required |

## Other answers the checker gave

| When (EST) | Question | Answer | Still open |
| --- | --- | --- | --- |
| 24 Nov 00:23 | May staging central be redeployed overnight | Yes, with a redeploy proposal first | The redeploy is HELD on the owner's Cloudflare login. Bundles for da53ebf68 are built. Order: redeploy first, then enroll |
| 24 Nov 01:10 | Operator's redeploy proposal | Holds | Read-back to come to the checker after the deploy |
| 24 Nov 04:07 | Delivery 7 page (one kind of call) | Four notes | Owner decision M4; nothing built |
| 24 Nov 04:12 | Cloudflare keeps sleeping sockets across a redeploy | Rollback after a Mac connects needs every link closed and reopened | In the runbook; nobody has yet held a Mac's link across a real redeploy |
| 24 Nov 05:50 | Owner task dies mid-turn: a subscriber is told nothing (fault on main) | Agreed to carry it as a named limit and study it first | Reading-only step zero owed by the Lead; goes to the owner before any build |

## Waiting on the owner (as the checker understands it; the Lead's map is the authority)

1. `cf auth login --profile default` from `~/dev/fleet-ops`, so central can be redeployed to staging before the first enrollment.
2. The staging sign-in (Google, second factor) and "Create organization"; then approving each of the two Macs.
3. M3: clock tolerance on token issue time (zero today; the Lead recommends five seconds).
4. M4: one kind of call on the link.
5. Whether "every lifecycle is a state machine" is a delivery or a standing rule (about 41 still hand-written, 12 stored with more than one writer).
6. The upstream report for the DPoP replay window (written, not filed; public).

## Not handled through this session's inbox

Twelve direct-message notices from the evening of 23 November still show as unread in the checker's inbox: the PARKED and HANDOVER notices from the central helpers and the schema hand-off. Their content was collected as files under `handovers/central/` during the transfer to the Lead; the notices themselves were not opened one by one.
