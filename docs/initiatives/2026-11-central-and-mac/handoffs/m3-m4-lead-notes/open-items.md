# Open items

## Threads

- The conversation about his store model (section 4) is where the work stopped. He is waiting on design, not on more experiments.
- Not traced: how T3 Code and Orca save in-progress text (file and line).
- Not on any page: record round 6, the agent-kill probe.
- Not run: a real phone with the Router and Central; the same journey in local Claude Code and in Rex; real session sizes (needs his say).
- Router Host on this Mac was behind the CLI on 5 Dec (work-trail reads failed); restarting it is the owner's.

## Open with the owner since 09:26 ET 5 Dec: the project boundaries

His words: "what we need to make is a full design for M3, which is turning out to be a full project. Is it a project? What's the project boundary? I think session and gateway design need proper project boundaries and we need to design them."

M3 and M4 are milestones, not projects. The Lead proposed three boundaries by who owns the truth (Session: the Router; Gateway: gateway and daemon; TUI client: the shim) and told him in chat, with two alternatives. Not decided. Adding or splitting a project is the Initiative Lead's file (`initiative.ts`); do not edit it. The partner is attacking the proposal (helpers.md).

## After his boundary decision (09:41 ET 5 Dec)

- Hand the decision (two projects: Session and Gateway) to the Initiative Lead for the project list and the decision ledger. The board was unreachable from this session on 5 Dec; nothing has been sent.
- Still to settle with him, one at a time: where a request's receipt is kept (Session against Sessions Registry); what the read slice in Mac Cutover keeps; what a device shows after a Router restart.
- The partner's round 4 findings are only partly read by the Lead (the truth table of 39 ownership rows and both journeys remain).

## Open with the owner since about 09:50 ET 5 Dec: the tokio-quiche experiment

His words: "let's do an experiment for quiche-tokio and what we need to learn. The daemon will have lots of responsibilities later but we can focus on this one." "We need to separate work so the partner can organize it, or you can with another agent; we need to make sure we use the existing research." Platforms: "our devices are Macs, iPhones and Linux VMs."

Asked, not answered (he asked for the explainer page first, `quiche-explained.html`, delivered 10:00 ET):
1. A real link between two machines (this Mac as device, the spare Mac as machine; may the spare Mac be used today?) or one Mac with a simulated link.
2. Who runs it: a new Sol only for transport with the partner still checking the Lead, or the partner organising the transport work.
3. What to learn first: pacing from a Mac daemon, whether our admission loop fits tokio-quiche's interface, or the switch message.

Not commissioned until he answers. The five questions the experiment has to answer are on the explainer page (`#unknown`). Every brief carries the signing rule (helpers.md).

Lead's calls, 10:00 ET: the research record's one nudge (a section of older numbers with a table and no drawing) stays as a table; a drawing would add nothing to four rows of old results. The plan page was re-checked after `d-pipeline` became top-to-bottom: check and nudges clean, 12 of 12 drawings render.

## Answered by the owner 10:12 ET 5 Dec

- The spare Mac may be used (rules: `tmp/2026-12-04-experiments/SUNCLAW.md`; never write its address). This Mac being busy is the real condition, in his words; busy-machine runs count as real-use results and are not to be thrown away as "not timing-grade". The Lead's reading: keep both, the busy Mac as the real condition and the spare Mac as the quiet comparison, and say which a number came from.
- Next after round 10 returns: the real two-machine run (the spare Mac as the machine sending, this Mac as the device), and read his pacing notes in `owner-research/pacing.md` first.
- Carry into that brief: on the spare Mac, sleeps of processes started over ssh return late (10 ms about 40 ms late; SUNCLAW.md). A daemon that paces with its own timers depends on timers firing on time, so timer lateness on a Mac is part of the question, not only a fault of the test.

## Linux on Fly (owner, 10:18 ET 5 Dec: "for Linux I have Fly; we can spin up microVMs")

