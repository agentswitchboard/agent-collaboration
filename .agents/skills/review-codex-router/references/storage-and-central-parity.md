# Storage, SQLx metadata, Central dual-host parity, and wire contracts

Load this reference from `<merge-base>` when a change touches `collaboration-central-*`, `sqlx-durable-object*`, `fleet-*`, `central-storage`, `central-engine-model`, `workspace-*`, `message-board`, `agent-automation`, `central-link-*`, `central-person-link*`, `approval-request-protocol`, SQLite store crates (`switchboard-credentials-store`, `switchboard-machine-core-store`, `switchboard-machine-enrollment-store`, `switchboard-session-store`, `switchboard-session-log`, `codex-router-state`, `sqlite-storage-maintenance`, `ui-preference-store`), `.sqlx/**`, `Cargo.toml`/`Cargo.lock`, `.github/workflows/ci.yml`, `verification/tooling/prepare-sqlx.ts`, `verification/tooling/check-central-worker-bundle.ts`, `verification/tooling/check-central-native-artifacts.ts`, or any crate, manifest, or feature inside the transitive production dependency closure of `collaboration-central-cloudflare`.

## 1. SQLite schema and Rust domain validation

Check every migration and SQLite read/write path against `AGENTS.md` ("SQLite And Rust Validation" and "Identifiers"):

- **Boolean-only SQL `CHECK` constraints.** Use SQL `CHECK` constraints **only** for boolean storage (`0` or `1`). Encoding enum/tag membership, string lengths, numeric ranges, or variant cross-field rules in SQL `CHECK` constraints is Blocking.
- **Two-sided Rust domain validation.** Enforce enums, lengths, ranges, and cross-field invariants through Rust enums, Serde, and validated domain constructors on **both** incoming requests and stored-row decoding.
  - Decoding an invalid or unrecognized stored value must return an explicit error; silently coercing, defaulting, or clamping a corrupt stored row is Blocking.
- **Relational integrity & keys.** Keep primary keys, foreign keys, `NOT NULL` constraints, and unique indexes in SQLite schemas. Every new table has a UUIDv7 primary key and `created_at` / `updated_at` timestamps unless an explicit reason is written next to the table (a natural UUIDv7 key stays the PK; any other unique key becomes a `UNIQUE` constraint; counters are ordinary columns).
- **Migrations keep existing data.** Per `AGENTS.md` ("Upgrades And Existing Data"), every migration under `crates/*/migrations` (list them on `<target>`; this includes `crates/fleet-storage-schema/migrations/{central,workspace,kek_ledger}` and `crates/switchboard-session-log/migrations`) runs on stores that already hold the owner's data.
  - Dropping a table or column without moving its rows, `ADD COLUMN ... NOT NULL` without a sound default, a `UNIQUE` index that existing rows can violate, a new lookup table left unfilled, and an edited shipped migration are Blocking, unless the owner approved that exact removal of data.
  - Require a test that fills the store as the last production release leaves it, with that release's own migrations, upgrades it, and reads it through the real reader. When a workspace row names a Central row, both stores are filled and upgraded.
  - Require one missing and one unreadable record in the fixture of a display list. The other rows still come back, the bad ones are reported or logged, and strict decoding stays: never coerce a bad value, allow an action or restore a queue from incomplete data.
  - Do not remove existing constraints or rewrite unrelated historical migrations outside the requested scope.
- **Atomicity & foreign keys.** Multi-row state transitions must execute inside a single transaction/atomic boundary so partial writes cannot be observed on crash or retry, with foreign-key enforcement intact.

### SQLite query-cost goalpost (Blocking)

