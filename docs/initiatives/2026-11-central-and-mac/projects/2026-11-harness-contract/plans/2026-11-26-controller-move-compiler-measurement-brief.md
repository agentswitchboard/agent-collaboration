# Measurement brief · what crosses the cut, from the compiler's own resolution

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 17:34 EST.

**Why.** To move the session controller out of the Host I need two lists: what the files that move still use of the files that stay (and of ACP's crate), and what the files that stay use of the files that move. An earlier table matched names in text and is wrong in its first rows. `cargo-modules` 0.28.0, which the repository's module-cycle check already runs, resolves uses the way the compiler does. Use it.

**Where.** The Implementer's worktree, on the head of `feat/harness-connection-seam` (`ccc05d20b`; pull request 456). **No source file changes; the worktree stays clean.** Everything you write goes under `tmp/2026-11-26-controller-move/measure/`. Build only in the worktree's own `target`; no `CARGO_TARGET_DIR`; nothing run from `target/` unsigned. No Router. The script that turns the graph into tables is TypeScript or Rust, not Python; keep it in the same `tmp` folder.

## The classes

Every file under `crates/codex-router-host/src` gets one class, from table 1 of `../../../evidence/2026-11-26-controller-move/controller-move-inventory.md` (controller, mixed, ACP, Claude on ACP, Host), with these changes: `session_owner_ingress.rs`, `host_request_policy.rs` and `external_provider_approval_context.rs` are **controller**; the new `external_provider_supervisor/harness_connection.rs` is **controller**; `external_provider_runtime.rs` and everything under `external_provider_runtime/` is **ACP**. A file the inventory does not list is **Host**. Write the class list you used as the first table, with the source of each class.

## The graph

Run `cargo modules dependencies` for `codex-router-host`'s library **without** test configuration (product code only), with uses, and with types, traits and functions shown, externs included so that uses of `acp_client_runtime`, `acp_provider_adapters` and `agent_client_protocol` appear. Record the exact command and the tool's version. If the tool cannot give item-level nodes for a module, say so and give that module's edges at module level. Then the same once more with the `test-support` feature, kept apart.

## The tables

1. **Out of the controller.** Every use edge from a controller file to: a Host file, an ACP file, a Claude file, or an item of the three ACP crates. One row per used item: the item, its declaring file or crate, its kind and visibility, and every controller file that uses it. Sorted by declaring file.
2. **Into the controller.** Every use edge from a Host, ACP or Claude file to an item declared in a controller file. One row per used item: the item, its file, its kind, its visibility today, and every using file with its class.
3. **The mixed files.** For each mixed file: each item it declares, and for each item the classes of what it uses and of what uses it. An item that uses nothing of ACP, Claude or the Host and is used only by controller files is "would move"; say which items are not.
4. **Cycles the cut would make.** Every pair of files, one controller and one not, that use each other in both directions.
5. **Counts.** Items in table 1 by target class; items in table 2 by using class; mixed-file items by "would move" or not.

Do not judge, do not propose a home or a port. Where the tool's graph and the source disagree, or an edge looks wrong, check the source line and say what you found.

## What you return

`tmp/2026-11-26-controller-move/measure/what-crosses-the-cut.md` with the five tables, the script, the raw graph files, and one message to the Lead with the path and the counts.
