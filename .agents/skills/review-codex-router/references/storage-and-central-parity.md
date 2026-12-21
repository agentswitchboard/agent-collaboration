# Storage, SQLx metadata, Central dual-host parity, and wire contracts

Load this reference from `<merge-base>` when a change touches `collaboration-central-*`, `sqlx-durable-object*`, `fleet-*`, `central-storage`, `central-engine-model`, `workspace-*`, `message-board`, `agent-automation`, `central-link-*`, `central-person-link*`, `approval-request-protocol`, SQLite store crates (`switchboard-credentials-store`, `switchboard-machine-core-store`, `switchboard-machine-enrollment-store`, `switchboard-session-store`, `switchboard-session-log`, `codex-router-state`, `sqlite-storage-maintenance`, `ui-preference-store`), `.sqlx/**`, `Cargo.toml`/`Cargo.lock`, `.github/workflows/ci.yml`, `verification/tooling/prepare-sqlx.ts`, `verification/tooling/check-central-worker-bundle.ts`, `verification/tooling/check-central-native-artifacts.ts`, or any crate, manifest, or feature inside the transitive production dependency closure of `collaboration-central-cloudflare`.

## 1. SQLite schema and Rust domain validation

Check every migration and SQLite read/write path against `AGENTS.md` ("SQLite And Rust Validation" and "Identifiers"):

- **Boolean-only SQL `CHECK` constraints.** Use SQL `CHECK` constraints **only** for boolean storage (`0` or `1`). Encoding enum/tag membership, string lengths, numeric ranges, or variant cross-field rules in SQL `CHECK` constraints is Blocking.
- **Two-sided Rust domain validation.** Enforce enums, lengths, ranges, and cross-field invariants through Rust enums, Serde, and validated domain constructors on **both** incoming requests and stored-row decoding.
  - Decoding an invalid or unrecognized stored value must return an explicit error; silently coercing, defaulting, or clamping a corrupt stored row is Blocking.
- **Relational integrity & keys.** Keep primary keys, foreign keys, `NOT NULL` constraints, and unique indexes in SQLite schemas. Every new table has a UUIDv7 primary key and `created_at` / `updated_at` timestamps unless an explicit reason is written next to the table (a natural UUIDv7 key stays the PK; any other unique key becomes a `UNIQUE` constraint; counters are ordinary columns).
- **Clean-start migrations.** Per `AGENTS.md` ("Where This Repository Is Going"), every migration under `crates/*/migrations` (list them on `<target>`; this includes `crates/fleet-storage-schema/migrations/{central,workspace,fleet_registry}` and `crates/switchboard-session-log/migrations`) only needs to apply cleanly to an empty store.
  - Refuse migrations or readers built to upgrade old pre-cutover state.
  - Do not remove existing constraints or rewrite unrelated historical migrations outside the requested scope.
- **Atomicity & foreign keys.** Multi-row state transitions must execute inside a single transaction/atomic boundary so partial writes cannot be observed on crash or retry, with foreign-key enforcement intact.

## 2. SQLx offline query metadata

- `.cargo/config.toml` sets `SQLX_OFFLINE = "true"`, so workspace builds compile against committed offline descriptions in `.sqlx/**` rather than a live database.
- See `sqlitePreparationTargets` in [prepare-sqlx.ts](../../../../verification/tooling/prepare-sqlx.ts) for the SQLite preparation targets and their migration inputs.
- `.sqlx/**` must match the prepared SQLite queries and migrations as verified by `node verification/tooling/prepare-sqlx.ts --check` (CI `Checks, SQLx and E2E` step `Check SQLx query metadata against native migrations`); an unchanged `.sqlx/**` diff is valid when a migration or query edit does not alter any checked query's metadata.
- **Evidence boundary:** SQLx checked queries prove SQL syntax and schema compatibility only — they do not prove Rust domain validation, transaction atomicity, or migration behavior on real SQLite/DO stores.

## 3. Tokio vs Cloudflare Worker / Durable Object dual-host parity

Central runs one shared core (`crates/collaboration-central-core` plus `fleet-*` and `central-storage`) across two real hosts: native Tokio + SQLite (`crates/collaboration-central-tokio`, `crates/fleet-store-sqlx`) and Cloudflare Worker + SQLite-backed Durable Objects (`crates/collaboration-central-cloudflare`, `crates/sqlx-durable-object-core`, `crates/sqlx-durable-object`).

Check:

