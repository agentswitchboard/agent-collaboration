# Cross-Repo Release & Deployment SOP (`RELEASE.md`)

Switchboard ships as one coupled cross-repository system across:

- **`agentswitchboard/agent-collaboration`** — Rust Central Workers (`switchboard-central`, `switchboard-central-link`), wire-export contracts (`crates/central-link-protocol/contracts/`, `crates/approval-request-protocol/contracts/`), and signed macOS CLI/Host binaries (`codex-router`, `agent-collaboration`, `agent-sessions`) published via Homebrew (`ShravanSunder/homebrew-taps`).
- **`agentswitchboard/switchboard`** — Sign-in & Web UI Cloudflare Worker (`switchboard-auth`), strict Zod person-link decoders (`packages/sign-in-core/src/person-link/`), and producer-aligned fixtures (`packages/sign-in-core/contract-fixtures/`).
- **`getagentstudio/agentswitchboard-tui`** — Local Gateway and terminal UI (`agstui`) consuming local Router/Central surfaces.

**Every staging cutover, production Cloudflare deploy, GitHub release tag, and Homebrew publication MUST follow this document.** Skipping a gate, testing only an empty org, or deploying a producer ahead of a strict consumer causes live production outages.

---

## 0. Authorization & Safety Boundaries

1. **Explicit owner grant per target and action:**
   - A PR merge grant **never** authorizes staging deploy, production deploy, GitHub tag push, Homebrew release, or local Router restart.
   - A staging deploy grant **never** authorizes production deploy.
   - A Cloudflare production deploy grant **never** authorizes a GitHub release tag, Homebrew tap push, or local production `codex-router` restart.
   - Never stop, restart, or replace a running production Mac `codex-router` process unless the owner explicitly says: `"replace the production Codex router process"`.
2. **Account isolation guard:** Before every Cloudflare API read or Wrangler command, verify the active token resolves to **exactly one** expected account (`accounts.length === 1 && accounts[0].name === "<expected-account>"` — staging vs production). Abort immediately on mismatch.
3. **Secrets & private ops hygiene:** Real account IDs, Cloudflare tokens, private Wrangler configs, D1 IDs, and deployment receipts live strictly outside Git in owner-private `0700`/`0600` ops directories. Never commit credentials, vault paths, or personal runtime logs.

---

## 1. Cross-Repo Compatibility & Expand-Before-Contract Gate (Mandatory Before Staging)

> **Clean-start boundary (`AGENTS.md` — `Where This Repository Is Going`):** Until the owner declares the initial production change-over, the clean-start policy governs — do **not** write migrations of legacy `0.1.125` stored state, backward-compatibility shims, or old-store upgrade proofs. The expand-before-contract, mixed-version wire-parity, and live-data backfill checks below apply to ongoing releases **after** the owner-authorized initial change-over (and to staging cutovers of the new system).

Because `switchboard` decodes Central person-link replies with `z.strictObject` (unknown fields are treated as `protocol-violation`), **producer and consumer releases must be compatibility-checked together** before touching staging or production:

1. **Exact Commit Pair Pinning:** Record the exact `origin/main` commit SHAs to be released together:
   - `agent-collaboration`: `<last-prod-sha>..<candidate-sha>`
   - `switchboard`: `<last-prod-sha>..<candidate-sha>`
2. **Wire-Parity Diff Audit:**
   - Diff every change in `agent-collaboration` under `crates/central-link-protocol/`, `crates/approval-request-protocol/`, and their exported `contracts/*.ts` & reply vector JSONs across `<last-prod-sha>..<candidate-sha>`.
   - Verify every added, renamed, or tightened field is matched in `switchboard/packages/sign-in-core/src/person-link/` and `packages/sign-in-core/contract-fixtures/`.
   - **Rule:** Never deploy a Central commit that emits a new field or changes a wire shape until the matching `switchboard-auth` consumer update is merged and deployed first.
3. **Expand-Before-Contract Rule:**
   - Prefer additive/compatible wire transitions when mixed versions can overlap during rollout.
   - Deploy **consumer (`switchboard-auth`) FIRST**, then **Central storage (`switchboard-central`) SECOND**, then **Central private link (`switchboard-central-link`) THIRD**.
