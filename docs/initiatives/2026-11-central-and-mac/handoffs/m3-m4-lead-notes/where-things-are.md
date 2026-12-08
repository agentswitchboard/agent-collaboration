# Where things are

**Where things live, so old research does not leak into planning (his instruction, 5 Dec: "relegate the old data and research into a separate document so it doesn't infect what we are planning"):**
- The plan: `projects/2026-11-session-stream/session-design-from-the-evidence.html` (title "The session design: the plan").
- Test tables, the result under each part, and older research with what replaced it: `projects/2026-11-session-stream/session-design-research-record.html`.
- The investigation of 4 December (long report, morning page, evidence): research only. Rows from it that predate his direction (for example "one scheduler of ours 443 / 964", which is quinn with the library's priorities unused) are not the plan.

## Paths

Design worktree: `/Users/shravansunder/code/projects/codex-router.design-central-and-mac` (branch `design/central-and-mac`; never pushed; no commits without the owner; other agents' uncommitted edits live here). Paths below are relative to `docs/initiatives/2026-11-central-and-mac/` unless they start with `tmp/`.

| What | Where |
| --- | --- |
| **The design draft, pictures first, with the data under each part** (written 08:05 ET 5 Dec; page check and nudges clean, 9 of 9 drawings render) | `projects/2026-11-session-stream/session-design-from-the-evidence.html` |
| **quiche and tokio-quiche explained for the owner** (written 10:00 ET 5 Dec; page check and nudges clean, 6 of 6 drawings render): the four layers, why pacing is done for us only on Linux, his three platforms, two ways forward, quiche's tradeoffs, five open questions | `projects/2026-11-daemon-gateway-tui/quiche-explained.html` |
| The Lead's twelve claims as told to the owner, and the partner's brief | `tmp/2026-12-05-partner/LEAD-IDEAS.md`, `BRIEF.md`; the partner writes under `tmp/2026-12-05-partner/sol/` |
| The handoff from the previous Lead | `handoffs/2026-12-05-handoff-m3-m4-session-stream-tui-lead.md` |
| The investigation, one report (47 drawings) | `projects/2026-11-daemon-gateway-tui/transport-paths.html` |
| The owner's short page | `projects/2026-11-daemon-gateway-tui/morning-2026-12-05.html` |
| Session design pages | `projects/2026-11-session-stream/where-we-are-going.html`, `event-log.html`, `specification.html`, `m3-stage-1-design.html` |
| Decision proposals | `projects/2026-11-session-stream/design-decisions.ts` |
| Checked evidence, each with a `LEAD-CHECK.md` | `evidence/2026-12-04-session-path/` |
| The night's board, step by step | `tmp/2026-12-04-experiments/OVERNIGHT.md` |
| What every Sol is told first | `tmp/2026-12-04-experiments/CONTEXT-FOR-SOLS.md` |
| The owner's decisions examined (Lead, challenger) | `tmp/2026-12-04-experiments/owner-decisions/` |
| The owner's own research notes (quinn priorities, quiche and demand; **pacing, pasted 10:16 ET 5 Dec**, with the Lead's claim-by-claim check in `LEAD-READING-3.md`) | `tmp/2026-12-04-experiments/owner-research/` |
| First-principles work of 3 Dec | `tmp/2026-12-03-m3-m4-first-principles/` |
| Prior systems, seven families, with what the Lead opened | `tmp/practices-research/2026-12-04-breadth/` (`LEAD-VERIFIED.md`) |
| Store-model evidence not on any page yet | `tmp/2026-12-04-experiments/record/round6/` and `acp-kill/RESULT.md` |
| References he named | Rex docs: `tmp/practices-research/2026-12-04-breadth/sources/rex-llms-full.txt`; T3 Code: `~/code/opensource/agent-workspaces/t3code`; Orca: `~/code/opensource/agent-workspaces/orca` (barely read); OpenCode's client: `vendors/opencode` in the TUI repository |
| The TUI's repository | `/Users/shravansunder/code/projects/agentswitchboard-tui` |

Sols: session ids, commands and the two traps (silent stops; provider refusals on QUIC library work) are in handoff section 8.

- Fly microVM pacing probe (Lead-run, 5 Dec): `tmp/2026-12-05-fly-pacing-probe/` (`RESULT.md`, `probe.py`, two run outputs).
- quiche and tokio-quiche source, a full clone the owner asked for (5 Dec): `~/code/opensource/libraries-rust/quiche` (one Cloudflare repository holds both: `quiche/`, `tokio-quiche/`, `datagram-socket/`). Its master is the same commit the experiments pin (499e8a28, 17 Nov 2026), so file and line references on the pages match it.
- The owner's second research paste (5 Dec): `tmp/2026-12-04-experiments/owner-research/pacing-2.md`, checked in `LEAD-READING-4.md` beside it.
- Kept out of the scratch folder before the restart of 5 Dec: `tmp/2026-12-05-lead-kept/` (the render script `render/cdp.mjs`, `h2t.py`, the Lead's rerun outputs for the partner rounds, drawing screenshots, and a snapshot of round 10's files as of 11:05).
- Decision page for the owner (5 Dec): where a request's receipt is kept: `projects/2026-11-session-stream/decision-where-a-requests-receipt-is-kept.html`.
