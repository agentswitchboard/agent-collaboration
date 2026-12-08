# 🦁 Handoff: M3 and M4, the session stream and the TUI (design Lead)

Written at 07:09 ET on 5 December 2026 by the outgoing Lead (claude-local session `b6c5a046-59b2-465e-b566-f57f0f06cf98`, Claude Fable 5.2), at the owner's request. The session had been summarised several times and had started to drift; a fresh session takes over from this file. **Design only. No product code.**

Read this file once, then the pages under "First reads". Do not report status from this file alone: it is a summary, and the pages are the truth.

---

## 1. What we are trying to do

The owner's words:

- "I want updates that feel like Rex, even remote Rex. We should feel like it is Claude Code with the local computer as much as possible."
- "I want to be able to use the tool in the complex IDE on any device and talk to machines that are many-to-many with central, and have the machines work with agents easily and quickly."
- "Expect terrible connections like on phones."
- "Help me understand the paths we can take and tradeoffs."
- "Use grounding and verify, do not respond with intuition ever."

The yardstick is a person acting in a view: open a session, read live text, scroll, send, interrupt, answer, come back after a drop, switch session, use a second device. It is not a transport sample.

```
   person, on any device
        │
   TUI: OpenCode's screen, unchanged      ← pinned at 521ceac004e59fbbfca0929596107cd8430f2b26, upgraded only behind 34 checks
   shim + our plugin                      ← the shim speaks OpenCode's shapes and hides a dropped link; the plugin tells the person
   gateway on the device                  ← holds what the device has; knows what is in view
        │   one direct QUIC connection per machine (streams and datagrams)
   daemon on the machine
   Router                                 ← the only writer of a session
        │
   agents: Claude, Cursor, Antigravity over ACP now; Codex and the native SDKs in M5

   Central: introduces devices and machines, carries other messages (approvals). It is NOT on a session's path.
```

## 2. Where this sits in the broader system

The initiative is "Central and the Mac": a distributed agent system. Central, and many machines in a fleet; agents on different machines, and bots, coordinate in workspaces; a signed-in device gets real access to a machine's Router. The milestone map is [milestones.html](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/milestones.html).

| Milestone | What it closes | State on 5 December (from the map) |
| --- | --- | --- |
| M0 | Foundation and the reviewed map | 18 of 19 accepted |
| M1 | Enrolled Macs, live Central, messaging, board tools | Live in production |
| M2, M2b | Autonomous agents; people as workspace members | Merged; cutover pending the owner |
| **M3** | **Sessions stream and TUI MVP: watch a real turn** | **Design. This handoff** |
| **M4** | **TUI full driving and restart-proof history** | **Design. This handoff** |
| M5a, M5b, M5c | Harness core; Claude native SDK; Codex app-server | After M4 |
| M6 | Integration, retiring the old, packaging | Last |

Two projects carry M3 and M4, and this Lead designs across both:

- **session-stream** ([folder](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-session-stream/)): what the Router knows about a session, keeps, and serves.
- **daemon-gateway-tui** ([folder](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-daemon-gateway-tui/)): how that reaches a device and what the person sees. The TUI's own repository is `/Users/shravansunder/code/projects/agentswitchboard-tui` (OpenCode vendored under `vendors/opencode`).

## 3. What M3 is shaped for, then M4

```
M3  watch a real turn, live, from a remote machine
    Router turns what an agent reports into typed items (a session has turns, a turn has items,
      an item has a kind, a stable id and a fixed place) and stops dropping tool input, output and diffs
    items are kept in MEMORY and served as a watch: history so far → marker → live updates,
      text arriving as additions, honest endings (continue / start again / stop)
    Router → daemon → gateway → shim → the unchanged OpenCode screen
    no wait on disk, on commands, or on the M5 harnesses
    Stage 1 is design and types (in parallel with M2); Stage 2 serving waits for M2 admission

M4  sessions survive a Router restart, and a person drives a session from the TUI
    every lasting fact saved once as a numbered event in the session log (SQLite, own file, one writer);
      the readable view and the search are derived from it in the same save
    a reader continues after the last number it saw, also across a Router restart
    a restart closes what was open as "interrupted"; an agent's replay only fills those turns, never replaces the log
    commands: prompt (steer or queue), edit or cancel a queued prompt, interrupt, answer approvals and questions
```

