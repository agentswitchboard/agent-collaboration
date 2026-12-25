# Reviewing a codex-router change

This file is for any agent or person reviewing a change to this repository. It
says how to review one, routes changed paths to lenses and proof gates, and
states the review rules. The automated rules below are also the rulebook for the
checks in [`review/`](review/README.md): each automated rule statement carries a
hidden marker that binds it to its check.

It adds repository review criteria to [AGENTS.md](AGENTS.md); it does not
replace it. Per-area checklists live in
[`.agents/skills/review-codex-router/SKILL.md`](.agents/skills/review-codex-router/SKILL.md).
The commissioned review procedure (for agents, `role-reviewer`) retains check
selection, reviewer independence, and the final report. Running the automated
nudges belongs to
[`sunstack-review-checks`](.agents/skills/sunstack-review-checks/SKILL.md);
driving live debug-target journeys belongs to
[`verify-codex-router`](.agents/skills/verify-codex-router/SKILL.md). Report any
conflict between sources instead of settling it quietly.

## What review is here

Review checks a change's quality, its fit with the design it claims to follow,
and the repository's rules. Verification, which proves behaviour on the real
target, is a different role and is not covered here.

## Where the rules are read from

The rules are read from the destination branch at the commit before the change's own commits, never from the change, and the review names the source it read.

