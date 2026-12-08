# Review brief · the step B page, before the owner reads it

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 23:15 EST.

**One full review, everything in one pass.** Read-only. No builds, tests, agents or model traffic. No Python.

## What is reviewed

`../step-b-agents-fill-the-item.html` at the design tree commit named in the message that brings you this brief, with its two typed records in `../design-decisions.ts`: the choice D20 (open, the owner's) and the ruling D21 (mine). Product code at `origin/main` `30b86473548bf9a01ab744a0e1a089439467cf0d`.

The page puts one structure question to the owner: is an item's body one type from the agent to the client, or two types with a mapping, or the old item with the detail beside it. It recommends one. The owner reads it tomorrow morning. He has been given wrong facts by me three times this week; the point of this review is that he is not given a fourth.

## Sources it must agree with

- The source reading it rests on: `../evidence/2026-11-26-step-b-evidence.md`.
- The typed item on main: `crates/switchboard-session-payloads/src/` (`session_item.rs`, `tool_call.rs`).
- The Router's item and memory: `crates/session-event-model/src/session_event.rs`, `crates/acp-client-runtime/src/provider_item_projection.rs`, `crates/switchboard-session-events/src/provider_session_event_hub.rs` and `provider_session_event_hub_inbox.rs`.
- The dependency rules: `crates/workspace-architecture-check/tests/integration/` (`crate_layer_policy.rs`, `crate_layers.rs`, `workspace_boundaries.rs`).
- The owner's decisions it touches, in the typed records of this initiative: harness-contract D9, D11, D26; mac-side D33, D37; mac-foundation D16, D24, D25; session-stream D13 to D19; initiative D61 (lifecycles are declared state machines), D64 and D65 (types first, closed unions), D66 (the Host holds no logic), D67 and D68 (every design names crates, boundaries, seams, invariants and implicit state machines). Print them from each project's `design-decisions.ts` or `initiative-decisions.ts`.
- The plan the step sits in: `../where-we-are-going.html` (DEL-12, rules R24, R25, R28, checks V13 to V15).

## What to find

1. **Every statement of fact on the page, checked at the line.** A table: the statement, true / false / not what the source says, the file and line. Include the diagram's labels and the "Read by" column: where the page says I read something, the thing it says must be what those lines hold.
2. **Each of the three ways, as a builder would have to build it.** For each: is it buildable as drawn; what the page leaves out that a builder would have to invent; whether its stated gain and cost are true and complete; whether the dependency it names is the real one and the only one; what it does to the published observation schema and to each of the three ways out. If a fourth way exists that is simpler than all three, say it, drawn in words.
3. **Against the owner's decisions.** Does any of the three contradict a decided record listed above, or need one changed? Does the page say so where it does? In particular D33 (where a harness's facts are declared), D25 (interface types in crates of their own), D16 (the crate `collaboration-runtime` ceases to exist, and two of the three ways out live in it), D61 and D67 (is there a lifecycle on this page carried by flags or ordering that the page does not name as a state machine: the life of an item in memory, the life of a view across a reset).
4. **The ruling D21.** Is "memory records the first event's number and orders by it" enough for rule R24 and check V13 under a history reset, a replay, a load, and an item whose first event is an update with no start? Is it truly the same under each of the three ways?
5. **What the owner would have to ask.** Any word a reader who did not write the code would not know; any place a choice is presented without what waits on it; anything presented as known that is a helper's reading; anything that reads as settled and is not.

## What you return

One file, `tmp/2026-11-26-step-b-page-review/review.md` in your worktree: the fact table, then findings numbered, each with its evidence and the smallest change to the page that closes it. Then one message to the Lead: `STEP B PAGE READY` or `STEP B PAGE NOT READY`, the path, and the count of findings by kind (wrong fact, missing, contradicts a decision, unclear).
