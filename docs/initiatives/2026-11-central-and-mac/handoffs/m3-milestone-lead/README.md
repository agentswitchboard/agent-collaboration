# M3 handoff: start here (new M3 Milestone Lead)

**Checked by the design Lead at 20:21 ET on 6 Dec (README and the decided list read in full against the records; the other files spot-checked). The design is NOT closed yet: see item 3.** Drafted 6 Dec 2026, 20:10 to 20:30 ET, from the typed records, the pages, the owner's recorded words and the reviewer's reports. Every line points at its source. Where sources disagree: the owner's words win, then the typed records, then the pages.

**Warning:** the design Lead was still editing the records while this was drafted (gateway `design-decisions.ts` and session-stream `design.ts` changed at 20:13 to 20:14). The check below ran at about 20:11 (exit 0); a re-run at 20:19 exited 1 on one missing page anchor (`m4-driving.html#actions`) and printed no deliverable states. Re-run the check (command in [WORKING-RULES.md](WORKING-RULES.md)) before you trust any state below.

## Files in this package

| File | What it holds |
| --- | --- |
| [DECIDED-DO-NOT-REOPEN.md](DECIDED-DO-NOT-REOPEN.md) | Owner decisions governing M3, newest first; the agent decisions M3 rests on |
| [OPEN-AND-UNVERIFIED.md](OPEN-AND-UNVERIFIED.md) | Open with the owner, open assumptions, model-only evidence, untyped seams |
| [EVIDENCE-INDEX.md](EVIDENCE-INDEX.md) | Where each kind of evidence lives |
| [WORKING-RULES.md](WORKING-RULES.md) | The owner's rules, staffing, safety, tooling, helper sessions |
| [QUESTIONS.md](QUESTIONS.md) | Your questions to the design Lead |

## What M3 is, in the owner's words

