# Harness part two · evidence brief · where the other fourteen calls live today

Commissioned by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026, 21:43 EST. Role: Operator, exact collection. You read and report; you change nothing in the repository, build nothing, run nothing, and draw no design conclusion.

## Why

Part one (pull request 443, main `c253c97b4`) put the work calls behind the trait `HarnessBinding` in `crates/switchboard-harness-contracts/src/harness_binding.rs`: offer a prompt, a steer or a setting; hand over; take back; begin cancel; send cancel. Part two moves the rest of what the session controller does with a harness behind the contract, with ACP still the only harness. The Lead writes that plan and needs to know exactly what exists.

The full list of calls is the table "The contract, method by method" in `../program-design.html` (id `pd-contract`), nineteen rows. Rows 7, 15, 16 and 17 are done. This brief is about rows 1 to 6, 8 to 14, 18 and 19, and about the facts a harness reports.

## Read at

Product main `3c8dd21f1620c25b78f4c8f4de67593f070e6c83`, with `git show` and `git grep` against that commit. Do not check anything out.

## Table 1 · each of the fourteen calls, as the code does it today

One row per call (use the row numbers and names of the program design table). Columns:

- **Where the controller asks for it today**: every place in `crates/codex-router-host/src` (and any other crate that is not `acp-client-runtime`) that calls into `acp-client-runtime` or names one of its types to get this done. File and line of each call, the function it is in, and the ACP type or function it names.
- **Where ACP does it**: the function in `crates/acp-client-runtime/src` (or `acp-provider-adapters`) that does the work. File and line. Whether it sends something to the provider (which request or notification) or is bookkeeping on the Router's side.
- **What it returns, and how**: the type; whether the answer comes back at once or later through a channel, a watch or an event, and which.
- **State it reads or changes**: each field, map, enum or flag, with the type's file and line, and who else reads or changes it.
- **Tests that pin it today**: test names with file and line; say whether each drives the real ACP client against a scripted or real provider, or a stand-in.

## Table 2 · the facts a harness reports

Every event, update or notification that flows from `acp-client-runtime` to the session controller: the type (`OwnerEvent`, `StreamFact`, session updates, request callbacks, whatever exists), each variant, where it is produced (file and line), where the controller consumes it (file and line), and what it changes there. Include the two events for a lost connection and a lost run, and how a provider process ending is detected.

## Table 3 · state kept on the Router's side, outside the harness

Every enum, struct field, map or flag in `crates/acp-client-runtime/src` and in the Host's session files that holds a state which changes when events arrive (for example the offer slot `AuthorizationSlot` in `acp_transport.rs`, `Membership` in `callback_router.rs`, `OpenedSessionRoute` and `OpenRequest` in `owner_wire/owner_session_open.rs`, `SettingCorrelation`, `ProviderLifetime`, the cancel wait in `approval_turn_cancellation.rs`). For each: file and line; its states; each transition and the event that causes it (file and line); whether it is written as a declared state machine (`impl StateMachine`) or by hand; its tests.

## Table 4 · ACP types the controller still names

After part one, every remaining use of an `acp-client-runtime` or `agent-client-protocol` type or function inside the Host's session controller files (the session owner, its executors, the supervisor, the session loading and setup files): file, line, the name, and which of the nineteen calls it belongs to (or "none of them", with what it is for).

## Two narrow questions

1. An explicit steer to a session with no turn running: trace both ways a caller can ask for a steer (the prompt tool with delivery `steer`, and a message sent with delivery `steer`) from the MCP tool to `admit_steer` in `crates/provider-session-machines/src/session_owner/owner_reducer/input_effects.rs`. Name each function on the way with file and line, where `SteerIdlePolicy` (in `harness_binding.rs`) is chosen and by whom, and every test that today expects an idle steer to start a turn.
2. What happens to a session's saved records and to the Router's memory of its sessions when the Host starts: which records are read, what is rebuilt, and where an operation saved as "may have dispatched" is turned into "outcome unknown" (file and line of each).

## Rules

- Every row cites file and line at the commit above. "Not found" is an answer; say where you looked.
- Describe what the code does. Do not say what should move, be renamed or be deleted.
- No builds, no tests, no network. Your only write is the output file.

## Output

`/Users/shravansunder/code/projects/codex-router.feat-message-custody/tmp/2026-11-25-harness-part-2/harness-part-2-inventory.md`. One line back to the Lead (`agent-collaboration message send --endpoint claude-local --session 2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`) with the path and the count of rows in each table.