The pages: [where we are going](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-session-stream/where-we-are-going.html) (the core is four things: the typed session, the kept record, the watch, the commands), [the event log](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-session-stream/event-log.html), [the specification](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-session-stream/specification.html), [M3 stage 1 design](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-session-stream/m3-stage-1-design.html). The two storage pages (`storage-what-the-router-keeps.html`, `storage-the-tables.html`) carry a banner: their kept-view design was replaced by the event-log design. Do not design from them.

**The owner's rule on 5 December: "we are designing all the session stuff and everything is under decisions."** Nothing in the decision file binds the design. In particular D29 ("live text is never saved") and D24 were decided by an earlier Lead agent, not by the owner. Treat every entry as a proposal with its evidence. What the owner has said in his own words still stands until he changes it: data flows one way and only the Router writes; SQLite; Central introduces and sessions go direct; not iroh; the handshake is out of scope; OpenCode's client unchanged with a shim and a plugin.

## 4. The owner's model of the session store (stated 5 December, NOT yet recorded as a decision)

His words: "I thought we should save the live text at X interval in an intermediate table?" · "Think of it like a committed path, and a hot path directly to the device, and checkpoints on the hot path." · "Most items like in the T3 Code and Orca examples would have checkpoints on committed paths, so really we can have all 3." · "'Checkpoint' means something else for T3 Code; I just used a word to explain; if that doesn't explain it, find other words."

```
agent ─► Router (only writer)
           ├─ committed path:  lasting change ─► saved, numbered ─► sent ─► device
           │                   with a view of each item's latest state, kept in the same save
           └─ hot path:        live text ─► straight to the device (not numbered)
                               └─ every X: the text so far of each open item, saved in a side table
```

| His words | Where it already is in the M3 and M4 design |
| --- | --- |
| Committed path | M4's session log |
| "Checkpoint" on the committed path | The view derived from the log in the same save (my reading; he has not confirmed it) |
| Hot path straight to the device | M3's live watch from memory, text as additions |
| Saving live text every X | **New.** The 2 December design says live additions are never saved |

So his model changes the written design in one place: after a restart an open item would read "interrupted" with the text last saved, where the rule today (R40) says "interrupted" with no output.

**Where the conversation stopped:** I asked him whether that one row is the change he means. He has not answered. I read "committed" as saved before it is sent (option B of decision 1 below); he has not said so in those words. **Do not record any of this as his decision until he says it.** A selection made while he is asking what something means is never a decision. And do not ask him to confirm it over and over: I did, four times, and it was one of the things that went wrong.

Evidence gathered for his model (all in `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/`):

| What | Result | State |
| --- | --- | --- |
| Router killed mid-item, live text unsaved against saved in 100 ms groups (4 Dec) | 0 of 621 bytes back against 460 of 621 | Checked by me; on the report |
| The three parts together on one writer ([findings](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/record/round6/FINDINGS.md), [my check](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/record/round6/LEAD-CHECK.md)) | Typical wait on a lasting save unchanged (0.89 against 0.97 ms). Slow-case figures are noise: the Mac was loaded. A timer does not bound the loss: 9 of 720 saves landed more than 100 ms late. Same file lets finish, view and removal of the side row be one save; an own file avoids waiting behind a stuck save but leaves a cleanup gap | Table recomputed by me from raw rows; **not on any page yet** |
| What Claude's agent program keeps when its parent is killed mid-reply ([result](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/acp-kill/RESULT.md)) | Parent killed: the agent exited within 1 s and a later load replayed 1,431 bytes of the reply. Agent itself killed: 0 back | One run each, run by me; **not on any page yet**. Cursor and Codex not run |

What that last row means: for Claude, when only the Router dies, the agent already has the unfinished text, so interval saves cover the time until the next load and the case where the agent dies too. A saved row of live text can only mean "as last seen by the Router", never "this is where the item ended" (Codex keeps running without the Router).

## 5. The research: what was tested and what it showed

