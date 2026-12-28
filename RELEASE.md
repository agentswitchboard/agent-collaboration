# Cross-Repo Release & Deployment SOP (`RELEASE.md`)

Switchboard ships as one coupled cross-repository system across:

- **`agentswitchboard/agent-collaboration`** — Rust Central Workers (`switchboard-central`, `switchboard-central-link`), self-hosted `collaboration-central-tokio`, wire-export contracts (`crates/central-link-protocol/contracts/`, `crates/approval-request-protocol/contracts/`), and signed macOS CLI/Host binaries (`codex-router`, `agent-collaboration`, `agent-sessions`) published via Homebrew (`ShravanSunder/homebrew-taps`).
- **`agentswitchboard/switchboard`** — Cloudflare Workers (`switchboard-auth`, `app-host-cloudflare`, `composer-proxy`), self-hosted Node services (`sign-in-host-node`, `tool-host-node`), strict Zod person-link decoders (`packages/sign-in-core/src/person-link/`), and producer-aligned fixtures (`packages/sign-in-core/contract-fixtures/`).
- **`getagentstudio/agentswitchboard-tui`** — Local daemon, Gateway and terminal UI (`agentstudio-daemon`, `agentstudio-gateway`, `agstui`) consuming Router and Central surfaces.

**Every staging cutover, production Cloudflare deploy, GitHub release tag, Homebrew publication, and local TUI or Router client cutover MUST follow this document.** Skipping a gate, testing only an empty org, or deploying a producer ahead of a strict consumer causes live production outages.

