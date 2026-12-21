# Architecture, runtime, signing, and TUI

Load this reference from `<merge-base>` when a change touches runtime, clock/automation, Host, CLI, proxy/auth/quota, collaboration/MCP, provider harnesses, link/switchboard/fleet architecture, TUI crates (`*-tui`, `prototypes/ux_prototype`), `workspace-architecture-check`, `architecture/**`, workspace manifests/lints, signing scripts, `docs/upstream-workarounds/**`, `verification/tooling/check-rust-file-size.ts`, or `verification/tooling/check-tui-input-ownership.ts`.

For a changed protocol, provider, authentication path or session lifecycle, apply [the portability and signing checks](di-and-pq-cryptography.md) as well. Trace each port to the host that supplies it and record the consumer feature set.

## 1. Time, determinism, and timezones (`R001`–`R003`, UW-21)

- **Single injected clock.** Per `AGENTS.md` ("Time"), time comes from one injected clock (`RuntimeClock` in `crates/router-clock`), created once and passed down. New code takes every clock read, sleep, and bounded wait (`router_clock::timeout`) from that clock.
  - Production code (`R003`) never introduces its own clock source (`SystemTime::now()`, `Instant::now()`, `Utc::now()`) or drives expiry, lease, renewal, retry, or schedule state from the system clock.
  - Test files (`R001`) and inline `#[cfg(test)]` tests (`R002`) never sleep or spin waiting for real wall-clock time to pass; they advance the injected clock or wait on an event.
- **Embedded IANA timezone seam (UW-21).** Check `docs/upstream-workarounds/uw-21-croner-jiff-0-2-seam.md` and `Cargo.toml`:
  - `jiff = { version = "=1.0.1", default-features = false, features = ["alloc"] }` and `jiff-tzdb = "=1.0.0"` are the sole timezone engine and embedded database (direct dependency of `agent-automation` only). Neither reads host `/usr/share/zoneinfo` or bundles a separate database, keeping Tokio, containers, and Cloudflare Worker identical.
  - `jiff-croner = { package = "jiff", version = "=0.2.37", default-features = false, features = ["alloc"] }` is strictly confined to private `crates/agent-automation/src/timing_calculation/croner_seam.rs`. Any other crate or module importing `jiff_croner`, passing `jiff` 0.2 types across the seam, or accepting miscased IANA zone spellings (`jiff_tzdb::get` matches ASCII case-insensitively, so canonical spelling must be checked) is Blocking.
  - `chrono-tz` stays dev-dependency-only (`deny.toml` `RUSTSEC-2026-0555`, `agent-session-tui` DST tests only) and never enters normal/build graphs.

## 2. Host thinness (`R004`), module-cycle ratchet, and crate layers