Everything is on one report, pictures first: [transport-paths.html](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-daemon-gateway-tui/transport-paths.html) (about 2,300 lines, 47 drawings; section ids below). The short owner page is [morning-2026-12-05.html](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-daemon-gateway-tui/morning-2026-12-05.html). Evidence, each folder with a `LEAD-CHECK.md` saying what I reran or recomputed: [evidence/2026-12-04-session-path/](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/).

**No test ran on a real phone, through the real Router, or with Central. The same journey has not been compared side by side with local Claude Code or with Rex.** Everything below is the pinned client, real QUIC code and a test machine on one Mac, over a simulated link.

| Fork | What the tests showed | Report section |
| --- | --- | --- |
| How the Router keeps a session | Four shapes compared on one journey. Only the full numbered log can give back an old change; rows of latest state write less but cannot say what was asked before it was answered | `#record-shapes` |
| When a device may call a change confirmed | Saved-before-shown cost: under 2 ms typical, 8 to 31 ms slow one in a hundred, 169 ms once, on one Mac's test store. No network in that figure | `#d28` |
| What the device holds | A held window gives a labelled first view in 31 to 90 ms. An offline device cannot hear that access was withdrawn | `#history-hold`, `#held-copy` |
| Feels local | Typing, scrolling and switching in a held view stay quick while text streams at 47 and 363 pieces a second. One unbroken 200 KB paragraph slows the client itself | `#local`, `#stream-rates` |
| The joined run (real client over real QUIC) | Phone link, ten patterns of loss, after four changes: open 1.07 s to 0.75 s, return after a ten-second cut 3.2 s to 0.40 s, 8 of 10 met all three targets | `#end-to-end`, `#end-to-end-gaps` |
| The connection itself lost | 40 of 40 came back to the right transcript with the draft kept, usually 0.7 to 1.3 s after the path was usable | `#connection-lost` |
| Keeping history from crowding live text | Our own scheduler beat every budget rule tried on the phone link | `#holdback`, `#self-sizing` |
| How live text travels | Streams and datagrams equal without an outage; after a 5 s outage streams were 0.3 to 0.6 s behind | `#choice-live` |
| Which QUIC library | quinn passed every hard address change the spec requires; patched quiche ran out of connection ids after three moves (cause unknown) | `#library`, `#address-change` |
| How fast to send | No controller chosen. BBR v2 has earned a test on a real phone | `#outage-controllers` |
| A network that blocks UDP | A TCP path kept the staged view in a test; real blocked networks not tested | `#tcp-fallback` |
| A link worse than a phone's | With loss off every target is met; 13 of 17 first shortfalls were ours to fix, not the link's | `#link-floor`, `#our-share` |
| Several machines in one client | The shim must give sessions its own ids; raw ids sent a prompt to the wrong machine | `#many-machines` |
| Two machines on one phone link | A byte credit protected the switch on a clean link; on a lossy link nothing passed, so no verdict | `#two-machines-link` |
| A second device on a session | Watching and drafting work; acting from both needs a defined target and a check per action | `#two-devices` |
| Did my action run | An action's outcome is its own fact; "may have happened" must be an allowed answer | `#action-fate` |

Three things the report says are safe to build on: keep the held picture, the proof that it is current, and the permission to act apart; an action's outcome is its own fact; show the held view at once and say when it may be behind.

Wider reading under it: seven families of prior systems (remote terminals, agent products, chat sync, sync engines, transports, game networking and remote display, many devices through a central service) in `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/practices-research/2026-12-04-breadth/families/`, with what I opened myself listed claim by claim in [LEAD-VERIFIED.md](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/practices-research/2026-12-04-breadth/LEAD-VERIFIED.md).

## 6. The references the owner named

