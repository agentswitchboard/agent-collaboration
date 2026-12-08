# M4 handoff: start here (M4 Milestone Lead)

Drafted 6 Dec 2026, 21:10 to 21:20 ET, and brought up to the records as they settled at 22:10 ET after the Lead's rounds 26 and 27, by a helper of the M3/M4 design Lead. Sources: the typed records, the pages, the owner's recorded words, the Lead's decision files, the partner Sol's rounds 74 to 76, the independent reviewer's rounds 6 to 9 and the read-only check (Demistify 1.49.1, exit 0 with the same output at 22:12 and 22:14). Every line points at its source. Where sources disagree: the owner's words win, then the typed records, then the pages.

**Read first:** M4 is designed, not ready to build from. The four M4 deliverables are all "dependency-blocked" on M3 work. Open with the owner: gateway D22 to D27 (which TUI command families join M4), session-stream D46 (a stop when the disk cannot write; it holds ss DEL-15 and DEL-16) and his yes on the proposed homes M4 needs (approvals DEL-16, mac-cutover DEL-16). The independent reviewer's rounds 7, 8 and 9 all end "M4: plan with named waits"; the Lead answered them in rounds 26 and 27, and the records carry those answers ([OPEN-AND-UNVERIFIED.md, section 1](OPEN-AND-UNVERIFIED.md#1-the-independent-review)).

**Not reviewed:** the Lead's last decisions AB1 to AB3 ([round27/DECISIONS.md](../../../../../tmp/2026-12-06-round27/DECISIONS.md): the request-id fence written to the log; asking what happened is a command that settles the request, allowed only to its sender holding permission to drive; a stop sent unrecorded under D46's first option is never "not admitted"; one list of states) were written into the records (ss R61, R62, R80, M19, V29; gw R42, R43, V16) after round 9, the last independent pass. No reviewer has read them. An M4 Lead has them reviewed before planning on them. Re-run the check before you trust any state below (command in [../m3-milestone-lead/WORKING-RULES.md](../m3-milestone-lead/WORKING-RULES.md)).

## Files in this package

| File | What it holds |
| --- | --- |
| [DECIDED-DO-NOT-REOPEN.md](DECIDED-DO-NOT-REOPEN.md) | Owner decisions governing M4, newest first; the agent decisions M4 rests on, none confirmed by the owner |
| [OPEN-AND-UNVERIFIED.md](OPEN-AND-UNVERIFIED.md) | The independent review; open with the owner; open assumptions; what is shown only by source reading, scripts or models; what is not in M4; untyped seams; where sources still disagree |
| [QUESTIONS.md](QUESTIONS.md) | Your questions; answered by the Initiative Lead (the design Lead will have retired) |
| [../m3-milestone-lead/WORKING-RULES.md](../m3-milestone-lead/WORKING-RULES.md), [../m3-milestone-lead/EVIDENCE-INDEX.md](../m3-milestone-lead/EVIDENCE-INDEX.md) | Shared with M3; what M4 adds is at the end of this file |

## What M4 is, in the owner's words