- **Host crate thinness (`R004`).** `crates/codex-router-host` only builds components, passes configuration through, maps errors, applies assembly defaults, injects ports/adapters, and starts services. Any session logic, policy decision, state machine, retry/supervision loop, cache, migration, stored/wire type, or SQL placed in `codex-router-host` is Blocking. See [R004’s file selector](../../../../REVIEW.md#host-crate). Always manually read the files that selector excludes, including `crates/codex-router-host/src/lib.rs` and test files.
- **Module-cycle ratchet.** `architecture/module-cycle-baseline.json` freezes `cargo-modules` 0.28.0 nontrivial SCCs per workspace member (`architecture/README.md`, CI job `Variants, Native Guard and Cycles`: `cargo nextest run -p workspace-architecture-check --run-ignored only`).
  - Any new SCC, module joining an SCC, merged SCC, or new edge inside/entering an SCC is Blocking.
  - `ARCHITECTURE_BLESS=1 cargo nextest run -p workspace-architecture-check --run-ignored only` refuses growth and may only record real cycle/edge reductions alongside the code that removes them; never hand-edit the baseline to hide growth.
- **Crate layer and boundary policies.** Check every module under `crates/workspace-architecture-check/tests/integration/` on `<target>` (list the directory; do not rely on a quoted list): `crate_layers.rs`, `crate_layer_policy.rs`, and all sibling `*_policy.rs` and boundary modules (such as `test_support_policy.rs` and `workspace_boundaries.rs`) with their `*_test.rs` companions:
  - Normal/build edges stay strictly downward (e.g., `collaboration-contracts` → `collaboration-runtime` → `collaboration-service` → `codex-router-host` → `codex-router-cli`).
  - **Named `*-test-support` crates (`publish = false`)** may appear only in `[dev-dependencies]` or inside another crate whose own name ends in `-test-support` (`AGENTS.md`, `test_support_policy.rs`; a general debug-apparatus crate such as `codex-router-debug-hosts` does not qualify for a normal or optional dependency on a named `*-test-support` crate).
  - See the [test-feature rules and exception in REVIEW.md](../../../../REVIEW.md#core-blocking-invariants). CI's `Checks, SQLx and E2E` step `Early warning for shipping test-support closure (Linux host, Apple Silicon target)` (`cargo tree --locked --color never --target aarch64-apple-darwin -p codex-router-cli -p agent-collaboration -e normal,build,features`) matches `-test-support v[0-9]|feature "test-support"`, so it does not independently clear `keychain-test-guard` enabled on its own (check `keychain-test-guard` separately).

## 3. Rust workspace standards, HTTP/WS boundaries, and clean start

- **Workspace lints & safety (`Cargo.toml`, `clippy.toml`).**
  - `[workspace.lints.rust]` sets `unsafe_code = "forbid"`.
  - `[workspace.lints.clippy]` denies `unwrap_used`, `expect_used`, `panic`, `panic_in_result_fn`, `indexing_slicing`, `string_slice`, `todo`, `unimplemented`, `unreachable`, `dbg_macro`, `wildcard_imports`, `enum_glob_use`, `allow_attributes`, `allow_attributes_without_reason`, `large_futures` (`future-size-threshold = 16384` in `clippy.toml`), `await_holding_lock`, `await_holding_invalid_type`, `cast_possible_truncation`, `cast_sign_loss`, `cast_possible_wrap`, `unused_async`, and more. New crates must inherit `[lints] workspace = true` (and `autotests = false`), and no `#[allow(...)]` or unjustified `#[expect(...)]` may be added just to silence a gate.
- **Physical file-size limit.** `verification/tooling/check-rust-file-size.ts` enforces `maximumPhysicalLines = 1000` on every tracked or untracked non-ignored `*.rs` file (CI `Checks, SQLx and E2E` step `Enforce Rust file size limit`). Any Rust source or test file exceeding 1000 physical lines is Blocking.
- **Identifiers.** Per `AGENTS.md` ("Identifiers"), every generated identifier is UUIDv7 (`uuid` with `v7` feature). Generating UUIDv4 for a new system identifier is Blocking.
- **HTTP and WebSocket boundaries.** Per `AGENTS.md` ("Servers And HTTP"):
  - `codex-router-proxy` uses `hyper`, `hyper-util`, `hyper-rustls`, `hyper-tungstenite`, and `tokio-tungstenite` directly for fast pass-through. Harness connections (Codex app-server/native control, ACP providers, Claude Code peer messaging) also use `tokio-tungstenite` directly. Work on other surfaces must not rewrite those boundaries.
  - Every other server uses `axum`, HTTP clients use `reqwest`, and MCP uses `rmcp` mounted on `axum`.
- **No Python in repository.** Per `AGENTS.md` ("Languages"), write code in TypeScript or Rust only; no Python source is written in this repository (for any other language, ask the owner first).
- **Dependencies & upstream workarounds.** `deny.toml` (`cargo deny check`) forbids wildcard versions, unknown registries, and unapproved git sources; `cargo audit` checks advisories. Any workaround for an upstream defect must be logged in `docs/upstream-workarounds/` with evidence, reproduction, and removal check. Forking or pinning a fork of an upstream dependency requires explicit owner approval.
- **Clean start & no stand-ins.** Per `AGENTS.md` ("Where This Repository Is Going"):
  - Refuse any migration/reader for old stored state, remembered old installation/machine/session identity, backward-compatibility shim/flag for old request forms, or upgrade test from an older store. Wires and doors change once and refuse old forms with a message stating what to send instead.
  - Refuse any stand-in or interim rule bypassing a decided system (approval system, sessions in central, session secrets) or asking to ship a smaller subset of approvals. Build complete components in order and hold dependent steps until ready.
  - Do not design or build the production cutover/backup/enrollment procedure unless explicitly requested.

For a new SQLite join, qualify shared columns in projections, filters and ordering. Exercise each affected reader against real tables with overlapping names. Follow a raw `Option<u16>` limit into the validated domain type. Test omitted, zero, malformed and over-limit inputs separately. Reject silent clamping where the contract requires refusal.

## 4. Feature-unification hazard, debug signing, and production safety

- **Workspace `keychain-test-guard` feature-unification hazard (CRITICAL).**
  - Inspect `crates/codex-router-cli/Cargo.toml`, `crates/codex-router-quota-reset-test-harness/Cargo.toml`, and `crates/codex-router-secret-store/src/data_key_custody.rs`:
    - `crates/codex-router-cli/Cargo.toml` declares `default = []`, an opt-in `keychain-test-support` feature (enabling `codex-router-secret-store/keychain-test-guard`, `codex-router-secret-store/test-support`, and `codex-router-host/keychain-test-support`), and `[dev-dependencies]` enabling `codex-router-secret-store` with `features = ["keychain-test-guard", "test-support"]`.
    - `crates/codex-router-quota-reset-test-harness/Cargo.toml` enables `keychain-test-guard` via default-selected normal feature edges (`default = ["quota-reset-test-harness"]` → `codex-router-cli` with `features = ["quota-reset-test-harness", "keychain-test-support"]`).
    - In `crates/codex-router-secret-store/src/data_key_custody.rs`, `PlatformKeychainAccess` is compiled only under `#[cfg(not(any(test, feature = "keychain-test-guard")))]`, and `with_platform_keychain_for_production` fails closed with `SecretStoreError::TestKeychainAccessForbidden` whenever `keychain-test-guard` is active.
  - **What to check:**
    - Broad workspace feature selection (such as workspace-wide builds or `--all-features` on `codex-router-cli`) unifies `keychain-test-guard` and compiles out `PlatformKeychainAccess`. Preserving real `PlatformKeychainAccess` macOS Keychain custody is the consequence of a correctly scoped macOS build (`cargo build -p codex-router-cli --bin codex-router` with default features, without unifying `keychain-test-guard`).
    - `keychain-test-guard` and `keychain-test-support` must never become default features or enter shipping/production `[dependencies]`. See the [test-feature rules and exception in REVIEW.md](../../../../REVIEW.md#core-blocking-invariants). Because `shipping_support_early_warning` only searches for `-test-support v[0-9]|feature "test-support"`, check `keychain-test-guard` separately on default shipping graphs.
    - Conversely, test runs that launch the compiled `codex-router` binary as a child process (`cargo nextest run --workspace --features codex-router-cli/keychain-test-support`) must keep `keychain-test-support` enabled so test children never reach the real macOS Keychain (`docs/testing/rust-reliability-tools.md`).
    - CI step `Build codex-router variants and verify install shape` (in `Variants, Native Guard and Cycles`) runs on `ubuntu-latest` (where non-macOS `data_key_custody.rs` selects a fail-closed non-macOS adapter regardless), so that CI step proves default-feature compilation and `--all-features` compilation/single-binary `bin/codex-router` install shape only — NOT macOS Keychain custody or a clean production graph for `--all-features`.
- **Debug code signing (`scripts/cargo_debug_signing_runner.sh`).**
  - `.cargo/config.toml` routes `[target.aarch64-apple-darwin]` through `scripts/cargo_debug_signing_runner.sh` (Developer ID Application team `974QD84WVC`).
  - Released executables use `dev.shravansunder.<executable>` (hardened runtime + secure timestamp via `.github/workflows/release.yml`).
  - Local debug binaries (`codex-router`, `agent-collaboration`, `agent-sessions`, `board-debug-runtime`) use `dev.shravansunder.<executable>.debug` without timestamp so Keychain approvals stay strictly isolated from the production Router; test/example/helper binaries use `dev.shravansunder.test.<name>`.
  - Any debug child executable launched directly by another process (e.g., `--router-binary` or a debug Host) must be signed first with `scripts/cargo_debug_signing_runner.sh --sign-only <executable>...`. Signing must remain atomic (sign private copy then rename) and fail closed on developer Macs (only `GITHUB_ACTIONS=true` may run linker-signed). Any edit to the runner requires `bash scripts/tests/test_cargo_debug_signing_runner.sh`.
- **Local debug boundaries & production Router safety.**
  - Never stop, restart, or replace the running production Codex router process unless the user explicitly says `"replace the production Codex router process"`. Installing or publishing a binary never authorizes restarting it.
  - `$HOME/.codex/state_5.sqlite` and `$HOME/.codex/sessions/*.jsonl` are read-only normal Codex state (never redirected to a fake repo-local Codex home in debug builds). Router-owned debug state defaults to `$HOME/.codex-router-debug`; normal runs use `$HOME/.codex-router`. Debug Codex profile lives at `$HOME/.codex/codex-router-debug.config.toml`. `CODEX_ROUTER_DEBUG_APP_SERVER_SOCKET` stays debug-build-only inside an owner-controlled directory.
  - Development machines install released binaries via Homebrew, never `cargo install` into `~/.cargo/bin`.
- **Release version & `Cargo.lock`.** Per `AGENTS.md` ("Release And Homebrew Distribution"), user-facing code changes advance `[workspace.package].version` in `Cargo.toml` and update `Cargo.lock` before merge unless an explicit owner/slice hold (e.g., holding `0.1.179` during an unshipped M2 slice) or non-user-facing docs/skill scope applies.

## 5. Terminal UI layout and input ownership

- **Strict `iocraft` layout primitives.** Per `AGENTS.md` ("Terminal UI Layout"), every TUI crate (`agent-collaboration-tui`, `agent-router-quota-tui`, `agent-session-tui`, `prototypes/ux_prototype`) must build layouts solely with nested `View`s, flex growth/shrink, gaps/margins/padding, and separate `Text` children. Navigation, content, flexible empty space (flex-growing spacer), and bottom shortcuts stay distinct `iocraft` siblings so detail panels remain content-sized. Simulating alignment/layout with manually padded formatted strings or terminal-filling child panels is Blocking.
- **Terminal input ownership gate.** `crates/agent-session-tui/clippy.toml`, `crates/agent-router-quota-tui/clippy.toml`, and `crates/agent-collaboration-tui/clippy.toml` disallow direct calls to `use_terminal_events`, `use_local_terminal_events`, and `use_terminal_size`. `node verification/tooling/check-tui-input-ownership.ts` (CI `Checks, SQLx and E2E` step `Challenge TUI terminal input ownership`) verifies all three disallowed method names in those consumer configs and compiles negative Clippy controls for `use_terminal_events` and `use_local_terminal_events` (plus a render-only control); `use_terminal_size` is covered by the config check only. Any weakening of those `clippy.toml` bans or bypassing of the single input owner is Blocking.

### CLI-AUTH-01

[Blocking manual rule](../../../../REVIEW.md#cli-auth-01-blocking-manual-rule).

- **Source.** Owner Review `47554f68` (2026-12-20, `D-PH-2`, `B1 = 1a + 2a`, Strictest).
- **Trigger (repo-local only).** The diff adds or modifies Switchboard /
  Central user-facing CLI authentication or login code under
  `crates/codex-router-cli/src/central_command/**` or
  `crates/central-person-link-client/src/**`, or adds a new Switchboard /
  Central user-facing CLI login command under `crates/**` (third-party
  provider account logins such as `provider_account_login.rs` are out of scope).
- **Check (Blocking).** Every added or modified Switchboard / Central
  user-facing CLI login flow must support remote or headless sign-in via
  RFC 8628 `/device` when the browser cannot reach `127.0.0.1` on the CLI host.
  Enforce `B1 = 1a + 2a` (Strictest) with passkey/2FA step-up within 15 minutes
  before approval and manual entry of the 8-character `user_code`, omitting
  `verification_uri_complete` on every approval. Repo-local proof must show
  the CLI never prints or encodes `verification_uri_complete`, shows the
  8-character `user_code` and directs manual entry at the verification URI,
  and links to the `switchboard`
  sign-in server proof for the 15-minute passkey/2FA step-up window. While
  the in-flight device-flow deliverable replaces untouched legacy loopback
  login, bug fixes to existing legacy loopback code that do not add or
  expand loopback-only login behavior are not blocked by this rule.
- **What does not satisfy it.** Same-machine Chromium tests that exercise
  only a `127.0.0.1` loopback callback.
- **Retires when** loopback-only user CLI login is retired and CI requires an
  automated non-loopback `/device` end-to-end check.
