# Storage, SQLx metadata, Central dual-host parity, and wire contracts

Load this reference at the policy revision when a change touches Central (`collaboration-central-*`, `sqlx-durable-object*`), `fleet-*`, `central-storage`, `central-engine-model`, `workspace-*`, `message-board`, `agent-automation`, `central-link-*`, `central-person-link*`, `approval-request-protocol`, SQLite store crates (`switchboard-*-store`, `switchboard-session-log`, `codex-router-state`, `sqlite-storage-maintenance`, `ui-preference-store`), migrations, `.sqlx/**`, or any crate inside `collaboration-central-cloudflare`'s production dependency closure.

## 1. SQLite schema, validation, and migrations (`AGENTS.md`)

- **Boolean-only SQL `CHECK` constraints.** Use SQL `CHECK` only for booleans (`0`/`1`). Enforce enums, lengths, ranges, and cross-field rules in Rust on both ingress and stored-row decode; reject invalid stored rows explicitly (never silently coerce).
- **Keys & atomicity.** Every new table has a UUIDv7 PK and `created_at` / `updated_at` unless documented next to the table. Multi-row state transitions execute atomically with foreign keys intact.
- **Upgrades keep existing data.** Never drop tables/columns without moving data, add `NOT NULL` columns without sound defaults, add `UNIQUE` indexes existing rows can violate, or edit shipped migrations (`crates/*/migrations/**`). Require a filled-store upgrade test using the last production release's migrations and the real reader (filling both stores when rows reference each other). Display lists must tolerate one missing or unreadable record without hiding good ones, while keeping strict decoding for actions/state.
- **SQLx offline metadata.** Required `CI Gate` runs `prepare-sqlx.ts --check` against `.sqlx/**`. SQLx proves SQL/schema compatibility only, never domain validation or atomicity.

### SQLite query-cost goalpost (Blocking)

For PR-changed SQL statements matching the [sqlite-query-cost row](../../../../VERIFICATION.md#changed-paths-and-mandatory-verification) (per `D208`; untouched pre-existing queries stay out unless regressed), check the code and the Verifier's receipt against [sqlite-query-cost.md](../../verify-codex-router/references/sqlite-query-cost.md):

1. Trace the full call for page-walking loops, N+1 queries, unbounded `DELETE`, unindexed `json_each`, missing keyset/covering indexes, or full-history sorts before `LIMIT`.
2. Match each changed statement to its raw `EXPLAIN QUERY PLAN` output and 100 vs 5,000 row measurements per [sqlite-query-cost.md](../../verify-codex-router/references/sqlite-query-cost.md). Block missing receipts, unexplained scans, or work proportional to unrelated or other users' rows. For a joined filter excluding a contiguous run of `K` caller writes, allow `O(K)` only when isolated in measurements, disclosed in receipt and PR description, and accepted by the Lead or owner.

## 2. Tokio vs Cloudflare Worker / Durable Object dual-host parity

Central runs one shared core across native Tokio + SQLite (`collaboration-central-tokio`) and Cloudflare Worker + Durable Objects (`collaboration-central-cloudflare`).

- **Portable core & Worker artifacts.** Required `CI Gate` checks native + `wasm32-unknown-unknown` builds/Clippy on shared core crates, `worker-release` production bundles (`build` and `build-link`), `check-central-worker-bundle.ts production`, `check-central-native-artifacts.ts`, `workerd` bridge lint/typecheck, and zero `LEAK` / surviving `workerd` processes.
- **Behavioral parity.** Behavioral Central changes on **either** host (including Tokio-only changes that alter externally visible timing or delivery) must keep Tokio and `workerd` aligned under `collaboration-central-conformance`. Keep `cloudflare.config.ts` placeholder-only (`workersDev: false`, `previewUrls: false`, no private IDs/routes) and `wrangler.config.ts` `noBundle: true`.
- **Evidence boundary.** Local `workerd` proves local Worker/DO behavior only — never hosted Cloudflare deployment, real idle hibernation, or billing.

### CENTRAL-SEC-01

Apply [REVIEW.md#central-sec-01-blocking-manual-rule](../../../../REVIEW.md#central-sec-01-blocking-manual-rule) at PR review; all staging/production cutover secret derivation, provisioning readback, and custody drills live in [RELEASE.md §1.5](../../../../RELEASE.md#15-code-derived-required-secrets-and-release-receipt), [§3.4](../../../../RELEASE.md#34-live-staging-key-custody-verification), [§3.6](../../../../RELEASE.md#36-self-hosted-tokio-and-node-tier-3-parity), and [§4](../../../../RELEASE.md#4-production-cloudflare-cutover-standing-promotion-after-staging-pass-01).

To audit `.secret(` reads at a pinned commit, run `git grep -nF '.secret(' "$target" -- crates/collaboration-central-cloudflare/src/` and trace both `central` (`build`) and `central-link` (`build-link`, feature `link`).

## 3. `wire-export` TypeScript parity and Specta isolation

- When exported wire types change (`wire-export` crates), verify `CI Gate` ran the affected TypeScript wire-export tests and authority doctests (`fleet-actor-identity`, `fleet-mail`, `fleet-signin`, `fleet-runtime-ports`).
- `wire-export` must stay non-default; required `CI Gate` (`Keep Specta out of production dependency graphs`) guards against `specta` entering shipping or production Worker builds.
