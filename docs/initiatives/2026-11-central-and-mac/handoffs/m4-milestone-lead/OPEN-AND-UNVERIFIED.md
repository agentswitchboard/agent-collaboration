# Open and unverified (M4)

Sources: the typed records of both projects as they settled at 22:10 ET on 6 Dec; the read-only check (Demistify 1.49.1, `tmp/2026-12-06-demistify-convert/HOW-TO-REFRESH.md`) at 22:12 and 22:14, exit 0, same output both times ("Generated views are missing or stale"); the independent reviewer's rounds 7 to 9; the Lead's [round26](../../../../../tmp/2026-12-06-round26/DECISIONS.md) and [round27](../../../../../tmp/2026-12-06-round27/DECISIONS.md) decisions; the Initiative Lead's notes in [m3-m4-lead-notes](../m3-m4-lead-notes/); [owner-words.md](../m3-m4-lead-notes/owner-words.md). ss = session-stream, gw = daemon-gateway-tui, mc = mac-cutover.

## 1. The independent review

The same independent reviewer (OpenAI Sol, session `01a24c29-c422-7523-b542-8dcb285f31f9`) ran rounds 7, 8 and 9; all three end "M3: plan now / M4: plan with named waits". Reports: [round 7](../../../../../tmp/2026-12-06-design-review/sol/round7/REVIEW.md), [round 8](../../../../../tmp/2026-12-06-design-review/sol/round8/REVIEW.md), [round 9](../../../../../tmp/2026-12-06-design-review/sol/round9/REVIEW.md). The Lead answered round 7 with round 26 (Z1 to Z11), round 8 with round 27 AA1 to AA5, and round 9 with round 27 AB1 to AB3 ([round27/DECISIONS.md](../../../../../tmp/2026-12-06-round27/DECISIONS.md)).