- "Without driving I don't see hardening works. It impacts transport; it's a huge point of change in the transport requirements." (6 Dec 11:52). "So is driving M4?" and "M3/M4 should be fully specced out, and those parts of the projects." (6 Dec 13:10). Source: [owner-words.md](../m3-m4-lead-notes/owner-words.md).
- Initiative D127 (owner, 6 Dec 13:29, "Yes, I allow it."): M4 is "TUI Full Driving & TUI Approvals over Central Person WS", after M3 and before M5a to M5e. Source: [initiative-decisions.ts](../../initiative-decisions.ts) D127; members in [initiative.ts](../../initiative.ts) lines 82 and 88: session-stream DEL-15, DEL-16; gateway DEL-05, DEL-11.
- "TUI commands: I need to actually use the TUI, so it needs to be functional." (19:57, on choosing fork and rename in M4). "Enter is steer, or send; queueing is its own key." (20:03). "Rewind is less important than fork and rename and others, so you can push that to a later milestone." (20:41). Source: owner-words.md.
- What a person can do when M4 is done (the eight steps, session-stream V33): type a prompt into an idle session on the other Mac; press Enter mid-turn to steer (or be refused with the reason); queue a prompt and send it now, delete it or pull it back; press Escape twice to stop the running turn; answer an approval in the TUI (first answer from any client wins); answer a question the same way; pull the cable mid-send and be told sent, not sent or may have been sent; restart the Router with a prompt queued and find it kept and paused. Source: [m4-driving.html#done](../../projects/2026-11-session-stream/m4-driving.html#done); V33.
- Also in M4: rename and fork where the agent can (ss D42); prompts larger than one frame sent in pieces (gw D18). Rewind is not (gw D28).
- Who leads M4 is not decided; the Initiative Lead appoints.

## M4 deliverables, in build order

Order comes from the typed `blockedBy` edges in each project's `design-delivery.ts`; it is not a separate decision. "State" is the read-only check at 22:14 ET on 6 Dec (unchanged since 21:47). ss = session-stream, gw = daemon-gateway-tui, mc = mac-cutover.

| # | Deliverable | Project | State (check) | Waits on (typed) | Also waits on (owner, assumptions, homes) | Where sources differ |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | ss DEL-15 Commands under the one session name: prompt, steer, queue, interrupt; also the Router's rename and fork (M21, V39) | Session stream | dependency-blocked | ss DEL-13, ss DEL-14 (both M3) | Owner D46; ss A15, A20, A21, A22, A26, A27; AB1 to AB3 not reviewed | none |
| 1 | gw DEL-11 Approvals and questions in the TUI, answered through Central | Gateway | dependency-blocked | gw DEL-02 (M3) | gw A26 = approvals DEL-16 (no record; owner's yes) | The deliverables page needs waiting approvals (approvals DEL-16); the typed record holds it only through A26 |
| 2 | gw DEL-05 Driving a session from the TUI over the link | Gateway | dependency-blocked | ss DEL-15 (also the producer of rename and fork); gw DEL-01, DEL-02, DEL-04 (M3) | Owner D22 to D27 set its scope; gw A17, A18, A19, A21, A25 (sessions DEL-23, drive scope), A27 (mc DEL-16), A31, A33 to A36; AB1 to AB3 not reviewed | Pages add the person ticket with driving on and mc DEL-16; the typed record holds both only through A25 and A27 |
| 3 | ss DEL-16 The real journey: a person drives a session from the TUI (V33 also closes gw A33 on real agents; V38 rename and fork live) | Session stream | dependency-blocked | ss DEL-15; gw DEL-05, DEL-11 | Owner D46; ss A20, A21, A22; gw A33 | The deliverables page adds "every M4 serving piece" (mc DEL-16, not typed) |
| (proposed) | mc DEL-16 Serving commands on the Router's endpoint with permission to drive | Mac cutover (other Lead) | no typed record | Initiative Lead's direction: mc DEL-15, sessions DEL-23, ss DEL-15 | Owner's yes | [FROM-INITIATIVE-LEAD-M4-ADDITIONS.md](../m3-m4-lead-notes/FROM-INITIATIVE-LEAD-M4-ADDITIONS.md) section 1 |

Order on the M4 page: "DEL-15 then DEL-05, in parallel with DEL-11, then DEL-16" ([m4-driving.html#delivers](../../projects/2026-11-session-stream/m4-driving.html#delivers)); it matches the typed edges. M4 cannot start building until M3's ss DEL-13, DEL-14 and gw DEL-01, DEL-02, DEL-04 are accepted. Full reconciliation: [OPEN-AND-UNVERIFIED.md, section 7](OPEN-AND-UNVERIFIED.md#7-where-sources-still-disagree).

## What M3 already reserves for M4

Round 26 Z1: M3 builds nothing that only M4 uses; it keeps the seams.

| Hook | Record (M3 deliverable) | What M4 fills |
| --- | --- | --- |
| Every user item has a sender field; every event has a request-id field, both empty in M3 | ss R50 (DEL-11 issue `reserved-seams-sender-and-request-id`; DEL-13) | M4 fills them; events saved in M3 are not rewritten |
| A bounded waiting list in what a reader is told about a session, always empty in M3 | ss R58 (DEL-14) | The queue (R66, R72) |
| Room in each event for what caused it; seven kinds of row in the log file, none a receipt, waiting-list or blob row | ss M18 (DEL-13) | Receipt events (R80), the waiting-list index and the blob rows (R78), all in M19 (DEL-15) |
| `workspace_id` on every session header row; `drive_sessions` named in the one authorization model | ss D43 (DEL-13, DEL-14) | Drive checked at admission and at effect (R70) |
| A reserved command stream kind; a command stream opened in M3 is refused and counted | gw R17, V5 (DEL-03) | The command machine (gw D16: specified in M3, built in M4) |
| Upward streams counted in the daemon's 4.5 MiB link memory | gw R14 case (DEL-03), A6 | Commands and prompt pieces |
| A ticket with "drive defined but off until M4" | sessions DEL-23 (no record yet) | Drive scope |
| Room for M4's commands, queue and receipts in the exported read types | mc DEL-11 (record not yet adopted; the M3 package's OPEN file, section 4) | The command types |

Sources: session-stream [design.ts](../../projects/2026-11-session-stream/design.ts) (R50, R58, M18, M19), gateway [design.ts](../../projects/2026-11-daemon-gateway-tui/design.ts) (R14, R17, V5), [m4-driving.html#m3-room](../../projects/2026-11-session-stream/m4-driving.html#m3-room), [m3-m4-deliverables.html](../../projects/2026-11-session-stream/m3-m4-deliverables.html) (sessions DEL-23 and mc DEL-11 rows), [round26 Z1](../../../../../tmp/2026-12-06-round26/DECISIONS.md).

## The first three things to do

1. **Re-ground.** Re-run the check (the 1.49.1 command in `tmp/2026-12-06-demistify-convert/HOW-TO-REFRESH.md`). Have AB1 to AB3 reviewed (above). Read the reviewer's round 9, then [m4-driving.html](../../projects/2026-11-session-stream/m4-driving.html), [m4-tui-commands.html](../../projects/2026-11-daemon-gateway-tui/m4-tui-commands.html), the M4 half of [m3-m4-deliverables.html](../../projects/2026-11-session-stream/m3-m4-deliverables.html), then [DECIDED-DO-NOT-REOPEN.md](DECIDED-DO-NOT-REOPEN.md). Read [../m3-milestone-lead/CHANGES-AFTER-HANDOVER.md](../m3-milestone-lead/CHANGES-AFTER-HANDOVER.md) for any M3 change that touches the hooks above.
2. **Clear the gates only others can clear, through the Initiative Lead:** the owner's answers on gw D22 to D27 and ss D46 (both on decision components: [m4-tui-commands.html#choices](../../projects/2026-11-daemon-gateway-tui/m4-tui-commands.html#choices), [m4-driving.html#yours-disk-stop](../../projects/2026-11-session-stream/m4-driving.html#yours-disk-stop)); his yes on approvals DEL-16 and mc DEL-16; records for sessions DEL-23 with drive scope and for the title-change and child-session seam (ss A26). Source: the check's "Waiting on owner"; the OPEN file, section 2.
3. **Settle the agent unknowns before planning the build.** The M4 page lists live tests per agent (prompt, queue, steer, interrupt, approvals, questions) and the per-agent fork, rename and size-bound checks; none has been run ([m4-driving.html#agents](../../projects/2026-11-session-stream/m4-driving.html#agents); ss R73: M4 is not accepted for Antigravity until its steer works or the owner changes harness-contract D83). Every plan goes to Sol for review before it reaches the owner, and nothing is committed, pushed or merged without him (M3 README item 3; WORKING-RULES).

## Who to ask

| Who | For what | How |
| --- | --- | --- |
| The Initiative Lead (antigravity-local `f5afce79-a3af-4a2e-98ee-fdcc508b2c07`) | Who leads M4, the milestone map, homes, other projects' Leads, owner decisions, and questions about this design once the design Lead has retired | [QUESTIONS.md](QUESTIONS.md), or a DM as in [FROM-INITIATIVE-LEAD.md](../m3-m4-lead-notes/FROM-INITIATIVE-LEAD.md); poll `agent-collaboration message inbox --json` |
| The M3 Milestone Lead (antigravity-local `518b952e-98d8-4315-a58c-a22841f9525e`) | The state of M3's hooks and code M4 builds on | Through the Initiative Lead's board |
| The owner | Decisions only, as framed decision pages with Demistify decision components | Through the Initiative Lead |

## What M4 adds to the shared working rules and evidence

- Rules: same as [WORKING-RULES.md](../m3-milestone-lead/WORKING-RULES.md). Added for M4: the daemon and the link crates live in the TUI's repository, beside the gateway (gw D12, owner, 20:46); the commands' real power-cut check (ss V36) runs only on a sacrificial machine, and none is named in the records.
- Evidence added for M4: Sol's command contract and kill model [tmp/2026-12-06-gaps/sol-m4/](../../../../../tmp/2026-12-06-gaps/sol-m4/) (COMMAND-CONTRACT.md, CUTS.md, model.out); partner Sol [round 74](../../../../../tmp/2026-12-05-partner/sol/round74/FINDINGS.md) (client-made id, outbox), [round 75](../../../../../tmp/2026-12-05-partner/sol/round75/FINDINGS.md) (receipts as log events, fork, rename, rewind, every TUI command), [round 76](../../../../../tmp/2026-12-05-partner/sol/round76/FINDINGS.md) (prompt limit and staging); the Lead's decisions [round20](../../../../../tmp/2026-12-06-round20/DECISIONS.md), [round23](../../../../../tmp/2026-12-06-round23/DECISIONS.md), [REWIND-LATER](../../../../../tmp/2026-12-06-round23/REWIND-LATER.md), [round25](../../../../../tmp/2026-12-06-round25/DECISIONS.md), [round26](../../../../../tmp/2026-12-06-round26/DECISIONS.md); the Lead's [round27](../../../../../tmp/2026-12-06-round27/DECISIONS.md); the reviewer's [round 7](../../../../../tmp/2026-12-06-design-review/sol/round7/REVIEW.md), [round 8](../../../../../tmp/2026-12-06-design-review/sol/round8/REVIEW.md) and [round 9](../../../../../tmp/2026-12-06-design-review/sol/round9/REVIEW.md); owner picks [decisions-review-1.md](../../../../../tmp/2026-12-06-owner-review/decisions-review-1.md), [gateway-decisions-review-1.md](../../../../../tmp/2026-12-06-owner-review/gateway-decisions-review-1.md); TUI probes for prompt, queue, interrupt and approvals: [REPORT-2.md](/Users/shravansunder/code/projects/agentswitchboard-tui/tmp/2026-12-06-probes/REPORT-2.md) to REPORT-7 and `m4-harness.ts` (REPORT-8 and REPORT-9 are M3's page landing); Gemini's M4 checks [tmp/2026-12-06-gemini-verify/](../../../../../tmp/2026-12-06-gemini-verify/) (M4-DRIVING.md, M4-DRIVING-DETAIL.md, M4-PAGE-CHECK.md). All `tmp/` files are uncommitted and can be lost.
