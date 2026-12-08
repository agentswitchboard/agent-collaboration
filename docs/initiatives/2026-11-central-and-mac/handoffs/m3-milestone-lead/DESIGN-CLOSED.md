# The M3 and M4 design is closed; the M3 records are yours (design Lead, 6 Dec 2026, 22:04 ET)

**What "closed" means.** The design Lead has stopped designing and retires after this note. It does not mean accepted: the owner has not reviewed tonight's changes, the Initiative Lead has not reviewed the design, and nothing has run on the product. The last independent review says **"M3: plan now / M4: plan with named waits" (rounds 8 and 9, the same line both times)** (see the end of this file).

## Ownership from now
- **You (M3 Milestone Lead) own the M3 records and pages** in both projects: session-stream DEL-11 to DEL-14 and gateway DEL-01, 02, 03, 04, 07, 08, with the rules, realizations, checks and assumptions they scope. Change them through the normal design steps (a different-lineage review before anything reaches the owner).
- **M4 records** (session-stream DEL-15, DEL-16; gateway DEL-05, DEL-11) wait for an M4 Lead the Initiative Lead appoints. Package: [../m4-milestone-lead/README.md](../m4-milestone-lead/README.md). Do not build M4 work in M3; M3 keeps only the seams (reviewer round 7, finding 1; round 8, item 1).
- **The design worktree** (`codex-router.design-central-and-mac`, branch `design/central-and-mac`) is no longer edited by the design Lead's helpers after commit the commit that follows `3876ba796` on `design/central-and-mac` ("docs(design): close the M3 and M4 design", made at about 22:22 ET on 6 Dec; `git log -3` shows its id). Whether you merge it into `session-m3` is the owner's or the Initiative Lead's call; it was asked and not answered.
- **Questions** now go to the Initiative Lead. QUESTIONS.md holds Q1 to Q5 with answers; nobody answers there any more.

## Read in this order
1. [CHANGES-AFTER-HANDOVER.md](CHANGES-AFTER-HANDOVER.md): it wins over the tables in README.md and OPEN-AND-UNVERIFIED.md (those are 20:11 snapshots).
2. The reviewer's last planning table: `tmp/2026-12-06-design-review/sol/round8/REVIEW.md` ("M3 planning"), and round 9 beside it. `tmp/` is not committed; copy what you need.
3. The Lead's decision files for tonight's rounds, in order: `tmp/2026-12-06-round23/`, `round25/`, `round26/DECISIONS.md` (Z1 to Z11), `round27/DECISIONS.md` (AA1 to AA5).

## What you still wait on (none of it is the design Lead's any more)
| Wait | Who | Holds |
|---|---|---|
| "Merge ok" for the design branch into `session-m3`; whether your team may commit locally | The owner (asked 20:53 and 21:03, not answered) or the Initiative Lead | Building on the merged records; planning in place is not held |
| The branch base in the TUI's repository (your Q2) | The owner through the Initiative Lead | Gateway DEL-01 and DEL-03 branches |
| The yes on approvals DEL-16's home | The owner | Gateway DEL-02's waiting-approval line (A26) |
| D43's prerequisite on the milestone map and the typed graph (M2b; sessions DEL-22 and DEL-23; mac-cutover DEL-11 and DEL-15) | The Initiative Lead and those Leads | The live gate of session-stream DEL-14 and gateway DEL-02; planning is not held |
| Open assumptions on M3 deliverables | You, by measurement | Acceptance, as the check lists |

## Decisions of the design Lead the owner has not seen (tell him if a plan leans on one)
- **D47** (session-stream): what is cut when a message's text or an item's metadata would exceed the item limit; the cut is in the log and search too. Shown to him on part 1 as decided without him.
- **D39, D36** (session-stream), **D21** (gateway): as recorded; unchanged tonight.
- **Z10, Z11** (your Q3, Q4): the quinn proof peer is retired in gateway DEL-02, not DEL-03; the first page-read route is DEL-01's.

## Tooling that changed tonight
Demistify is on **1.49.1**. The read-only check line and the scoped refresh wrapper are in `tmp/2026-12-06-demistify-convert/HOW-TO-REFRESH.md`. The Initiative Lead ran a live initiative-wide write at 21:39; initiative-level files in the design worktree are its uncommitted work.

## The last review, in its own words
Round 9 (22:06 ET), the reviewer's seven lines for planning Leads, shortened; the full text is in `tmp/2026-12-06-design-review/sol/round9/REVIEW.md`:
1. **M3:** the ten scoped plans are independent. Keep the M2b/D43 live gate on session-stream DEL-14 and gateway DEL-02 with the Initiative Lead; do not drop it because the checker is green. D47's caps are an agent decision, and what is cut stays cut.
2. to 5. **M4, the "what happened" contract:** four edges the reviewer named. The design Lead decided them after this pass (AB1 to AB3 in `tmp/2026-12-06-round27/DECISIONS.md`) and **no reviewer has read those lines**: an M4 Lead has them reviewed before planning on them.
6. **M4 waits:** the owner's D46 and gateway D22 to D27, the five proposed homes, and the external ticket, approvals, serving and Central title seams. Real resource and agent measurements and compiled journeys are future proof.
7. Keep DEL-15 as producer and DEL-16 as consumer; keep the old quinn proof until gateway DEL-02 shows parity. No planned check and no static checker establishes that anything runs.
