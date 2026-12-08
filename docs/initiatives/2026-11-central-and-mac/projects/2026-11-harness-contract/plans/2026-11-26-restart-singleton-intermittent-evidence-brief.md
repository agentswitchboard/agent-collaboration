# Evidence brief · a Host restart test that fails once in a while under the broad suite

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 17:32 EST.

**The symptom, seen three times on unrelated heads.** `update_reexec::host_restart_exec_failure_releases_singleton_after_settling_children` (`crates/codex-router-host/tests/integration/update_reexec.rs:306`) fails at about line 391: straight after the Host task has returned its expected exec error and the app-server child has settled, `HostInstance::acquire` on the same lock file answers `AlreadyRunning`. Each time it was one failure inside a broad parallel run; alone and in 25 repeats it passed. The test starts no provider (`ManagedChildLaunchPlans::new(None, app_server)`), so no session code is in it. The test's own diagnostic says it does not observe who holds the lock.

**The question.** At the moment the Host task has returned from a failed restart exec, what can still hold `instance.lock`, and for how long? Source reading only: no build, no test run, no edit, no Router. Read at main `104d1813974cbf8cd8913aa1a0607e0d4183dbd7`. Every statement cites file and line. Another pair is editing `crates/codex-router-host` in their own worktrees; do not touch those.

## What to trace

1. **The lock.** Where `HostInstance::acquire` opens and locks the file: the open flags, the kind of lock (flock, fcntl, a lock crate and which call), whether the descriptor is close-on-exec, and every place that changes that flag. Where and when it is released: on drop, explicitly, by whom.
2. **The restart path to the exec.** From `OperatorRequest::RestartHost` to the `exec` call: every step that touches the lock's descriptor (handing it to the new image, clearing close-on-exec, duplicating it), and what is undone when the exec fails. Does the failed-exec path restore the flag, drop the instance, or leave it for the task's return?
3. **Every process started between acquire and the test's second acquire** in this test: the app-server child and anything the restart path spawns. For each: is it spawned while the lock's descriptor is inheritable; does it get the descriptor; when does it exit relative to the Host task's return; who waits for it. What "settled" means in the code for the app-server child (exit observed, or signalled only).
4. **What the Host task's return guarantees.** In `HostRuntime::run`, the order of: children settled, operator socket closed, instance dropped, task returns. Anything dropped after the future completes (in a spawned task, a blocking thread, a detached cleanup).
5. **The interleaving.** If the code allows it, write one schedule, step by step with file and line, in which the second `acquire` runs while the lock is still held. If more than one is possible, each. If none can be shown from source, say what observation in the test would tell them apart (which process id, which descriptor).
6. **The other two timing-sensitive restart tests** the same file or `compiled CLI` tests have: name any test in `update_reexec.rs` that depends on the same release, and whether the investigation `docs` in this repository's evidence (search the repository for "restart" under `docs/` and `verification/`) already names this cause.

## What you return

One file, `tmp/2026-11-26-restart-singleton/who-holds-the-lock.md` in your worktree, then one message to the Lead with its path and one line: a schedule was found (and its first step), or none was found from source.