[AGENTS.md](AGENTS.md#reviews-automations-and-skills) adopts this rubric.
Every reviewer (Claude, OpenAI, Gemini or human) must load all the files below
at that commit before judging a diff. The commissioned procedure
(`practices-review`) resolves the commit called `<merge-base>` here. Read with
`git show <merge-base>:<path>`, never through candidate worktree links.

- `AGENTS.md` and `REVIEW.md`;
- `.agents/skills/review-codex-router/SKILL.md` and
  `.agents/skills/review-codex-router/references/*.md`;
- `.agents/skills/sunstack-review-checks/**`;
- `review/sunstack.lint.json` and `review/rules/review.rules.json`;
- `review/**` executable code, whenever credentials would be in scope.

- **Proposed policy:** when `<target>` edits `AGENTS.md`, `REVIEW.md`,
  `review/**`, `.agents/skills/review-codex-router/**`, or
  `.agents/skills/sunstack-review-checks/**`, review those edits separately as
  proposed policy against the trusted base rubric, `<merge-base>`'s `AGENTS.md`,
  and the governing spec or commission.
- **Combined policy + Rust edits (takes precedence over `## Running the checks`):**
  `node review/src/review-checks.ts` loads `REVIEW.md`,
  `review/sunstack.lint.json`, and `review/rules/review.rules.json` from the
  checked-out working tree. Whenever `<target>` modifies `REVIEW.md`,
  `review/**`, or `.agents/skills/sunstack-review-checks/**` alongside Rust
  files under `crates/`, this trusted-base branch **replaces and supersedes**
  the normal candidate-checkout `node review/src/review-checks.ts` /
  `sunstack-review-checks` command gate and receipt throughout the entire
  workflow (taking precedence over the preserved
  [Running the checks](#running-the-checks) section below). **Never execute
  candidate-owned `review/**` tooling with reviewer credentials
  (`OPENROUTER_API_KEY`).** Satisfy the authoritative Rust `R001`–`R004` check
  by either:
  1. running the trusted `<merge-base>` runner, rulebook, and instructions; or
  2. completing a full manual audit of every changed Rust file against
     `<merge-base>`'s `R001`–`R004`, producing a **manual audit receipt plus an
     explicit candidate `review-checks.ts` command N/A (superseded by
     trusted-base policy)**.

  Scope any candidate-tool validation of proposed `review/**` changes strictly
  to isolated, **credential-free** apparatus checks (`env -u OPENROUTER_API_KEY`:
  `pnpm --dir review` `check`, `lint`, `format:check`, `test`, and
  `sunstack lint --config review/sunstack.lint.json --check`), and report
  trusted-base Rust coverage separately from proposed-policy checks.
- **First introduction:** when no skill or extended rubric exists at
  `<merge-base>`, evaluate the proposed rubric as the subject under
  `<merge-base>`'s [AGENTS.md](AGENTS.md), the existing `REVIEW.md` rulebook,
  and the governing spec or commission.

## How to review a change

1. List changed paths using the commissioned `<merge-base>` and `<target>`
   revision IDs with `--no-renames`:
   `git diff --no-renames --name-only <merge-base>..<target>` (`<merge-base>` is
   the commit named in [Where the rules are read from](#where-the-rules-are-read-from);
   never rely on ambient `HEAD`). `--no-renames` retains both old and new paths
   on cross-crate moves so source-crate lenses and gates are never dropped.
2. Match every changed path to **all matching rows** in the routing table below
   (taking the union when a path matches multiple rows, using the fallback row
   file was edited. Behavioral or guarded product changes always load
   `references/verification-and-hygiene.md` and trigger affected behavioral and
   negative-control proof checks even when no test or driver file was edited.
3. Read the change on `<target>`, and the design it claims to follow. Open cited
   source on `<target>` before claiming a finding.
4. For normal Rust changes (when `REVIEW.md`, `review/**`, and
   `.agents/skills/sunstack-review-checks/**` are unchanged), run the checks
   (see [Running the checks](#running-the-checks)), read each nudge at its line
   with the code around it, and decide whether the rule is broken and why. When
   `<target>` modifies `REVIEW.md`, `review/**`, or
   `.agents/skills/sunstack-review-checks/**` alongside Rust files under
   `crates/`, the **Combined policy + Rust edits** rule above takes precedence
   over [Running the checks](#running-the-checks): **never execute
   candidate-owned `review/**` tooling with reviewer credentials
   (`OPENROUTER_API_KEY`)**; replace the candidate-checkout command gate with
   either the trusted `<merge-base>` runner/rulebook/instructions or a complete
   manual `<merge-base>` `R001`–`R004` audit receipt with explicit candidate
   command `N/A`, scope any candidate `review/**` validation strictly to
   isolated credential-free apparatus checks (`env -u OPENROUTER_API_KEY`), and
   report trusted-base coverage separately from the proposed-policy check.
5. Report each finding with its repository-relative `path:line`, its rule and
   source, the wrong behavior or exposure that results, and its severity
   (`Blocking` or `Non-blocking`). Treat a missing proof gate as a finding, not
   as a pass.

Check output names absolute paths on the machine that ran it. Don't paste it
into a public pull request, issue or thread; quote the repository-relative path
and line instead.

Deep checklists, loaded from `<merge-base>` (`git show <merge-base>:<path>`) by
surface:

- [di-and-pq-cryptography.md](.agents/skills/review-codex-router/references/di-and-pq-cryptography.md)
  covers portable protocols, broker custody, signing and joined session lifecycles.
- [architecture-and-runtime.md](.agents/skills/review-codex-router/references/architecture-and-runtime.md)
  covers time and determinism (`R001`–`R003`, `RuntimeClock`, `jiff` +
  `jiff-tzdb` + UW-21), host thinness (`R004`), module-cycle ratchet and crate
  layer policies, Rust/Clippy/file-size/UUIDv7/HTTP/no-Python/no-stand-in rules,
  workspace `keychain-test-guard` feature unification, debug signing and
  production-Router safety, and `iocraft` TUI layout and input ownership.
- [storage-and-central-parity.md](.agents/skills/review-codex-router/references/storage-and-central-parity.md)
  covers SQLite boolean-only `CHECK` and Rust domain validation on ingress and
  stored-row decode, `.sqlx/**` offline metadata, migrations that keep existing data, Tokio
  vs Cloudflare Worker/DO dual-host parity, bundle/native artifact guards,
  `workerd` conformance, and `wire-export` TypeScript parity without `specta` in
  production graphs.
- [verification-and-hygiene.md](.agents/skills/review-codex-router/references/verification-and-hygiene.md)
  covers the five-tier verification pyramid, Hegel/`proptest` campaign
  reachability vs standalone witnesses, `turmoil` simulation, behavioral and
  negative-control test quality for added or modified high-risk guards (zero
  manual code-mutation loops), Rust test layout and ownership, `review/` and
  `verify-codex-router` upkeep, and three-surface public/privacy hygiene.

## Routing: changed path → lenses → proof gates

All Rust changes under `crates/` also require `cargo fmt --all -- --check`,
`node verification/tooling/check-rust-file-size.ts`,
`cargo clippy --workspace --all-targets -- -D warnings` (or the affected
targeted clippy/test lanes plus CI confirmation), and automated review checks
(`node review/src/review-checks.ts`, or — when `<target>` also modifies
`REVIEW.md`, `review/**`, or `.agents/skills/sunstack-review-checks/**` — the
trusted `<merge-base>` runner receipt or a complete manual `<merge-base>`
`R001`–`R004` audit receipt with explicit candidate command `N/A`). Behavioral
or guarded product changes always load `references/verification-and-hygiene.md`
and trigger affected behavioral and negative-control proof checks even when no
test or driver file was edited.

For `collaboration-central-cloudflare`'s **transitive production dependency
closure** (discovered via
`cargo tree --locked --offline --target wasm32-unknown-unknown -p collaboration-central-cloudflare -e normal,build`
with `--no-default-features` and `--no-default-features --features link`,
covering shared crates such as `agent-automation`, `fleet-*`,
`collaboration-central-core`, and `sqlx-durable-object*`):

- **Reference loading:** any edit inside a closure crate loads
  `references/storage-and-central-parity.md` so the reviewer classifies the
  changed files and feature edges.
- **Affected production-input artifact trigger:** trigger the production Worker
  build and artifact checks (`worker-release` on `build` and `build-link`,
  `check-central-worker-bundle.ts production`,
  `check-central-native-artifacts.ts <temp-dir>`) **only when a changed file or
  feature edge is actually consumed by those production builds or artifact
  guards** (e.g., production `src/**`, `build.rs`, embedded migrations/assets,
  `Cargo.toml` normal/build dependencies or enabled production features,
  `Cargo.lock`, Worker configs, or the production guard scripts themselves) —
  regardless of which routing table row matched the path, and independent of
  whether a behavioral parity claim changed.
- **Explicit non-trigger:** an isolated test-only, integration-test-only,
  fixture-only, or doc-only change inside a closure crate — such as
  `crates/agent-automation/tests/integration/timing_daylight_saving.rs` (a
  separate integration test target not compiled into the
  `--no-default-features` / `--features link` Worker bundles or native
  production binary) — does **not** trigger production Worker bundle or native
  artifact receipts; it requires only its affected crate/test proof.

| Changed path | Review lenses | Proof gate the author must report |
| --- | --- | --- |
| All SQL, migration, store and inventory paths in the [sqlite-query-cost row](VERIFICATION.md#changed-paths-and-mandatory-verification) | [SQLite query-cost goalpost](.agents/skills/review-codex-router/references/storage-and-central-parity.md#sqlite-query-cost-goalpost-blocking). Inspect the caller for scans and N+1 queries. | Require the 🔬 Verifier's plans and 100 versus 5,000 row measurements for each affected path. |
| `crates/collaboration-central-core/**`, `crates/collaboration-central-tokio/**`, `crates/collaboration-central-cloudflare/**`, `crates/collaboration-central-conformance/**`, `crates/sqlx-durable-object-core/**`, `crates/sqlx-durable-object/**` | Tokio vs Cloudflare Worker/DO dual-host parity; shared async core native + `wasm32-unknown-unknown`; `worker-release` profile; `check-central-worker-bundle.ts` (`production` on `build` and `build-link`); `check-central-native-artifacts.ts <temp-dir>`; `wire-export` TS parity with `specta` out of production graphs; `R001`–`R003` | Affected package tests + `collaboration-central-conformance`; **production build & artifact gates** (`wasm32-unknown-unknown` check/clippy, `worker-release` on both `build` and `build-link`, `check-central-worker-bundle.ts production`, `check-central-native-artifacts.ts <temp-dir>`) apply whenever a changed file or feature edge is consumed by those production builds or artifact guards (production `src/**`, `build.rs`, embedded migrations/assets, `Cargo.toml` normal/build deps or enabled production features, `Cargo.lock`, Worker configs, or production guard scripts), independent of whether a behavioral parity claim changed (isolated test-only/doc-only edits do not trigger production bundle receipts); **dual-host behavioral parity** (`collaboration-central-conformance` on both Tokio and `workerd`, `Build Central Worker WASM bundles` + `Central Worker workerd (1-6/6)` with zero `LEAK`) applies whenever a change alters shared Central behavior or a dual-host behavioral contract on **either** host — including a Tokio-only production change (such as `crates/collaboration-central-tokio/src/workspace_alarm_owner.rs`) that can alter externally visible timing or delivery semantics across hosts; pure Tokio test-fixture edits (such as `crates/collaboration-central-tokio/src/test_support.rs`, changing no shared Central behavior contract) require Tokio/conformance proof without an unrelated Worker bundle/`workerd` run; `prepare-sqlx.ts --check` when SQLx queries change; `Keep Specta out of production dependency graphs` when `wire-export` changes |
| `crates/fleet-*/**`, `crates/central-storage/**`, `crates/central-engine-model/**`, `crates/workspace-ids/**`, `crates/workspace-model/**`, `crates/workspace-rules/**`, `crates/workspace-capability-ticket/**`, `crates/message-board/**` | Check [DTO portability, signatures and rollout](.agents/skills/review-codex-router/references/di-and-pq-cryptography.md) (D175, D130). Pure domain state machines & Hegel PBT reachability; SQLite boolean-only `CHECK` + ingress/decode validation; migrations that keep existing data (`crates/fleet-storage-schema/migrations/`); `.sqlx/**` metadata; UUIDv7 PKs + `created_at`/`updated_at`; `crate_layer_policy.rs`; `wasm32-unknown-unknown` for shared core crates; production Worker closure hygiene for crates included by `collaboration-central-cloudflare`; `wire-export` TS parity where enabled | Affected crate unit/PBT (`hegel`/`proptest`) and integration tests; `node verification/tooling/prepare-sqlx.ts --check` when SQL/migrations change; native + `wasm32-unknown-unknown` check/clippy for `fleet-runtime-ports`, `fleet-contracts`, `fleet-runtime`, `fleet-storage-schema`, `fleet-workspace-access`, `fleet-engine`; **production Worker artifact gates** (`worker-release` on `build` and `build-link`, `check-central-worker-bundle.ts production`, `check-central-native-artifacts.ts <temp-dir>`) whenever a changed file or feature edge in a closure crate is consumed by those production builds (e.g., `crates/fleet-engine/Cargo.toml` normal/build edges or production `src/**` — isolated test-only/doc-only edits do not trigger production bundle receipts), since wasm compiles and test-feature `workerd` bundles do not prove production bundles stay clean; doc-tests for `fleet-actor-identity`, `fleet-mail` (`AdmittedReceipt`), `fleet-signin`, `fleet-runtime-ports` (deterministic-nonce seal must not compile without `test-support`) |
| `crates/central-link-*/**`, `crates/central-person-link/**`, `crates/central-person-link-client/**`, `crates/central-tool-port/**`, `crates/approval-request-protocol/**`, `crates/state-machine-core/**`, `crates/switchboard-*/**` | Check [protocol purity and peer rollout](.agents/skills/review-codex-router/references/di-and-pq-cryptography.md) for D175, D130, `mac_call_capabilities.rs` and operator `deny_unknown_fields`. Link/approval/coordination contracts & state machines; `crate_layer_policy.rs` & policy modules in `workspace-architecture-check`; `wire-export` TS parity (`approval-request-protocol`, `central-link-protocol`); SQLite/SQLx rules for `switchboard-credentials-store`, `switchboard-machine-core-store`, `switchboard-machine-enrollment-store`, `switchboard-session-store`, `switchboard-session-log` (`crates/switchboard-session-log/**`, runtime `sqlx::query` with its own migrations; not a `prepare-sqlx.ts` target); `turmoil` sim for `switchboard-approval-holder` and `switchboard-central-link-test`; existing data kept/no stand-ins; `R001`–`R003` | Affected crate unit/Hegel/Turmoil/integration suites; `prepare-sqlx.ts --check` for SQLite store changes; `wire-export` TS tests + `Keep Specta out of production dependency graphs` when protocol wire types change; direct behavioral positive and negative-control tests asserting real failure paths for high-risk approval/custody/lease guards (do not run manual code-mutation/recompile loops) |
| `crates/switchboard-router-broker/**`, `crates/switchboard-local-peer-auth/**` | Inject macOS and Linux peer authentication and credential minting. Reject absent release keys and new Ed25519/SHA-256 manifest signing (D130). Apply R001–R003 | Affected broker and peer-auth tests including release refusals, `workspace-architecture-check` and peer compatibility evidence |
| `crates/router-clock/**`, `crates/agent-automation/**` | Single injected `RuntimeClock` (`R001`–`R003`); `jiff = "=1.0.1"` + single embedded `jiff-tzdb = "=1.0.0"` + UW-21 `croner_seam.rs` (`jiff-croner` confined strictly to that private module); zero host zoneinfo reads; production Worker closure classification when touching `agent-automation` | Affected crate unit/DST/seam tests (`croner_seam_test.rs`, `timing_daylight_saving.rs`), `mail::timing_contract::daylight_saving` parity when timing rules change, and production Worker build/artifact gates (`worker-release` on `build` and `build-link`, `check-central-worker-bundle.ts production`, `check-central-native-artifacts.ts <temp-dir>`) only when a changed file or feature edge in a closure crate is consumed by those production builds (an isolated integration-test edit such as `crates/agent-automation/tests/integration/timing_daylight_saving.rs` requires only its affected crate/test proof, not production Worker bundle receipts) |
| `crates/switchboard-harness-controller/**` | Controller owns request admission and settlement, session owners and their state machines. Check injected Host ports, closed declared and resolved dependencies, reverse provider paths, test-only features and `R001`–`R003`. | Controller unit and scripted integration suites, Host composition and retention, `workspace-architecture-check` including the cycle ratchet, and affected provider journeys |
| `crates/codex-router-host/**` | Host thinness (`R004` — build/wire/inject only; zero session logic, state machines, stored/wire types, or SQL); `crate_layer_policy.rs` layer order; `R001`–`R003` | `node review/src/review-checks.ts` (including `R004` plus manual review of [changed files its selector excludes](#host-crate); or the trusted `<merge-base>` runner / complete manual `<merge-base>` `R001`–`R004` audit receipt with explicit candidate command `N/A` on combined policy/runner + Rust edits); affected `codex-router-host` integration tests; `workspace-architecture-check` |
| `crates/codex-router-cli/**`, `crates/codex-router-secret-store/**` | Workspace `keychain-test-guard` feature-unification hazard (`codex-router-cli/Cargo.toml` has `default = []`, opt-in `keychain-test-support`, and dev-deps enabling `keychain-test-guard`, while `codex-router-quota-reset-test-harness` enables `keychain-test-guard` via default-selected normal feature edges; broad workspace feature selection or `--all-features` compiles out `PlatformKeychainAccess`); `scripts/cargo_debug_signing_runner.sh` (`--sign-only`); `$HOME/.codex-router-debug` vs `$HOME/.codex-router`; production Router non-replacement; `shipping_support_early_warning` (plus separate `keychain-test-guard` check); `crate_layer_policy.rs` | Targeted crate tests (`--features codex-router-cli/keychain-test-support` in tests); `Build codex-router variants and verify install shape` (in `Variants, Native Guard and Cycles`, running on `ubuntu-latest`, where non-macOS `data_key_custody.rs` uses a fail-closed non-macOS adapter regardless — so CI proves default-feature compilation and `--all-features` compilation/single-binary install shape only; preserving real `PlatformKeychainAccess` macOS Keychain custody is the consequence of a correctly scoped macOS `cargo build -p codex-router-cli --bin codex-router` build without unifying `keychain-test-guard`); `shipping_support_early_warning` (`-test-support v[0-9]\|feature "test-support"` on `codex-router-cli` and `agent-collaboration`) plus separate verification that `keychain-test-guard` is absent from default shipping graphs |
| `crates/codex-router-proxy/**`, `crates/codex-router-auth/**`, `crates/codex-router-core/**`, `crates/codex-router-quota/**`, `crates/codex-router-quota-service/**`, `crates/codex-router-selection/**`, `crates/codex-router-state/**` | `hyper`/`tungstenite` pass-through boundary in `codex-router-proxy` (do not replace with axum/reqwest); SQLite/SQLx rules for `codex-router-state` migrations; quota/selection invariants (`proptest`); `crate_layer_policy.rs`; `R001`–`R003` | Affected crate unit/proptest/integration tests; `prepare-sqlx.ts --check` when `codex-router-state` SQL/migrations change; quota-reset stage (`select-quota-stage.ts` / `codex-router-quota-reset-test-harness`) when quota paths change |
| `crates/collaboration-contracts/**`, `crates/collaboration-protocol/**`, `crates/collaboration-mail-protocol/**`, `crates/collaboration-client/**`, `crates/interactive-session-token-file/**`, `crates/collaboration-mcp/**`, `crates/collaboration-runtime/**`, `crates/collaboration-service/**`, `crates/agent-collaboration/**`, `crates/agent-session-inventory/**`, `crates/sqlite-storage-maintenance/**`, `crates/ui-preference-store/**` | `axum`/`reqwest`/`rmcp` boundary; strict layer direction (`collaboration-contracts` → `collaboration-runtime` → `collaboration-service` → `codex-router-host`); local SQLite/SQLx rules (`ui-preference-store`, `sqlite-storage-maintenance`); MCP schema/snapshot parity; `R001`–`R003` | Affected crate unit/Hegel/proptest/integration suites; `prepare-sqlx.ts --check` when `ui-preference-store` SQL/migrations change; `Checks, SQLx and E2E` step `Run deterministic local process journeys` (`agent-collaboration` `e2e` with zero `LEAK`) when CLI/MCP/board E2E flows change |
| `crates/acp-client-runtime/**`, `crates/acp-provider-adapters/**`, `crates/codex-acp-adapter/**`, `crates/codex-native-integration/**`, `crates/claude-code-peer-messaging/**`, `crates/provider-session-machines/**`, `crates/session-event-model/**`, `crates/vendor-protocol/**` | Check provider independence from `switchboard-harness-controller` including test graphs. Harness `tokio-tungstenite` direct boundary; read-only `$HOME/.codex/state_5.sqlite` and `$HOME/.codex/sessions/*.jsonl` (with `$HOME/.codex/codex-router-debug.config.toml` as a separate debug Codex profile); `CODEX_ROUTER_DEBUG_APP_SERVER_SOCKET` debug-only isolation; `turmoil` simulation in `acp-client-runtime`; `crate_layer_policy.rs`; `R001`–`R003` | Affected crate unit/Hegel/Turmoil/integration suites; `pnpm --dir verification run check` / `lint` / `format:check` when `crates/acp-client-runtime/tests/support/behavior-agent*.ts` changes; affected `verify-codex-router` journey when live provider/native behavior changes |
| `crates/agent-collaboration-tui/**`, `crates/agent-router-quota-tui/**`, `crates/agent-session-tui/**`, `prototypes/ux_prototype/**` | `iocraft` layout primitives only (nested `View`, flex, gaps/margins/padding, separate `Text` children, flex-growing spacer — zero manually padded strings or terminal-filling panels); terminal input ownership ([Sessions](crates/agent-session-tui/clippy.toml), [Quota](crates/agent-router-quota-tui/clippy.toml), and [Collaboration](crates/agent-collaboration-tui/clippy.toml) consumer configs disallow `use_terminal_events`, `use_local_terminal_events`, `use_terminal_size`); `R001`–`R003` | Affected TUI tests; `node verification/tooling/check-tui-input-ownership.ts`; `pnpm --dir scripts/verification/tui` checks & compiled TUI journeys (`verify-codex-router`) when presentation changes |
| `crates/workspace-architecture-check/**`, `architecture/**` | Module-cycle ratchet (`architecture/module-cycle-baseline.json` — blessing refuses growth; reductions reviewed alongside code); crate layer & test-support policies (`crate_layers.rs`, `crate_layer_policy.rs`, `test_support_policy.rs`) | `cargo nextest run -p workspace-architecture-check` and `cargo nextest run -p workspace-architecture-check --run-ignored only` (`Variants, Native Guard and Cycles` CI job, `cargo-modules` 0.28.0) |
| `crates/*-test-support/**`, `crates/codex-router-debug-hosts/**`, `crates/codex-router-quota-reset-test-harness/**`, `crates/node-test-fixture/**`, `crates/switchboard-central-link-test/**`, `crates/tailnet-verification-host/**` | Named `*-test-support` crates (`publish = false`) may appear only in `[dev-dependencies]` or inside another crate whose own name ends in `-test-support` (a general debug-apparatus crate such as `codex-router-debug-hosts` does not qualify for a normal or optional dependency on a named `*-test-support` crate). See the [test-feature rules and exception](#core-blocking-invariants). Zero `pub` widened solely for tests; never `#[path]` across crates; `shipping_support_early_warning`; `R001`–`R002`; signed debug-host boundaries | `cargo clippy --locked -p codex-router-debug-hosts --features signin-test-support --all-targets -- -D warnings` (for debug-hosts); `cargo test -p codex-router-tailnet-verification-host` & clippy (for tailnet host); `shipping_support_early_warning` (plus separate `keychain-test-guard` check when touching CLI/keychain edges); affected integration/e2e/Turmoil suites |
| `.sqlx/**` | Offline SQLx query metadata matches checked SQLite queries and migrations; zero stale entries | `node verification/tooling/prepare-sqlx.ts --check` (`Checks, SQLx and E2E` CI job) |
| `review/**`, `REVIEW.md` | Existing `R001`–`R004` markers, rule statements, and examples intact; proposed policy edits reviewed against trusted base rubric & `<merge-base>` `AGENTS.md`; never run candidate `review/**` tooling with `OPENROUTER_API_KEY`; zero absolute paths or private data | Isolated credential-free (`env -u OPENROUTER_API_KEY`) apparatus checks: `pnpm --dir review install --frozen-lockfile`, `check`, `lint`, `format:check`, `test`, and `sunstack lint --config review/sunstack.lint.json --check` |
| `verification/**`, `scripts/verification/tui/**` | Verification apparatus integrity (`verify-approval-guards.ts`, `approval-guard-witnesses.json`, `check-central-worker-bundle.ts`, `check-central-native-artifacts.ts`); edits to guard scripts listed in `SKILL.md`'s `Keep the criteria current` table also load the reference(s) owning their guard contracts (`check-rust-file-size.ts`, `check-tui-input-ownership.ts` → `architecture-and-runtime.md`; `prepare-sqlx.ts`, `check-central-worker-bundle.ts`, `check-central-native-artifacts.ts` → `storage-and-central-parity.md`); `verify-codex-router` journey table & open/draft surfaces stay truthful; apparatus checks are not product proof | Scope by path: for `verification/**`, run `pnpm --dir verification install --frozen-lockfile`, `check`, `lint`, `format:check`, `test` (plus `test:workerd` for `verification/targets/**`, narrowed affected witness groups for guard-driver/manifest edits, and production Worker/native artifact checks when production guard scripts change); run `pnpm --dir scripts/verification/tui install --frozen-lockfile`, `typecheck`, `lint`, `format:check`, `test` only when `scripts/verification/tui/**` changes |
| `providers/claude-acp/**` | Embedded Claude ACP metadata package parity and deterministic build output | `pnpm --dir providers/claude-acp install --frozen-lockfile`, `check`, `lint`, `format:check`, `test`, `build:check` |
| `.agents/skills/**`, `.claude/skills/**`, `agent-skills/**` | Portable YAML frontmatter; relative `.claude/skills/<name>` symlink (`../../.agents/skills/<name>`) resolving strictly inside repo; open/draft journeys stay listed in `verify-codex-router`; proposed `review-codex-router` and `sunstack-review-checks` edits reviewed against base rubric; redaction | Symlink & YAML frontmatter verification; three-surface redaction + manual review; all cited base paths verified against `<merge-base>` (`origin/main`) and self-references at `<target>` |
| `Cargo.toml`, `Cargo.lock`, `deny.toml`, `clippy.toml`, `rust-toolchain.toml`, `rustfmt.toml`, `.cargo/**`, `.config/**` | Dependency policy (`cargo deny check`, `cargo audit`); workspace lints (`unsafe_code = "forbid"`); `jiff`/`jiff-croner`/`jiff-tzdb` seam; `worker-release` profile; `specta` & `-test-support` excluded from shipping/production graphs; user-facing semantic version bump + `Cargo.lock` rule (unless explicitly held by owner/slice direction); no unapproved upstream forks | `cargo deny check`, `cargo audit`, `shipping_support_early_warning`, `Keep Specta out of production dependency graphs`, and affected workspace build/check gates |
| `RELEASE.md` | Check consistency with [CENTRAL-SEC-01](#central-sec-01-blocking-manual-rule) and [CLI-AUTH-01](#cli-auth-01-blocking-manual-rule) using [storage-and-central-parity.md](.agents/skills/review-codex-router/references/storage-and-central-parity.md) and [verification-and-hygiene.md](.agents/skills/review-codex-router/references/verification-and-hygiene.md) | Verify the release gates and cross-references against both rules, then perform three-surface redaction and manual review. Collect live cutover evidence at release review. |
| `.github/**`, `scripts/**`, `protocol-schemas/**`, `docs/**` | CI/release workflow parity; debug signing runner fail-closed behavior (`scripts/cargo_debug_signing_runner.sh`); no Python written in repo; upstream workaround records (`docs/upstream-workarounds/`); spec/contract alignment & redaction | Scope by touched surface: `bash scripts/tests/test_cargo_debug_signing_runner.sh` when the debug signing runner changes, `bash scripts/tests/test_main_cache_pruning.sh` when cache pruning changes, affected `verification/tooling/*.test.ts` when matching tooling/workflows change (a `docs/specs/**`-only edit does not trigger shell signing or cache-pruning tests), plus three-surface redaction + manual review |
| Any other changed path (fallback, e.g., `README.md`, `RELEASE_NOTES.md`, `.gitignore`, `assets/**`, `tests/**`) | Universal hygiene (no Python written in repo, no stand-ins/carry-over, zero secrets/private identifiers/local paths across diff, commits, and PR body); inspect affected gates and load the next relevant lens — never leave a changed path silently unchecked | Affected checks/tests for the touched surface plus three-surface redaction + manual review |

`.github/workflows/ci.yml` plans each changed path's obligations in `Select CI plan` (Cargo reverse dependents; `verification/**` files to the Rust crates that launch or import them and to the CI guards that run them; Worker bundle reachability; native Central host parity; anything unattributable runs in full), runs Wave 1 (`Checks, SQLx and E2E`, `Variants, Native Guard and Cycles`, `Build workspace tests`, and `Build Central Worker WASM bundles`), fans out Wave 2 (`Test Rust workspace (k/N)` over the non-empty slices `Build workspace tests` lists, `N` from `1` to `6` for full runs (`1` to `4` for scoped runs) and no shard when every selected package is compile-only, and `Central Worker workerd (1-6/6)`), and finishes in `CI Gate` (`Prune superseded main caches` runs on `main` pushes). Check that any local proof report matches the affected CI jobs and names any job or prerequisite that did not run locally.

## Core blocking invariants

Apply the reference checklists at `<merge-base>` to the affected paths.

- **Portability (D175).** Shared data and state machines must remain usable
  on iOS, Linux, macOS and Workers. Inject custody, TLS, IPC, peer auth,
  launch, clocks, environment, filesystem, signals and entropy at host roots.
  Reject dependencies from portable protocols to automation or boards.
  See [AGENTS.md § Dependency injection and cross-platform portability](AGENTS.md#dependency-injection-and-cross-platform-portability-d175).
- **Cryptography (D130, D169).** Require ML-DSA-65 (32-byte FIPS 204 seeds,
  explicit `alg` and `kid`), hybrid TLS 1.3 `X25519MLKEM768`, AES-256-GCM
  and SHA-512, HKDF-SHA512 and HMAC-SHA512 for controlled surfaces. Reject
  new Ed25519, ECDSA, RSA, SHA-256 signing or integrity digests and `ring`.
  Require the exact OS, external protocol or tracked pre-PQ2 exception
  in [AGENTS.md § Post-quantum cryptography](AGENTS.md#post-quantum-cryptography-d130).
  Keep existing XChaCha20-Poly1305 stores. For native outbound TLS (R11),
  require rustls (`aws-lc-rs`, `prefer-post-quantum`) to negotiate
  `X25519MLKEM768` when offered and preserve classical-only peer
  compatibility (`X25519`, `secp256r1`). Check the negotiated group and
  fresh-client P-256 HelloRetryRequest per the [TLS checklist](.agents/skills/review-codex-router/references/di-and-pq-cryptography.md#3-signing-tickets-and-tls-d130).
  This changes neither signing policy nor gateway daemon pins.
- **Enforcement and rollout.** Enforce explicit policy even if a port is
  unavailable. For wire changes, show mixed-version evidence and document
  Central-before-Homebrew ordering. Exercise existing behavior tests on the
  replacement and update CLI guidance and skills with the command surface.
  See [AGENTS.md § Dependency injection (D175)](AGENTS.md#dependency-injection-and-cross-platform-portability-d175),
  [Where This Repository Is Going](AGENTS.md#where-this-repository-is-going)
  and the [rollout checks](.agents/skills/review-codex-router/references/di-and-pq-cryptography.md#4-joined-lifecycle-and-rollout).

- **Time & determinism (`R001`–`R003`).** Time comes from one injected
  `RuntimeClock` (`crates/router-clock`). Tests never wait on real time;
  production state machines never read the system clock. Timezone rules come
  solely from embedded `jiff-tzdb = "=1.0.0"` via `jiff = "=1.0.1"`, with
  `jiff-croner = "=0.2.37"` confined strictly to private
  `crates/agent-automation/src/timing_calculation/croner_seam.rs` (UW-21).
- **Host thinness (`R004`) & architecture ratchet.** `codex-router-host` only
  builds and wires components. Module cycles (`architecture/module-cycle-baseline.json`)
  never grow (blessing refuses growth). Crate layer edges (`crate_layer_policy.rs`)
  stay downward. Named `*-test-support` crates (`publish = false`) may appear
  only in `[dev-dependencies]` or inside another crate whose own name ends in
  `-test-support` (`AGENTS.md`, `test_support_policy.rs` — a general
  debug-apparatus crate such as `codex-router-debug-hosts` does not qualify for
  a normal or optional dependency on a named `*-test-support` crate). Opt-in
  test features (such as `runtime-test-support`, `signin-test-support`,
  `test-support`) may be selected on ordinary dependencies inside an isolated
  debug-apparatus graph (e.g., `codex-router-debug-hosts`), while
  **shipping/production dependency graphs** (`codex-router-cli`,
  `agent-collaboration`, production Central binaries/Worker bundles) forbid both
  `-test-support` crates and `test-support` features. CI's
  `shipping_support_early_warning` checks `codex-router-cli` and
  `agent-collaboration` for `-test-support v[0-9]|feature "test-support"`, so it
  does not independently clear `keychain-test-guard` enabled on its own. Rust
  files stay at or under 1000 physical lines (`check-rust-file-size.ts`),
  `unsafe_code = "forbid"`, and no Python source is written in this repository.
- **SQLite, SQLx & dual-host Central parity.** SQL `CHECK` constraints are
  restricted to booleans (`0`/`1`); enums, lengths, ranges, and cross-field
  rules are enforced in Rust on **both** ingress and stored-row decode (explicit
  rejection, never silent coercion). Tables use UUIDv7 PKs + `created_at`/
  `updated_at` unless documented next to the table. `.sqlx/**` passes
  `prepare-sqlx.ts --check`. Tokio and
  Cloudflare Worker/DO runtimes stay behaviorally aligned on shared
  `collaboration-central-core` (`wasm32-unknown-unknown`, `workerd` conformance,
  zero `LEAK`), production bundles strip all test-support/fixture SQL, and
  `specta` never enters production graphs.
- The [SQLite query-cost goalpost](.agents/skills/review-codex-router/references/storage-and-central-parity.md#sqlite-query-cost-goalpost-blocking)
  applies to each matching path in [VERIFICATION.md](VERIFICATION.md).
  Trace the complete call for unbounded reads, deletes, sorts and queries
  repeated per item. Apply [SQLITE-COST-01](#sqlite-cost-01-blocking-manual-rule)
  to the plans, measurements and any claimed exclusion.
- **Build, feature-unification, signing & production safety.**
  `crates/codex-router-cli/Cargo.toml` sets `default = []` with opt-in
  `keychain-test-support` and dev-deps enabling `keychain-test-guard`, while
  `crates/codex-router-quota-reset-test-harness/Cargo.toml` enables
  `keychain-test-guard` via default-selected normal feature edges. Broad
  workspace feature selection (such as workspace-wide builds or `--all-features`
  on `codex-router-cli`) therefore unifies `keychain-test-guard` and compiles out
  `PlatformKeychainAccess`. CI's `Build codex-router variants and verify install shape`
  step (in `Variants, Native Guard and Cycles`) runs on `ubuntu-latest` (where non-macOS `data_key_custody.rs` uses a fail-closed
  non-macOS adapter regardless), proving default-feature compilation and
  `--all-features` compilation/single-binary install shape only; preserving real
  `PlatformKeychainAccess` macOS Keychain custody is the consequence of a
  correctly scoped macOS build (`cargo build -p codex-router-cli --bin codex-router`
  without unifying `keychain-test-guard`). Local debug runs sign via
  `scripts/cargo_debug_signing_runner.sh` (`--sign-only` for child binaries
  launched directly). Never stop, restart, or replace the running production
  Router process; keep `$HOME/.codex/state_5.sqlite` and
  `$HOME/.codex/sessions/*.jsonl` read-only, keep the debug Codex profile
  `$HOME/.codex/codex-router-debug.config.toml` separate from Router state, and
  store debug Router state in `$HOME/.codex-router-debug`.
- **TUI layout & input ownership.** Every terminal UI uses `iocraft` layout
  primitives only (no manually padded strings or terminal-filling child panels)
  and keeps terminal input hooks disallowed in consumer crates
  (`check-tui-input-ownership.ts`).
- **Harness-native auto mode & approval escalation (`D184`).** `--mode auto`
  and tool/shell approvals belong strictly to each harness natively; never
  inject Router-side `PreToolUse` hooks or shell/folder approval classifiers —
  Router auto-allows only its own MCP tools and escalates whatever a harness
  asks straight up the approval tree.
- **Upgrades keep existing data.** Per `AGENTS.md` ("Upgrades And Existing
  Data"): a migration or stricter stored-row read that drops, hides or locks out
  existing rows is Blocking unless the owner approved that exact removal, and so
  is one without a test on a store filled as the last production release leaves
  it. An edited shipped migration is Blocking. So is a display list that one
  missing or unreadable record can fail. An empty-store run alone proves none of
  this.
- **No stand-ins & three-surface hygiene.** Per `AGENTS.md` ("Where This
  Repository Is Going"): zero backward-compatibility shims or old request forms,
  zero readers or migrations for `0.1.125` data, zero stand-ins for decided
  systems (approvals, sessions in central, session secrets). Zero secrets,
  credential URIs, account/database IDs, private machine names, or local user
  paths across added diff lines, commit messages, or proposed PR descriptions.

## What the author's proof report must contain

- For `sqlite-query-cost` paths, include the 🔬 Verifier's
  [query-cost receipt](.agents/skills/verify-codex-router/references/sqlite-query-cost.md#return-the-receipt)
  with raw `EXPLAIN QUERY PLAN` output, scan justifications and work at 100
  and 5,000 rows for the full operation. Document any accepted cost of skipping
  the caller's own writes in both the receipt and PR description.
  The 50,000-row benchmark runs in
  [nightly-perf-do-cost.yml](.github/workflows/nightly-perf-do-cost.yml)
  outside per-PR `ci.yml`.
- The tested commit, exact commands, exit codes, and pass/fail/skip counts
  (plus `node review/src/review-checks.ts` exit code, summary line, and a
  decision for every nudge or unevaluated piece — or, on combined `REVIEW.md`/
  `review/**`/`.agents/skills/sunstack-review-checks/**` + Rust edits, the
  trusted `<merge-base>` runner receipt or a complete manual `<merge-base>`
  `R001`–`R004` audit receipt with explicit candidate command `N/A`, alongside
  isolated `env -u OPENROUTER_API_KEY` apparatus checks).
- Explicit treatment of **all five verification pyramid tiers** declared up
  front in the design before implementation: observed proof at each applicable
  real boundary (including Tier 3 stateful integration PBT over real SQLite +
  Tokio alongside `turmoil`, Tier 4 real built-entry multi-process E2E and
  generated/randomized E2E scenarios in addition to multi-Mac/staging, and
  Tier 5 cold-start execution of any affected living `verify-codex-router`
  journey before closing its shipped scope), a justified N/A with applicability
  rationale, or a named tool/platform/real-entry/generated-E2E/cold-start gap.
- For Hegel (`hegeltest = "=0.52.6"`) and `proptest` campaigns: configured run
  parameters and **campaign-recorded reachability observations** proving
  generated sequences hit the claimed rules and boundaries (standalone witnesses
  never substitute for campaign reachability).
- For **each distinct added or modified high-risk guard (or equivalent failure
  class)**: direct **behavioral positive and negative-control tests** exercising
  the real guarded runtime boundary and asserting the expected refusal or
  invariant (static/stored-literal checks never substitute for behavioral
  assertions). Do **not** clone, manually mutate, recompile, and restore
  production code during verification or review (`sunstack-dev:practices-verification`
  Step 5; `initiative/D192`).
- Explicit receipts for affected CI-equivalent gates (`prepare-sqlx.ts --check`,
  `check-rust-file-size.ts`, `check-tui-input-ownership.ts`,
  `check-central-worker-bundle.ts`, `check-central-native-artifacts.ts <temp-dir>`,
  `workspace-architecture-check`, `workerd` conformance with zero `LEAK`,
  `pnpm --dir review` / `verification` / `providers/claude-acp` /
  `scripts/verification/tui`), naming any unavailable tool or skipped platform
  as an explicit proof gap.

## Not findings (intentional patterns)

Do not report these unless the change breaks their stated condition:

- `jiff-croner` (`jiff = "=0.2.37"`) confined exclusively inside private
  `crates/agent-automation/src/timing_calculation/croner_seam.rs` and fed TZif
  bytes from `jiff-tzdb = "=1.0.0"` (UW-21).
- `jiff-tzdb` 0.1.8 appearing in `Cargo.lock` as an uncompiled weak optional
  dependency of `serde_with` (`cargo tree -i jiff-tzdb@0.1.8 --target all -e all --all-features`
  empty; UW-21).
- `hyper` and `tungstenite` used directly in `codex-router-proxy`, and
  `tokio-tungstenite` used directly in harness connections (Codex
  app-server/native control, ACP providers, Claude Code peer messaging);
  `axum`/`reqwest`/`rmcp` apply to all other servers and HTTP/MCP clients
  (`AGENTS.md`, "Servers And HTTP").
- `#[cfg(any(test, feature = "keychain-test-guard"))]` failing closed with
  `TestKeychainAccessForbidden` in test builds so tests never touch the user's
  real macOS Keychain.
- `allow-expect-in-tests`, `allow-unwrap-in-tests`, `allow-panic-in-tests`, and
  `allow-indexing-slicing-in-tests` enabled in root `clippy.toml` (tests only;
  denied in production).
- Fixed fixture timestamps and `#[tokio::test(start_paused = true)]` advancing
  virtual time without real-time waiting. Note: `R001`–`R003` "Not flagged by
  this check" examples (such as raw `tokio::time::timeout` on a socket or raw
  `tokio::time::sleep`) are **automated-nudge blind spots, not exemptions from
  `AGENTS.md` ("Time")** — new production code and tests still require injected
  `RuntimeClock` and `router_clock::timeout`.
- Holding workspace version unchanged (e.g., `0.1.179`) on a non-user-facing
  docs/skill/internal slice or when an explicit owner/slice hold is cited.

## Worked routing examples

- **`0464cf2e0` (PR #498, `notices/DEL-01` Slice 1, 62 paths).** Touches
  `Cargo.lock` and crates across `agent-collaboration`, `central-tool-port`,
  `codex-router-host`, `collaboration-central-tokio`, `collaboration-client`,
  `collaboration-mcp`, `collaboration-service`,
  `switchboard-central-link-test`, `switchboard-coordination-ports`,
  `switchboard-machine-core-store`, `switchboard-message-custody`,
  `switchboard-message-system`, and `switchboard-workspace-ports`. Routes to all
  four references, including `di-and-pq-cryptography.md` (host custody and
  session lifecycle), `architecture-and-runtime.md` (`R001`–`R004` on
  `codex-router-host` and runtime/MCP layers, crate-layer boundaries),
  `storage-and-central-parity.md` (`switchboard-machine-core-store` SQLite
  handoff + Tokio Central test support, scoped to Tokio/conformance rather than
  unrelated Cloudflare Worker/`workerd` bundles), and
  `verification-and-hygiene.md` (five-tier accounting, O2 fairness/restart
  integration tests, MCP schema snapshots, behavioral negative-control tests on
  handover guards, and three-surface redaction).
- **`17e3897c2` (PR #499, `schedules-and-runs/DEL-02` Slice 1, 18 paths).**
  Touches `Cargo.lock` and `crates/fleet-schedules/{Cargo.toml,src/*,tests/README.md}`
  (pure S4b schedule and run state machines plus new Hegel property tests using
  the existing `hegeltest = "=0.52.6"` dev-dependency already present on
  `0464cf2e0`, while `Cargo.toml`/`Cargo.lock` add Serde and UUID edges). Routes
  to `architecture-and-runtime.md` (`R001`–`R003` injected `EngineTime` / zero
  ambient clock, 1000-line file limit, crate-layer purity),
  `storage-and-central-parity.md` (domain model invariants and
  `fleet-schedules` dependency hygiene), and `verification-and-hygiene.md` (Tier
  1 colocated `*_test.rs` + Tier 2 Hegel campaign reachability in
  `s4b_run_machine_property_test.rs` and `s4b_schedule_machine_property_test.rs`,
  `autotests = false` + `tests/README.md`, behavioral negative-control tests on
  deadline/exclusive-thread guards, and explicit N/A or next-slice deferral for
  Tiers 3–5 since no storage/host wiring changed yet).

## Severity

**Blocking.** The merge waits until fixed or an explicit owner decision is cited.

- A `sqlite-query-cost` path lacks the required receipt, leaves a `SCAN`
  unexplained, scans unrelated or other users' history, sorts an unbounded
  role history or fails the two-size cost check. Only the measured exclusion
  in [SQLITE-COST-01](#sqlite-cost-01-blocking-manual-rule) can qualify.
- Breaks any core invariant above, `R001`–`R004` (confirmed after reading the
  code), `AGENTS.md` ("Where This Repository Is Going", Rust test layout, SQLite
  validation, signing/production safety), or a public wire/MCP/CLI contract.
- Unifies `keychain-test-guard`, `-test-support`, `specta`, or fixture SQL into
  a production binary or Worker bundle, or breaks Tokio/workerd parity.
- Grows module cycles (`module-cycle-baseline.json`), violates crate layers,
  exceeds 1000 physical lines in a Rust file, writes Python source in this
  repository without owner approval, or violates TUI `iocraft`/input-ownership
  gates.
- A claimed test/property cannot fail for the wrong behavior, relies only on
  standalone witnesses for campaign reachability, backs a high-risk guard only
  with static/stored-literal checks, weakens assertions, or drops/falsely closes
  an open `verify-codex-router` surface.
- Leaks any secret, credential URI, private identifier, real machine name, or
  local path in added diff lines, commit messages, or proposed PR description.
- Missing required proof gate, unreported command/exit/count, or unhandled
  `review-checks.ts` nudge/unevaluated piece (or, on combined policy/runner +
  Rust edits, missing trusted `<merge-base>` runner receipt or complete manual
  `<merge-base>` `R001`–`R004` audit receipt with explicit candidate command
  `N/A`).

**Non-blocking.** Record it; it can be fixed later.

- Naming, comment, or readability improvements that leave behavior and contracts
  unchanged.
- Extra test coverage or diagnostic checks beyond what the stated claims and
  governing plan require.
- Documentation drift outside the changed surface (unless it hides a Blocking
  defect).

"I would write it differently" is not a finding. Every finding names its source
anchor and its consequence.

## The rules

### Time

Code takes time from one injected clock, created once and passed down (the
`RuntimeClock` in `router-clock`). New code takes every clock read, sleep and
timeout from that clock, including `router_clock::timeout` for a bounded wait;
that is the Time rule in [AGENTS.md](AGENTS.md#time). These checks flag only the
subset a reviewer most needs to see: tests that need real time to pass, and
production code that makes its own clock or times its own state from the system
clock. An example marked "Not flagged by this check" is outside what the check
looks for; it is not an exception to the Time rule.

#### Test files

Check: `review.time.test_file_waits_on_real_time` (R001).

A test file never needs real time to pass: it drives the injected clock or waits on an event instead. <!-- R001 -->

A test that waits for time to move is slow and flaky, and it hides the same
reach for the system clock in the code it tests.

Bad: a test sleeps until an expiry it is checking arrives.

```rust
#[tokio::test]
async fn invite_expires() {
    let invite = registry.issue_invite(Duration::from_secs(2));
    std::thread::sleep(Duration::from_secs(3));
    assert!(registry.redeem(invite).is_err());
}
```

Not flagged by this check: a deadline that only bounds a wait for an event, and
fires only when the test is already failing.

```rust
#[tokio::test]
async fn delivery_is_announced() {
    let mut events = hub.subscribe();
    hub.deliver(message());
    let event = router_clock::timeout(&*clock, WAIT_LIMIT, events.recv()).await;
    assert!(matches!(event, Ok(Some(Event::Delivered { .. }))));
}
```

Not flagged by this check: the test runs on tokio's paused time, so the sleep
advances a virtual clock and takes no real time.

```rust
#[tokio::test(start_paused = true)]
async fn retry_waits_its_backoff() {
    let task = tokio::spawn(retrying_send(peer.clone()));
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(peer.attempts(), 2);
    task.abort();
}
```

#### Tests inside production files

Check: `review.time.inline_test_waits_on_real_time` (R002).

A test inside a production file never needs real time to pass: it drives the injected clock or waits on an event instead. <!-- R002 -->

The rule is R001's, for a `#[test]` function or `#[cfg(test)]` module that lives
in a production source file.

Bad: an inline test sleeps until a lease runs out.

```rust
#[cfg(test)]
mod tests {
    #[test]
    fn lease_lapses() {
        let lease = Lease::grant(Duration::from_millis(50));
        std::thread::sleep(Duration::from_millis(80));
        assert!(lease.has_lapsed());
    }
}
```

Not flagged by this check: the time is a fixed fixture value. It builds data, and
nothing waits for it to move.

```rust
#[cfg(test)]
mod tests {
    #[test]
    fn old_records_are_listed_as_stale() {
        let reference = Utc.with_ymd_and_hms(2026, 1, 15, 12, 0, 0).unwrap();
        let record = Record::new_seen_at(reference - chrono::Duration::days(40));
        assert!(record.is_stale_against(reference));
    }
}
```

#### Production code

Check: `review.time.production_decides_on_system_clock` (R003).

Production code never makes its own clock source, and never drives the system's own expiry, lifetime or schedule state from the system clock. <!-- R003 -->

A second clock source splits time in two, and state timed by the system clock
cannot be tested without waiting for it.

Bad: a function in production hands out the current time to its callers.

```rust
pub fn current_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}
```

Bad: an expiry is computed from the system clock.

```rust
let cursor = Cursor { expires_at: Instant::now() + CURSOR_LIFETIME, ..cursor };
```

Not flagged by this check: a timeout that only bounds how long to wait on a
socket. New code takes it from the injected clock with `router_clock::timeout`.

```rust
let reply = tokio::time::timeout(REPLY_WAIT, socket.next()).await;
```

Good: a timestamp from the injected clock that records when something happened.

```rust
row.recorded_at = clock.utc_now();
```

### Host crate

Check: `review.crate.file_within_stated_job` (R004).

The `codex-router-host` crate only builds components and injects them: no session logic, state machine, stored or wire type, or SQL lives in it, and a module is added to it only if it constructs or wires something. <!-- R004 -->

The adopting source is
[AGENTS.md, Host Crate Thinness](AGENTS.md#host-crate-thinness).

Logic that settles in the Host cannot be reused or tested on its own, and the
crate grows into a second owner of what other crates own. A Host file may pass
configuration through, map errors, apply defaults while assembling, inject ports
and adapters, and start services. A policy, a stored or wire format, a retry or
supervision loop, a migration, a cache or a state machine belongs in the crate
that owns that job.

The file selector in [source-file.yml](review/evidence/rules/source-file.yml)
excludes `**/*_test.rs`, `**/*_tests.rs`, `**/*_tests/**`, `**/test_support/**`
and `**/lib.rs`. Manually review the files it excludes, including the Host
crate's `lib.rs` and test files.

### Manual rules and watch items (no automated check)

#### Blocking manual rules (Owner-adopted)

##### SQLITE-COST-01 (blocking manual rule)

- **Source.** Owner ruling of 2026-12-22 on SQLite query cost and the nightly
  50,000-row Durable Object benchmark.
- **Trigger.** Any path in the [sqlite-query-cost row](VERIFICATION.md#changed-paths-and-mandatory-verification).
- **Check (Blocking).** The 🔎 Reviewer traces the full call for scans and
  N+1 queries. Compare the 🔬 Verifier's raw `EXPLAIN QUERY PLAN` output
  with measured work at 100 and 5,000 rows. Block missing receipts,
  unexplained scans, work proportional to unrelated or other users' rows,
  and sorts over an entire held-role history. Require
  `work[5000] < 2 * work[100]` for point lookups, unrelated history,
  other authors' matching posts and bounded prunes.

  When a join filters out the caller's own writes, measure a contiguous run
  of K such rows separately. An O(K) cost qualifies only if the extra work
  visits solely those excluded writes, the receipt and PR description give
  the measurements and bound, and the 🦁 Lead or owner explicitly accepts it.
  Block any other budget failure.
- **Basis.** Durable Object SQLite charges for rows read. A local inventory
  lookup that walks every page also delays caller admission.

##### CENTRAL-SEC-01 (blocking manual rule)

- **Source.** Owner Review `47554f68` (2026-12-20, `D-PH-1` and
  `D-PH-4 Option A`) and Owner Decision `D181` (`D-PH-3`, zero-escrow
  dual-slot custody for Central and Sign-in signing-key KEKs).
- **Trigger (repo-local only).** The diff adds, renames or removes a
  `.secret(...)` call in `crates/collaboration-central-cloudflare/src/**`, or
  edits `crates/collaboration-central-cloudflare/cloudflare.config.ts`,
  `crates/collaboration-central-cloudflare/cloudflare-link.config.ts` or
  `RELEASE.md`.
  It also triggers when the diff changes which entry points, handlers or other code paths reach an existing `.secret(...)` read or KEK accessor in `crates/collaboration-central-cloudflare/src/**`, including `kek_ledger_object.rs` and `worker_ticket_custody.rs`.
- **Check (Blocking).**

  **At PR review**

  1. For code or config changes touching `.secret(...)` calls or paths
     reaching them, require the PR description or linked receipt to list
     every newly required or changed secret name per Worker (`central` or
     `central-link`), with zero values. State the operator provisioning
     step before deployment. Under `D181`, keep Central and Sign-in signing-key
     KEKs zero-escrow and write-only. Keep external KEK backup steps out of
     the procedure. Note the downstream obligations
     in [RELEASE.md §1.5](RELEASE.md#15-code-derived-required-secrets-and-release-receipt),
     [§3.4](RELEASE.md#34-live-staging-key-custody-verification) and
     [§3.6](RELEASE.md#36-self-hosted-tokio-and-node-tier-3-parity).
  2. For docs-only `RELEASE.md` edits, check consistency with this rule and
     the release requirements in §1.5, §3.4, §3.6 and
     [§4](RELEASE.md#4-production-cloudflare-cutover-explicit-owner-go-required).
     Live staging and production cutover evidence belongs to release review.
  3. When the diff implements or modifies `D181` dual-slot signing-key KEK
     custody (transitions, writer selection, recovery or restore fencing),
     require a three-lineage security review (`D171`) on that PR, Hegel
     generated-history and Turmoil interruption proof over the seven-state
     `state-machine-core` model, and an explicit record of which of `P0-1`
     through `P0-8` ([RELEASE.md §0.4](RELEASE.md#0-authorization--safety-boundaries))
     the PR closes.

  **At release / cutover evidence**

  1. Derive required names from the pinned source for
     [each Worker](.agents/skills/review-codex-router/references/storage-and-central-parity.md#central-sec-01)
     and target environment. Require
     `derived_required_secrets ⊆ target_worker_secrets` and, on production,
     `staging_only_secrets ∩ prod_worker_secrets = ∅`. Record names only
     in the private `0600` receipt. For `central` and `central-link`, derive
     `staging_only_secrets` separately from `.secret(...)` reads reachable
     only under non-production, test or staging features at the pinned commit
     per [RELEASE.md §1.5](RELEASE.md#15-code-derived-required-secrets-and-release-receipt).
     Record `staging_only_secrets = ∅` explicitly for each Worker with no such names.
  2. For each newly required secret, require operator provisioning before
     deployment and bounded `GET /secrets` readback with backoff and at least
     three attempts available. Under `D181`, keep Central and Sign-in signing-key
     KEKs zero-escrow and write-only. Keep external KEK backup steps out of
     the procedure.
  3. Require steady-state `IssueMachineCapabilityTicket` at every Central
     staging cutover. When key-custody code or `TICKET_KEY_WRAP_KEKS` changes,
     require staging `Stage -> Activate -> IssueMachineCapabilityTicket` with
     the uniform 10-minute `STAGE_INTERVAL_MS` for genesis and rotations.
     While the
     [scripted driver is `draft`](.agents/skills/verify-codex-router/references/central-staging.md#positive-key-custody-round-trip),
     record the gap alongside actual owner-present staging passkey execution,
     or cite an explicit written Owner Waiver under
     [RELEASE.md §3.7](RELEASE.md#37-cutover-unverified-boundary-reconciliation).
     Production cutover of `D181` seven-state dual-slot (`SLOT_A` / `SLOT_B`)
     signing-key KEK custody also requires Hegel generated-history and Turmoil
     interruption proof over the `state-machine-core` model, closure of `P0-1`
     through `P0-8`, live staging dual-slot rotation and disaster-recovery drills
     (both `draft` until implemented and exercised on live staging), and full
     three-lineage security review (`D171`) approval under
     [RELEASE.md §3.4](RELEASE.md#34-live-staging-key-custody-verification).
  4. For every staging cutover whose candidates include shared Central or
     Sign-in code, require live self-hosted Tokio and Node Tier 3 proof
     alongside Cloudflare staging under
     [RELEASE.md §3.6](RELEASE.md#36-self-hosted-tokio-and-node-tier-3-parity).
     While the cross-repo cutover wrapper is `draft`, require a manual
     joined run or an explicit written §3.7 Owner Waiver.

- **Basis.** In the 2026-12-19 production deployment, production lacked
  `TICKET_KEY_WRAP_KEKS` despite equal binding counts (`before == after`),
  and Owner Review `47554f68` promoted this rule to blocking.
- **What does not satisfy it.** Equal binding counts alone cannot prove the
  required names are present. Neither a read-only `list` nor a fail-closed
  `stage` refusal without a passkey proves custody.
- **Retires when** CI requires automated static `.secret(...)` parity in
  `verification/tooling/check-central-worker-bundle.ts` and the deployment
  gate automatically blocks deployment if a required secret is missing.

##### CLI-AUTH-01 (blocking manual rule)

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
  sign-in server proof for the 15-minute passkey/2FA step-up window.
- **What does not satisfy it.** Same-machine Chromium tests that exercise
  only a `127.0.0.1` loopback callback.
- **Retires when** loopback-only user CLI login is retired and CI requires an
  automated non-loopback `/device` end-to-end check.

#### Watch items (non-blocking until adopted)
Report watch-item observations under `Advisory (watch: <ID>)`, separate from `Blocking` and `Non-blocking` findings; advisory watch items never block merge.

*(None currently.)*

## What a nudge means

A nudge is a reason to look, not a verdict. It points at a line and names the
rule that may be broken there; the reviewer reads the code and decides.

- **Finding:** the check thinks the rule is broken here. Confirm or dismiss it,
  with a reason.
- **Uncertain:** the check could not tell. Read the code and decide.
- **Unavailable:** the check could not evaluate that piece; the script lists each
  one with its place. Read it yourself, or run the command-line equivalent below.

Every rule here has severity `warn`: no finding or uncertain result changes the
script's exit code. Exit 1 means the checks could not run or did not finish,
including a run with pieces it could not evaluate.

## Running the checks

From the repository root, after `pnpm --dir review install --frozen-lockfile`,
with the change's head checked out:

```sh
node review/src/review-checks.ts --base origin/main --head HEAD
```

With no arguments it checks the changes between `git merge-base origin/main HEAD`
and `HEAD`. It checks only the Rust files under `crates/` that the change adds,
copies, modifies or renames, and stops if the checked-out commit or any of those
files differs from the requested head. [`review/README.md`](review/README.md)
describes its output and exit codes.

The script runs the checks through `@sunstack/sdk`. Judged checks need a model
key in `OPENROUTER_API_KEY`. Launch the script under your secret manager's run
command so the key reaches the process without being printed or stored in a
file. Without a key, judged checks come back unavailable, and the script prints
the equivalent `sunstack` command for the same files:

```sh
sunstack lint --config review/sunstack.lint.json <the changed files>
```

Judged checks make paid model requests. The cost per pull request is small.

## Adding a rule

A new rule is measured before it is trusted; the shared `skill-rules-authoring`
skill owns that measurement process.
[`review/README.md`](review/README.md#adding-a-rule) lists the files a new rule
touches here and the order to add them in.
