# Central: everything open, parked on 23 November 2026 at 22:20 EST

Main is `cb82bc654`. Production is untouched on 0.1.125. Every helper below was told to stop at a clean commit, write `tmp/PARKED.md` in its worktree and cancel its wake. Worktrees are under `/Users/shravansunder/code/projects/`.

## Merged at central today (on main)

| Pull request | What it does | Main commit |
| --- | --- | --- |
| 384 | A Mac raises an approval over its link, stops it, is told how it ended | 9f2969b60 |
| 386 | Messages cut back to one deadline, told once | a822c8cdb |
| 389 | A signed-in person lists, reads and answers approvals (by the relay that D30 now removes) | 1ede5c1b9 |
| 394 | Contracts for the engine screens through sign-in (the relay; R1 would delete it) | 4593797b1 |
| 387 | Named indexes; a past wake refused at creation | c1a92e42a |
| 396 | The receipt command built only by the code that checked it | be4868f29 |
| 393 | A parent session lists, reads, answers or passes a request up | 271281e3c |
| 397 | Central calls a Mac only for what it said it can take | d5e3a229d |
| 403 | Ended approvals erased at 60 days | cb82bc654 |

## Open pull requests

| Pull request | Branch, head | State | What is left |
| --- | --- | --- | --- |
| 399 | fix/central-link-offer-claim-and-limits, 17906271b | Reviewed twice, corrected twice, OBSERVED as claimed on both hosts, checks green, the Mac Lead read its Mac files | Only the merge. Held for the owner's word. It adds: one offer per connection, a lapsed link closed, a 1 MiB limit, no reply too big for the Mac, the status answer "central unavailable" |
| 404 | feat/central-session-project-and-workspace, pushed 531becc8e; local b52ca96bc has main with erasure merged in | Reviewed, corrected twice, reviewer confirmed all but one disposed item | The final run with both migrations, one observation, merge. Migration 0016 |
| 405 | feat/engine-remove-batch-spacing, pushed 54c770fe8; local cac0cb7ec | Reviewed (13 findings), corrected; second correction in progress when parked | Second correction (no compound query in the alarm statement; one budget per reply; empty reply ordering on Cloudflare; the one-line timestamp rule), then observation. Migration renumbered 0017. Two erasure tests on main expect one batch per mark and must be re-read against four |

## Branches not yet pull requests

| Branch (worktree) | What | State when parked |
| --- | --- | --- |
| feat/central-message-session-proof (codex-router.feat-central-message-session-proof), ed1cde882 | Contract C7: a send says who vouches, "proven" or "not yet" | Types signed by the Mac Lead at f5f588a44; the real check was being built |
| feat/central-link-admits-a-person (codex-router.feat-central-link-admits-a-person), 26b618b15 | Contract C8 step A: central's link accepts a person | The token verifier compiles; admission and the one call not built |
| chore/remove-engine-admin-relay (codex-router.chore-remove-engine-admin-relay), cb82bc654 | Rip-out R1: delete the engine relay | Not started; its builder stopped before editing |
| fix/central-stored-times-as-milliseconds (codex-router.fix-central-stored-times-as-milliseconds), a20a0bf04 | The two text due times become numbers | Inventory of 139 time columns done (tmp/stored-times-inventory/INVENTORY.md there); the codec and its tests exist |

## Helpers (all codex-local, model gpt-6.2-sol; parked)

| Session id | Was doing |
| --- | --- |
| 01a20139-f7a3-74e3-b7df-598e2917ef49 | Engine, pull request 405 |
| 01a1fe7c-e498-7711-bbdb-38f1da89888f | Link rules (399), then a person on the link (C8 step A) |
| 01a204f7-d0bc-7761-9763-b741831b579b | Erasure (403), then stored times |
| 01a2013b-4d6c-7151-ab5a-cf4ba060b5d6 | Session start names its project (404) |
| 01a20b54-865c-7c70-94b8-153d47818861 | Message session proof (C7) |
| 01a20b81-c969-7b32-9e4b-45692fc8d2fb | Rip-out R1 (did not start) |
| 01a20680-eb74-7782-a421-c5aa0b381e03 | Research: backlog status; crate boundaries |
| 01a20b59-ccb6-7a63-9fa8-e2200032db79 | Verifier for 405 (paused) |
| 01a20b09-f952-7c72-824b-083db141a930 | Operator: deployed central to staging (in ~/dev/fleet-ops) |

## Where the Lead's working papers are

| What | Where |
| --- | --- |
| Contracts between Leads (C2, C3, C5, C6, C7, C8), rulings on each review, briefs | `/Users/shravansunder/code/projects/codex-router.collab-improvements/tmp/2026-11-19-unravel/` |
| The Lead's trail, every merge, id and ruling by time | `~/dev/memory-logs/work-trails/codex-router/2026-11-19-central-and-mac-cleanup/LEAD-SPACE.md` |
| The plan and backlog (sections 8 and 9 are tonight's) | `../../../../wip/2026-11-22-central-sequence-and-backlog.md` |
| The seam file between the two Leads | `../../../../wip/2026-11-22-central-mac-seam.md` |
| Typed decisions D1 to D30 | `../../project-decisions.ts` |
| Reports: what is still open on main; crate boundaries | `/Users/shravansunder/code/projects/codex-router.feat-session-link-types/tmp/2026-11-23-backlog-status/report.md`; `/Users/shravansunder/code/projects/codex-router.feat-approval-stop-cause-local-refusal/tmp/2026-11-23-crate-boundaries/report.md` |

## Staging (Cloudflare), deployed 23 November

Central: two new Workers from main 5535e9152 (one takes a Mac's link and owns the stores, one takes sign-in's calls), no public address. Sign-in: redeployed on a fresh database. Not yet exercised: nothing has gone through to central; the first call is the owner creating the organization. Details: `sign-in-handover.md` section 2 and the Operator's private record `~/dev/fleet-ops/attempts/2026-11-23-central-staging-cloudflare/attempt.md`.