- He signed `fly` in at 10:21 ET. Throwaway machines go in the `personal` org (his earlier probe apps live there). No `sprite` command on this Mac.
- **Done 10:25 ET, Lead-run, two runs (`tmp/2026-12-05-fly-pacing-probe/RESULT.md`):** kernel 6.12.119-fly, the queue is fq as the machine comes up, the send-time option is accepted, 50 packets stamped 10 ms apart leave 10 ms apart (unstamped: inside 1 ms). Not shown: the far end, and tokio-quiche itself on that machine. The app was destroyed.
- What to check there, from Cloudflare's own words (quiche PR 2297): pacing "only works correctly on Linux and if TxTime is available (qdisc fq kernel module enabled)". So on a Fly microVM: is the send-time option accepted, what queueing setup does the interface have, can it be set to fq, and do packets then leave spaced.
- His pacing notes are checked claim by claim in `tmp/2026-12-04-experiments/owner-research/LEAD-READING-3.md`. Two things to carry: option A may be small (the wrapper's loop already waits; the switch is Linux-only and crate-private), and "Cubic first" is contradicted by round 9.

- 10:26 ET: his pacing notes grew a second part (another agent's research, his words). Checked in `LEAD-READING-3.md`. It assumes a **no-fork constraint** on tokio-quiche. Ask him once whether that is his rule; if yes, option A on the explainer page is out and the Mac daemon choice is B (our own driver on raw quiche) or C (stock wrapper unpaced). The platform picture after the Fly probe: a daemon on Fly gets paced BBR v2 from the stock wrapper (kernel part measured); a daemon on a Mac is the open case.

## Decided by the owner 10:28 ET 5 Dec: no fork of tokio-quiche

Option A on the explainer page (change the wrapper) is out as something we carry; it survives only as "propose it upstream". For a daemon on a Mac the choice is now: **B** our own small driver on raw quiche (pacing with our own timer, the same on every platform), or **C** the stock wrapper with BBR v2 unpaced and our admission loop doing the shaping. Round 10's arms T and W are those two. A daemon on Fly is not affected: the stock wrapper paces through the kernel there.

- 11:00 ET 5 Dec: the explainer page (`quiche-explained.html`) passes the page check and nudges after the partner's corrections, but **two drawings are not yet looked at after their last change**: `d-ways` (option A removed) and `d-platforms` (new, now top-to-bottom). The headless browser would not start with the machine's load at 119 to 169 (a disk scanner, a container helper and a linker were the top users; round 10's executables are signed). Render them before calling the page done.

## Being prepared for the owner (13:24 ET 5 Dec): where a request's receipt is kept

Not yet shown to him. What the Lead has opened so far:
- `session-stream/D9` (`projects/2026-11-session-stream/design-decisions.ts:74`), **agent-decided** by mac-lead on 26 Nov, weight "process": the session's row, saved life and operations are designed in the sessions project; "the log is not used to settle an operation after a crash, so the session database stays the one authority on operations".
- `sessions/D79` (`projects/2026-11-sessions/design-decisions.ts:984`), **owner's words**, 27 Nov: "The Mac drops fake idempotency and the provider_operations logbook, and its session tables are designed from first principles."
- `initiative/D110` (`initiative-decisions.ts:2667`), owner, 4 Dec: secrets live only in credentials.sqlite; it still names "session metadata/ops (provider-operations.sqlite)" and "M3 session content" as separate stores.
- `session-stream/D32` (`design-decisions.ts:472`), owner-decided 2 Dec: the session log is its own database file with its own single writer.
- `harness-contract/R14` (`design.ts:34`): one controller, one outcome per request, one saving path. `R42` (`design.ts:492`): a prompt reaches a harness only by being taken from the shared send ledger; "only a kept ledger with no take supports 'not sent'".
- Tested needs (partner rounds 1 and 2): the device's id is kept and the Router answers by it; with the id lost a scoped lookup is needed; a queued prompt has no place in the transcript yet; status-only left 1 effect where a blind resend left 2.

What must be guaranteed, from first principles (the Lead's, not yet checked with him): a device that sent a request and lost the link learns exactly one of "never received" or "received, and this happened", with no second effect; the receipt exists before the agent is asked to act; it can be found by the device's id even when the prompt is still queued or the session's record was replaced; the Router is the only writer.

Still to read before drawing options: what the sessions project actually designs for operations after D79 (is there any operations table today, in records and in code); whether the harness send ledger is saved or only in memory; Mac Cutover R43 and R11. A read-only survey helper is gathering the anchors; the Lead opens each before using it.

## Open with the owner since 13:32 ET 5 Dec: where a request's receipt is kept (brief shown in chat and as a page)

Page: `projects/2026-11-session-stream/decision-where-a-requests-receipt-is-kept.html` (check and nudges clean, 7 drawings rendered and looked at). Options: A the receipt is an event in the session's log (recommended); B a separate operations table with a repair rule; C nothing lasting (today's TUI path; the stand-in M3 can ship with). Requests that start, load or move a session stay with Sessions Registry and Mac Cutover in every option.

What the survey found and the Lead opened: no record says where a prompt's receipt is saved; the old `provider_operations` table exists in code (`crates/collaboration-runtime/migrations/202609200001_provider_operations.sql:1`; admits a repeat on the id alone, `provider_operation_store.rs:249-273`) and the owner ordered it dropped (`sessions/D79`); the TUI path makes a new id per call (`crates/codex-router-host/src/provider_acp_delivery_route/provider_content_commands.rs:155`); `session-stream/D7` and `D9` (agent-decided, 26 Nov) say the log settles nothing; `D28` (saved before shown) is still his. Survey items not opened by the Lead: the harness ledger being memory-only (its records `V9`, the plan file), Mac Cutover `R11`/`R43`/`DEL-11` quotes, sessions `D57`/`D88`.

Point back to this brief; do not ask again. Not blocking M3.