- **Shared core compiles cleanly on native and `wasm32-unknown-unknown`.** CI `Checks, SQLx and E2E` step `Check the shared asynchronous core on native and wasm` runs `cargo check` (native), `cargo check --target wasm32-unknown-unknown`, and `cargo clippy --target wasm32-unknown-unknown --lib -- -D warnings` on `collaboration-central-core`, `fleet-runtime-ports`, `fleet-contracts`, `fleet-runtime`, `fleet-storage-schema`, `fleet-workspace-access`, and `fleet-engine` (native Clippy comes from the separate `Lint Rust workspace` step). No native-only syscall, ambient clock, host zoneinfo read, or `tokio::time` dependency may leak into the wasm-portable core.
- **Worker shell & portable conformance contract.** CI jobs `Build Central Worker WASM bundles` and `Central Worker workerd (1-2/2)` check:
  - `cargo fmt --manifest-path crates/collaboration-central-cloudflare/Cargo.toml -- --check`
  - `cargo clippy --locked --manifest-path crates/collaboration-central-cloudflare/Cargo.toml --target wasm32-unknown-unknown --all-features -- -D warnings`
  - `cargo check --locked -p collaboration-central-conformance --no-default-features --target wasm32-unknown-unknown`
  - Worker bridge lint, format, and strict typecheck on `crates/collaboration-central-cloudflare/tests/support/workerd-bridge.mts` (`pnpm --dir verification exec oxlint --deny-warnings ...`, `oxfmt --check ...`, and `tsc --ignoreConfig --noEmit --strict ...`)
  - Surviving `workerd` process check (`pgrep -x workerd` must match nothing)
