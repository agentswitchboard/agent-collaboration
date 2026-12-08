# Build piece · the controller's code stops naming the ACP runtime in its tests' hooks

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 13:26 EST. Harness contract DEL-06 (the controller leaves the Host). **In the Host only. No behaviour change. No test deleted, weakened or rewritten.** You are commissioned as the Implementer for this piece.

## Why

The controller's product code is nearly free to move to its own crate. A measurement of the tests at `origin/main` `6d72014860aed6ce77fd33a04d82299bfdeda109` (`../../../evidence/2026-11-27-controller-move/tests-homes.md`; plan section "Where the tests go, measured" in `2026-11-25-the-controller-leaves-the-host.md`, beside this file; read both) found that the Host's tests which drive the controller through a scripted ACP agent stay in the Host, and that five places in the code that will move still name ACP's concrete runtime or mix a Host value and a controller value **for tests**. A crate that must not depend on a harness cannot hold them, even under `cfg(test)`. This piece removes those five, in place, before anything moves.

## The five, read by me at that commit

1. **`ExternalProviderBinding.runtime`**, `#[cfg(test)] Arc<ExternalProviderRuntime>` (`external_provider_supervisor/harness_connection.rs`, lines 86 to 87, and the constructor's parameter and field at 99 and 110).
2. **`RuntimeBinding.runtime`**, the same value kept by the supervisor (`external_provider_supervisor.rs`, lines 166 to 167 and 518), and **`ExternalProviderSupervisor::runtime_for`** (lines 211 to 220), which hands it to tests: about 37 calls in 20 files, one of them inside `provider_session_command_port.rs` (line 390; say what guards it).
3. **The constructor's two test-only calls** (`external_provider_supervisor.rs`, lines 443 to 451): `binding.runtime.fixture_owner_door().unwrap_or_else(build_door)` and `binding.runtime.remember_fixture_door(&owners)`. The runtime keeps the door in a `OnceLock` (`external_provider_runtime.rs`, lines 104 to 105 and 239 to 252) so a fixture can supply or find the session door.
4. **`external_provider_runtime/owner_fixture_failures.rs`**: functions that translate ACP failures beside two neutral helpers; used from the gated supervisor module (`external_provider_supervisor.rs`, line 13), the command port and tests.
5. **Two tests that assert a Host value and a controller value in one table:** `external_provider_supervisor/operation_failure_cause_test.rs` (`coded_projection_preserves_the_base_tuple_and_attempted_restore_wording` calls the Host's `coded_load_outcome` and the controller's `restore_operation_failure`) and `collaboration_runtime/provider_retention_startup_test.rs` (real Host start-up plus the controller's held-result probe).

## What it must look like after

- No file that the evidence classes as controller or as the moving half of a mixed file names `ExternalProviderRuntime`, `owner_fixture`, or any item of `acp-client-runtime`, under any `cfg`. (The task loop's names are the one exception; they go when the loop has its crate.)
- **1 to 3:** the door hand-over goes through `HarnessConnectionTestSupport` (already neutral, already `cfg(any(test, feature = "test-support"))`, `harness_connection.rs` line 69): the Host's ACP side puts the slot there that today lives on the runtime; the supervisor's constructor uses the slot. Tests that need the concrete runtime of an endpoint ask a Host test-support lookup kept where the Host builds the binding, not the supervisor. `runtime_for` leaves the supervisor.
- **4:** the ACP translation stays in Host test support; the two neutral helpers sit with the code they describe.
- **5:** each test becomes two with the same inputs and the same expected values: one asserts the Host's half, one the controller's. Every assertion that exists today exists after; list them one by one, before and after.

Read first, then **send me your cut as a short note before building** (the types and where each lives, the callers of `runtime_for` and what each becomes). If any of the five cannot be cut without a change in behaviour or a new seam in product code beyond `HarnessConnectionTestSupport`, say which and why.

## Rules

- You are building in your own worktree: new branch `refactor/controller-move-test-cuts` from `origin/main`. **Never a new cargo build folder and never a clone with its own target.** `CC=/usr/bin/clang CXX=/usr/bin/clang++`; the signing runner as `AGENTS.md` says.
- No source-scan tests, no wall-clock tests, no Python, files under 1,000 lines. The architecture check is not changed.
- Commit with `--no-gpg-sign`, never `--no-verify`, no amend, no force. Push the branch; open no pull request.

## Proof to send

1. `cargo nextest run -p codex-router-host` (counts, exit code); `cargo fmt --check`; clippy with `-D warnings` on the Host; both architecture runs.
2. The search that shows the "after" statement holds, with its output.
3. For cut 5, the assertion list before and after.
4. The test count before and after (it may only rise, by the two splits).
5. The branch and commits.

One message to the Lead with those five, and a line confirming it shows as delivered.
