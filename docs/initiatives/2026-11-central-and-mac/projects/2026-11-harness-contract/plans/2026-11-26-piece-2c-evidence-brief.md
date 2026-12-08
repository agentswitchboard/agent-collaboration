# Evidence brief · piece 2C · the Router's own book-keeping inside ACP's crate

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 17:21 EST.

Piece 2C of the harness contract (`../program-design.html`, the pieces table) moves five things the Router keeps for itself out of ACP's crate into shared code, as declared state machines: **the offer record, the held attempts, the close mark, turn membership, and the cancel wait.** Codex and Claude's SDK wait on it. The Lead has to design those machines and needs to know exactly what the code holds today. An earlier reading (`../../../evidence/2026-11-25-reading-and-checks/harness-evidence.md`, table 3) was taken before part two merged; use it to find things, not as the answer.

Collect and table what the code says. Do not judge, do not propose a machine, a crate or a name, do not edit product code. Source reading only: no build, no test, no new build folder, no Router. Every cell cites file and line. Where you could not find something, say where you looked. Nothing under a home `.codex*` or `.codex-router*` folder. Another pair is editing `crates/codex-router-host` on a branch in their own worktrees; do not touch those.

**Read at main `104d1813974cbf8cd8913aa1a0607e0d4183dbd7`** (`git show`, `git grep`, or a detached checkout if your worktree is clean).

## For each of the five

Find it first: name every type, field, map, flag and function in `crates/acp-client-runtime/src` (and `acp-provider-adapters`, and the contracts and shared-mechanics crates if part of it already lives there) that holds or changes it. Starting points from the earlier reading: `AuthorizationSlot` in `acp_transport.rs`, `Membership` in `callback_router.rs`, `OpenedSessionRoute` and `OpenRequest` in `owner_wire/owner_session_open.rs`, the cancel wait in `approval_turn_cancellation.rs`, `TurnMembership` in `provider-session-machines`. Then one table per item:

1. **Its states.** Every value it can hold, as the code writes them (enum variants, `Option`s, flags, a map's presence or absence), with the declaring file and line. Say whether it is written as a declared state machine (`impl StateMachine` from `state-machine-core`) or by hand.
2. **Every transition.** From, to, the function that makes it (file and line), what causes it (a call across the harness contract, by name; a frame from the agent; a timer; a retirement), under which lock, and what else is done in the same step (a reply sent, a frame written, another of the five changed).
3. **Every reader.** Who asks what state it is in, where, and what they decide from it.
4. **What crosses the contract.** Which of the calls of `HarnessBinding`, `OwnerHarnessBinding` and `HarnessProvider` (`crates/switchboard-harness-contracts/src/harness_binding.rs`, `harness_lifecycle.rs`) read or change it, and which refusal each returns when it is in the wrong state.
5. **What is ACP's and what is not.** For each field and each transition: does it name a type of the ACP library (`agent_client_protocol`), a JSON-RPC id, a frame, the writer, or anything else that only an ACP connection has? Name it. If nothing, say "names nothing of ACP".
6. **Tests.** Every test that pins a state or a transition, with file and line; whether it drives the real client against a scripted agent or calls the type directly; any model or property test.

## Then, across the five

7. **Where two of them change in one step**, or one is read to decide another: each place, file and line.
8. **Locks.** Which lock guards each, and every place two of those locks are held together, in which order.
9. **What the shared-mechanics crate already holds** (`crates/switchboard-harness-shared-mechanics`): its items, and who uses each.

## What you return

One file, `tmp/2026-11-26-piece-2c/book-keeping.md` in your worktree, then one message to the Lead with its path, and for each of the five: how many states, how many transitions, declared machine or by hand.