- **Behavioral parity & leak-free `workerd` conformance.**
  - Behavioral changes to Central handlers, storage, alarms, wakes, schedules, mail, notices, approvals, or links — on **either** host, including a Tokio-only production change such as `crates/collaboration-central-tokio/src/workspace_alarm_owner.rs` that can alter externally visible timing or delivery semantics across hosts — must keep Tokio (`collaboration-central-tokio`) and Cloudflare (`collaboration-central-cloudflare`) aligned under `collaboration-central-conformance` and `workerd` (`pnpm --dir verification run test:workerd` and `cargo nextest run --locked --profile worker-ci -p collaboration-central-cloudflare --features test-support --test integration`). Pure Tokio test-fixture edits (such as `crates/collaboration-central-tokio/src/test_support.rs`, changing no shared Central behavior contract) require Tokio/conformance proof without an unrelated Worker bundle/`workerd` run.
  - CI's `Select CI plan` enforces the Tokio leg separately from Worker bundle reachability: any changed file of `collaboration-central-tokio` or of its normal/build workspace dependencies runs `Build Central Worker WASM bundles` and `Central Worker workerd (1-2/2)`, except files under a package's `tests/` directory. The planner cannot infer semantics from a path, so it also runs both hosts for a `src/test_support.rs` edit that this rubric would not require; the Worker bundle closure remains the separate trigger for §4's production artifact gates.
  - Nextest logs for `workerd` integration runs must contain zero `LEAK` lines (matching CI's `grep -Eq '^[[:space:]]*LEAK[[:space:]]'` guard). Any surviving `workerd` child process or unverified host leg is Blocking if the PR's claim depends on dual-host parity.
  - Note: local `workerd`/Miniflare conformance proves local Worker/DO behavior only — never hosted Cloudflare deployment, natural idle hibernation timing, or production billing (`verify-codex-router` `durable-object-hibernation.md`).

## 4. Production Worker bundle and native artifact guards

- **Artifact-gate trigger (affected production inputs in full production closure).** Discover `collaboration-central-cloudflare`'s transitive production dependency closure via `cargo tree --locked --offline --target wasm32-unknown-unknown -p collaboration-central-cloudflare -e normal,build` with both `--no-default-features` and `--no-default-features --features link` (covering shared crates such as `agent-automation`, `fleet-*`, `collaboration-central-core`, and `sqlx-durable-object*`). Any edit inside a closure crate loads this reference so the reviewer classifies the changed files and feature edges, and triggers production Worker build and artifact gates (`worker-release` on both `build` and `build-link`, `check-central-worker-bundle.ts production`, and `check-central-native-artifacts.ts <temp-dir>`) **only when a changed file or feature edge is actually consumed by those production builds or artifact guards** (e.g., production `src/**`, `build.rs`, embedded migrations/assets, `Cargo.toml` normal/build dependencies or enabled production features, `Cargo.lock`, Worker configs, or the production guard scripts themselves) — regardless of routing row and independent of whether a behavioral parity claim changed. Neither a `wasm32-unknown-unknown` compile nor a test-feature `workerd` bundle proves that the default (`--no-default-features`) and `link` production bundles remain clean. Conversely, an isolated test-only, integration-test-only, fixture-only, or doc-only change inside a closure crate — such as `crates/agent-automation/tests/integration/timing_daylight_saving.rs` (a separate integration test target not compiled into the `--no-default-features` / `--features link` Worker bundles or native production binary) — does **not** trigger production Worker bundle or native artifact receipts; it requires only its affected crate/test proof.
- **`worker-release` profile.** Root `Cargo.toml` must preserve `[profile.worker-release]` with `inherits = "release"`, `lto = true`, `opt-level = "s"`, `codegen-units = 1`, and `crates/collaboration-central-cloudflare/README.md` must keep the `--profile worker-release --no-opt -- --locked --no-default-features` prebuild command.
- **Worker bundle guard (`verification/tooling/check-central-worker-bundle.ts`).** CI builds both production variants (`build` with `--no-default-features` and `build-link` with `--no-default-features --features link`) and runs `node verification/tooling/check-central-worker-bundle.ts production`:
  - `crates/collaboration-central-cloudflare/cloudflare.config.ts` must set `workersDev: false` and `previewUrls: false`, omit private `accountId`, `domains`, or `routes`, and keep placeholder names/vars only (`REPLACE_*` text vars where present).
  - `crates/collaboration-central-cloudflare/wrangler.config.ts` must keep `noBundle: true` so the guarded `worker-build` output uploads byte-identical.
  - Production bundles must contain zero test-support routes (`worker-test-support-markers.ts`), zero fixture SQL (`central-engine-fixture-markers.ts`), zero `_cf_test_directory_updates`, zero temporary `central depth measurement` instrumentation, zero retired credential/override markers (`ADMIN_CREDENTIAL_HASH`, `ACCESS_TEST_JWKS_URL`, `worker-retired-markers.ts`), and zero fault-conformance markers.
- **Native production artifact guard (`verification/tooling/check-central-native-artifacts.ts`).** CI runs `node verification/tooling/check-central-native-artifacts.ts <temp-dir>` (passing an existing temporary directory such as `"$RUNNER_TEMP"` in CI; bare invocation without a directory exits `2`) to verify that declared fixture SQL markers never leak into the native `codex-router-cli` / `codex-router` production binary or workspace archives. Both `check-central-worker-bundle.ts` and `check-central-native-artifacts.ts` scan their declared marker sets on the checked artifacts; any bypass or relaxation of either artifact guard is Blocking.

### CENTRAL-SEC-01

[Blocking manual rule](../../../../REVIEW.md#central-sec-01-blocking-manual-rule)
adopted in Owner Review `47554f68` under `D-PH-1` and `D-PH-4 Option A`.
Owner Decision `D181` (`D-PH-3`) defines zero-escrow dual-slot custody for
Central and Sign-in signing-key KEKs.

**At PR review**

1. For code or config changes touching `.secret(...)` calls or paths
   reaching them, require the PR description or linked receipt to list
   every newly required or changed secret name per Worker (`central` or
   `central-link`), with zero values. State the operator provisioning
   step before deployment. Under `D181`, keep Central and Sign-in signing-key
   KEKs zero-escrow and write-only. Keep external KEK backup steps out of
   the procedure. Note the downstream obligations
   in [RELEASE.md §1.5](../../../../RELEASE.md#15-code-derived-required-secrets-and-release-receipt),
   [§3.4](../../../../RELEASE.md#34-live-staging-key-custody-verification) and
   [§3.6](../../../../RELEASE.md#36-self-hosted-tokio-and-node-tier-3-parity).
2. For docs-only `RELEASE.md` edits, check consistency with this rule and
   the release requirements in §1.5, §3.4, §3.6 and
   [§4](../../../../RELEASE.md#4-production-cloudflare-cutover-explicit-owner-go-required).
   Live staging and production cutover evidence belongs to release review.
3. When the diff implements or modifies `D181` dual-slot signing-key KEK
   custody (transitions, writer selection, recovery or restore fencing),
   require a three-lineage security review (`D171`) on that PR, Hegel
   generated-history and Turmoil interruption proof over the seven-state
   `state-machine-core` model, and an explicit record of which of `P0-1`
   through `P0-8` ([RELEASE.md §0.4](../../../../RELEASE.md#0-authorization--safety-boundaries))
   the PR closes.

**At release / cutover evidence**

1. Derive required names from the pinned source for each Worker and target
   environment. Require
   `derived_required_secrets ⊆ target_worker_secrets` and, on production,
   `staging_only_secrets ∩ prod_worker_secrets = ∅`. Record names only
   in the private `0600` receipt.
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
   [scripted driver is `draft`](../../verify-codex-router/references/central-staging.md#positive-key-custody-round-trip),
   record the gap alongside actual owner-present staging passkey execution,
   or cite an explicit written Owner Waiver under
   [RELEASE.md §3.7](../../../../RELEASE.md#37-cutover-unverified-boundary-reconciliation).
   Production cutover of `D181` seven-state dual-slot (`SLOT_A` / `SLOT_B`)
   signing-key KEK custody also requires Hegel generated-history and Turmoil
   interruption proof over the `state-machine-core` model, closure of `P0-1`
   through `P0-8`, live staging dual-slot rotation and disaster-recovery drills
   (both `draft` until implemented and exercised on live staging), and full
   three-lineage security review (`D171`) approval under
   [RELEASE.md §3.4](../../../../RELEASE.md#34-live-staging-key-custody-verification).
4. For every staging cutover whose candidates include shared Central or
   Sign-in code, require live self-hosted Tokio and Node Tier 3 proof
   alongside Cloudflare staging under
   [RELEASE.md §3.6](../../../../RELEASE.md#36-self-hosted-tokio-and-node-tier-3-parity).
   While the cross-repo cutover wrapper is `draft`, require a manual
   joined run or an explicit written §3.7 Owner Waiver.

To derive the names, set `target` to the pinned commit and run
`git grep -nF '.secret(' "$target" -- crates/collaboration-central-cloudflare/src/`.
Trace the entry points and Durable Object bindings separately for `central`
(`build`) and `central-link` (`build-link`, feature `link`). Resolve each
constant to its string literal at the same commit.

Under `D-PH-4 Option A`, Signing Keys belongs under Security in the
`auth./me` tabs.

## 5. `wire-export` TypeScript contract parity and Specta isolation

- **Generated wire contract parity.** Crates with a `wire-export` feature (`approval-request-protocol`, `central-link-protocol`, `collaboration-central-core`, `fleet-contracts`, `fleet-engine`, `fleet-identity-protocol`, `fleet-runtime-ports`, `fleet-signin`, `message-board`, `workspace-ids`, `workspace-model`) export TypeScript types via `specta` (`=2.0.0-rc.28`) / `specta-serde` / `specta-typescript`.
  - When a PR modifies exported wire types, check that the one CI `Build workspace tests` step `Check affected TypeScript wire contracts and command authority doctests` passed and ran the commands for each affected package (the step runs only the packages in the plan's test selection, or all of them in a full run):
    - Central sign-in: `cargo check --locked --offline -p fleet-contracts --features wire-export`, then `cargo nextest run --locked --offline -p collaboration-central-core --features wire-export --lib --no-tests fail` for each `signin_wire_export_test` case and `signed_claims` test;
    - transitive `wire-export` crates: `cargo check --locked --offline -p <crate> --features wire-export` for each selected `workspace-model`, `fleet-engine` and `fleet-signin`; the leaf crates `workspace-ids`, `message-board` and `fleet-runtime-ports` do not build standalone with `wire-export` and are checked through the exporters that enable it;
    - approval requests: `cargo nextest run ... -p approval-request-protocol --features wire-export --test integration` for `typescript_export::approval_typescript_contains_expected_roots_and_matches_generation`;
    - organization roster, Mac call capabilities, direct-message settlement, Person workspace governance, the unavailable request status and the `/ws/web` Person Link contract: `cargo nextest run ... -p central-link-protocol --features wire-export --lib` for `organization_roster_rpc::typescript_tests::organization_roster_typescript_matches_the_serde_wire`, `mac_call_capabilities::typescript_tests::mac_capabilities_typescript_matches_the_serde_wire`, `link_delivery::message_settlement_typescript_test::message_settlement_typescript_matches_the_serde_wire`, `person_link_rpc::workspace_governance_typescript_tests::workspace_governance_typescript_matches_the_serde_wire`, `request_status::typescript_tests::unavailable_status_typescript_matches_the_serde_wire`, `person_link_rpc::person_link_wire_export_test::central_person_link_types_match_generated_serde_wire`, `person_link_rpc::person_link_wire_export_test::canonical_person_link_fixtures_typecheck_in_typescript` and `person_link_rpc::person_link_wire_export_test::invalid_person_link_fixtures_fail_at_marked_specimens`;
    - session lifecycle: `cargo nextest run ... -p fleet-identity-protocol --features wire-export --test integration` for `session_typescript::session_lifecycle_types_match_generated_typescript`.
  - Also confirm doc-test authority invariants (`fleet-actor-identity`, `fleet-mail` `AdmittedReceipt`, `fleet-signin`, `fleet-runtime-ports` deterministic-nonce seal that must not compile without `test-support`) when session/receipt/approval authority or runtime-port types change.
- **Keep `specta` out of production dependency graphs (CRITICAL).**
  - `wire-export` must remain an opt-in non-default feature. CI `Variants, Native Guard and Cycles` step `Keep Specta out of production dependency graphs` runs `cargo tree --locked --offline --prefix none -e normal,build` against:
    - `--target aarch64-apple-darwin -p codex-router-cli -p agent-collaboration`
    - `-p collaboration-central-tokio --no-default-features`
    - `--target wasm32-unknown-unknown -p collaboration-central-cloudflare --no-default-features`
    - `--target wasm32-unknown-unknown -p collaboration-central-cloudflare --no-default-features --features link`
  - Any `specta` or `specta-*` crate entering any production normal/build dependency graph is Blocking.
