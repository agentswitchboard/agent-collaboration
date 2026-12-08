# Decided: do not reopen (M4)

Build from these. The owner said on 5 Dec 13:46 that "all my decisions before are something we can discuss and advocate" ([owner-words.md](../m3-m4-lead-notes/owner-words.md)), so a decision is reopened only with new evidence, as a framed decision page to him, never by building around it.

Sources: session-stream [design-decisions.ts](../../projects/2026-11-session-stream/design-decisions.ts) (ss), gateway [design-decisions.ts](../../projects/2026-11-daemon-gateway-tui/design-decisions.ts) (gw), [initiative-decisions.ts](../../initiative-decisions.ts), [owner-words.md](../m3-m4-lead-notes/owner-words.md), his picks in [decisions-review-1.md](../../../../../tmp/2026-12-06-owner-review/decisions-review-1.md) and [gateway-decisions-review-1.md](../../../../../tmp/2026-12-06-owner-review/gateway-decisions-review-1.md). Quotes have spelling fixed. "Against the Lead" means he chose a different option from the one the record marks `recommended`.

## 1. Owner decisions made for M4, newest first

| Record | What he chose | His words as recorded | Date (ET) |
| --- | --- | --- | --- |
| gw D12 | The daemon and the link crates it shares with the gateway live in the TUI's repository, beside the gateway, built and released from there. Against the Lead (Router's repository). | "In the TUI's repository. I think this is what I initiated with the prior TUI code and PRs." | 6 Dec 20:46 (owner-words heading; the M3 README says 20:44) |
| gw D28 | Rewind is not in M4; it moves to a later milestone (the record's chosen option now reads "A later milestone"). In M4 the TUI's undo, redo and revert are refused with a notice. He named no milestone; the Initiative Lead places it on the map. Against the Lead (an honest-refusal command path built in M4). | "Rewind is less important than fork and rename and others, so you can push that to a later milestone." | 6 Dec 20:41 |
| gw D18 | A prompt larger than one frame is sent in pieces, built in M4. The limit is to rest on a relation, not a picked number; the Lead's proposal (R50's conditions) he has not reviewed. Against the Lead (one frame in M4). | Picked "Sending in pieces ... is built in M4"; then "OK, this should be based on a heuristic or relation, not some arbitrary 20 MiB." | 6 Dec 20:02; 20:04 |
| gw D20 | Enter = send now: starts a turn if idle, steers the running turn; refused where the agent cannot take text mid-turn. The Lead's recommendation. | Picked "Send now"; commented "Doesn't it mean steer? I'm confused. What plugin?"; then "Enter is steer, or send; queueing is its own key." | 6 Dec 20:02; 20:03 |
| ss D42 | Fork and rename are in M4 (rewind later, gw D28). Against the Lead (later, in the TUI-actions stub). | Picked "In M4"; "TUI commands: I need to actually use the TUI, so it needs to be functional." | 6 Dec 19:56; 19:57 |
| ss D33 | A command's receipt is an event in the session's log. Against the Lead (the Router's session store, apart from the log). | Picked "An event in the session's log" | 6 Dec 19:56 |
| ss D35 | A queued prompt across a Router restart is kept, and paused until he acts. The Lead's recommendation. | Picked "Kept, and paused until you act" | 6 Dec 19:56 |
| ss D37 | After he stops a turn, queued prompts wait until he sends, as the unchanged TUI does. The Lead's recommendation. | Picked "They wait until you send" | 6 Dec 19:56 |
| ss D44 | The Router makes a user message's id; his Mac makes the send id; no outbox in M4. The Lead's (changed) recommendation; his own idea had been the client-made id. | "Yes, makes sense." (after "Why can't the client create the UUIDv7 and send it to us ...?" at 19:24) | 6 Dec 19:47 |
| ss D43 | One authorization model from day one: workspace membership plus named permissions; `drive_sessions` in M4, checked at admission and again at effect. Approved through the Initiative Lead. | "Yes to 1; it does look like it aligns." | 6 Dec 19:37 |
| ss D41 | The 100 ms is a target, not a hard limit; while recording is behind, no new turn or command for that session (a stop is still accepted; R68). The Lead's recommendation. | "Target." | 6 Dec 19:09 |
| ss D40 | Force a save as soon as a lasting event is waiting; a receipt is flushed at once (R60). The Lead's recommendation; the record says he may revisit. | "Sounds good. Pros and cons?" | 6 Dec 19:09 |
| ss D38 | A forced save, batched every 100 ms; losing up to 100 ms of unconfirmed data is acceptable. Against the Lead (an ordinary save). | "I think this is better: every 100 ms, batched, and 100 ms of data is fine to lose." | 6 Dec ~17:20 |
| ss D31 | Search covers what the person typed, the agent's replies and what each tool was asked (applies to large messages kept by reference, R78). | "This makes sense to me." | 6 Dec ~17:20 |
| initiative D127 | The milestone cut: M4 = TUI full driving and TUI approvals over Central; members ss DEL-15, DEL-16, gw DEL-05, DEL-11. | "Yes, I allow it." | 6 Dec 13:29 |

## 2. Earlier owner decisions M4 inherits

| Record | One line | Date |
| --- | --- | --- |
| harness-contract D83 | A steer goes into a running turn; otherwise an error with why and the proper next move; a working steer is required on Antigravity (ss R73: M4 is not accepted for Antigravity until it works or he changes this) | 27 Nov |
| harness-contract D85 | "Queue should be supported." "I don't want messages to be sent in the queue by default." Also the earlier wish for fork, rename and rewind (a wish, not a milestone) | 27 Nov |
| sessions D79 | Drop fake idempotency and the old operations table (a worklog summary, not his words verbatim, per the M4 page) | 27 Nov |
| initiative D47 | Keep the caller's own queue: the Router holds the input and sends it when the turn ends (D37 settles the stop case) | 25 Nov |
| initiative D48 | A steer with no running turn is refused: "Tell the caller it's invalid, why, and what the right state transitions are." | 25 Nov |
| initiative D13 | Approvals can be answered in a client attached to the session, through Central, as the signed-in person | 19 and 23 Nov |
| initiative D104 | No shortcuts: live serving only after Central sessions and approvals (sessions DEL-03, approvals DEL-08) | 30 Nov |
| initiative D116, D123, D92; workspace-collaboration D8 | Strict workspace membership; concrete `WorkspacePermission` variants; access = person and workspace, revoked on leaving; attaching a machine needs org AllowMachine and an active Workspace Manager | 27 Nov to 6 Dec |
| ss D16 | The Router's own UUIDv7 per item, never changing; others' ids kept beside it ("Make sure we lose no correlation to any systems and their own ids", 6 Dec 11:55) | 2 Dec |
| ss D22 | Frames up to 512 KiB, items up to 384 KiB; unchanged by large prompts (R78) | 1 Dec |
| ss D26, D32 | A numbered event log per session; its own database file with one writer (receipts are written by that writer, M19) | 2 Dec |
| gw D2, D4, D6 | The link is built on tokio-quiche; no credit ledger of our own; explicit state machines tested with Hegel (the command machine included) | 6 Dec 07:10, 10:05, 10:15 |

Sources: the M4 page's "What you asked for" table ([m4-driving.html#asked](../../projects/2026-11-session-stream/m4-driving.html#asked)) and the M3 package's [DECIDED-DO-NOT-REOPEN.md](../m3-milestone-lead/DECIDED-DO-NOT-REOPEN.md) section 2.

### Owner words that govern M4 but are not typed decisions

| Words | Date (ET) | Source |
| --- | --- | --- |
| "Without driving I don't see hardening works. It impacts transport ..." (driving shapes the link now) | 6 Dec 11:52 | owner-words.md; cited by gw D16 |
| "I think in general all events should have a UUIDv7 for each 'item' that's ours, with correlation." "Should commands from gateway (TUI) have correlated ids too?" (the Lead answered yes: the request id, ss R25 and the M4 page's ids table) | 6 Dec 18:24 | owner-words.md |
| "We can build plugins later, but it has nothing to do with send." The Lead did not read this as moving our plugin out of M4; M4's stop key rests on it (gw M17, R46). No reply recorded. | 6 Dec 20:03 | owner-words.md |
| The TUI is fixed; our plugins are the only addition ("Yes TUI (only plugins for effect RPC is extra)") | 5 Dec 13:49 | owner-words.md |
| Staffing: "the lead will be Neon, Opus implementers, Sol verifiers and Sol or Neon reviewers" | 6 Dec 20:10 | owner-words.md |
| No forks of quiche, tokio-quiche or quinn; public interfaces only | 5 Dec 10:28, 10:29 | owner-words.md |

## 3. The Lead's agent decisions M4 rests on

None of these is an owner decision. "Not confirmed" means the owner has not said yes to it in any recorded word.

ss D46 (a stop when the disk cannot write) was an agent ruling until round 26 Z8; it is now an owner-open choice and holds ss DEL-15 and DEL-16 ([OPEN-AND-UNVERIFIED.md, section 2](OPEN-AND-UNVERIFIED.md#2-open-with-the-owner-touching-m4)). For context only: ss D47 (agent, round 26 Z9) sets M3's item cuts under D22 (text at most 320 KiB, metadata caps, a notice item as the last guard); M4's large messages stay inside it through R78's preview and reference.

| Id | One line | Owner |
| --- | --- | --- |
| ss D45 | "A prompt that could not be sent, when things are back": not applicable under D44 (nothing waits on his Mac) | Follows from his D44 yes; not asked separately |
| ss D39 | A lasting event (a receipt included) is confirmed and shown only after the forced batch holding it succeeds | Not confirmed |
| ss D36 | The Router keeps three verbs: explicit start, explicit steer, and 'auto'; the TUI's Enter sends 'auto' (gw D20) | Not confirmed (made a ruling in the Lead's round 12) |
| ss D9 | The Router's session tables are designed in the Sessions project (M19 is governed by it; under D33 no receipt store is needed there: ss A24 and gw A28 refuted) | Not confirmed |
| gw D16 | Five pure state machines; the fifth (commands) specified in M3 and built in M4 (gw DEL-05), with its Hegel test | Not confirmed |
| gw D13, D14 | One gateway-opened stream per request (the command stream included); one table of classes, interrupt and status in rank 1 (R49) | Not confirmed |
| gw D3, D15, D17 | Stock tokio-quiche with BBR v2, public interfaces only; fixed windows; the simulated network is a stand-in for quiche | Not confirmed |
| gw D1 | The TUI's shim turns items into screen rows; gateway and daemon only carry items | Not confirmed |

The Lead's proposed rules behind M4 (all marked "proposed" on the pages; none reviewed by the owner):

| Lead's decision file | What it set | Records |
| --- | --- | --- |
| [round23 X1](../../../../../tmp/2026-12-06-round23/DECISIONS.md) | Receipt events: what each is, not part of the history a screen draws, not searchable, generic refusal with nothing written for someone who may not drive, flushed before "received", claim flushed before hand-off | ss R60 to R63, R66 to R72, M19, V29, V36 |
| round23 X2, [REWIND-LATER](../../../../../tmp/2026-12-06-round23/REWIND-LATER.md) | Rename = the Router's own title on all three agents; fork where the agent can, new ids, same workspace and Mac, registered with Central; rewind later | ss R75, R76, R77, M21, V38; gw R56 to R58, V19 |
| round23 X3 | Every TUI command classified into five families; the six "needed" families became owner choices D22 to D27 | gw D22 to D27, [m4-tui-commands.html](../../projects/2026-11-daemon-gateway-tui/m4-tui-commands.html) |
| [round26 Z1 to Z11](../../../../../tmp/2026-12-06-round26/DECISIONS.md) (21:16 and 21:40, answering reviewer round 7 and the M3 Lead's Q3 to Q5) | For M4: M3 keeps only seams (Z1); a received or queued receipt holds the prompt or its body reference (Z2); message, place and search entry made at placement, and the body's life defined (Z3); the command writer alone orders finalize, stop, cancel and expiry, 'auto' resolved at finalize, loss around finalize is "unknown" unless proven (Z4); the consumer verifies the whole body (Z5); one canonical id plus a display alias, no outbox (Z6); rename and fork built in ss DEL-15 (Z7); D46 to the owner (Z8). Z9 to Z11 are M3 (item cuts, the quinn proof peer, the first paging route) | ss R75, R76, R78, R79, R80, M18, M19, M21, V39, A27; gw R42, R44, R47, R49, R50, M15, V16, A33 to A36; ss D46, D47 |
| [round27 AA1 to AA5](../../../../../tmp/2026-12-06-round27/DECISIONS.md) (21:51, answering reviewer round 8) | "What happened" has four answers (on record, not admitted and final, cannot tell yet, unreachable); a receipt holds the whole accepted prompt and its settings; the real-agent size run has a finite envelope; D47's retention said out loud; two M3 clarifications | ss R35, R62, R78, R80, M19, V29, V33, D47; gw R43, R50, V16 |
| [round27 AB1 to AB3](../../../../../tmp/2026-12-06-round27/DECISIONS.md) (22:06, answering reviewer round 9). **Applied after the last independent pass; no reviewer has read them; have them reviewed before planning on them** | The request-id fence written to the log ("request X retired, not admitted"); asking what happened is a command that settles the request, owned by M19, allowed only to that request's sender holding permission to drive; a stop sent unrecorded under D46's first option answers "no record: a stop may have been sent", never "not admitted"; one list of states (ss R62's; gw R43 refers to it) | ss R61, R62, R80, M19, V29; gw R42, R43, V16 |
| [round25 Y1 to Y5](../../../../../tmp/2026-12-06-round25/DECISIONS.md) | What fits (five conditions, no picked total); large message kept as preview plus reference; begin, pieces of at most 16 KiB, finalize; stop and "what happened" never behind an upload; search over large text; one body-range read call | gw R49, R50, M15, V16, A33 to A35; ss R60, A22, R78, R79, M18, M19, V29, V36 |
| [round20 W1](../../../../../tmp/2026-12-06-round20/DECISIONS.md) | `drive_sessions` checked at admission and at effect | ss R70 (from his D43) |

### Superseded or dropped: do not build from

- ss D45's options (a waiting outbox; sending by itself): fall away under D44.
- The "exact send from our plugin" option of gw D20 and the "TUI's own Enter with our key record" idea (dropped after seven probe rounds): [m4-driving.html#enter](../../projects/2026-11-session-stream/m4-driving.html#enter).
- A separate receipts store and sessions DEL-25: not needed under D33 (ss A24 and gw A28 refuted).
- gw D28's "honest-refusal command path built in M4": not chosen; no rewind route is built (gw R58).
- Round 25 Y4's "search entry written in the same forced batch as the receipt": replaced by round 26 Z3 (message, place and search entry made at placement). Round 25 Y3's "nothing resumes; the screen shows not sent" after a loss before the receipt: replaced by Z4 (unknown unless the Router proves the stage was retired).
