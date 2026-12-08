# Build piece · the session task loop gets a crate of its own (on a branch; merged only on the owner's yes)

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 13:34 EST. Harness contract DEL-06 (the controller leaves the Host), step 3a of `2026-11-25-the-controller-leaves-the-host.md` (beside this file; read "Decision 1" and the last three sections). **A move. No behaviour change.**

## Why

The controller's product code still names 23 items of ACP's crate in 183 places, and every one is the session task loop (`crates/acp-client-runtime/src/session_owner_task.rs`). The loop names nothing of ACP's. While it lives in ACP's crate, the controller cannot leave the Host without depending on a harness, which the owner's D33 forbids. Decision 1: the loop moves to a small crate both sides may name.

## What I read at `origin/main` `6d72014860aed6ce77fd33a04d82299bfdeda109`

- `session_owner_task.rs`, its head and public surface (473 lines). It imports only: `provider-session-machines` (`session_owner`), `router-clock`, `switchboard-harness-contracts`, `switchboard-harness-shared-mechanics` (the reply carrier), `tokio`, `tokio-util`, `thiserror`, `std`. Its tests are `session_owner_task_test.rs` and `session_owner_carrier_test.rs` (declared at lines 467 to 473; I did not read their bodies).
- **ACP's product build already names no item of the loop:** the three uses in `owner_wire.rs` (line 39 and the two functions at 552 and 690) and in `owner_wire/owner_session_stream.rs` (line 4) are behind `#[cfg(feature = "test-support")]`. The rest of ACP's uses are its fixture (`test_support/acp_owner_fixture.rs`, `acp_owner_fixture_ports.rs`) and `owner_wire_test.rs`. `lib.rs` line 92 still has `pub mod session_owner_task;` unconditionally.
- The Host names the loop in 15 files, product and test (`session_owner_door.rs`, `_registry.rs`, `_execution.rs`, `_publication.rs`, `_storage.rs`, `_calls.rs` and others).
- The architecture check's closed rows (`crates/workspace-architecture-check/tests/integration/workspace_boundaries.rs`): a listed crate's workspace dependencies, declared and **reachable**, must all be in its row; `check_declared_session_owner_edges` reads the declared ones, `check_harness_layers` and `check_harness_reachability` the resolved ones.

## What to build

1. **A new crate, `switchboard-session-task`**, holding `session_owner_task.rs` and its two test files, moved as they are (module layout as the repository's crates do it; public items unchanged). Its dependencies are exactly what the file imports today. If a test file needs anything else, stop and tell me what.
2. **ACP's crate:** `pub mod session_owner_task` is removed. The new crate becomes an **optional** dependency enabled by ACP's `test-support` feature (and a dev-dependency for ACP's own tests); the fixture, `owner_wire_test.rs` and the three gated wrappers import from it. ACP's default build must not have the edge: show it (`cargo tree -p acp-client-runtime -e normal` without features lists no `switchboard-session-task`).
3. **The Host:** every importer changes its path; the Host depends on the new crate directly. Nothing else changes.
4. **The architecture check, in the same commit as the crate:** a closed row for `switchboard-session-task` listing what it may depend on, enforced for declared and resolved edges the way the two session crates and the harness crates are; and the test-only edge from ACP's crate written as test-only. **This table is the owner's.** You build the row the code needs and tell me exactly what it contains and which check functions read it; I show it to him; the branch is merged only on his yes. Do not loosen any existing row to make this fit: if an existing rule refuses the new crate or the test-only edge, stop and tell me which rule and why.

## Stop and tell me when

- the check cannot tell an edge that exists only under a test feature from a normal one (the plan's named stop);
- adding the row makes the new crate a governed destination that an existing edge then violates;
- a moved test names an ACP item;
- anything but import paths changes in a file that is not moved.

## Rules

- New branch `refactor/session-task-crate` from `origin/main` in your own worktree. **Never a new cargo build folder and never a clone with its own target.** `CC=/usr/bin/clang CXX=/usr/bin/clang++`; the signing runner as `AGENTS.md` says.
- No behaviour change, no renaming of items, no Python, files under 1,000 lines, no source-scan tests.
- Commit with `--no-gpg-sign`, never `--no-verify`, no amend, no force. Push the branch. **Open no pull request and merge nothing.**

## Proof to send

1. The new crate's manifest; the row you added, quoted; the check functions that read it.
2. `cargo nextest run -p switchboard-session-task -p acp-client-runtime -p codex-router-host` (counts, exit code); both architecture runs (`cargo nextest run -p workspace-architecture-check` and with `--run-ignored only`); `cargo fmt --check`; clippy with `-D warnings` on the three crates.
3. The two `cargo tree` outputs for ACP's crate: default (no edge) and with `test-support` (the edge).
4. Two made-up graphs the check refuses, each for the edge it names: the new crate depending on ACP's crate; ACP's crate depending on the new crate as a normal dependency. Use the check's existing way of testing made-up graphs if it has one; if not, say so and do not invent one.
5. The count of the controller's and mixed product files' uses of ACP's crate after the move (it should be none), with the search you ran.
6. The branch and commit.

One message to the Lead with those six, and a line confirming it shows as delivered.

## Ruling, 13:37 EST: the check cannot tell a test-only edge; build with the plain form, show the owner both

The Implementer stopped before any edit (push `01a21e4b-38d9-7a60-bcbc-45c8c4f76156`), on the plan's named stop and on the tests' needs. Opened by me: `crate_layer_policy.rs` has a closed row of normal and build edges for ACP's crate (`vendor-protocol`, `state-machine-core`, `provider-session-machines`, `router-clock`, and the two harness crates; I first wrote `collaboration-service` here, which is the next row's). An optional dependency switched on by `test-support` is a Normal edge in the all-features graph the check reads, so a row cannot allow it for tests only.

Two honest forms of the owner's table:

1. **Plain.** The new crate is a small neutral crate below both sides; ACP's row lists it as allowed; ACP's manifest keeps the edge optional under `test-support`. No new mechanism. The check would not notice the edge becoming an ordinary dependency of ACP's product build.
2. **Exact.** The check learns to recognise an edge that exists only under a named test feature and holds it to its own list. It would refuse ACP's product build depending on the loop. New check code.

**Built on the branch with form 1** (the same code moves either way); the report quotes every row touched and says what form 2 would need. Both go to the owner on the crates picture; nothing is merged before his answer. The moved tests' extra needs (`uuid`, `chrono`, `router-clock` with `test-support`, `session-event-model`) are dev-dependencies of the new crate only.