4. **Schema, Migration & Runtime-Flag Audit:**
   - Check D1 migrations (`packages/sign-in-core/drizzle/`), Central DO SQLite migrations (`0001..N`), new Durable Object classes (additive `new_sqlite_classes` migrations only; never drop/rename live DO classes), and required Wrangler `compatibility_date` / `compatibility_flags` (e.g., `webcrypto_modern_algorithms`).
   - Check new fail-closed authorization or standing rules against **existing production data** (for example, pre-existing workspaces or enrollments that predate a new membership table) and document any required operator action or backfill before deploying. This applies only to data the new system created after the owner-authorized initial change-over; legacy `0.1.125` stored state is left behind and is never migrated or backfilled.

---

## 2. Build & Guard Production Candidate Bundles (From Clean Isolated Worktrees)

Build from clean isolated worktrees pinned to the exact verified `origin/main` SHAs (`HEAD == origin/main`, zero dirty tracked files). Record exact SHA-256 digests so production deploys the **exact bytes proven in staging**:

1. **Sign-in (`switchboard`):**
   - Run `pnpm install --frozen-lockfile` and `pnpm --filter @agent-collaboration/sign-in-host-cloudflare... build`.
   - Run Wrangler `--dry-run` against the target private config and verify zero leaked secrets, expected D1 migration count, and `SIGN_IN_CONFIGURATION` schema validity (`workers_dev: false`, `preview_urls: false`, and Turnstile enabled for production; zero staging flags/secrets in production).
   - Record SHA-256 of `packages/sign-in-host-cloudflare/dist/index.js` and the Wrangler dry-run bundle.
2. **Central Workers (`agent-collaboration`):**
   - Build Central storage without test features:
     ```sh
     env -u CC -u CXX CARGO_INCREMENTAL=0 worker-build crates/collaboration-central-cloudflare --profile worker-release --no-opt -- --locked --no-default-features
     node verification/tooling/check-central-worker-bundle.ts production
     ```
   - Build Central private link (`--features link`) into its separate `build-link` output directory and guard that directory explicitly (`0` forbidden test/debug symbols; without `--bundle-directory` the check re-scans `build/`):
     ```sh
     env -u CC -u CXX CARGO_INCREMENTAL=0 worker-build crates/collaboration-central-cloudflare --profile worker-release --no-opt --out-dir build-link -- --locked --no-default-features --features link
     node verification/tooling/check-central-worker-bundle.ts production --bundle-directory crates/collaboration-central-cloudflare/build-link
     ```
   - Verify Wrangler `--dry-run` output is byte-equal to the checked `build/index.js` + `build/index_bg.wasm` (and `build-link/`). Record all 4 SHA-256 digests.

---

## 3. Mandatory Staging Cutover & Real-Chromium Proof (`a03` / Staging Account)

Every production Cloudflare candidate **MUST** pass a full staging cutover on the isolated staging account first:

1. **Account & Declaration Guard:** Assert `accountCount === 1` on the staging account. Diff the applied Wrangler declarations against the previous known-good staging baseline so only intentional fields (`main`, additive DO classes/flags) change.
2. **Ordered Staging Deploy:**
   1. Deploy staging Sign-in Worker (`staging-auth`) FIRST → verify `pnpm verify:sign-in:deployed --origin <staging-auth-origin>` (5/5 PASS) and `GET /.well-known/fleet-login` (`200`), `GET /api/auth/jwks` (`200`).
   2. Deploy staging Central storage Worker (`staging-central-p1`) SECOND → verify `GET /` (`404`) and `GET /v1/organizations/<org-id>/link` (`426`).
   3. Deploy staging Central link Worker (`staging-central-link-p1`) THIRD (`workers_dev: false`, `preview_urls: false`, `CENTRAL` DO binding intact).
3. **Mandatory Non-Empty Real-Chromium Browser Proof (Blocking Gate):**
   - **CLI-only scripts and empty-org checks are NOT sufficient.**
   - Provision/seed a staging organization with:
     - **≥ 1 active workspace** and **≥ 1 organization change record**,
     - **≥ 1 enrolled isolated signed debug Host** (started as a direct child process with an isolated temp root and ephemeral ports — **NEVER** register a `~/Library/LaunchAgents/*.plist` that pollutes macOS Login Items),
     - **≥ 1 real pending approval** (session admission and/or provider approval/question).
   - Open **real Chromium** against live `staging-auth` connected to live `staging-central-p1` and prove, with **zero uncaught console errors and zero `protocol-violation` / unavailable banners**:
     - `/approvals` renders the real pending approval(s) (never `"Approvals are unavailable right now"`) and completes an approve/decide round-trip end-to-end.
     - `/organization-admin` renders the real active workspace(s) (`Active Workspaces (>= 1)`), renders real change records (never `"Change records are unavailable"`), and exercises workspace `Join` / `Members` flows cleanly.
   - Prove live CLI round-trip against the same staging deployment (`codex-router session admit`, idempotent retry, Board post/read, and concurrent read wave).
