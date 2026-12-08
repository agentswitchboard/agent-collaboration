# A diagnostic for the restart test that fails once in a while

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 17:39 EST.

**Why.** `update_reexec::host_restart_exec_failure_releases_singleton_after_settling_children` has failed once inside a broad run on three unrelated heads with `AlreadyRunning` at its second `HostInstance::acquire`, and passes alone. A source reading (`../../../evidence/2026-11-26-restart-singleton-who-holds-the-lock.md`) found no schedule that explains it when each test runs in its own process, and names the observation that would: who holds the lock's open file at the moment of the failure. The test does not record that. This change makes it record it. **It fixes nothing and changes no product code.**

**Who and where.** Implementer: codex-local `01a21564-a347-7f50-bca7-fab3d1d79716`, in `/Users/shravansunder/code/projects/codex-router.feat-central-signed-approvals-removed`, on a new branch `test/restart-lock-holder-diagnostic` from main `104d1813974cbf8cd8913aa1a0607e0d4183dbd7`. Another pair has pull request 456 open on `crates/codex-router-host/src`; touch only the test files named here.

**What the last failure itself printed** (the test already records two facts, `update_reexec.rs:398-411`; from the broad run on `ccc05d20b`): `immediate HostInstance::acquire failed: AlreadyRunning; after-failure lock-file dev/inode: Ok((16777231, 2209426001)); actual stdin fstat dev/inode: Ok((-468872710, 336)); other descriptors and holder identity are unobserved`. So at the failure the test process's descriptor 0 was **not** the lock: the hand-over alias had been replaced. The holder is another descriptor of this process, or another process. The existing message says itself what is missing; this change fills that in, in the same `inspect_err`.

## The change, in test code only

In `crates/codex-router-host/tests/integration/update_reexec.rs`, at the second acquire of that test (about line 398), and in its support file if a helper belongs there:

1. Before the Host starts, record the lock file's device and inode once it exists, and the test process's id.
2. When the second acquire answers `AlreadyRunning`, and only then, gather and put in the failure's message:
   - every open descriptor of the test process whose `fstat` gives that device and inode, with its number and its close-on-exec flag (descriptor 0 included);
   - every other process that has that file open, with its process id, parent id and command: on macOS from `lsof` on the lock's path, on Linux from `/proc/*/fd`; if neither can be read, say so in the message;
   - the app-server child's recorded process id and whether it has been reaped.
3. A passing run does nothing new: no extra process, no sleep, no retry. The test's pass and fail conditions do not change.

No wall-clock wait is added. No test is retried. Nothing under `crates/codex-router-host/src` changes. If the gathering needs more than the test file and its existing support file, stop and say why.

## Proof

- The test alone, signed, passes as before; the Host's integration tests build in the feature compositions the repository's checks use.
- **The diagnostic must be shown to work.** Add nothing permanent for this: in your worktree, temporarily hold the lock from a second process you start in the test (not committed), run the case, and paste the failure message into your entries: it must name that process and the inode. Then remove the temporary holder and show the diff is only the diagnostic.
- Clippy with warnings denied, format. Entries in `tmp/2026-11-26-restart-singleton/entries-implementer.md`. Commit with `--no-gpg-sign` if signing fails twice; never `--no-verify`, never amend. Do not push. Build only in the worktree's own `target`; no `CARGO_TARGET_DIR`; nothing run from `target/` unsigned. No Router.
- One message to the Lead with the head, the captured failure message, and the test totals.
