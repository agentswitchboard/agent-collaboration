# Architecture, runtime, signing, and TUI

Load this reference at the policy revision when a change touches Host, CLI, clock/automation, proxy/auth/quota, accounts, collaboration/MCP, harnesses (including `providers/claude-acp/**`, whose `claude_metadata.mjs` is embedded by `claude_launch.rs`), link/switchboard/fleet runtime, TUI crates, `workspace-architecture-check`, `architecture/**`, workspace manifests/lints, signing scripts, or `docs/upstream-workarounds/**`.

For protocol portability, signing, TLS, or joined session lifecycles, also load [di-and-pq-cryptography.md](di-and-pq-cryptography.md).

## 1. Time, determinism, and timezones (`R001`–`R003`, UW-21)

- **Single injected clock (`AGENTS.md`).** All time reads, sleeps, and bounded waits (`router_clock::timeout`) use the injected `RuntimeClock`. Production (`R003`) never reads system time for expiry/lifetime/schedule state; tests (`R001`–`R002`) never sleep on real time.
- **Timezone seam (UW-21).** `jiff = "=1.0.1"` + embedded `jiff-tzdb = "=1.0.0"` are the sole timezone engine (no host `/usr/share/zoneinfo` reads); `jiff-croner` (`jiff = "=0.2.37"`) stays confined strictly inside private `crates/agent-automation/src/timing_calculation/croner_seam.rs` with canonical IANA spelling checks; `chrono-tz` stays dev-dependency-only.

## 2. Host thinness (`R004`), cycles, and crate layers

- **Host thinness (`R004`).** `crates/codex-router-host` only builds, configures, wires, and starts components — never session logic, policy decisions, state machines, retry loops, caches, migrations, stored/wire types, or SQL. Manually inspect files excluded by `review/evidence/rules/source-file.yml` (`lib.rs`, `*_test.rs`).
- **Ratchet & policies.** Required `CI Gate` enforces `architecture/module-cycle-baseline.json` (blessing refuses growth; never hand-edit to hide new cycles), downward crate layers, `test_support_policy.rs`, and Rust ≤ 1,000 physical lines.

## 3. Workspace standards, boundaries, and no stand-ins

- **Lints & languages.** New crates inherit `[lints] workspace = true` (`unsafe_code = "forbid"`, no unjustified `#[allow]`/`#[expect]`) and `autotests = false`. Generated IDs are UUIDv7. No Python written in this repo. Upstream workarounds are logged in `docs/upstream-workarounds/`; upstream forks require explicit owner approval.
- **HTTP/WS boundaries (`AGENTS.md`).** Keep `hyper`/`tungstenite` directly in `codex-router-proxy` and `tokio-tungstenite` directly in harness connections; use `axum`/`reqwest`/`rmcp` everywhere else.
- **No stand-ins.** Reject backward-compatibility shims for retired request forms, `0.1.125` readers/migrations, or interim stand-ins bypassing decided systems. Qualify shared columns in SQLite joins and reject silent clamping where the contract requires refusal.

## 4. `keychain-test-guard`, debug signing, and production safety

- **`keychain-test-guard` unification hazard.** `codex-router-cli` keeps `default = []`; `keychain-test-guard` and `keychain-test-support` must never become default features or enter shipping dependencies (`shipping_support_early_warning` only matches `-test-support`, so check `keychain-test-guard` separately on shipping graphs). Workspace-wide or `--all-features` builds unify `keychain-test-guard` and compile out `PlatformKeychainAccess`; real macOS Keychain custody requires scoped default-feature builds (`cargo build -p codex-router-cli --bin codex-router`). Child-process test runs keep `--features codex-router-cli/keychain-test-support` so tests never touch the login Keychain.
- **Debug code signing (`scripts/cargo_debug_signing_runner.sh`).** Released binaries use `dev.shravansunder.<executable>` (timestamped); local debug binaries use `.debug` without timestamp (isolated Keychain items); directly launched debug children must be signed with `--sign-only`. Signing stays atomic and fails closed on developer Macs (`GITHUB_ACTIONS=true` only runs linker-signed). Runner edits require `bash scripts/tests/test_cargo_debug_signing_runner.sh`.
- **Local debug & production Router safety.** Never stop, restart, or replace the running production Router outside a passing `RELEASE.md` §0.1 promotion or direct owner request. Keep `$HOME/.codex/state_5.sqlite` and `sessions/*.jsonl` read-only, debug Router state in `$HOME/.codex-router-debug`, and debug Codex config in `$HOME/.codex/codex-router-debug.config.toml`. Version bumps and `Cargo.lock` follow [AGENTS.md](../../../../AGENTS.md#release-and-homebrew-distribution) (once when a release is cut; refresh `provider_observation.schema.json` with that bump, or at once when a PR changes the tool schema).

## 5. Terminal UI layout and input ownership

- **Strict `iocraft` layout (`AGENTS.md`).** Use nested `View`s, flex, gaps/margins/padding, separate `Text` children, and a flex-growing spacer — never manually padded strings or terminal-filling panels.
- **Input ownership.** Consumer `clippy.toml` configs disallow `use_terminal_events`, `use_local_terminal_events`, and `use_terminal_size` (enforced by required `CI Gate` via `check-tui-input-ownership.ts`).

### CLI-AUTH-01

Apply [REVIEW.md#cli-auth-01-blocking-manual-rule](../../../../REVIEW.md#cli-auth-01-blocking-manual-rule) and [RELEASE.md §5b](../../../../RELEASE.md#5b-tui--client-cutover--remote-first-cli-auth-policy) to user-facing Switchboard/Central CLI login changes (excluding third-party provider logins).
