# Provider binding uncertainty across Host restart

On macOS, run `scripts/cargo_debug_signing_runner.sh --sign-only <path>...` after each build, before recording hashes or launching debug executables directly.

Proves that a Claude provider binding left Unknown by a Host restart does not block later delivery, and that the Host restarts cleanly after graceful and abrupt death.

## Launcher

```sh
cargo run --locked -p codex-router-debug-hosts --features runtime-test-support --bin provider-only-debug-host -- --help
```

The `--help` output describes the permanent provider-only launcher. It uses the real `CollaborationRuntime`, without a native process or Codex home. Supply:

- an owned private runtime directory;
- a task-owned debug Router snapshot in its `router/` child;
- a separately signed debug Router;
- a qualified Claude ACP executable;
- free loopback ports checked with `netstat`.

## Drive

1. Create a Claude Session with the explicitly permitted model and observe it before input. After every load, set and observe it again: the provider may restore a different default.
2. While its first prompt runs, retain its durable Unknown operation and a concurrent conversation prompt refused with the blocking ID. Auto messages may steer into an active turn and bypass new-operation admission.
3. Restart only this Host on the same directory. Require a different full binding generation, an unchanged historical Unknown effect and delivery of an Auto message to the idle Session.
4. Qualify the same real route on the pre-fix product bytes too: after a graceful restart its Auto push must remain held/notSubmitted with the old reason. The permanent same-generation push integration test checks that admission failure IDs reach the held receipt.

## Graceful and abrupt Host death

Exercise each separately. Record the actual old provider PID/group, post-stop `ps` and turn-termination evidence before claiming concurrency safety.

The launcher and production startup use the held `HostInstance` to clear only known endpoint socket files after an `ECONNREFUSED` probe; binders never unlink. Require restart after abrupt death without manual socket deletion, a new epoch and new socket inodes; graceful restart must still work. Preserve live listeners and unknown directory entries.

A surviving orphan leaves crash safety unverified and must be reported before further input.

## Evidence and cleanup

Keep raw text evidence outside runtime storage. Settle and remove only exact owned processes and state.
