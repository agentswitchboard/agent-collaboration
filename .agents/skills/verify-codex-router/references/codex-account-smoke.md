# Codex account smoke (DEL-HA-1 V5)

Run this Tier 5A journey only with permission to read the declared Codex
authentication file and process inventory. It starts one signed-out Codex
app-server in a fresh private directory. Keep the existing Router running.

From the declared checkout on Apple Silicon, record the commit and Codex
version. Sign before starting the binary. The full path to the Unix socket
must fit in 103 bytes. Use a short, empty 0700 state root outside Codex and
Router homes.

```sh
git rev-parse HEAD
cargo gc build -p codex-router-debug-hosts --bin codex-account-smoke
scripts/cargo_debug_signing_runner.sh --sign-only target/debug/codex-account-smoke
state_root="$(mktemp -d /tmp/ha1.XXXXXXXX)"
codex_executable="$(command -v codex)"
"$codex_executable" --version
target/debug/codex-account-smoke --state-root "$state_root" --codex-executable "$codex_executable" --json
```

Use plain Cargo if cargo-gc is unavailable. Without an explicit executable,
the driver prefers the managed Codex installation and falls back to PATH.
An explicit `--codex-home` changes the read-only fingerprint target and
cannot prove preservation of the owner's normal home.

Require exit 0 and the JSON receipt. Every original Router must retain its
PID, birth time and command. The auth file's existence, size, mtime, inode,
link count and SHA-512 digest must stay identical. D130 supersedes the
earlier SHA-256 wording in V5. Require a 0600 database, a 0700 managed
home, refusal of default-home mutation, native provider
configuration without Router injection, and a typed `account/read` result.
The initialized epoch must be live and then dead after the probe reaps its
own child. A missing Router, timeout, decode error or changed invariant fails
the journey. Keep raw process details and fingerprints out of reports.

Tier 5B requires separate authorization and an already signed-in isolated
profile. Never copy a normal home, initiate login or send provider input as
part of Tier 5A. This journey does not establish authenticated quota reads,
successful prompts or live Host failover.
