# Reading brief · the controller's move: where every test goes

Written 13:09 EST, 27 November 2026, by the Mac Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`). A measurement, not a build. You change no product file and push nothing.

## Why

The session controller leaves the Host for its own crate (harness contract DEL-06; plan: `2026-11-25-the-controller-leaves-the-host.md`, beside this file; read its last two sections, "What still holds the move" and "Two of the groups are gone"). Product code is nearly free to move: what remains is the task loop's 13 rows, which go when the loop has its own crate. **The tests are not listed.** This morning's measurement found 31 product items held only because a test names them, 7 rows where a product file names a test fixture, 2 where it names `ExternalProviderRuntime` for tests only, and earlier about 404 test functions in the moving families. Before anything moves I need to know, for every test, which of three things happens to it.

## What to measure, at `origin/main` `6d72014860aed6ce77fd33a04d82299bfdeda109`

Use the scripts and file classes of the earlier measurements (`evidence/2026-11-26-controller-move/body-measure/`: `measure.ts`, `refine-mixed.ts`, `file-classes.ts` and their check scripts; this morning's results are in `evidence/2026-11-27-controller-move/`), on a fresh index of that commit, with these rulings applied to the classes: the command port (`provider_session_command_port.rs`) and the whole cache-warming family stay in the Host; `provider_session_scratch.rs` moves with the controller; pull request 467 moved the work-roots data types and added `restore_failure_text.rs` (both controller-side). Say what class you gave any file added or renamed since `874324e01`.

For **every test function and every test-only item** (fixtures, probes, `cfg(test)` fields and functions) in `crates/codex-router-host` that names at least one item that will move, or that lives in a file that will move, give one of:

| Class | Meaning |
| --- | --- |
| **Goes with its code** | It lives in or beside a moving file and names only moving items, items of crates the controller's crate may depend on, or test helpers that are themselves in this class |
| **Stays and calls from outside** | It stays in the Host and reaches moving items only through items that staying product code also uses (so they will be public anyway). List those items |
| **Knot** | It names a moving item that no staying product code uses (so it would have to become public only for this test), or it names both private moving items and private staying items, or it needs `ExternalProviderRuntime` or another harness's type. Say exactly which names make it a knot |

## What to send back: two files in the design tree (write them there; commit nothing)

**1. `evidence/2026-11-27-controller-move/tests-homes.md`, at most 250 lines:**

- the three counts, by test file, largest first;
- **every knot, one row each:** the test or fixture, its file and line, the names that make it a knot, and the smallest thing that would undo it (the fixture moves too; the test is split; the item is already public for a product caller you found; nothing small);
- the test fixtures named from product files (`session_owner_preparation_fixture.rs`, `binding_store_fixture.rs`, `owner_fixture_failures.rs`) and the test-only uses of `ExternalProviderRuntime`: for each, who uses it and which class it falls in;
- the items that would have to be public in the new crate, in two lists: used by staying product code; used only by staying tests;
- what you could not resolve and why.

**2. The full table** (one row per test function and test-only item, with its class and the names that decided it), beside it.

Say what you checked the classes against: the check scripts, and ten rows opened by hand in the code, at least four of them knots.

## Rules

Your own worktree, detached at the commit above; its normal `target` if you build anything; **never a new cargo build folder and never a clone with its own target**; `CC=/usr/bin/clang CXX=/usr/bin/clang++`. No Python. Do not read anything under the home `.codex*` or `.codex-router*` folders. One message to the Lead with the two paths and the three counts, and a line confirming it shows as delivered.
