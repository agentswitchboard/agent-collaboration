# Review brief · the session's row and how a session starts

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 07:34 EST. One independent review of a design before the owner reads it. Nothing is built from it yet.

## Role

Reviewer. You did not write this design and you are asked to find what is wrong with it, not to confirm it. One full report with everything you find, ranked; there will be no second round of small points. No product changes, no builds, no agents, no Python. One Markdown file under `tmp/2026-11-27-session-row-review/` in your worktree.

## What to review (design tree `/Users/shravansunder/code/projects/codex-router.design-central-and-mac`, commit `3763a59b6`, under `docs/initiatives/2026-11-central-and-mac/projects/2026-11-sessions/`)

1. The page: `session-persistence-step-2.html` (the row, the start, the saved states, two open choices).
2. The rewritten typed records in `design.ts`: rule **R2**, rule **R46**, check **V14**.
3. The decisions in `design-decisions.ts`: D23 (rewritten, mine), D57 and D76 (the owner's, 27 Nov), and the two open choices D77 and D78.

## What it must agree with

- **The owner's decisions, which win over everything else.** In the same `design-decisions.ts`: D1, D2, D4, D5, D9, D19, D20, D21, D22, D24, D25, D28, D46, D56, D57, D76, Q3, Q6. In `../2026-11-harness-contract/design-decisions.ts`: D15, D54, D75. In `../../initiative-decisions.ts`: D6, D59, D61. Read each one's statement and its quoted words before judging. A sentence of the design that contradicts an owner-decided record is a finding even if the design's reasoning is good.
- **The code on main**, `origin/main` `874324e015fe7d3de16a137baea6ecee1f1ab760`, wherever the page says what the code does today: Central's session code (`crates/fleet-identity-protocol/src/session_lifecycle.rs`, `crates/fleet-actor-identity/src/session_machine.rs`, `session_state.rs`, `session_service.rs`, `session_end_service.rs`, migration `crates/fleet-storage-schema/migrations/central/0011_actor_identity.sql`); the Mac's saved session (`crates/switchboard-session-store/src/provider_session_record.rs` and its migrations); the lifecycle a client sees (`crates/provider-session-machines/src/session_lifecycle_machine.rs`).
- **Your own two readings** of this morning (the operations table's jobs; each agent's session id across load), which the page cites.

## Questions the report must answer

1. **Contradictions.** Every place the page, R2, R46 or V14 contradicts an owner-decided record, another rule of the sessions project, or the code it describes. Quote both sides.
2. **The row.** For each column: is there a reader after a restart or on a later request, as the page claims? For each field today's `provider_session_records` holds that the row drops (creator, approver, the endpoint in the key, anything else): name every reader on main and say what that reader would do without it. Is `agent_session_id` alone unique enough on one Mac across three agent programs?
3. **The states and every crash window.** Walk the start step by step (request, launch, first message, id arrives, row saved, register sent, Central commits, answer arrives, row saved again, caller told) and for a stop of the Router between each pair of steps say what the row holds, what Central holds, what the agent holds, and what the design says happens at the restart. Name every window the design does not cover or covers wrongly. Do the same for a link loss with the Router running.
4. **Central's side of R2.** "A register for a registered address returns the same session with a new secret": what goes wrong, concretely, with two register calls in flight, with a delegate whose parent ended in between, and with an enrollment that changed. Does ending "that address" for a row that was only launched work against today's end call, or does it need a call that does not exist?
5. **The unregistered session.** The design says it can be reached by no reader, its requests that need Central are answered "not registered yet", and a permission request waits. Which existing readers and paths on main would reach it anyway, and does a waiting permission request deadlock an agent that asks before its first output?
6. **The two choices as posed (D77, D78).** Is each option described fairly and can each be built as described? Is anything the owner would need to choose well missing? For D78, check my table of the three sources against the sources.
7. **What the page claims and cannot support.** Any sentence stated as fact that you cannot find a source for.

## Checks before you send

1. Three of your findings found again by a plain text search of the file and line you cite.
2. A count at the top: findings by rank (blocks the design; should change before the owner reads it; note).
3. A sentence on what you did not look at.

One message to the Lead with the file's path and the count, and a second line confirming it shows as delivered. Your last two messages did not reach me although the files did, so please confirm.