Sections 2, 3.2 and 4.2 define the build and deploy order for
`switchboard-auth`, `switchboard-central` and `switchboard-central-link`.
`app-host-cloudflare` and `composer-proxy` follow
[§1.5 required secrets](#15-code-derived-required-secrets-and-release-receipt),
[§3.7 boundary reconciliation](#37-cutover-unverified-boundary-reconciliation)
and their package-specific deploy procedures in `switchboard`. The self-hosted
`collaboration-central-tokio`, `sign-in-host-node` and `tool-host-node` stack
follows [§3.6](#36-self-hosted-tokio-and-node-tier-3-parity).

Private cloud Workers follow their owning private repository's deployment procedure, applying the same code-derived required-secrets gate and cutover unverified-boundary reconciliation against their owning private verification skill.

---

## 0. Authorization & Safety Boundaries

1. **Standing promotion authorization:** The owner's standing orders:
   - 25 December 2026: *"you can restart it. when I say deploy it means do the whole process"* and *"you don't need my approval, there is a process to follow"* (typing fixed).
   - 27 December 2026: *"I told you that you release when promotion passes"* and *"follow the process of promoting staging. it was always the goal"* (typing fixed).
   - 27 December 2026 (20:03 ET): *"yes to tui you should be able to do this as release process; shift left, update release process to do it after validation and verification as expected"* (typing fixed).
   - Once a change merges to `main` after passing CI, paired verification, independent review, and Lead acceptance, **run this promotion process end-to-end without pausing to ask the owner per PR, per stage, or per release**:
     - **Cloudflare / Web / Central:** Complete §1 (wire parity & §1.5 required-secrets receipt), §2 (guarded candidate bundles), and §3 (isolated staging deploy + 100% PASS non-empty real-Chromium proof & §3.6 self-hosted Tier 3 parity), then promote directly through §4 production Cloudflare cutover in expand-before-contract order (`switchboard-auth` -> `switchboard-central` -> `switchboard-central-link`).
     - **macOS Router / CLI (`agent-collaboration`):** Verify cross-repo version coupling (never ship a Mac release ahead of a required Central/Website/TUI consumer), push `v<version>`, run `release.yml`, publish Homebrew (`publish-homebrew-tap-local.ts`), record pre-restart existing-data counts, `brew upgrade codex-router`, restart the production Router on each enrolled Mac (secondary Macs first) at a quiet moment, verify post-restart existing-data counts, and run live real-path checks.
     - **macOS Native TUI / Client (`agentswitchboard-tui`):** Once CI, paired verification (§3.5.1 release feature provenance and §3.5.2 six-grid `@wterm` proof), independent review, and Lead acceptance pass, install the Developer ID signed `agstui` and its pinned sibling binaries (`agstui-ui`, `agentstudio-gateway`, `agentstudio-daemon`) into `~/.local/bin/` on each enrolled Mac where `agstui` is installed (secondary Macs first, matching the Router rollout order). Before replacing any of them, save a timestamped backup of the **resolved prior binary targets**, not merely the symlinks in `~/.local/bin/`. Never overwrite an existing versioned target directory in place: stage into a fresh versioned directory or replace the links atomically. Then run the zero-mutation read-only §3.5.3 / §4.3 production TUI/gateway smoke on each updated Mac before moving to the next. If it fails, restore the backed-up prior binaries and symlinks and halt the cutover. Both steps run automatically, without pausing for per-release owner approval.
   - **When to stop and ask the owner:** Stop ONLY on a change or cutover that the owner has put on hold (for example, PQ2 cutover), a failed gate, a missing required proof or non-standing `draft` surface requiring a written §3.7 Owner Waiver (the zero-mutation read-only §3.5.3 / §4.3 production TUI smoke is standing), a production secret addition/rotation or key-custody mutation, any §3.5.3 / §4.3 smoke step that would write to or mutate production, a 1-way data/contract break, or an account-isolation mismatch. Never pause to ask permission to promote a green, staging-verified candidate that is not on hold.
   - **Outside a release promotion:** Local builds, tests, or `brew upgrade` alone never authorize restarting the running production `codex-router` process unless the owner directly asks for the restart. Local builds or tests alone never authorize replacing `~/.local/bin/agstui` or its sibling binaries outside a passing release promotion or a direct owner request.
2. **Account isolation guard:** Before every Cloudflare API read or Wrangler command, verify the active token resolves to **exactly one** expected account (`accounts.length === 1 && accounts[0].name === "<expected-account>"` — staging vs production). Abort immediately on mismatch.
3. **Secrets & private ops hygiene:** Real account IDs, Cloudflare tokens, private Wrangler configs, D1 IDs, and deployment receipts live strictly outside Git in owner-private `0700`/`0600` ops directories. Never commit credentials, vault paths, or personal runtime logs.
4. **Write-only secret verification and eventual-consistency readback.**
   Prefer the versioned path. Upload the guarded §2 candidate bundle with
   `wrangler versions upload` and record its version ID. Before each
   `wrangler versions secret put`, confirm the candidate is still the latest
   version of that Worker. Each secret addition or rotation creates a new
   undeployed version. Use its returned ID as the candidate for the next step.

   Verify the final candidate's secret binding names with
   `wrangler versions view <version-id>` or the Cloudflare Versions API.
   For already-deployed Workers, verify names with `GET /secrets`. Secret
   values are write-only. For both readbacks, use bounded retries with backoff
   allowing at least three attempts. Retry an immediate miss and stop deployment
   if any required name is still missing after that budget.

   Confirm the candidate's code digest matches the guarded §2 bundle for
   staging and the exact staging-proven bundle for production. Deploy only
   the verified version ID with `wrangler versions deploy <version-id>@100%`
   in [§3.2](#32-ordered-staging-deploy) or [§4.2](#42-ordered-production-deploy) order.

   Direct `wrangler secret put` deploys immediately. On a deployed production
   Worker, adding or rotating a secret (or an API secret mutation) is outside
   standing promotion and requires explicit owner approval. For either mutation, follow
   [§4.1](#41-preflight--before-fulljson-0600) and re-capture `before-full.json`
   with the updated active rollback Version IDs immediately after bounded
   readback and before §4.2.

   Owner Decision `D181` (`D-PH-3`) applies to Central and Sign-in signing-key
   KEKs. Keep these KEKs zero-escrow and write-only. Keep external vault and
   backup steps out of their runbooks. Losing a wrapping generation makes
   every outstanding machine capability ticket signed under the unreadable
   key unverifiable across all machines. Recovery revokes the unreadable key
   and issues replacement tickets under a new key in a fresh wrapping
   generation. Follow the same recovery procedure for unreadable signing keys
   after a restore.

   The target is verifiable dual-slot custody (`SLOT_A` / `SLOT_B`) with a
   seven-state machine. The rotation path is
   `Steady -> Prepared -> Promoted -> Fenced -> Sweeping -> Drained -> Steady`.
   Use `RecoveryFenced` for disaster recovery. Select the writer from durable
   state alone, regardless of the highest populated slot. Enforce independent
   recovery authority and restore fencing. Close all eight security-audit
   blockers before production cutover (`P0-1` complete live-envelope restore
   detection, `P0-2` restore authority-history fencing, `P0-3` fleet-wide
   overwrite recovery, `P0-4` independent recovery authentication, `P0-5`
   restartable recovery and KEK fencing, `P0-6` restore identity/replay/primary-freshness
   checks, `P0-7` downstream organization-statement and standing reconciliation,
   and `P0-8` durable writer selection independent of slot population).

---

## 1. Cross-Repo Compatibility & Expand-Before-Contract Gate (Mandatory Before Staging)

> **Existing data (`AGENTS.md`, `Upgrades And Existing Data`):** production holds the owner's real data, so the checks below apply to every release that touches their target. Before a Central deploy or a Router restart onto new code, record the counts and ids of the oldest and newest threads, posts, messages and sessions through the public reads, never their contents. Read the same items once the new code is running and compare. Until it runs, record that check as pending. The release's risk list names what could happen to existing data, or says why nothing can.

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
   - Check new fail-closed authorization or standing rules against **existing production data** (for example, pre-existing workspaces or enrollments that predate a new membership table) and document any required operator action or backfill before deploying. Data from `0.1.125` is never migrated or backfilled.

### 1.5 Code-derived required secrets and release receipt

Under `D-PH-1` (Owner Review `47554f68`), for each Worker and target
environment (staging or production), derive
`derived_required_secrets` at the exact pinned commit SHAs. Record the source
pins, target and secret names in an owner-private `0600`
`required-secrets-receipt.json` outside Git. Record names only for secrets and
derive the set again for each release.

- **Rust Workers.** In `crates/collaboration-central-cloudflare/src/**`, trace
  reachable `.secret(` reads from each target's entry points and Durable
  Object bindings. Derive the sets separately for `central` (`build`) and
  `central-link` (`build-link`, `--features link`). Resolve constants to string
  literals at the pinned commit. For example, `TICKET_KEY_WRAP_KEKS_SECRET`
  resolves to `"TICKET_KEY_WRAP_KEKS"` in
  `crates/collaboration-central-cloudflare/src/kek_ledger_object.rs`.
  For each Worker, include in `staging_only_secrets` the names read by
  `.secret(...)` only under non-production, test or staging features at the
  pinned commit. If none qualify, record `staging_only_secrets = ∅` explicitly
  in that Worker's private `0600` receipt.
- **TypeScript Workers.** Read the target environment's `secrets.required` in
  the corresponding `switchboard` `packages/*/wrangler.example.jsonc` (for
  example, `sign-in-host-cloudflare`, `app-host-cloudflare` or
  `composer-proxy`). Cross-check it against runtime `env.*` secret reads in
  `src/**` and the actual private deployment config used for the target
  (§2.1). Classify staging-only names such as `STAGING_VERIFICATION_SECRET`
  as forbidden on production.

Before deploying to either environment, assert
`derived_required_secrets ⊆ target_worker_secrets` per Worker. On production,
also assert `staging_only_secrets ∩ prod_worker_secrets = ∅`. Refuse deployment
if either applicable assertion fails. Equal binding counts (`before == after`)
can conceal missing or substituted names.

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

Every production Cloudflare candidate **MUST** pass a full staging cutover on the isolated staging account first.

### 3.1 Account & Declaration Guard

Assert `accountCount === 1` on the staging account. Diff the applied Wrangler declarations against the previous known-good staging baseline so only intentional fields (`main`, additive DO classes/flags) change. Apply [§1.5](#15-code-derived-required-secrets-and-release-receipt) before deployment.

### 3.2 Ordered Staging Deploy

1. Deploy staging Sign-in Worker (`staging-auth`) FIRST → verify `pnpm verify:sign-in:deployed --origin <staging-auth-origin>` (5/5 PASS) and `GET /.well-known/fleet-login` (`200`), `GET /api/auth/jwks` (`200`).
2. Deploy staging Central storage Worker (`staging-central-p1`) SECOND → verify `GET /` (`404`) and `GET /v1/organizations/<org-id>/link` (`426`).
3. Deploy staging Central link Worker (`staging-central-link-p1`) THIRD (`workers_dev: false`, `preview_urls: false`, `CENTRAL` DO binding intact).

### 3.3 Mandatory Non-Empty Real-Chromium Browser Proof (Blocking Gate)

- **CLI-only scripts and empty-org checks are NOT sufficient.**
- Provision/seed a staging organization with:
  - **≥ 1 active workspace** and **≥ 1 organization change record**,
  - **≥ 1 enrolled isolated signed debug Host** (started as a direct child process with an isolated temp root and ephemeral ports — **NEVER** register a `~/Library/LaunchAgents/*.plist` that pollutes macOS Login Items),
  - **≥ 1 real pending approval** (session admission and/or provider approval/question).
- Open **real Chromium** against live `staging-auth` connected to live `staging-central-p1` and prove, with **zero uncaught console errors and zero `protocol-violation` / unavailable banners**:
  - `/approvals` renders the real pending approval(s) (never `"Approvals are unavailable right now"`) and completes an approve/decide round-trip end-to-end.
  - `/organization-admin` renders the real active workspace(s) (`Active Workspaces (>= 1)`), renders real change records (never `"Change records are unavailable"`), and exercises workspace `Join` / `Members` flows cleanly.
- Prove live CLI round-trip against the same staging deployment (`codex-router session admit`, idempotent retry, Board post/read, and concurrent read wave).

### 3.4 Live staging key-custody verification

- **Every Central staging cutover.** Assert
  `derived_required_secrets ⊆ staging_central_secrets`, including
  `TICKET_KEY_WRAP_KEKS`. Confirm an active organization ticket-signing key on
  staging Central and observe a successful real `IssueMachineCapabilityTicket`.
  A read-only `list` or a fail-closed `stage` refusal without a passkey leaves
  issuance unverified.
- **When key-custody code or `TICKET_KEY_WRAP_KEKS` changes.** Require a
  positive `Stage -> Activate -> IssueMachineCapabilityTicket` round-trip on
  staging. The
  [scripted driver](.agents/skills/verify-codex-router/references/central-staging.md#positive-key-custody-round-trip)
  stays `draft` pending an automated staging passkey route and live proof.
  While it is `draft`, satisfy this check by running the round-trip with the
  owner present to use the staging passkey and recording the automation gap,
  or by citing an explicit written
  [§3.7 Owner Waiver](#37-cutover-unverified-boundary-reconciliation)
  naming this round-trip and the accepted risk.
- **`D181` production readiness.** Before production cutover of Central and
  Sign-in zero-escrow dual-slot signing-key KEK custody, require Hegel
  generated-history and Turmoil interruption proof over the seven-state
  `state-machine-core` model, closure of `P0-1` through `P0-8`, a live staging
  dual-slot rotation drill, and a live staging disaster-recovery drill. Both
  drills remain `draft` until implemented and exercised on live staging.
  Require three-lineage security review (`D171`) approval on the implementing
  PR and before production cutover.

Owner Review `47554f68` adopted `D-PH-4 Option A`. Signing Keys belongs under
**Security** in the `auth./me` tabs with the existing hostnames.
`STAGE_INTERVAL_MS` requires the same 10-minute propagation wait for the
genesis key and every rotation.

### 3.5 Live staging TUI, feature provenance and terminal grids

Apply this gate to Central releases and [§5b client cutovers](#5b-tui--client-cutover--remote-first-cli-auth-policy).

1. **Release feature provenance.** Record the exact feature set and build
   flags from the owning `release.yml` at the pinned release commit, including
   `staged=none` for the release gateway. Confirm zero forbidden test, debug
   or fixture features in the release binary.
2. **Terminal grids.** Verification scripts and skills must use
   `@wterm` `0.6.1` or direct PTY ownership, with zero `tmux`. Prove all six
   grids (`120×36`, `76×30`, `48×24`, `48×12`, `40×24`, `32×24`) with
   positive assertions that the picker renders live session rows.
3. **Hosted staging journey (`draft`).** Drive Developer-ID-signed
   `agentstudio-daemon`, `agentstudio-gateway` (`staged=none`) and `agstui`
   against live staging Central and Sign-in over real `wss://` TLS. Observe
   the broker accepting each peer's Developer ID signature and sealed
   `Info.plist` minimum version, a real `mint.sock` bearer mint,
   the `/ws/cli` handshake with `rxbytes > 0` and `txbytes > 0` within
   `CONNECT_LIMIT`, successful `IssueMachineCapabilityTicket`, a
   `gateway.sock` bind at `0600`, a live session read in `agstui` and clean
   teardown. A loopback Central fixture leaves the hosted journey unverified.
   - The release gateway needs a staging-enrolled Router serving `mint.sock`.
     Isolate the Login Keychain with a separate macOS user account or a
     separately signed staging code identity. A second release-signed Router
     on the owner's account can collide with production Keychain items even
     with a different `$HOME`.
   - Before marking the journey operable, reproduce the 2026-12-19 build's
     failure against staging and record the fixed build passing against the
     same declared target.
   - While this journey is `draft`, or if staging cannot reproduce a
     production-edge defect, standing promotion
     ([§0.1](#0-authorization--safety-boundaries)) authorizes a zero-mutation
     read-only production TUI/gateway smoke. Run it automatically once all
     required validation, paired verification (§3.5.1–§3.5.2), independent
     review, Lead acceptance and staging checks pass. The smoke itself needs
     no per-release owner approval or §3.7 Owner Waiver.
   - Use the owner's existing production Router `mint.sock` and signed-in
     identity for the target organization. Prove traffic in both directions
     (`rxbytes > 0` and `txbytes > 0`), the `gateway.sock` bind at `0600`,
     read-only session listing and single-session read in `agstui`, and clean
     teardown. Keep session creation, admission and approval writes,
     key-custody mutations, Keychain changes and production Router restarts
     at zero.
   - For a Central release, run this smoke automatically after deployment
     under [§4.3](#43-post-deploy-inventory-diff--live-continuity). For a
     [§5b](#5b-tui--client-cutover--remote-first-cli-auth-policy) TUI or
     client cutover, install the signed binaries with a prior-binary backup
     and run it automatically before declaring cutover complete.
   - Record any remaining hosted-staging gap in the cutover receipt under
     [§3.7](#37-cutover-unverified-boundary-reconciliation). List the
     read-only production smoke separately from the hosted-staging coverage
     that stays unverified.

### 3.6 Self-hosted Tokio and Node Tier 3 parity

Every staging cutover whose candidates include shared Central or Sign-in
code **MUST** pair Cloudflare staging proof with a live joined Tier 3 smoke
on the self-hosted stack. Start `collaboration-central-tokio`,
`sign-in-host-node` and `tool-host-node` together at the pinned candidates
and exercise an end-to-end journey through the joined deployment. While the
automated cross-repo cutover wrapper is `draft`, satisfy this gate with a
manual joined live Tier 3 smoke or an explicit written
[§3.7 Owner Waiver](#37-cutover-unverified-boundary-reconciliation).

When `changes.json` sets `requiresDualHostStagingParity`, follow the §3.9
prepare, start and check sequence for the joined stack. Use the receipt for
the running binary, `--staging-host self-hosted-tokio-node`, that stack's
target file, distinct web and Central origins and a fresh evidence directory.
Do not rebuild over a running Host. The gate rejects reuse of either Cloudflare
origin or either report digest. Include at least one passing Router
`approvals` row. Supply Switchboard results from this host too when its product
changed. Keep the live joined smoke receipt with the reports. Only an explicit
§3.7 waiver pinned to both candidates can excuse missing parity.

### 3.7 Cutover unverified-boundary reconciliation

Before declaring any Central, Auth, Homebrew or TUI production or client
cutover, inspect the open and unverified boundaries of every participating
verification skill. Include `verify-codex-router`, `verify-auth`,
`verify-agentswitchboard-tui` and any owning private repository's verification
skill when its Workers participate.

List each declared-unverified boundary crossed by the live user path in the
cutover receipt. For each one, record live target proof under §0.1 (standing
promotion for passing releases) or attach an explicit written Owner Waiver naming
the unverified surface and accepted risk. A boundary with neither disposition
blocks cutover.

### 3.8 Teardown & Local Process Safety

Stop the direct child Host process, remove its ephemeral temp root, confirm ephemeral ports are free, confirm zero leftover LaunchAgents, and confirm running production Mac `codex-router` processes were untouched.

### 3.9 Feature checks with real agent programs

First list what this release changes: every merged pull request since the version now in production. Then run the [feature checks](.agents/skills/verify-codex-router/SKILL.md#features) against staging, on Routers built from the release candidate, with the real agent programs switched on and settings like a person's own.

| Run | When |
| --- | --- |
| tools, sessions, approvals, upgrade | every release |
| time, board | when [VERIFICATION.md](VERIFICATION.md#which-features-to-check) names them for a change in this release |

From the Router candidate root, use full production and candidate commit IDs.
Keep evidence outside both clean checkouts in a private directory (`umask 077`).
Fetch the release tags before comparing the live Router with the latest tag.
Use `--switchboard-unchanged-at "$PROD_WEB"` in place of the Switchboard range
only when that candidate is unchanged.

```sh
node verification/release/release-changes.ts --since "$PROD_ROUTER" --until "$ROUTER_SHA" \
  --switchboard-dir "$WEB" --switchboard-since "$PROD_WEB" --switchboard-until "$WEB_SHA" \
  --json > "$EVIDENCE/changes.json"
```

Inspect the inventory and add every touched journey to the baseline below.
Use `--allow-non-latest-prod-tag` only after confirming why live production
differs. Missing tickets warn. Reserve `--require-links` for PR review.

1. **Prepare the build before starting the Host.** Save the [pre-upgrade inventory](.agents/skills/verify-codex-router/references/feature-upgrade.md)
   before upgrading. From the clean candidate checkout, build and sign both
   executables and record their paths, inodes and SHA-512 digests in a new
   private receipt.

   ```sh
   node verification/release/release-run-features.ts \
     --prepare-build "$EVIDENCE/build-receipt.json" --router-dir .
   ```

2. **Start the staging Host** from the receipt's `routerBinaryPath`. Set up the
   [admitted staging target](.agents/skills/verify-codex-router/references/feature-checks.md)
   named `staging` with the receipt's `cliBinaryPath` and both Macs. Rebuilding or
   signing again can replace the live executable. If the build changes, start
   over with a new receipt.
3. **Run the checks** with that receipt and a fresh evidence directory. Verify
   the origins against the deployment yourself. The runner checks both
   checkouts and the listening executable without rebuilding. It records the
   supplied origins without querying the Host's Central enrollment.

```sh
node verification/release/release-run-features.ts tools sessions approvals upgrade \
  --build-receipt "$EVIDENCE/build-receipt.json" \
  --router-dir . --switchboard-dir "$WEB" --target "$TARGET" --before "$BEFORE" \
  --target-origin "$WEB_ORIGIN" --central-origin "$CENTRAL_ORIGIN" \
  --staging-host cloudflare --evidence "$EVIDENCE/cloudflare" \
  --switchboard-results "$WEB_RESULTS" --other-mac-receipt "$OTHER_MAC_RECEIPT" \
  --worker-deploy-receipt "$WORKER_RECEIPT"
```

When Switchboard changes, include sign-in, approvals and every touched feature
from its §3 step 4. Supply a [Switchboard report](verification/release/release-schemas.ts)
with matching `target`, `switchboardCommit` and a nonempty `rows` array naming
the evidence paths, or repeat `--switchboard-feature-cmd 'feature=command'`
with trusted commands run from its checkout. Omit both for an unchanged website.
Check the second Mac and Worker receipts separately. Local hashes cover neither.

A Router whose agent programs are switched off proves the website and the board, and nothing about sessions.

Every row must pass, with one exception: a row that fails in the same way on the version now in production, and that this release does not claim to repair, does not stop it. Name it in the receipt with its ticket. "Not run" is not a pass.

**Stop if any staging check (§3.1–§3.9) fails.** Fix the defect via normal
reviewed PRs and re-run staging from §3.1. A written §3.7 Owner Waiver
satisfies a `draft` surface only where §3.4–§3.6 explicitly permit it.

---

## 4. Production Cloudflare Cutover (Standing Promotion After Staging Pass, §0.1)

Execute automatically once a 100% PASS staging receipt is recorded (with any remaining non-standing `draft` surface or unverified boundary reconciled under §3.7) — do not pause to ask the owner for per-release approval ([§0.1](#0-authorization--safety-boundaries)). While §3.5.3 is `draft`, it needs no per-release Owner Waiver: run the standing zero-mutation read-only production TUI smoke after deployment under [§4.3](#43-post-deploy-inventory-diff--live-continuity) and record the remaining hosted-staging gap under §3.7.

Before cutover, run the check below against the exact staging evidence.
Append `--self-hosted-report`, `--self-hosted-provenance` and, for a changed
website, `--self-hosted-switchboard-report` from §3.6 when parity is required.
Omit `--switchboard-report` only if none was collected or required.

```sh
node verification/release/release-promote.ts --check-only --changes "$EVIDENCE/changes.json" \
  --prod-router-sha "$PROD_ROUTER" --candidate-router-sha "$ROUTER_SHA" \
  --candidate-router-version "$VERSION" --prod-switchboard-sha "$PROD_WEB" \
  --candidate-switchboard-sha "$WEB_SHA" --report "$EVIDENCE/cloudflare/report.json" \
  --provenance "$EVIDENCE/cloudflare/report-provenance.json" \
  --switchboard-report "$EVIDENCE/cloudflare/switchboard-report.json" --json
```

Record the decision and reconcile the four listed manual steps and all §3
receipts. Exit 1 refuses promotion and exit 2 means invalid inputs. Both stop
cutover. Exit 0 covers the scripted checks only. For documented exceptions,
pass `--exceptions` with an `exceptions` array using the [pinned variants](verification/release/release-schemas.ts).
Verify the owner quote or compare the exact failed check with live production
and its ticket. A known production failure can never excuse `notRun`.

### 4.1 Preflight & `before-full.json` (`0600`)

- Assert `accountCount === 1` on the production account.
- Capture `before-full.json` (all Workers, active Version IDs for [immediate rollback](#44-immediate-rollback-rule), D1 databases, DO namespaces, custom domains, Worker bindings, and `workers_dev`/`preview_urls` settings).
- Apply [§1.5](#15-code-derived-required-secrets-and-release-receipt) per
  Worker. Verify deployed secret names with `GET /secrets` using §0.4
  bounded readback.
- Direct `wrangler secret put`, API secret provisioning or removal of
  `staging_only_secrets` on a deployed production Worker is outside standing
  promotion and requires explicit owner approval. Remove any staging-only
  names once approved. Immediately after §0.4 bounded readback
  confirms each change, re-capture `before-full.json` including the
  updated active rollback Version IDs before the §4.2 deploy.
- Prefer the §0.4 versioned path under §0.1 standing promotion. Upload the guarded
  candidate bundle with `wrangler versions upload`. Confirm the candidate
  is still the latest version before each `wrangler versions secret put`
  and track the new ID after each addition or rotation. Active rollback
  Version IDs stay unchanged until deployment.
- Read the final candidate's secret binding names with
  `wrangler versions view <version-id>` or the Cloudflare Versions API
  using §0.4 bounded retries with backoff allowing at least three attempts.
  Use those names for `before_worker_secrets`. Before deployment, assert
  `derived_required_secrets ⊆ before_worker_secrets` and
  `staging_only_secrets ∩ before_worker_secrets = ∅`.
- Confirm [§3.6 self-hosted Tier 3 parity](#36-self-hosted-tokio-and-node-tier-3-parity)
  (for shared Central or Sign-in candidates) and
  [§3.7 reconciliation](#37-cutover-unverified-boundary-reconciliation)
  are complete.
- Confirm D1 migration parity and match the SHA-256 digest of each final
  candidate's code to the staging-proven bundle from §2. Record
  the verified version ID for `wrangler versions deploy` in
  [§4.2](#42-ordered-production-deploy).

### 4.2 Ordered Production Deploy

Deploy the staging-proven Workers in the order below. For a versioned
candidate, the deploy action at that Worker's step is
`wrangler versions deploy <version-id>@100%` with the exact ID verified in §4.1.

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

### 4.3 Post-Deploy Inventory Diff & Live Continuity

- Capture `after-full.json` and `inventory-diff.json` (`0600`): confirm zero unrelated Workers, D1 databases, DO namespaces, bindings, or custom domains changed, and `workers_dev: false` / `preview_urls: false` remain enforced.
- Assert `derived_required_secrets ⊆ after_worker_secrets` and
  `staging_only_secrets ∩ after_worker_secrets = ∅` per Worker. Record
  both results in `inventory-diff.json`. Equal binding counts
  (`before == after`) leave both name checks open.
- Verify local production Mac `codex-router` PIDs are untouched and `codex-router enrollment status` reports `enrolled, connected`.
- **Read-only production TUI/gateway smoke (§3.5.3).** For a Central
  release, run the smoke after deployment if §3.5.3 is `draft` or staging
  cannot reproduce a production-edge defect. Execute automatically under
  [§0.1](#0-authorization--safety-boundaries) standing promotion (zero
  per-release owner approval required) while strictly enforcing §3.5.3's
  zero-mutation bounds: read-only session listing and single-session read
  only, with zero session creation, admission or approval writes, key-custody
  mutations, Keychain changes or production Router restarts. Record the
  receipt under [§3.7](#37-cutover-unverified-boundary-reconciliation).

### 4.4 Immediate Rollback Rule

If any post-deploy smoke, inventory invariant, or real-browser check fails, halt remaining deploys immediately and roll back the affected Worker to its prior active Version ID captured in `before-full.json`.

---

## 5. `agent-collaboration` Version Bumps, GitHub Release & Homebrew Tap

1. **Before Merging Releasable Rust Changes:**
   - Advance the workspace package version (`Cargo.toml`, `Cargo.lock`, and any version-checked schema files such as `provider_observation.schema.json`) to the next unused semantic version.
   - Serialize concurrent PRs targeting `main` so each PR claims a unique sequential version slot before merge.
2. **Publishing `v<version>` (Standing Promotion, §0.1):**
   - Only after the versioned commit is on `main` (and any required Central/Website/TUI consumers are live when coupled), push the matching `v<version>` tag, then start the release from `main` with `gh workflow run release.yml --ref main -f tag=v<version> -f dry_run=false` (pushing the tag alone starts nothing) so `.github/workflows/release.yml` builds the Developer ID signed Apple Silicon release asset (`dev.shravansunder.<executable>`).
   - Once the build job has published the GitHub release asset, optionally run `node verification/tooling/publish-homebrew-tap-local.ts` from the repository root on Apple Silicon to verify the digest, update `ShravanSunder/homebrew-taps`, test a real Homebrew install, and push without waiting for a second CI runner. Confirm `.github/workflows/release.yml` completes green on both jobs.
   - Do **not** `cargo install` release binaries into `~/.cargo/bin` (they shadow `/opt/homebrew/bin`).
   - A passing `RELEASE.md` promotion covers installation and restarting the production Router on each enrolled Mac at a quiet moment ([§0.1](#0-authorization--safety-boundaries)). Outside a release promotion or a direct owner request for the restart, installing or upgrading Homebrew alone never authorizes a restart.
   - **On each real Mac:** save the [upgrade](.agents/skills/verify-codex-router/references/feature-upgrade.md) inventory before the upgrade. Afterwards run the upgrade, tools and sessions checks there, with the person's own settings, under the same rule as [§3.9](#39-feature-checks-with-real-agent-programs). They start a few short sessions and close them.
   - Complete [§3.7 Cutover unverified-boundary reconciliation](#37-cutover-unverified-boundary-reconciliation)
     before declaring a Homebrew release cutover complete.

## 5b. TUI / Client Cutover & Remote-First CLI Auth Policy

Publishing or installing signed `agstui`, `agstui-ui`, `agentstudio-gateway`
or `agentstudio-daemon` for live owner production use is a client cutover,
including when zero Cloudflare Workers deploy. Once CI, paired verification
(§3.5.1–§3.5.2), independent review and Lead acceptance pass, these steps run
automatically under [§0.1](#0-authorization--safety-boundaries) standing
promotion:

1. Install the Developer ID signed `agstui` and its pinned sibling binaries
   (`agstui-ui`, `agentstudio-gateway`, `agentstudio-daemon`) into
   `~/.local/bin/` on each enrolled Mac where `agstui` is installed
   (secondary Macs first, matching the Router rollout order). Before
   replacing any of them, save a timestamped backup of the **resolved prior
   binary targets**, not merely the symlinks in `~/.local/bin/`. Never
   overwrite an existing versioned target directory in place: stage into a
   fresh versioned directory or replace the links atomically.
2. Run the zero-mutation read-only production smoke in
   [§3.5.3](#35-live-staging-tui-feature-provenance-and-terminal-grids) on
   each updated Mac before moving to the next. If this post-install smoke
   fails, immediately restore the backed-up prior binaries and symlinks and
   halt the client cutover.

Before declaring the cutover complete, satisfy
[§3.5](#35-live-staging-tui-feature-provenance-and-terminal-grids) and record
the receipt and any remaining hosted-staging gap under
[§3.7](#37-cutover-unverified-boundary-reconciliation).

Owner Review `47554f68` adopted `D-PH-2` (`B1 = 1a + 2a`, Strictest).
User-facing CLI login must support remote and headless sign-in via RFC 8628
`/device` when the browser cannot reach `127.0.0.1` on the CLI host. Approval
requires passkey/2FA step-up within the previous 15 minutes and manual entry
of the 8-character `user_code`. Omit `verification_uri_complete` and require
manual entry on every approval. Block loopback-only regressions.
