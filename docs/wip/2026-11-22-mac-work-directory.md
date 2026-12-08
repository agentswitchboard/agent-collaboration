# The Mac side: directory of every piece of work

Kept by the Mac Lead. Written 21:17 EST, 22 November 2026, after the owner asked why there was no directory of work and why each
delivery was not a board thread. One row per piece of work that exists anywhere: on main, in an open pull
request, on an unmerged branch, or only as a design. Updated whenever a row changes; the board thread for a
delivery carries the running account, this file is the index.

Before anyone says "that does not exist", this file, the open pull requests and the unmerged branches are
searched. That rule exists because on 22 November both Leads missed pull request 307.

## Deliveries (each has a board thread in project "Central and Mac: approvals through central")

| Delivery | What it is | Design | Code, where | State | Builder now |
|---|---|---|---|---|---|
| DEL-15 · the Mac's half of the message system | Core database (machine identity, outbox, inbox), the outbox on the minute mark, the inbox, receipts, hand-over to a session | Owner's: `docs/specs/owner-designs-2026-11-17/2026-11-19-link-and-mac-core/` (requirements, specification). Plans: mac-side `plans/del-15a-core-database-port-plan.md`, `del-15b-message-custody-port-plan.md` | BUILT but unmerged: draft pull request 307, `feat/link-router-inbox` 5ef053a50 (also 300, 306). Part A (the core database crate `switchboard-machine-core-store`) is ON MAIN 26301a557, pull request 373, merged 00:06 EST 23 Nov, with no caller yet. Part B (message custody) in build on `feat/message-custody`; the link driver's message lane on `feat/central-link-driver`. Was: being ported on `feat/machine-core-store` (part A) | FIRST PRIORITY. Part A in build; part B planned; parts C (hand-over to a session) and D (Host wiring) not planned yet | codex-local 01a2062d-b466 (part A) |
| DEL-13 · the Mac's connection to central | Enrollment by device login; one link driver: dial, welcome, typed closes, renewal | mac-side `del-13-mac-connection.html`; plans 13a, 13b | Enrollment client: ON MAIN 53229cd50 (pull request 369, merged 22:35 EST 22 Nov; the enroll command is not registered and the store adapter is not built, so the task "the Mac holds its enrollment credential" is NOT complete; the re-pin to sign-in's contract at a7fbe13a is ON MAIN a7363d865, pull request 374, merged 23:59 EST). Link driver: `feat/central-link-driver` (local, stacked on central's pull request 367) | Enrollment client in CI, merge when green. Driver: nine review findings have source changes; waiting for its hand-back, then one confirmation. This is the ONE driver; 307's transport is not ported | 01a20614-9fe3 (driver) |
| DEL-12 · the approval core on the Mac | Run gate and waiting request machines; ports; custody; harness wiring | mac-side `del-12-approval-core-on-the-mac.html`; plan 12b | Machines ON MAIN 3188783f3 (pull request 365). Ports: ON MAIN 2d2ea8ad0 (pull request 370, merged 23:16 EST 22 Nov; a held session call cannot reach a harness port). Held-start change: 64ff46344 on `origin/feat/holder-unproven-call`, waits for central's 366 on main | Ports in CI, merge when green; custody and harness not started | none building; board thread 01a20644-8442 (project Approvals core) |
| DEL-14 · sessions through central, on the Mac | Ask central before a start; hold, then open once; reopen check; end for good | mac-side `del-14-sessions-through-central.html`; decision D39 open with the owner | none yet | Designed, reviewed and confirmed. First build step waits for central's session types (pull request 368) on main | none |
| DEL-11 · the read slice for Phase 2 | Private session read types | mac-side `del-11-read-slice.html` | ON MAIN (pull request 358) | First task merged; the rest held | none |
| DEL-07 · one interface between controller and harness | Harness contracts and shared mechanics | mac-side `del-07-provider-interface.html`; plan | Steps 1 and 2 ON MAIN (357, 359) | Steps 3 to 9 not started | none |

## DEL-15 is not a new delivery: it is the owner's K1 to K5, already typed

Found 22 November, 21:54 EST, from the inconsistency inventory's first finding ("DEL-15 has no typed delivery").
The owner's link-and-Mac-core design is already a typed milestone,
`docs/initiatives/2026-11-central-and-mac/projects/2026-11-link-and-mac-core/` (15 needs, 25 rules, four checks, five
deliverables). "DEL-15" is my working name for the port; it gets no second typed entry. Each part's work is recorded
against the owner's rows:

| Owner's deliverable (link-and-mac-core) | Rules | My part that builds it | Not yet owned by any part |
|---|---|---|---|
| DEL-01 · K1 one machine identity and the session address | R1 to R4 | A: the identity row and `load_or_create_machine_id` (R1, R2 storage) | local and machine address resolving the same; unknown and ambiguous session refused (R3, R4): with sessions through central, mac-side DEL-14 |
| DEL-02 · K2 the outbox on the minute mark | R5 to R14 | A: outbox storage, the 15-minute ending, own-write status. B: accept with a receipt, flush on the mark, everything else at once, one outcome entry a minute | R14 same-Mac send through central: falls out of B (no local shortcut exists to remove in the new path) but needs its own proof; own unsent writes in reads: with the front door |
| DEL-03 · K3 the inbox and the hand-over to a session | R15 to R20 | A: keep durably, two answers. B: acknowledge after keeping, re-offer only on reconnect | C: exactly once to the agent, at most once a minute, held for a session not running. Built nowhere, pull request 307 included. Needs its design page from me |
| DEL-04 · K4 one link driver, admitted and renewed | R21 to R23 | mac-side DEL-13 (enrollment client, link driver). The same work under two typed ids: DEL-13 stays the working record, K4 is the owner's rule set it is accepted against | D: one driver in the Host |
| DEL-05 · K5 one core database, prefixed tables, old storage deleted | R24, R25 | A: the core database file and its prefixed tables | deleting the old Mac storage first: the sequence's last phase |

Also from the owner's later words and not in K1 to K5: terminal sessions adopted at central for messaging only
(owner, 22 November). No delivery owns it yet; it belongs with mac-side DEL-14.

## Board threads (board "Central and Mac: delivery")

| Delivery | Project | Thread |
|---|---|---|
| Core database port (DEL-15 part A) | 1 Link and Mac core | 01a20643-e0a5-728a-a4b0-c1848f0a6fe7 |
| The one link driver (DEL-13 part B) | 1 Link and Mac core | 01a20644-843e-709b-954a-08cef0f101ff |
| Enrollment client (DEL-13 part A), pull request 369 | 5 Enrollment and sign-in | 01a20644-8440-73c5-81d9-fa7f46952315 |
| Approval core (DEL-12), pull requests 365 and 370 | 4 Approvals core | 01a20644-8442-7a23-bdc2-f8d9202c91ff |
| Sessions through central (DEL-14) | 3 Sessions | not created yet |
| Message custody on the link (DEL-15 part B) | 1 Link and Mac core | not created yet |

## Inventories in progress (owner, 22 November: "make sure any inconsistencies are found because you missed this")

| Inventory | Who | Output |
|---|---|---|
| Every specification about the Mac's core database, the machine id included, and their inconsistencies with the port | codex-local 01a2012a | Mac Lead worktree `tmp/2026-11-22-core-database-spec-inventory/inventory.md` |
| Everything else: where the Mac-side designs and today's work contradict, ignore or duplicate an owner design, an owner decision or unmerged work | codex-local 01a1ff58 | Mac Lead worktree `tmp/2026-11-22-mac-inconsistency-inventory/inventory.md` |
| Pull request 307 against today's two branches, piece by piece (done) | codex-local 01a200e4 | Mac Lead worktree `tmp/2026-11-22-pr307-comparison/comparison.md` |
| Pull requests 300, 306, 307 against the owner's 25 rules (done, Central Lead) | Central Lead | collab-improvements worktree `tmp/2026-11-19-unravel/pr307-inventory.md` |

## The inconsistency inventory: 23 findings and what happens to each

Full file: Mac Lead worktree `tmp/2026-11-22-mac-inconsistency-inventory/inventory.md` (written 22:00 EST, 22 November,
by an independent reader; design pin 8b857bd0d, code pin 0e4d893e5). It also holds a verdict (port, finish, close,
superseded) for all 11 open pull requests and 17 named branches; that table replaces the NOT YET INVENTORIED marks
below. Counts: contradicts 1, ignores 5, duplicates 3, asks 1, stale 6, missing 7.

| # | Finding, short | What happens | State |
|---|---|---|---|
| 1 | "DEL-15" had no typed entry | It is the owner's K1 to K5; I record progress in those deliverable files (seam row 17, agreed) | closed |
| 2 | A real session sequenced before the approval it needs | Central Lead corrected the sequence: phase 3 is adopted terminal sessions, the first operator-started session is phase 4 | closed; DEL-12's page still calls a provider permission "the first approval": mine to correct |
| 3 | The owner-approved 15-tool retrofit ("PR 4") is in no Mac delivery | Becomes a named piece above the outbox: port from `feat/router-tools-central` and pull request 306 through the frozen seam, rebound to today's identity and wire | OPEN: needs its plan; after part B |
| 4 | Same-Mac send has no owner at the submitting door | One task in part B's plan: local and remote sends take the same path; a forced central refusal yields no local delivery | in plan B (efaf1015e); proof owed with the build |
| 5 | The per-minute hand-over has no executable owner | Part C; evidence commissioned, design page mine | OPEN |
| 6, 7 | The link driver and token source duplicate 307 and B3 | Today's are the base (agreed); carry forward 307's and B3's proofs that still apply, list the rest as superseded | OPEN: proof carry-forward list owed with the driver's pull request |
| 8 | Enrollment plan called the machine-id home open | Corrected (d742c15bf) | closed |
| 9 | First-message proof uses a pre-session unknown-recipient shape and calls it final | Central Lead's milestone; raised in the seam file | OPEN: his |
| 10 | Adopted terminal sessions have no Mac delivery | Now sequenced as phase 3; the typed task and the Mac design are mine, with DEL-14 | OPEN |
| 11 | Pull request 329's four fixes are not carried by the controller move | Finish 329 on current main before DEL-06 moves the code | OPEN |
| 12 | DEL-07 ignores pull request 323's settings codec | Schema Lead's pull request; DEL-07 step 3 binds to it | OPEN: ask Schema Lead |
| 13 | The 15 November session-control branch's caller and delegate work is not carried | Port its route and negative tests into DEL-03 and DEL-14; its local authority is superseded by central | OPEN |
| 14 | Held-start types called unwritten | Corrected (d742c15bf). One sentence still calls the fresh-factor rule open; it is fixed | closed (efaf1015e) |
| 15 | Registry retirement and its proofs are in no delivery | Belongs to the sequence's last phase (delete old storage); port `feat/retire-session-registry` after listing surviving readers | OPEN |
| 16 | The Codex overview still shows the old Remote Control choices as live | Marked historical (efaf1015e) | closed |
| 17 | The driver's pin keeps a withdrawn renewal variant | Re-pin against pull request 367 as merged, prove the renewal matrix; already the driver's next step | OPEN |
| 18 | No product read shows a renewal for the first-message proof | Decide with the Central Lead: a redacted link status read, or change the joint proof | OPEN: seam |
| 19 | DEL-06's clock work ignores pull request 194's controls | Carry the controls that still protect today's path; retire the rest with their code | OPEN |
| 20 | No delivery owns Codex work-root parity | Port the one commit of `feat/codex-work-roots` with DEL-02 | OPEN |
| 21 | Typed R7 refuses a provider ask that DEL-12 holds | Agreed in seam row 14; the typed rule is the Central Lead's to change | OPEN: his |
| 22 | The entity page still promises an outage notice to a waiting agent | That part is later (approvals core first); corrected (efaf1015e) | closed |
| 23 | Delegate turn completion and the wake reminder have no Mac task | Add under the delegate follow-on with central's scheduling named | OPEN |

## The core database inventory: 20 comparisons and what happens to each

Full file: Mac Lead worktree `tmp/2026-11-22-core-database-spec-inventory/inventory.md` (written 22:02 EST, 22 November;
22 archive sets and nine code refs read; port head d71867a61). No finding asks for a change to the three ported tables
as built; the open ones are about what comes next.

| # | Finding, short | What happens | State |
|---|---|---|---|
| 1, 2 | The message contract needs an expiry saved at first arrival and a guarded waiting-to-writing step; the ported inbox table has neither. R19 ("waits until the session next runs") holds only inside that window | Part C's design. The expiry is a new column: the owner's to approve, brought with that design, not added quietly | OPEN: owner decision owed with part C |
| 3 | 307 keeps a message but never hands it to an agent | Part C; plan B's claim to R17 is narrowed to "kept and acknowledged exactly once" | OPEN |
| 4 | The receipt protocol changed after 307 (receipts repeated until answered) | Part B ports custody onto main's receipts: every pending receipt kept across short, stale or missing answers | in plan B's scope; say so explicitly when commissioning |
| 5 | On 307 the Host and enrollment each had a machine identity | One method, one root, composed in both (part D and the enrollment adapter); the saved enrollment and the welcome are checked against the one row | OPEN: part D |
| 6 | Cut-over names (machine id plus session id) and today's private route differ | The pair in the core store and the published contract; any bridge stays private under D28 | noted for B and C |
| 7 | D38's callers still called it open | Plan corrected (d742c15bf); DEL-13's heading corrected now | closed |
| 8 | An empty identity row always creates a new id; D38 says a damaged identity is a fault, never a quiet new id | The store cannot tell a fresh root from a lost row alone. Rule for the enrollment adapter and part D: a saved enrollment whose machine id is not the row's id is refused as a fault, never repaired by minting; a root with no saved enrollment and no row is fresh | OPEN: in the enrollment adapter's design |
| 9 | The migration comment said 24 hours for posts | Corrected in the port; a recorded one-line difference from 307 | closed |
| 10 | D38's picture folds three stores into "the Router database" | The split stands (core, provider sessions, proxy, UI); the picture is corrected with part D's page | OPEN: small |
| 11 | The inbox migration's comment names a store that no longer exists | The port works without it; who keeps a shown message's body is finding 19 | with 19 |
| 12, 13 | R24 says four database files; there are four store families and five physical files once both UI programs have run; two file names are spelled two ways | The typed rule is the Central Lead's; told in the seam file | OPEN: his |
| 14 | The archived prefix audit disagrees with the tables it names | The three core tables carry their concern as prefix; the audit is archive, not acted on | closed |
| 15 | Session registry retirement is unfinished on main | See finding 20 | OPEN |
| 16 | Session facts have a requirement and an open owner choice (D39) | Nothing of sessions or approvals goes into this port | holds |
| 17 | An older project page said the Mac half was undesigned | Corrected in the account page tonight | closed |
| 18 | Old installation mapping and backup wording | No upgrade, re-key or fallback anywhere in the port; the backup scope is written with the cut-over instructions | noted |
| 19 | Who keeps a message's readable body after it is handed over, and when retention starts | Part C's design must decide; proofs: a shown body read after restart, and a late duplicate keeping the first outcome | OPEN |
| 20 | The owner's U15 says the old Mac storage is deleted BEFORE the new is built; the sequence deletes it last | Raised with the Central Lead (seam row 18). My position: the owner's order stands; the registry and old identity paths go before part D wires the new root | OPEN: seam |

## Defects found in work already on main (to fix; none started)

| Found | Where | What | Source |
|---|---|---|---|
| 23 Nov, 02:34 EST, Schema Lead | DEL-08 / DEL-11, the watch call's end-of-history marker (on main) | The hub captures an exact attach cut, but the collector uses the last-kept cursor as its marker and the fixture equates the two; a cut beyond the last retained record is not tested | Schema Lead notes `codex-router.feat-codex-app-server-contract/tmp/2026-11-22-del-02-source-notes.md:245` |
| same | same | A retained item update can lose its transcript placement: A starts, B starts, A updates yields B then A in the kept records. Stable item placement must be carried separately from revision | same |
| 23 Nov, 02:11 EST, CI | `codex-router-cli` quota_concurrency_tests | `served_router_websocket_uses_persisted_quota_while_background_refresh_is_blocked` binds a fixed loopback port (127.0.0.1:40107) and fails when it is taken | run 45127004059, shard 4 |
| 22 Nov, Schema Lead | old Codex-wire door | "provider session is busy" straight after turn/completed (known defect B); DEL-03 must prove the replacement cannot do it; DEL-04 retires the door | `tmp/debug-workflows/2026-11-23-...-native-readmission/debug-investigation.md` in my worktree |

## Unmerged work that is NOT a delivery of today, and what it is

| Branch or pull request | Last touched | What it holds | Whose | What happens to it |
|---|---|---|---|---|
| pull request 307, `feat/link-router-inbox` | 19 Nov | The Mac's inbox, outbox, machine identity and an earlier link driver | Central Lead's lane | Source of the DEL-15 port; not merged; closed or kept as the record after the port |
| pull requests 300, 306 | 19 Nov | Earlier link slices and contract additions | Central Lead's lane | Central Lead's inventory decides |
| `feat/router-tools-central` (no pull request) | 19 Nov | 207 commits: the Router's tools moved onto central; contains 307 | Mac side, paused since 20 Nov | Verdict in the inventory: PORT the 15 scoped tools through the frozen seam (finding 3) |
| `feat/b3-machine-token-source` | 19 Nov | The Router's machine token source from sign-in | Sign-in line | Compared against today's enrollment client in the 307 comparison |
| `feat/cli-mcp-d2-session-control` | 15 Nov | Session-control door work | Mac side, dropped | Verdict in the inventory: port (findings 13 and 20) |
| `feat/codex-work-roots` | 17 Nov | One commit: Codex work roots | Mac side, dropped | Verdict in the inventory: port (findings 13 and 20) |
| pull request 329, `fix/sessions-admission-follow-up` | 21 Nov | Four defects merged with pull request 291 | Mac side | Verdict: FINISH on current main before the controller move (finding 11) |
| pull request 323, `feat/phase-1-acp-12b` | 21 Nov | ACP settings offers | Schema Lead | Schema Lead's |
| pull requests 251, 194 | Oct to Nov | SQLx-only storage; no-wall-clock Host tests | older lanes | Verdict: port the surviving controls and fixtures, not the old diffs (finding 19) |

There are 144 worktrees and many more local branches than this table lists. Every row above now has a verdict from the inventory; no new design touches a subject before its row is acted on.

## Where things are

- Typed project and pages: `docs/initiatives/2026-11-central-and-mac/projects/2026-11-mac-side/`.
- The two Leads' shared file: `docs/wip/2026-11-22-central-mac-seam.md`.
- Evidence, reviews, hand-backs: Mac Lead worktree `codex-router.feat-acp-cli-actions/tmp/`, one dated folder per piece.
- The owner's account page: mac-side `work-account.html`.
