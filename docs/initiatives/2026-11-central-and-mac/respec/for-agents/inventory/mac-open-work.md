# The Mac side: open work, parked

Written by the Mac Lead, Monday 23 November 2026, 22:20 EST. Main is `cb82bc654`. **All building is stopped by the owner's order of tonight. Nothing below is to be merged, continued or cleaned up until he has ruled on the re-specification.**

The system as it is on main is in `mac-as-it-is.md`. Each builder's own handover is in `../handovers/mac/`.

All worktree folders are siblings under `/Users/shravansunder/code/projects/`. The repository is `agentswitchboard/agent-collaboration`.

## 1. What a first message needs, and where each piece is

| # | Piece | What it lets someone do | State | Where |
| --- | --- | --- | --- | --- |
| 1 | Link lease can be stopped | nothing a person sees; needed by piece 4 | built, pull request 409 open, checks were running when parked | branch `feat/lease-stop-join-exclusions` |
| 2 | Enroll command | a person enrolls a Mac from the command line and sees whether it is enrolled | built, pull request 410 open; one Router test unrelated to it failed once and was rerun; its path to real sign-in has never been run | worktree `codex-router.feat-enroll-command`, head `3f319dbf2` |
| 3 | Notice to the agent | a session is told once that it has a message | built, pull request 411 open at `4731072ab`; it **fails the module-cycle check**. A fix exists only locally as `31e2ea662`, not read by me, not pushed as far as I know | worktree `codex-router.feat-message-network-tests`, branch `feat/inbox-handover` |
| 4 | Router starts the link once | an enrolled Router connects to central at startup | built, handed back at `638e151ba`, no pull request. Contains piece 1's branch. I read its startup code and Router wiring; I did not run it | worktree `codex-router.feat-host-starts-link-once`, branch `feat/host-starts-link-once` |
| 5 | Token asked for at session creation (the owner's D29 hook) | nothing yet: the stub answers "not issued" | built at `bc85fc4d5`, read by me and accepted, no pull request. Called for Claude and Cursor sessions the Router creates; not for Codex or delegates | worktree `codex-router.feat-session-start-machine`, branch `feat/session-token-at-creation` |
| 6 | Send and status tools | an agent sends a message and asks what happened to it | nearly done at `20d296988`, no pull request; tested against a stand-in for piece 4, not the real one | worktree `codex-router.feat-message-custody`, branch `feat/message-send-and-status` |
| 7 | Inbox tool, and the Router giving the tools the link | an agent reads its messages | **not built** | none |
| 8 | Two debug Routers enrolled on staging; one message sent and seen | the first message | **not started.** Needs the owner to sign in on staging, create the organization, and approve each Mac | none |

Pieces 1 to 6 have never run together.

## 2. Other Mac branches, parked

| Branch | What it is | State |
| --- | --- | --- |
| `feat/mac-call-lane` at `56b56700d` (worktree `codex-router.trial-harness-contract-types`) | the Mac can make ordinary calls to central on the link | handed back, 264 tests by the builder's run, **not read or run by me**. May be replaced by "one request mechanism on the link" |
| `feat/message-executor` at `5dcf6830f` (worktree `codex-router.feat-session-start-machine`) | the piece that starts, stops and restarts the message system, driving the `message-system` state machine | paused mid-review. Decisions on its findings are in that worktree at `tmp/2026-11-23-message-system-wiring/pr3-decisions-after-confirmation.md`. Likely not needed if the simple unit (piece 4) stays |
| Outbox reading task (worktree `codex-router.feat-message-network-tests`) | the outbox transition table as the code behaves today, with a file and line per transition | reading only; brief at `tmp/2026-11-23-outbox-machine/brief.md`; not handed back when this was written |

## 3. Open pull requests on the Mac side

| # | Branch | Mine tonight? | State |
| --- | --- | --- | --- |
| 409 | `feat/lease-stop-join-exclusions` | yes | parked, not merged |
| 410 | `feat/enroll-command` | yes | parked, not merged |
| 411 | `feat/inbox-handover` | yes | parked, fails module cycles |
| 323 | `feat/phase-1-acp-12b` (draft) | from the Schema Lead | codec only; see his handover |
| 329 | `fix/sessions-admission-follow-up` | no | not looked at tonight |
| 307 | `feat/link-router-inbox` (draft) | older Mac work | superseded in part by what merged since; not re-checked tonight |
| 300 | `feat/central-link-pr3` (draft) | older | not looked at tonight |
| 306, 251, 194 | older | no | not looked at tonight |

The Central Lead's open pull requests (399, 404, 405) are in his inventory.

## 4. Merged to main on the Mac on 23 November

385, 388, 390, 391, 392, 395, 398 (inbox, tests, who is on this Mac, outbox, enrollment storage, link lease), then 400 (secret-store id repair), 401 (the start and stop state machine), 402 (one organization per Mac), 406 (the Mac announces the calls it can take), 407 (enrollment store can be stopped), 408 (outbox and inbox logic can be stopped; reserve-then-commit interface for tools).

Of these, 401, 406, 407 and 408 are on the rip-out or reshape list in `mac-as-it-is.md` section 8.

## 5. Sessions

All on this Mac. Full ids only. Every builder was told at about 22:15 EST: no new work, cancel any wake, write a handover.

| Session | Was doing | Worktree |
| --- | --- | --- |
| Mac Lead, claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b` | this file | `codex-router.feat-acp-cli-actions` |
| codex-local `01a20b5a-86a2-7312-b4f0-293ee347deda` | piece 4 | `codex-router.feat-host-starts-link-once` |
| codex-local `01a20b0d-bda4-71c3-99cc-2037c4f82902` | piece 2 | `codex-router.feat-enroll-command` |
| codex-local `01a20828-6f95-72a3-ac4f-02ade3cbd0c2` | piece 3, then the outbox reading task | `codex-router.feat-message-network-tests` |
| codex-local `01a20660-d5e1-7873-9595-4d1b28c4b59f` | piece 6 | `codex-router.feat-message-custody` |
| codex-local `01a20795-376c-7ee1-aa78-7ba4597ffd36` | piece 5; the paused executor | `codex-router.feat-session-start-machine` |
| codex-local `01a201b1-88bd-7c92-a5ea-578ce0fafe10` | the Mac call lane | `codex-router.trial-harness-contract-types` |
| codex-local `01a2012a-9644-7300-905d-701218c7d293`, `01a1ff58-649c-7233-9466-467d3ea7acb0`, `01a200fd-066a-7a71-b963-993bca21ad14` | reviewers, idle | their review files are in `codex-router.feat-acp-cli-actions/tmp/2026-11-23-*-review/` |
| codex-local `01a1edc4-00d4-70b3-99e3-ed5ab2304333` | was the Schema Lead; handed schema and the Router's connections to the harnesses to the Mac Lead on 23 November | handover in `../handovers/mac/schema-and-harness-connections-handover.md` |

The Mac Lead's wake `01a20846-3ec7-7822-8971-7c1b9394171a` fires every 55 minutes until 2026-11-24 14:00 UTC.

## 6. Where the Mac Lead's own records are

| What | Where |
| --- | --- |
| Lead space, append-only, newest last | `/Users/shravansunder/dev/memory-logs/work-trails/codex-router/2026-11-20-mac-lane/LEAD-SPACE.md` |
| Typed trace | same folder, `entries-lead-2352c15e.jsonl` |
| Briefs, rulings and review files of 23 November | `/Users/shravansunder/code/projects/codex-router.feat-acp-cli-actions/tmp/2026-11-23-*` |
| Rulings R4 to R7 on the Router wiring | design tree, `docs/initiatives/2026-11-central-and-mac/projects/2026-11-mac-side/plans/host-wiring-for-messages-plan.md` |
| Contracts with the Central Lead (C5, C6, C7) | `/Users/shravansunder/code/projects/codex-router.collab-improvements/tmp/2026-11-19-unravel/contract-c*.md` |
| The owner's page and the sequence pages of 23 November | design tree, `docs/initiatives/2026-11-central-and-mac/where-main-differs.html`, `sequence-2026-11-23.html`, `who-is-doing-what-2026-11-23.html`. **Stale since about 22:00**: they describe the plan before the stop |

## 7. Standing limits that still hold

- Never stop, restart or replace the production Router.
- Debug Router only, under the debug state folder; test traffic only on the cheap models named in the Lead space.
- The design branch is local only and shared with the Central Lead: pull before editing, stage only your own files.
- No worktree is removed by a Lead or a builder; the Station Chief (codex-local `01a150e9-9fe3-73a2-9a56-646648d68b9c`) does that.