- "M3 was about getting the TUI working as an MVP with different session systems." (5 Dec) "Mac to Mac, my own network is M3." (6 Dec) "M3 had session storage, so where is that?" (6 Dec). Source: [m3-whole.html#requirements](../../projects/2026-11-session-stream/m3-whole.html#requirements), row 6.
- Initiative D127 (owner, 6 Dec 13:29, "Yes, I allow it."): M3 is the complete reading side across Claude through ACP, Cursor and Antigravity, with SQLite session storage, batched live saves and search (session-stream DEL-13) plus gateway DEL-03, DEL-04 and DEL-07; it reserves wire and log hooks for commands, the canonical SessionRef (D124) and multi-app daemon framing. Driving is M4. Source: [initiative-decisions.ts](../../initiative-decisions.ts), D127.
- What a person can do when M3 is done: open the TUI on one Mac and see the sessions on the other; open one and see its newest page with tool details; watch live text; scroll up for history; switch about as fast as on this Mac; search and go to the hit; a dropped connection is shown and caught up; after a Router restart the session reads back without starting the agent. Not in M3: typing a prompt or interrupting. Source: [m3-whole.html#journey](../../projects/2026-11-session-stream/m3-whole.html#journey).
- M3 is done when both the first live link (gateway DEL-02) and switching (gateway DEL-04) pass. Source: [m3-m4-deliverables.html#m3-picture](../../projects/2026-11-session-stream/m3-m4-deliverables.html#m3-picture).
- Live two-Mac serving waits on the M2 gate (initiative D104): sessions DEL-03 and approvals DEL-08. Source: same page, DEL-14 row.

## M3 deliverables, in build order

Order is derived from the typed `blockedBy` edges in each project's `design-delivery.ts`, plus the untyped Central pieces; it is not a separate decision. "State" is the read-only check run at about 20:11 ET. "Plan now?" is the independent reviewer's round 6 table ([round6/REVIEW.md](../../../../../tmp/2026-12-06-design-review/sol/round6/REVIEW.md), "M3 per-deliverable planning boundary"), written before the owner's 19:09 to 20:02 answers.

| # | Deliverable | Project | State (check) | Waits on (typed) | Plan now? (reviewer r6) | Where sources differ |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | session-stream DEL-11 typed item | Session stream | implementation in progress; 3 issues open | nothing | Yes, scoped remainder | none |
| 1 | mac-cutover DEL-11 read calls as types | Mac cutover (other Lead) | implementation in progress; 6 issues open | nothing | Owning Lead input needed | Record still says "inspect, load and watch"; M3 needs five calls (seam not adopted) |
| 1 | gateway DEL-03 the link | Gateway | design-blocked: D12 | nothing typed | Candidate plan yes; placement waits D12 | Overview page (19:50 snapshot) also lists D19; D19 was decided at 20:02 |
| 1 | sessions DEL-22 session list | Sessions (other Lead) | no typed record | n/a | Owning Lead input needed | Home approved (D127); record not written |
| 1 | sessions DEL-23 the Central-signed workspace ticket (was: person ticket) | Sessions (other Lead) | no typed record | n/a | Owning Lead input needed | Home approved (D127); record not written |
| 1 | approvals DEL-16 waiting approvals | Approvals (other Lead) | no typed record | n/a | Owner's yes on the home first | Home still waiting for the owner |
| 2 | session-stream DEL-12 agents fill the item | Session stream | dependency-blocked | ss DEL-11 | Yes; execution waits DEL-11 | none |
| 2 | session-stream DEL-13 session log | Session stream | dependency-blocked; 5 assumptions | ss DEL-11 | Common work yes; full plan waited D40/D41 and R6-01 | D40/D41 since decided (19:09) and R6-01/R6-02 cases appear in records (20:14), but no reviewer round 7 recheck exists |
| 2 | gateway DEL-08 introduction | Gateway | dependency-blocked; A24, A25, A10 | gw DEL-03 | Outline only until sessions DEL-22/23 | Typed record waits only on DEL-03; reviewer and Initiative Lead add sessions DEL-22/23 |
| 3 | gateway DEL-01 TUI on the shim | Gateway | dependency-blocked; 7 assumptions | ss DEL-11, ss DEL-12, mc DEL-11 | Yes, against pinned A30/A32 | none |
| 3 | session-stream DEL-14 read calls | Session stream | dependency-blocked; 5 assumptions | ss DEL-12, ss DEL-13, mc DEL-11, sessions DEL-03, approvals DEL-08 | Outline yes; full plan waits read-type adoption | none in substance |
| 4 | gateway DEL-07 pages and search | Gateway | dependency-blocked; 11 assumptions | gw DEL-01, mc DEL-11 | Yes, as cache/assembly plan | Overview snapshot lists D19 (since decided) |
| 4 | mac-cutover DEL-15 serving | Mac cutover (other Lead) | dependency-blocked | mc DEL-11, ss DEL-14, sessions DEL-03, approvals DEL-08 | Owning Lead input needed | Typed record lacks sessions DEL-23; reviewer, Initiative Lead and pages require it |
| 5 | gateway DEL-02 first live link | Gateway | dependency-blocked; D12; 15 assumptions | gw DEL-01, 03, 07, 08; ss DEL-14; mc DEL-15; sessions DEL-03; approvals DEL-08 | Integration outline only | Typed record lacks sessions DEL-22/23 and approvals DEL-16 (held through A24, A25, A26 instead) |
| 6 | gateway DEL-04 switching | Gateway | dependency-blocked; 10 assumptions | gw DEL-02, gw DEL-07 | Yes in scoped focus design | Reviewer also named D19 (since decided: placeholders) |

Full reconciliation, with every disagreement: [OPEN-AND-UNVERIFIED.md#where-sources-disagree](OPEN-AND-UNVERIFIED.md#where-sources-disagree).

## The first three things to do

1. **Re-ground.** Re-run the read-only check; read [m3-whole.html](../../projects/2026-11-session-stream/m3-whole.html), [m3-m4-deliverables.html](../../projects/2026-11-session-stream/m3-m4-deliverables.html) and [DECIDED-DO-NOT-REOPEN.md](DECIDED-DO-NOT-REOPEN.md). The design Lead (not you) is commissioning the independent reviewer's round 7 on the changes made after round 6; wait for its report and the design Lead's close-out note `DESIGN-CLOSED.md` in this folder. Source: round 6 R6-01 and R6-02; record times above.
2. **Clear the gates only others can clear,** through the Initiative Lead: ~~the owner's answer on gateway D12~~ (decided 20:44: the TUI's repository; see CHANGES-AFTER-HANDOVER.md), his yes on the five proposed homes (approvals DEL-16 is an M3 member), and adoption of the seams by the Mac cutover, Sessions and Approvals Leads. Source: check output; [SEAMS-FOR-OTHER-PROJECTS.md](../m3-m4-lead-notes/SEAMS-FOR-OTHER-PROJECTS.md); the Initiative Lead's "Stage 2 authoring hold" in [FROM-INITIATIVE-LEAD-MILESTONES.md](../m3-m4-lead-notes/FROM-INITIATIVE-LEAD-MILESTONES.md), section 4.
3. **Start real work on M3: the owner released it at 20:40 ET on 6 Dec** (his words: "OK, the M3 Lead should take over now. It's ready for real work."). That lifts the earlier hold. Write plans for what the reviewer marks plannable first (session-stream DEL-11's remaining 3 issues, DEL-12, gateway DEL-01, gateway DEL-03 (placement decided: the TUI's repository, D12)), then the rest in the table's order. Two things he did not waive, so keep them: every plan goes to Sol for review before it reaches him (a Neon Lead's own plan is reviewed by Sol), and nothing is committed, pushed or merged without him. **Still not done on the design side, and what that means for you:** a seventh independent review of tonight's changes is not in yet, and the Initiative Lead has not reviewed the design; if either changes an M3 record, the design Lead will tell you in `CHANGES-AFTER-HANDOVER.md` in this folder. **Who edits what until the design Lead retires:** you own M3 delivery (plans, the build pair, acceptance) in your own worktree; the design records and pages in the design worktree are still edited only by the design Lead's helpers (M4 design is being closed in the same files), so ask for a design change through QUESTIONS.md. When the design branch is committed and merged where you can build from it, ownership of the M3 records passes to you, and that file will say so.

## Who to ask

| Who | For what | How |
| --- | --- | --- |
| The Initiative Lead (antigravity-local `f5afce79-a3af-4a2e-98ee-fdcc508b2c07`) | Milestone map, homes, other projects' Leads, owner map diffs | DM with Central's machineId + sessionId JSON (command in [FROM-INITIATIVE-LEAD.md](../m3-m4-lead-notes/FROM-INITIATIVE-LEAD.md)); poll `agent-collaboration message inbox --json` |
| The design Lead (M3/M4) | Why a design choice was made; anything not in the records | Only through [QUESTIONS.md](QUESTIONS.md); answered once, in the file |
| The owner | Decisions only, as framed decision pages | Through the Initiative Lead; see [WORKING-RULES.md](WORKING-RULES.md) |