4. **Teardown & Local Process Safety:** Stop the direct child Host process, remove its ephemeral temp root, confirm ephemeral ports are free, confirm zero leftover LaunchAgents, and confirm running production Mac `codex-router` processes were untouched.

**Stop if any staging check fails.** Fix the defect via normal reviewed PRs and re-run staging from Step 1.

---

## 4. Production Cloudflare Cutover (Explicit Owner GO Required)

Execute ONLY after a 100% PASS staging receipt and an explicit owner authorization naming the exact target Workers and commit SHAs:

1. **Preflight & `before-full.json` (`0600`):**
   - Assert `accountCount === 1` on the production account.
   - Capture `before-full.json` (all Workers, active Version IDs for instant rollback, D1 databases, DO namespaces, custom domains, Worker bindings, and `workers_dev`/`preview_urls` settings).
   - Confirm D1 migration parity and re-verify exact SHA-256 digests match the staging-proven bundles.
2. **Ordered Production Deploy (Deploy only the owner-authorized Workers; when deploying multiple, preserve strict order):**
   1. **`switchboard-auth` FIRST:**
      - Deploy via `scripts/deploy-cloudflare-sign-in.ts` / Wrangler against private prod config.
      - Verify BEFORE moving on: `pnpm verify:sign-in:deployed --origin https://auth.getagentswitchboard.com` (**5/5 PASS**), `GET /.well-known/fleet-login` (`200`), `GET /api/auth/jwks` (`200`), `workers_dev: false`, `preview_urls: false`.
   2. **`switchboard-central` SECOND** (when Central is part of the release):
      - Verify `32/32` bundle guards + byte-equal `--dry-run` + required `compatibility_flags` & additive DO migrations.
      - Deploy `switchboard-central`.
      - Verify `GET https://central.getagentswitchboard.com/` (`404`) and `GET /v1/organizations/<org-id>/link` (`426`).
   3. **`switchboard-central-link` THIRD** (when Central is part of the release):
      - Verify `32/32` bundle guards + byte-equal `--dry-run` (`workers_dev: false`, `preview_urls: false`, `CENTRAL` DO binding intact).
      - Deploy `switchboard-central-link`.
3. **Post-Deploy Inventory Diff & Live Continuity:**
   - Capture `after-full.json` and `inventory-diff.json` (`0600`): confirm zero unrelated Workers, D1 databases, DO namespaces, bindings, or custom domains changed, and `workers_dev: false` / `preview_urls: false` remain enforced.
   - Verify local production Mac `codex-router` PIDs are untouched and `codex-router enrollment status` reports `enrolled, connected`.
4. **Immediate Rollback Rule:** If any post-deploy smoke, inventory invariant, or real-browser check fails, halt remaining deploys immediately and roll back the affected Worker to its prior active Version ID captured in `before-full.json`.

---

## 5. `agent-collaboration` Version Bumps, GitHub Release & Homebrew Tap

1. **Before Merging Releasable Rust Changes:**
   - Advance the workspace package version (`Cargo.toml`, `Cargo.lock`, and any version-checked schema files such as `provider_observation.schema.json`) to the next unused semantic version.
   - Serialize concurrent PRs targeting `main` so each PR claims a unique sequential version slot before merge.
2. **Publishing `v<version>` (Explicit Owner GO Required, Separate from Cloudflare Deploy):**
   - Only after the versioned commit is on `main`, push the matching `v<version>` tag, then start the release from `main` with `gh workflow run release.yml --ref main -f tag=v<version> -f dry_run=false` (pushing the tag alone starts nothing) so `.github/workflows/release.yml` builds the Developer ID signed Apple Silicon release asset (`dev.shravansunder.<executable>`).
   - Once the build job has published the GitHub release asset, optionally run `node verification/tooling/publish-homebrew-tap-local.ts` from the repository root on Apple Silicon to verify the digest, update `ShravanSunder/homebrew-taps`, test a real Homebrew install, and push without waiting for a second CI runner. Confirm `.github/workflows/release.yml` completes green on both jobs.
   - Do **not** `cargo install` release binaries into `~/.cargo/bin` (they shadow `/opt/homebrew/bin`).
   - Installing or upgrading Homebrew (`brew update && brew upgrade codex-router`) never authorizes restarting the running production `codex-router` process.