**Not reviewed: AB1 to AB3.** They were written into the records after round 9, the last independent pass, and no reviewer has read them: the request-id fence written to the log ("request X retired, not admitted"); asking what happened is a command that settles the request, allowed only to that request's sender holding permission to drive; a stop sent unrecorded under D46's first option is never "not admitted"; one list of states (session-stream R62's, which gateway R43 refers to). **An M4 Lead has them reviewed by a different-lineage reviewer before planning on them.**

**Round 8's M4 planning table** (verbatim):

| Slice | Plan boundary / named waits |
|---|---|
| S15 | Yes settled log receipt/queue/producer structure; correct #2–4 status/payload/range before freezing affected contracts; owner D46 stop choice; A26 Central, S13/14. |
| S16 | Journey outline consuming S15/G05/G11; bounded real A33 measurement, A27/A34/35/36; D22–27 selected feature families; compiled two-Mac. V38/33 not current product proof. |
| G05 | Link/native routes plan, S15/G02/04/01; terminal status/range corrections; MC16 and drive ticket, D25 attachment. |
| G11 | Yes approvals/questions plan; G02/Approvals16 adoption and real capability. |
| MC16 | Proposed external owner yes, D43 drive and owning Lead. |
| G D22–27 | Owner decides actual optional families; record scope/owners/refusal or proof. Rewind D28 later, milestone unspecified. |

(S = session-stream, G = gateway. Round 8's items #2 to #4 were answered by round 27 AA1 to AA3; round 9 judged #2 and #4 closed and #3 partly closed.)

**Round 9, "What the planning Leads must not get wrong", lines 2 to 7** (verbatim; line 1 is M3's):

2. M4 AA1: S R62:718 promises final never-admit by request id, but M19:1064/R61:702 fence a *stage*, not all late inline/begin attempts across restart. Specify existing writer/log or admission identity/expiry fence and proof of finality across restart and inline/pieces; V29:1405 tests late finalize only.
3. M4 AA1/D46: S R62:718's no-receipt inference is unsafe for the possible unrecorded-stop exception (R61:703/D46). If selected, keep that operation unknown after restart, never falsely not admitted; distinguish in the status contract/proof.
4. M4 AA1 changes status from an observation (G R42:830 calls it a read) to retirement. Explicitly scope retirement to authorized drive operation on the matching request; M19 must own it with admission, not a read-only follower route.
5. G R43:854 lists only four on-record substates vs S R62:716's full set; carry all states (esp. claimed/may-have-happened), not just sent/refused. G part2:377 still describes an open polling policy in obsolete terms.
6. M4 D46 and G D22–27 choices, five proposed homes and external ticket/approval/serving/A26 seams remain waits; real resource/agent measures and compiled journeys are future proof.
7. Keep DEL15 producer/DEL16 consumer, G02 parity before retiring old peer; no planned check or static checker establishes runtime acceptance.

Lines 2 to 5 are what AB1 to AB3 answer (the line numbers in them refer to the records before AB); lines 6 and 7 stand as written.

## 2. Open with the owner, touching M4

The check's "Waiting on owner" lists, for M4: gw D22 to D27 and ss D46. With them, his yes on the proposed homes M4 needs.

| Item | What is open | What waits on it | Source |
| --- | --- | --- | --- |
| gw D22 | A new session from the TUI: in M4, or later and refused with a notice (Lead: in M4). Own extra work: the Router makes the new session with new ids, registers it with Central, and the screen gets a new witnessed first page (as for a fork) | gw DEL-05's routes and the Router's commands | gw design-decisions.ts; [m4-tui-commands.html#choices](../../projects/2026-11-daemon-gateway-tui/m4-tui-commands.html#choices) |
| gw D23 | The model, effort, agent and mode pickers (Lead: in M4). Own extra work: the per-family cost; nothing further known | same | same |
| gw D24 | Skills and the agent's slash commands (Lead: in M4). Own extra work: the per-family cost; nothing further known | same | same |
| gw D25 | Attachments and @-file search on the session's Mac (Lead: in M4). Own extra work: attachments go up R50's upload path (pieces, what fits, A33); @-file search the per-family cost | same; round 7 names D25 as a wait for gw DEL-05 | same |
| gw D26 | Compact, where the agent can (Lead: in M4). Own extra work: reading after the agent compacted is already covered (ss R40); compacting from the TUI the per-family cost | same | same |
| gw D27 | Copy and export of a whole transcript (Lead: later). Own extra work: showing or exporting a large prompt's whole body goes with it (ss R79) | same | same |
| ss D46 | If the disk cannot write, is a stop still sent once? (a) send the stop once, shown "stop sent, not recorded" (Lead's recommendation); (b) send nothing the disk cannot record | Holds ss DEL-15 and DEL-16 (check) | ss design-decisions.ts; [m4-driving.html#yours-disk-stop](../../projects/2026-11-session-stream/m4-driving.html#yours-disk-stop) |
| mc DEL-16 home | Serving commands on the Router's endpoint with permission to drive, M4, proposed by the Initiative Lead | gw DEL-05 (through gw A27) | [m3-m4-deliverables.html#yours-homes](../../projects/2026-11-session-stream/m3-m4-deliverables.html#yours-homes); [FROM-INITIATIVE-LEAD-M4-ADDITIONS.md](../m3-m4-lead-notes/FROM-INITIATIVE-LEAD-M4-ADDITIONS.md) |
| approvals DEL-16 home | Approvals waiting on one session for one person; placed in M3 | gw DEL-11 (through gw A26) | same page |
| gw DEL-12, ss DEL-18, gw DEL-13 homes | Later stubs (session actions; large attachments stored and sent); what is left in them depends on D22 to D27 | What M4 refuses | same page |

Not owner-open, but not confirmed by him either: R50's five conditions as the "relation" for the size limit (gw D18's record: "which he has not reviewed yet"); ss D40 ("Sounds good. Pros and cons?", may revisit); harness-contract D83's working steer on Antigravity, which Antigravity rejects today, so M4 is not accepted for Antigravity until it works or he changes the requirement (ss R73); his 20:03 line "we can build plugins later, but it has nothing to do with send", while M4's stop key rests on our plugin (gw M17), with no reply recorded.

## 3. Open assumptions on M4 deliverables

Mapping is the check's (22:14; unchanged since 21:47). All `open`. ss A21 and gw A21 are different assumptions.

| Id | On | One line | What closes it |
| --- | --- | --- | --- |
| ss A15 | ss DEL-15 | A page holds at most 64 items and 512 KiB (bounds the body-range read, R79) | Pinned-page measurement on the real Router |
| ss A20 | ss DEL-15, DEL-16 | A queue holds at most 32 prompts and 4 MiB; owns the numbers (gw A18 refers to it) | Measured before adoption; real agents |
| ss A21 | ss DEL-15, DEL-16 | A named state stays valid 30 s | Measured before adoption |
| ss A22 | ss DEL-15, DEL-16 | A prompt in one piece is at most the single-frame bound, gw A19's value; larger goes in pieces under gw R50 | gw V16 at and over the bound |
| ss A26 | ss DEL-15 | Sessions and Central accept a title change and a child session's registration from the Router | A Sessions record, or a named other home |
| ss A27 | ss DEL-15 | A large body and its search entry at placement save quickly enough at an agent's proven bound | Measured with A12's save cost at each agent's bound; if it fails, a question for the owner |
| gw A17 | gw DEL-05 | The shim answers the TUI's prompt call within 10 s (gw R44: the bound applies to each call of an upload) | Measured on the real link |
| gw A18 | gw DEL-05 | The waiting list's caps are ss A20's values | Real agents (V16, ss DEL-16) |
| gw A19 | gw DEL-05 | Inline up to 384 KiB encoded; owns the number (ss A22 refers to it) | V16 |
| gw A21 | gw DEL-05 | The room left for control and live text, W/2 - P | Real sockets between two Macs (V8, V13) |
| gw A25 | gw DEL-05 | Sessions DEL-23 (the ticket) exists; drive scope for M4 | The record; then named in `blockedBy` |
| gw A26 | gw DEL-11 | Approvals DEL-16 exists | Owner's yes and the record |
| gw A27 | gw DEL-05 | mc DEL-16 serves commands with permission to drive | Owner's yes and the record |
| gw A31 | gw DEL-05 | Our plugin uses the composer's text and the store's prompt function, which the TUI does not promise to plugins | Compiled app at the pinned version |
| gw A33 | gw DEL-05, ss DEL-16 | Each agent and version has a proven size bound; none measured | Only real agents at named versions: ss V33's size cases, stepping up to a ceiling set for that run (round 27 AA3); the scripted Router of V16 cannot close it |
| gw A34 | gw DEL-05 | Memory and disk reservations for a prompt in pieces; none measured | V16 peak memory and staged disk at the agents' bounds |
| gw A35 | gw DEL-05 | Ask before an upload longer than 10 s | First measured two-Mac run (V2, V16) |
| gw A36 | gw DEL-05 | A stage's expiry is set at begin from the estimate, under a ceiling the Router sets | With A34 and A35, the first measured two-Mac run |

Not tied to an M4 deliverable by the check but bearing on M4: ss A11 (the sender of an input can be carried to its record; open, cited by no rule); ss A25 (an agent can rewind exactly; later, no M4 deliverable relies on it); gw A30, A32 (TUI behaviours behind M3's page landing that M4's screens also use).

## 4. Shown only by source reading, script runs or models

| What | What was shown, and where | What would prove it |
| --- | --- | --- |
| Each agent's size bound (gw A33) | Source reading only: no limit published for Claude through ACP, Cursor or Antigravity; Claude's ACP source silently ignores some resource kinds ([Sol round 76](../../../../../tmp/2026-12-05-partner/sol/round76/FINDINGS.md)) | The real-agent journey ss V33 at named versions (the scripted Router of gw V16 cannot close A33) |
| What the TUI can produce | Source reading: 20 MiB per paste of up to 32 file paths, images and PDF only; text has no cap of its own; the clipboard limit at the pinned OpenTUI version unknown (Sol round 76) | The compiled app |
| Memory, disk and upload time (gw A34, A35) | Arithmetic: at the shaped phone rate 1 MiB about 4 s, 20 MiB 80 to 107 s; a home network unmeasured (Sol round 76) | V16 and the first two-Mac run |
| Rename per agent | Source reading: the Router's own title on all three; native rename not wired or unknown; nothing run ([Sol round 75](../../../../../tmp/2026-12-05-partner/sol/round75/FINDINGS.md) B1; ss R75) | V39 (made-up agent, kills), V38 live, V19 compiled app |
| Fork per agent | Source reading: Claude through ACP has a native fork (cut point unproven); Cursor unknown; Antigravity does not advertise it (Sol round 75; ss R76) | A live probe on each agent; V39, V38 |
| Steer per agent | Claude and Cursor: no code shows it; Antigravity rejects the steering call, "tested only in unit tests" ([m4-driving.html#agents](../../projects/2026-11-session-stream/m4-driving.html#agents)) | V32 live |
| Interrupt of a named turn | Unproven on all three: ACP's cancel names only the session; live Claude can answer "outcome unknown" in a race (same table) | V32; the real Router refusing a late stop |
| Queue | "Claimed, not run" on all three; in memory only today (same table) | V30, V33 with real agents |
| Approvals and questions from the TUI | Claude's approvals wired to Central, live smoke open; Cursor and Antigravity unproven; structured questions over ACP "claimed, not run" (same table) | V17, V33; the ACP schema and live prompts |
| Receipts survive kills | Sol's model on real SQLite: 128 kill points, 0 wrong answers, 0 double runs; the layout closest to D33 kept receipts as private rows, not events; counts, not timings ([sol-m4/](../../../../../tmp/2026-12-06-gaps/sol-m4/); ss R61 cases) | V29 on the Router's real log; V36 a real power cut on a sacrificial machine |
| The TUI side of driving | Script runs of the unchanged TUI at 521ceac against a made-up server: the reply under the TUI's own id, refusal text in the TUI's notice, the 10 s bound blocking one session only, the approval prompt and "answered elsewhere" in about 25 ms, Escape 200 of 200, the TUI's own interrupt failing 5 of 100 ([REPORT-2.md](/Users/shravansunder/code/projects/agentswitchboard-tui/tmp/2026-12-06-probes/REPORT-2.md) to REPORT-7; m4-driving.html) | The compiled app on two Macs (V16 to V19) |
| Hiding and refusing TUI commands | Read in source, not run; the 48-command map is from a run of the TUI ([m4-tui-commands.html#sources](../../projects/2026-11-daemon-gateway-tui/m4-tui-commands.html#sources)) | V19 in the compiled app |
| Two screens with skewed clocks; the TUI's id order against ours | Open tests (m4-driving.html "What is settled, what is open") | Run them in the real TUI |

## 5. Not in M4

| What | Why, and the record |
| --- | --- |
| Rewind (undo, redo, revert to here) | Owner moved it later (gw D28); refused with a notice on every entry, no route built (gw R58; ss R77 marked later; ss A25 later) |
| Resuming a broken upload; keeping unsent prompts on the person's Mac; copying bodies between Macs; tuning to a poor link | [round25 Y3](../../../../../tmp/2026-12-06-round25/DECISIONS.md) "Not in M4"; no outbox (ss D44, D45) |
| Showing or exporting a large message's whole body over the link | Goes with transcript export (gw D27's own extra work); ss R79 is used only by the Router and the checks in M4 |
| The six command families of D22 to D27 | Refused with a notice unless the owner chooses them in M4 |
| Dangerous commands (shell, terminal, worktrees, delete a session, integrations, MCP servers, reload, restart, plugin management) | Hidden or refused on every entry (gw R59) |
| Several people or devices driving one session | M5e; M4's exact-turn interrupt only stops one driver stopping another's turn ([m4-driving.html#left-out](../../projects/2026-11-session-stream/m4-driving.html#left-out)) |
| Moving a live session to another machine | sessions DEL-21, later |
| Codex; Claude through its SDK | M5c; M5b (initiative D109, D127) |

## 6. Seams to other projects not typed yet

| Seam | What M4 needs | State | Source |
| --- | --- | --- | --- |
| mc DEL-16 | Serve commands on the Router's endpoint with `drive_sessions`; depends on mc DEL-15, sessions DEL-23, ss DEL-15 | No record; owner's yes waiting | FROM-INITIATIVE-LEAD-M4-ADDITIONS.md |
| sessions DEL-23 (drive scope) | The ticket carries `drive_sessions`; checked at admission and at effect | No record | [FROM-INITIATIVE-LEAD-WORKSPACE-TICKET-SEAM.md](../m3-m4-lead-notes/FROM-INITIATIVE-LEAD-WORKSPACE-TICKET-SEAM.md); [SEAMS-FOR-OTHER-PROJECTS.md](../m3-m4-lead-notes/SEAMS-FOR-OTHER-PROJECTS.md) section 2 |
| approvals DEL-16 | M4 adds: the answer to Central as the person; the same answer twice returns the saved result (approvals R2) | No record; owner's yes waiting | SEAMS-FOR-OTHER-PROJECTS.md section 3 |
| Sessions: title and child session | Accept the Router's title copy (the title's owner is the Router's log, M21) and a fork's registration | No record anywhere (ss A26, now on ss DEL-15) | ss design-assumptions.ts A26 |
| mc DEL-11 | Room for M4's commands, queue and receipts in the exported types | Record still holds the three-call contract (M3 package) | [../m3-milestone-lead/OPEN-AND-UNVERIFIED.md](../m3-milestone-lead/OPEN-AND-UNVERIFIED.md) section 4 |

## 7. Where sources still disagree

Checked at about 22:15 ET against the records (last changed 22:10; the read-only check, Demistify 1.49.1, exit 0 with the same output at 22:12 and 22:14) and the pages. Fixed since the earlier draft and removed from this list after checking each: rename and fork on the pages (now built in ss DEL-15, proven in DEL-16); ss DEL-16's scope (now holds R75, R76); the numbers held twice (ss A20 owns the queue's caps and gw A19 the inline bound; gw A18 and ss A22 refer to them); D18's wording on the pages ("the Lead's proposal, gateway R50, not reviewed by you yet"); the page terms no record held ("the shared command contract" is now "the command rules (R60 to R80)"; gw DEL-11's "agreed rule for who may answer" is now D43's permission); the M4 picture drawing the ticket and switching into DEL-15; ss D42's option text; gateway part 2's command callout.

| What | The check | The records | The pages | Other |
| --- | --- | --- | --- | --- |
| D22 to D27 against M4 deliverables | Lists ss D46 against ss DEL-15 and DEL-16; D22 to D27 against no deliverable | D22 to D27 are in no deliverable's scope | Banners: building waits on "which TUI commands join M4" | Round 8: D22 to D27 set gw DEL-05's and ss DEL-16's feature families |
| gw DEL-05's cross-project edges | Waits on ss DEL-15, gw DEL-01, 02, 04 only; sessions DEL-23 and mc DEL-16 appear only as A25 and A27 | `blockedBy` lacks sessions DEL-23 and mc DEL-16 | Needs "the person ticket with driving on" and mc DEL-16 ([#d-g05](../../projects/2026-11-session-stream/m3-m4-deliverables.html#d-g05)) | Initiative Lead: mc DEL-16 depends on mc DEL-15, sessions DEL-23 and ss DEL-15 |
| gw DEL-11's cross-project edge | Waits on gw DEL-02 only; approvals DEL-16 appears only as A26 | `blockedBy` lacks approvals DEL-16 | Needs "Waiting approvals" ([#d-g11](../../projects/2026-11-session-stream/m3-m4-deliverables.html#d-g11)) | SEAMS section 5: "Gateway DEL-11 needs approvals DEL-16" |
| ss DEL-16's cross-project edge | Waits on ss DEL-15, gw DEL-05, DEL-11 | As the check | Also "every M4 serving piece", which includes mc DEL-16 (not typed) | |
| The milestone page | | At most once (ss R60, R62); ss DEL-15, DEL-16 and gw DEL-05 are M4 core; fork and rename in M4, rewind later (ss D42, gw D28) | [milestones.html](../../milestones.html) (21:21): M4's proof of done says "exactly-once durable receipts" and the full-journey row "exactly-once receipts"; "session-stream/DEL-15..17 ... and daemon-gateway-tui/DEL-05..06 follow-ups remain later until promotion is approved"; gw DEL-12 holds "rename/delete/fork/undo"; staffing "Claude Opus Lead" (the owner's 20:10 words make the Lead Neon) | The Initiative Lead's page; its queued fixes (FROM-INITIATIVE-LEAD-M4-ADDITIONS.md section 2) cover the first two, not the DEL-12 or staffing lines |

One point for whoever reviews AB1 to AB3 (this helper's reading, not a finding): ss R63 is titled "Asking never acts" and says a status question "never starts, queues, resumes or sends anything", while R62 and gw R42 now say asking settles the request and writes a retirement event. The two statements do not contradict as written, but the title reads differently from the new behaviour.

Not verified: no page was rendered (the check says generated views are stale, so a rendered page may lag its records); no product code, probe or agent was run.
