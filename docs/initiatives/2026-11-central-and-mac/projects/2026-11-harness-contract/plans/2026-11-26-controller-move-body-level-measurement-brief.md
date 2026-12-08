# Measurement brief · what crosses the cut inside function bodies

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 19:25 EST.

**Why.** To move the session controller out of the Host I need to know every use across the cut. The module graph (`../../../evidence/2026-11-26-controller-move/measure/what-crosses-the-cut.md`) resolves types in signatures and fields only. It does not see a call made inside a function body, so it misses most method calls: the supervisor's methods the Host calls, and what the controller's files call of the Host and of ACP. A trial move would not show them either, because the compiler stops at unresolved imports before it checks method calls. rust-analyzer's exported index does: it resolves every reference, in bodies too, without changing a file.

**Role.** You measure and report. Do not judge, do not propose a home, a port or a split.

## Where and how

- Your worktree, on a new local branch `tmp/controller-cut-body-measure` made at `origin/main` (`f12b3f8531479cef0946c547e2a6dc9b8d0b2a10`). **No tracked file changes; the worktree stays clean; nothing is committed or pushed.**
- Everything you write goes under `tmp/2026-11-26-controller-move/body-measure/` in that worktree.
- Build only in the worktree's own `target`. No `CARGO_TARGET_DIR`, no second build folder, nothing run from `target/` unsigned. No Router is started. If the analyzer must run build scripts or load proc macros, it does so in that same `target`.
- The script that turns the index into tables is TypeScript (Node runs `.ts` directly here) or Rust. **No Python.**

## The tool

`rust-analyzer lsif <path>` (JSON lines, needs no decoder) or `rust-analyzer scip <path>`. The pinned toolchain (1.98.1) does not have the component. One older copy exists: `~/.rustup/toolchains/1.88-aarch64-apple-darwin/bin/rust-analyzer` (1.88.0; it has `lsif`, `scip` and `analysis-stats`). Try it first. If it cannot load this workspace or its results fail the checks below, you may run `rustup component add rust-analyzer` for the pinned toolchain; say in your report that you did. Record the exact command, the binary's version and how long it ran.

**Prove the index before you trust it.** Three checks, reported with the lines you looked at:

1. `auth_file_reload.rs` calls a `pending`. An earlier name-matched table said it was `LiveOperation::pending`; the Lead read that it is another `pending`. The index must resolve it, and you say to what.
2. Take three methods with names unique in the workspace (your choice, one each from a controller file, an ACP file and a Host file). The index's reference count for each must equal a text search's.
3. Take one trait method of `HarnessConnection` (`external_provider_supervisor/harness_connection.rs`) called through a `dyn` or generic receiver in a supervisor file. Say whether the index lists that call as a reference to the trait's method.

If the index does not carry references for method calls, or a check fails and you cannot explain it, stop and tell the Lead what you saw. Do not fall back to matching names.

## The classes

Every file under `crates/codex-router-host/src` has a class in the first table of `what-crosses-the-cut.md` (Controller, Mixed, ACP, Claude on ACP, Host). Use that table with these changes, which the Lead made after reading the files: `binding_dispatch_permit.rs`, everything under `operation_machines/`, `session_store_dispatch.rs` and `session_close_evidence.rs` are **Controller**, with their test files. A file added since that table's commit: read its first lines, class it Host, and list it. Write the class list you used as your first table.

Test or product: say the rule you used (file names, `tests/` folders, fixture files, and `#[cfg(test)]` modules inside product files by their line spans) and mark every row.

## The tables

1. **Out of the controller.** Every item referenced from a Controller file and declared in a Mixed, ACP, Claude-on-ACP or Host file, or in the crates `acp-client-runtime`, `acp-provider-adapters` or `agent-client-protocol`. One row per item: the item with its path, its kind (function, method, type, trait, constant, field, variant), its visibility as written, its declaring file and class, and every referencing file with line numbers. Sorted by declaring file.
2. **Into the controller.** Every item declared in a Controller file and referenced from a Mixed, ACP, Claude-on-ACP or Host file. The same columns, with the referencing file's class.
3. **What the Host itself calls.** From table 2, only references from Host-class product files. For each item, its full signature copied from the source. This is the surface the Host would need from a controller crate.
4. **The mixed files, item by item.** For each item declared in a Mixed file: the classes of everything it references and of everything that references it. An item that references nothing of ACP, Claude on ACP or Host and is referenced only from Controller or Mixed files is "would move"; mark the others and say which reference holds each back.
5. **Counts.** Table 1 by declaring class and by kind; table 2 by referencing class and by kind; table 4 by "would move" or not; and how many rows of tables 1 and 2 are not in the module graph's tables 1 and 2 (the body-only uses).

Where the index and the source disagree, check the source line and say what you found.

## What you return

`tmp/2026-11-26-controller-move/body-measure/what-crosses-the-cut-in-bodies.md` with the class table, the three checks, the five tables, then the script and the command. The raw index stays in that folder and is not copied anywhere. One message to the Lead with the path, the counts and the result of the three checks.
