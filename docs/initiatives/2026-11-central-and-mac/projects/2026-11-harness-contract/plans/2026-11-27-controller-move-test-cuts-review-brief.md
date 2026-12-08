# Review brief · the controller's test cuts (draft pull request 472, if that is its number; branch `refactor/controller-move-test-cuts`)

From the Lead, 27 November 2026, 14:02 EST. You review as a Checker; you did not build this. Read-only on the branch; your own worktree's normal `target` for any run; **never a new cargo build folder and never a clone with its own target**; `CC=/usr/bin/clang CXX=/usr/bin/clang++`.

- **What was asked:** `2026-11-27-controller-move-piece-the-test-cuts.md`, beside this file, with one ruling during the build (two contract types re-exported from `provider-session-machines`; seven imports switched to neutral paths).
- **What was built:** `f4da836b29dbee230311e80304d12bb1c1d56a43` on `origin/main` `6d72014860aed6ce77fd33a04d82299bfdeda109`: 54 files, 860 lines added and 771 removed. The builder's hand-back: `../../../evidence/2026-11-27-controller-move/test-cuts-handback.md`; its receipts, with an assertion inventory and a test inventory comparison, are in its worktree at the path the hand-back gives.
- **What I read myself:** the changes to `external_provider_supervisor.rs`, `harness_connection.rs`, `provider_test_support.rs`, `session_owner_registry.rs` and the file list. They match the cut I approved. **I did not read the test files**, and this change removes 771 lines, most of them from tests. That is the risk and it is yours to check.

## Answer these

1. **Is any test deleted, weakened or rewritten?** The brief forbade all three. Compare the list of test names before and after (the builder says 867 listed before, 869 after, five with a changed module path and unchanged bodies). For every test function that was removed from a file, find where it is now and compare its body; for every test that was split, list each assertion before and where it is after. Report any assertion that is gone, loosened or changed in what it compares. The large removals to account for: `operation_failure_cause_test.rs` (251 lines), `provider_retention_test.rs` (131), `restore_recovery_test.rs` (49), `session_owner_registry.rs` (a test-only function, 36 lines), `provider_operation_failure_test.rs` (38), `provider_settings_control_test.rs` (26).
2. **Product behaviour unchanged?** Every change to a non-test line: is it a path, a visibility, a `cfg`, or the slot replacing the runtime field, and nothing else? Note anything made `pub(crate)` or re-exported that was private, and whether it is only under `cfg(test)` or the test-support feature.
3. **The slot and the lookup:** same order in the constructor (look up, build if absent, remember); the registry holds the runtime weakly and cannot hand one fixture's runtime to another supervisor with the same endpoint; nothing of it compiles into a default build.
4. **The "after" statement of the brief:** no file the evidence classes as controller or as the moving half of a mixed file names ACP's runtime, its fixtures, or any item of `acp-client-runtime`, under any `cfg`, except the session task loop. Run your own search; do not rely on the builder's script.
5. **`provider-session-machines/src/harness_lifecycle.rs`:** only two names added to the existing re-export list, the rest reflowed.
6. **Consumers** of every renamed or moved helper outside the Host (none expected).
7. Run `cargo nextest run -p codex-router-host` and both architecture runs. The builder notes its first sandboxed attempt failed 133 tests for lack of macOS file-watch access and passed with it; say what you saw.

One message: READY or NOT READY, every finding with file and line, and **what you did not check**. Add a line confirming it shows as delivered.