For each match in the [sqlite-query-cost row](../../../../VERIFICATION.md#changed-paths-and-mandatory-verification),
the 🔎 Reviewer checks both the code and the [🔬 Verifier's receipt](../../verify-codex-router/references/sqlite-query-cost.md#return-the-receipt).

1. Trace the full call. A `while read_page()` loop can walk an entire inventory.
   A query per item in a `for` loop can turn one lookup into N+1 queries.
   Inspect `DELETE` without a bounded key selection, unindexed `json_each`
   over stored rows, missing keyset or covering indexes and role histories
   sorted or deduplicated before `LIMIT`.
2. Match each changed statement to its raw `EXPLAIN QUERY PLAN` output on
   the migrated schema. Check the 100 and 5,000 row counts for unrelated
   and matching histories on both first and cursor pages. With page size
   and active target count fixed, require `work[5000] < 2 * work[100]` for
   unrelated history, other authors' matching posts (including held roles),
   point lookups and bounded prunes. Verify any claimed table bound.

Block a missing receipt, an unexplained `SCAN` (including an index walk),
work proportional to unrelated or other users' history, an unbounded
held-role sort or a failed budget. For a joined filter, [SQLITE-COST-01](../../../../REVIEW.md#sqlite-cost-01-blocking-manual-rule)
allows O(K) additional work only for a contiguous run of K excluded writes
by the caller. Check that separate measurements isolate those visits, the
receipt and PR description both disclose the figures and bound, and the
🦁 Lead or owner explicitly accepts it. A nightly result cannot establish
the cost of a different query or caller.

## 2. SQLx offline query metadata

- `.cargo/config.toml` sets `SQLX_OFFLINE = "true"`, so workspace builds compile against committed offline descriptions in `.sqlx/**` rather than a live database.
- See `sqlitePreparationTargets` in [prepare-sqlx.ts](../../../../verification/tooling/prepare-sqlx.ts) for the SQLite preparation targets and their migration inputs.
- `.sqlx/**` must match the prepared SQLite queries and migrations as verified by `node verification/tooling/prepare-sqlx.ts --check` (CI `Checks, SQLx and E2E` step `Check SQLx query metadata against native migrations`); an unchanged `.sqlx/**` diff is valid when a migration or query edit does not alter any checked query's metadata.
- **Evidence boundary:** SQLx checked queries prove SQL syntax and schema compatibility only — they do not prove Rust domain validation, transaction atomicity, or migration behavior on real SQLite/DO stores.

## 3. Tokio vs Cloudflare Worker / Durable Object dual-host parity

Central runs one shared core (`crates/collaboration-central-core` plus `fleet-*` and `central-storage`) across two real hosts: native Tokio + SQLite (`crates/collaboration-central-tokio`, `crates/fleet-store-sqlx`) and Cloudflare Worker + SQLite-backed Durable Objects (`crates/collaboration-central-cloudflare`, `crates/sqlx-durable-object-core`, `crates/sqlx-durable-object`).

Check:

- **Shared core compiles cleanly on native and `wasm32-unknown-unknown`.** CI `Checks, SQLx and E2E` step `Check the shared asynchronous core on native and wasm` runs `cargo check` (native), `cargo check --target wasm32-unknown-unknown`, and `cargo clippy --target wasm32-unknown-unknown --lib -- -D warnings` on `collaboration-central-core`, `fleet-runtime-ports`, `fleet-contracts`, `fleet-runtime`, `fleet-storage-schema`, `fleet-workspace-access`, and `fleet-engine` (native Clippy comes from the separate `Lint Rust workspace` step). No native-only syscall, ambient clock, host zoneinfo read, or `tokio::time` dependency may leak into the wasm-portable core.
- **Worker shell & portable conformance contract.** CI jobs `Build Central Worker WASM bundles` and `Central Worker workerd (1-6/6)` check:
  - `cargo fmt --manifest-path crates/collaboration-central-cloudflare/Cargo.toml -- --check`
  - `cargo clippy --locked --manifest-path crates/collaboration-central-cloudflare/Cargo.toml --target wasm32-unknown-unknown --all-features -- -D warnings`
  - `cargo check --locked -p collaboration-central-conformance --no-default-features --target wasm32-unknown-unknown`
  - Worker bridge lint, format, and strict typecheck on `crates/collaboration-central-cloudflare/tests/support/workerd-bridge.mts` (`pnpm --dir verification exec oxlint --deny-warnings ...`, `oxfmt --check ...`, and `tsc --ignoreConfig --noEmit --strict ...`)
  - Surviving `workerd` process check (`pgrep -x workerd` must match nothing)
- **Behavioral parity & leak-free `workerd` conformance.**
  - Behavioral changes to Central handlers, storage, alarms, wakes, schedules, mail, notices, approvals, or links — on **either** host, including a Tokio-only production change such as `crates/collaboration-central-tokio/src/workspace_alarm_owner.rs` that can alter externally visible timing or delivery semantics across hosts — must keep Tokio (`collaboration-central-tokio`) and Cloudflare (`collaboration-central-cloudflare`) aligned under `collaboration-central-conformance` and `workerd` (`pnpm --dir verification run test:workerd` and `cargo nextest run --locked --profile worker-ci -p collaboration-central-cloudflare --features test-support --test integration`). Pure Tokio test-fixture edits (such as `crates/collaboration-central-tokio/src/test_support.rs`, changing no shared Central behavior contract) require Tokio/conformance proof without an unrelated Worker bundle/`workerd` run.
  - CI's `Select CI plan` enforces the Tokio leg separately from Worker bundle reachability: any changed file of `collaboration-central-tokio` or of its normal/build workspace dependencies runs `Build Central Worker WASM bundles` and `Central Worker workerd (1-6/6)`, except files under a package's `tests/` directory. The planner cannot infer semantics from a path, so it also runs both hosts for a `src/test_support.rs` edit that this rubric would not require; the Worker bundle closure remains the separate trigger for §4's production artifact gates.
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

Apply the blocking rule in
[REVIEW.md#central-sec-01-blocking-manual-rule](../../../../REVIEW.md#central-sec-01-blocking-manual-rule).
Check the release procedure in [RELEASE.md §1.5](../../../../RELEASE.md#15-code-derived-required-secrets-and-release-receipt),
[§3.4](../../../../RELEASE.md#34-live-staging-key-custody-verification),
[§3.6](../../../../RELEASE.md#36-self-hosted-tokio-and-node-tier-3-parity) and
[§4](../../../../RELEASE.md#4-production-cloudflare-cutover-explicit-owner-go-required).

To derive the names, set `target` to the pinned commit and run
`git grep -nF '.secret(' "$target" -- crates/collaboration-central-cloudflare/src/`.
Trace the entry points and Durable Object bindings separately for `central`
(`build`) and `central-link` (`build-link`, feature `link`). Resolve each
constant to its string literal at the same commit. For each Worker, include
in `staging_only_secrets` the names read only under non-production, test or
staging features. If none qualify, record `staging_only_secrets = ∅` in
the private `0600` receipt.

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