| Reference | Where | What it was read for, and what we took |
| --- | --- | --- |
| **Rex** | Docs saved at `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/practices-research/2026-12-04-breadth/sources/rex-llms-full.txt`; API revision 19 from a public copy | The feel to match. Attach: apply the result, then each event with a higher number. State is read again after a gap; content resumes from an exact byte. Only blocks in view get data (at most 8). A reader more than 8 MiB behind is closed. Several servers at once with a "home" list. The owner has said terminal output is a separate later project, through Rex or zmx. **Not done: the same journey run side by side in Rex** |
| **T3 Code** | `~/code/opensource/agent-workspaces/t3code` at 3fd2b855c | The closest design to ours. A numbered event store with its current view updated in the same write (`apps/server/src/orchestration-v2/EventSink.ts:358`). On return: replay if at most 128 events and 1 MiB, else a snapshot (`ThreadStream.ts`). Opening bounded to 10 turns and 1 MiB. Live updates merged every 50 ms, newest wins. "Transport health and data freshness are separate." Every action carries a client id and gets a stored receipt (a helper's reading; not opened by me). Its own "checkpoint" is git snapshots of the working tree, which is not what the owner meant by the word |
| **Orca** | `~/code/opensource/agent-workspaces/orca` at 4e0f391c3 | **Barely read.** Two lines only: a streaming preview republished at each update (`src/shared/structured-agent-session-projection.ts:256`) and "per-host debounced writes and a synchronous shutdown checkpoint" (`src/renderer/src/app-shell/use-app-session-persistence.ts:42`). The mechanism was not traced. The owner named Orca as an example for his model, so this is a gap to close |
| **Overalls** | Report section `#overalls` | A push is only a hint; a connect always re-reads durable state. Strong reasoning, thin field data |
| **OpenCode's client** | `vendors/opencode` in the TUI repository, pinned | What the unchanged client forces on us: it batches events every 10 ms, appends deltas with no offset, and throws its cache away on a dropped connection. Report section `#client` |

## 7. What is open, and whose it is

The owner decides domain and storage boundaries, contracts, and what is promised to a person. Bring one decision at a time, drawn, with what each option gains and costs. The list, in order, is on the report at `#yours`:

1. **When may a person treat something as true** (saved before shown, shown first, or a third way). The only one asked so far. Drawn at `#d28` and on the morning page. This morning's conversation is this decision, widened by his model in section 4.
2. What must survive (which record; whether unfinished text may be lost).
3. Networks with no direct path.
4. What Central may carry for an approval.
5. What a second device may do.
6. Jump to first, and coming back to the exact place (mine unless he wants a promise).
7. Pin the client and upgrade behind the checks (mine; decided; told once).
8. Which QUIC library (my reference is quinn with quiche beside it; not asked).
9. What "works" means on a bad link.

Not run, and why: real session sizes (needs his say to read real transcripts, numbers only); a real phone with the Router and Central; a power cut; why patched quiche ran out of connection ids (see section 8, provider refusals); two machines on a lossy link (no verdict); Cursor and Codex under a Router kill; the same journey in local Claude Code and in Rex.

Still to do for his model, in my judgement: trace how T3 Code and Orca save in-progress text (file and line); rerun the three-parts test on a quiet machine before using its slow-case figures; then put his model on the session-stream pages once he has confirmed it.

## 8. How I work with the Sols, and why it helps

A **Sol** is a separate, persistent helper session on a different model family (OpenAI `gpt-6.2-sol`, high effort), created and prompted through the `agent-collaboration` CLI. The owner's instruction: "Sols are methodical experimenters and verifiers; help them with the bigger picture and with thinking laterally; give different Sols different starting points so they validate and try different bets."

Why it helps, from this week's record:

- **They are not anchored on my reading.** The challenger Sol wrote eleven reviews of my pages (numbered up to round 13) and each found claims that said more than their source (39, 28 and 20 corrections in the last three).
- **My predictions were wrong about half the time.** Writing the prediction first and letting a Sol run the test is what caught it.
- **They leave raw rows.** I can recompute every table myself, so nothing rests on a summary.

How to use them:

1. One Sol per boundary, each with its own **starting bet** to make the best case for and then try to break. A bet that loses with evidence is a good result.
2. Give the big picture first: [CONTEXT-FOR-SOLS.md](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/CONTEXT-FOR-SOLS.md) is the note every Sol reads. Then a short brief: why this, the bet, what to do, what to return, three cells I can rerun in under a minute.
3. Rules in every brief: **call no MCP tool** (a tool call that needs approval ends a managed turn at once); made-up content only; predictions before measuring; label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED; write only in your own folder; record machine load beside any timing.
4. **Verify before accepting.** Rerun the named cells, recompute the deciding table from raw rows with my own script, open the source lines, write a `LEAD-CHECK.md`, and only then put it on a page, drawing first.
5. **The Lead never delegates design.** Sols bring evidence; the Lead and the owner design.

Commands (run from any shell; the agent-router MCP server was not connecting, so use the CLI):

```sh
# prompt an existing Sol with a brief file
agent-collaboration conversation prompt --to '{"endpoint":{"serviceId":"01a22cdd-5037-7283-8c9e-740cdcc98608","endpointId":"codex-local"},"sessionId":"<id>"}' --cwd /Users/shravansunder/code/projects/codex-router.design-central-and-mac --text-file <brief.md> --timeout-seconds 15 --json
# is it still running, and where is its log
agent-collaboration session inspect --endpoint codex-local --session <id> --json    # result.record.thread.status.type, result.record.thread.path
# create a new one
agent-collaboration conversation create --endpoint codex-local --model gpt-6.2-sol --effort high --access workspace-write --cwd /Users/shravansunder/code/projects/codex-router.design-central-and-mac --json
```

Sessions (all idle unless noted): record `01a24381-f1dc-7a70-bce5-3ef2fe4dbb08` (built the storage tests; ran round 6 this morning) · return `01a243c3-d71e-7ed1-bbdd-b9aa930f739c` · client `01a243c3-d819-7673-a661-e45f801b09d2` · priorities `01a243ea-601c-7691-a2b6-5a2debdb3127` · congestion `01a2440a-a6d0-7251-9e32-65aa8a504820` · hold-back `01a24443-227c-72a3-83b0-514cad453625` · challenger `01a2433d-1bd1-7c92-92eb-4b51ca2dc2f2`. Retired: transport `01a243c3-dad5-7110-a5b1-134f8e23b650`, transport-b `01a244ef-3beb-7c22-9eb7-07891afd26ac`, quiche `01a2440a-a4da-7701-98a2-53b369f05809`, quiche-b.

Two traps:

- **A Sol that stops silently.** Read its session log's last `task_complete`; it carries the provider's error. Do not restart it blindly. I did, about fifteen times over three hours, on a wrong guess.
- **Provider refusals.** The four retired sessions were on QUIC library work (hard address changes, a quiche patch). Their turns were ended by their model provider: some with a message about not being authenticated with a hardware key, some flagged as a possible security risk. That is a guard. Do not reword the assignment to get past it. I do not know what would unblock that work; it is for the owner.

Two Claude helpers (teammates `exp-carrier` and `exp-two-machines`) ran timed tests on the owner's spare Mac; rules in [SUNCLAW.md](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/SUNCLAW.md) (one scratch folder only; never write its address anywhere). Anything they delivered after 03:13 on 5 December is unverified and not on the report.

## 9. What I work with

| Thing | Where |
| --- | --- |
| The design worktree (all pages and evidence) | `/Users/shravansunder/code/projects/codex-router.design-central-and-mac` on branch `design/central-and-mac`. **Never pushed. No commits without the owner: it holds other agents' uncommitted edits** |
| The night's board, every step with clock times | [OVERNIGHT.md](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/OVERNIGHT.md). Read it before any status |
| Helper briefs and findings | `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/<helper folder>/` |
| Checked evidence | `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/` |
| My saved notes (load themselves in this project) | `/Users/shravansunder/.claude/projects/-Users-shravansunder-code-projects-agentswitchboard-tui/memory/` |
| Work trail on the board | `agent-collaboration work-trail add --workspace-id 01a22cbe-5137-73dd-920f-768512de55a1 --category log --tag central-and-mac --tag stream:m3-m4-tui --tag <proof|correction|checkpoint> --tag who:lead --request-id <uuid v7> --json 01a22d5b-789d-7e50-847c-b70986cde086 --body "…"` |
| Page check | `cd /Users/shravansunder/code/projects/codex-router.design-central-and-mac && pnpm --silent dlx https://demistify.getagentstudio.dev/v1/demistify-cli.tgz check <page> --site-root docs` |
| Seeing a page | Docs served on `http://127.0.0.1:8791` by a background task of the old session; it ends with that session. The page check passes broken drawings, so look at a rendered page before saying it renders |

How a result reaches a page: read the findings → rerun cells and recompute from raw rows → open the source lines → copy evidence with a `LEAD-CHECK.md` → edit the page with a drawing first → page check → look at the rendered drawing → log it on the board file → add a work-trail row.

## 10. What went wrong in the old session, so it is not repeated

1. **Answered from a summary instead of the pages.** After each compaction, re-read the milestone map, the session design pages and the decision record before saying anything about status or design.
2. **Treated the written decision record as binding** when the owner said everything in the session design is open, and when the ruling in question was an agent's.
3. **Went to today's Router code when the milestone is the design that replaces it.** Read only what the design cannot change (what each agent program keeps and replays), and say why it is a constraint.
4. **Took an owner's word too literally** ("checkpoint" read as T3 Code's feature). When he names a concept, map it onto his system first and find his meaning.
5. **Asked him to confirm what he had already said,** four times. Take his stated model as the working spine and design it out; ask once at most, about what his words leave open.
6. **Answered a design question with a benchmark or a survey.** Start from the experience he names.
7. **Wrote clock times from memory, and invented a cause** (a limit of seven running helpers) instead of reading the helpers' logs.

## 11. Standing rules from the owner

- Design only for this Lead. Design-mode writes go to `docs/specs/`, `docs/initiatives/`, `docs/wip/` or `tmp` and nowhere else.
- Ground every claim and verify it; never answer from intuition. Helpers report; the Lead opens the deciding source before accepting.
- Plain English to the owner. Pictures before prose on design pages. Findings go on pages, not only in chat. One decision at a time, drawn.
- No Vercel deploy unless he asks ("local is fine"). If ever asked: preview only, behind sign-in, verified.
- Private things stay private: no names, paths or session content in any web query or outside service; never print a secret. Experiments use made-up content only; no helper reads real transcripts without his say.
- No destructive git; no merges, tags, rebases or pushes of the design branch; do not revert other agents' uncommitted work; no `rm` of directories beyond your own task's residue by exact path.
- Do not work around a denied command, a helper's guard or a provider's refusal.
- Read the clock before writing a time.
- End a long run with: Waiting on owner, Changed, Found.

## 12. First reads for the new session, in order

1. `role-lead` and `practices-manage-agents` (plugin `sunstack-workflow-v2`), `practices-collaboration` and `practices-show-me-your-work` (plugin `sunstack-dev`); the principles `principle-define-the-domain-first`, `principle-one-owner-per-truth`, `principle-build-the-shared-model-first`.
2. [milestones.html](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/milestones.html): the M3 and M4 sections.
3. [where-we-are-going.html](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-session-stream/where-we-are-going.html), [event-log.html](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-session-stream/event-log.html), [specification.html](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-session-stream/specification.html).
4. [morning-2026-12-05.html](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-daemon-gateway-tui/morning-2026-12-05.html), then [transport-paths.html](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-daemon-gateway-tui/transport-paths.html) sections `#fixed`, `#paths`, `#d28`, `#yours`.
5. [OVERNIGHT.md](/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/OVERNIGHT.md), the last forty lines.
6. Section 4 of this file again, then talk to the owner about his model. He is waiting on that conversation, not on more experiments.

## 13. Left on disk by the old session (nothing removed; the owner has not said to clear it)

- Scratch: `/private/tmp/claude-501/-Users-shravansunder-code-projects-agentswitchboard-tui/b6c5a046-59b2-465e-b566-f57f0f06cf98/scratchpad/` (page backups under `dec04/`, the render script, the agent-kill probe under `acp-kill/`).
- `/private/tmp/claude-501/research-2026-12-04/` (downloaded public sources).
- On the spare Mac (not this machine): `/private/tmp/claude-experiments-2026-12-04/`.
- Four small made-up sessions in the owner's Claude projects folder, created by the agent-kill probe (working folder `…/scratchpad/acp-kill/work`).
- A skill-failure note in `~/dev/memory-logs/skills/log/` (the MCP-interrupt one), uncommitted.
