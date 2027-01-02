# AGENTS.md

## Standards

- Engineering, review, and verification practices follow the owner's (sunstack-dev) plugin standards alongside this repository's [REVIEW.md](REVIEW.md) and `.agents/skills/`.

## Reviews, Automations, And Skills

Before judging any diff, every reviewer (Claude, OpenAI, Gemini or human) must load
`AGENTS.md`, [REVIEW.md](REVIEW.md),
[review-codex-router/SKILL.md](.agents/skills/review-codex-router/SKILL.md), and the matching
references that `REVIEW.md` routes to, at the policy revision (the destination branch's commit
before the change's own commits; see [Where the rules are read from](REVIEW.md#where-the-rules-are-read-from)).

- [VERIFICATION.md](VERIFICATION.md): the preview first and the mandatory checks for each
  changed path, with their recipes in
  [verify-codex-router](.agents/skills/verify-codex-router/SKILL.md). Read by the Verifier
  before observing a change and the Builder before handing one over.
- [REVIEW.md](REVIEW.md): the merge bar, the automated `R001`–`R004` rulebook, the
  blocking invariants, and the changed-path routing to
  [review-codex-router](.agents/skills/review-codex-router/SKILL.md) and
  [sunstack-review-checks](.agents/skills/sunstack-review-checks/SKILL.md). Read also by the
  Builder before opening a pull request or preparing proof.
- [RELEASE.md](RELEASE.md): staging cutover, production Cloudflare deploy, cross-repo
  wire-parity audit, GitHub release tag and Homebrew publication. Read by the Initiative
  Lead, or whoever releases, before any of them.
- [AUTOMATIONS.md](AUTOMATIONS.md): what CI proves and what still needs local Apple Silicon
  or live-target proof. Read by whoever checks CI, investigates a CI or release failure, or
  edits `.github/workflows/`.
- `AGENTS.md`, `AUTOMATIONS.md`, `RELEASE.md`, and `VERIFICATION.md` stay thin.
  Verification, review, and diagnostic procedures live in `.agents/skills/`
  ([verify-codex-router](.agents/skills/verify-codex-router/SKILL.md),
  [review-codex-router](.agents/skills/review-codex-router/SKILL.md),
  [sunstack-review-checks](.agents/skills/sunstack-review-checks/SKILL.md)) and
  in `sunstack-dev:debug-investigation`.

## Dependency injection and cross-platform portability (D175)

Shared protocol, identity, DTO and state-machine crates serve macOS, Linux,
embedded iOS clients and Cloudflare Workers (`wasm32-unknown-unknown`). Keep
them free of OS calls, ambient clocks and randomness (including `Uuid::now_v7()`), automation and board
dependencies. Platform adapters and `codex-router-host` inject custody, peer
authentication, TLS trust, transport and IPC, time, environment, paths and
entropy through traits. Explicit policy governs enforcement. Missing resources
or enrollment must fail closed without a local fallback.

## Post-quantum cryptography (D130)

Use ML-DSA-65 (32-byte FIPS 204 seeds and explicit `alg` and `kid` headers),
ML-KEM-768 in hybrid TLS 1.3 (`X25519MLKEM768`), AES-256-GCM for AAD-bound
envelopes and SHA-512, HKDF-SHA512 and HMAC-SHA512 on Switchboard-controlled
surfaces. Reject new Ed25519/EdDSA, ECDSA (P-256/P-384), RSA, SHA-256 signing
or integrity digests, and `ring`. Leave existing XChaCha20-Poly1305 stores intact.
Scope signing and digest exceptions to SecCode CDHash digests, external RFC
fields (PKCE S256, DPoP `jkt` and `ath`, TOTP and WebAuthn), mitigated Web Push VAPID ES256/P-256
(D169) and tracked pre-PQ2 compatibility pending removal.

For native outbound TLS (R11), rustls with `aws-lc-rs` and
`prefer-post-quantum` leads with `X25519MLKEM768`. Keep `X25519` and
`secp256r1` (P-256) reachable via HelloRetryRequest for classical-only peers.
Verify the negotiated group and a fresh-client P-256 HelloRetryRequest.
This key exchange rule never permits classical signing or weaker gateway
daemon pin checks.

## Module Cycle Ratchet

With cargo-modules 0.28.0 installed, run `cargo nextest run -p workspace-architecture-check --run-ignored only`.
After reducing cycles or their edges, update `architecture/module-cycle-baseline.json` with `ARCHITECTURE_BLESS=1 cargo nextest run -p workspace-architecture-check --run-ignored only`; blessing an existing baseline refuses growth.

## Host Crate Thinness

- `crates/codex-router-host` stays a thin wiring and composition crate: it
  builds components, passes configuration through, and injects them.
- Domain and runtime logic (session logic, state machines, policies, stored or
  wire types, SQL) belongs in the dedicated crate that owns that job, not in
  the Host.
- Keep `crates/codex-router-host/src` and crate `src/lib.rs` files from growing;
  place new logic in its owning crate and split growing folders into subfolders.
  CI enforces size and folder limits via `node verification/tooling/check-source-sizes.ts`.

## Languages

- No Python in this repository. Write code in TypeScript or Rust; for any
  other language, ask the owner first.

## Identifiers

- Every identifier we generate is UUIDv7. Never UUIDv4.
- Every table has a UUIDv7 primary key and `created_at` / `updated_at` timestamps, unless a really good reason is written next to the table. A key that is already UUIDv7 stays the key; any other key becomes a UNIQUE constraint; counters are ordinary columns.

## Rust Test Layout

- Colocate unit tests with their implementation in `*_test.rs` files.
- Set `autotests = false`. Declare one nonempty integration target at
  `tests/integration/main.rs` and one nonempty e2e target at `tests/e2e/main.rs`
  when that kind of test exists. Do not add loose `tests/*.rs` targets or empty
  aggregates.
- Keep `tests/README.md` describing what each test folder covers.
- Run integration tests under nextest, with one process per test.
- Declare shared helpers once per aggregate; give each former test root its
  own module namespace.
- Derive self-reexec child selectors from `module_path!`.
- A relaunched child test must fail loudly when its selector matches nothing,
  using the child's actual success signal.

## Test Ownership And Proof

1. **Where a test goes.**
   - A private implementation detail goes in the sibling `*_test.rs`.
   - One product's public API goes in that package's `tests/integration`.
   - A whole-process startup journey goes in `tests/e2e`.
   - A journey that spans several products stays with its primary product until a named system suite exists (phase 2).
2. **Shared test code.**
   - Used by one package: it lives in that package's tests.
   - Used by two or more packages: it lives in a named support crate (`*-test-support`, `publish = false`), or behind the owning crate's non-default `test-support` feature when it needs that crate's internals.
   - Never `#[path]` into another crate.
3. **Production never sees test support.**
   - A support crate or `test-support` feature appears only in `[dev-dependencies]`, or in another test-support crate. See the [exception in REVIEW.md](REVIEW.md#core-blocking-invariants).
   - A test never widens a production API (no `pub` added only for a test).
4. **Layout.**
   - Every package sets `autotests = false`.
   - It has at most one non-empty integration target and one non-empty e2e target, plus a README naming each target's contract.
   - Modules are named for their responsibility. The file-size limits apply.
5. **Crates, test crates included, are planned out for decomposition and good boundaries.**
6. **Property-based testing is the norm.** Use fuzz testing with Hegel and with Turmoil as well.
7. **Proof never changes in a move:** ignores, scheduling groups, priorities, deadlines, per-case process isolation and zero-match checks stay as they are.

## Time

No wall-clock testing. Time comes from one injected clock, created in one place and passed down; production code and tests never read or sleep on the system clock or Tokio's time directly, and tests advance only that one clock.

## Verification Tooling

- Install tooling dependencies with `pnpm --dir verification install --frozen-lockfile`.
  Run `check`, `lint`, `format:check`, and `test` through that package.
- The isolated Tailnet Host driver is a verification-only Rust executable:
  `cargo build -p codex-router-tailnet-verification-host` and
  `target/debug/codex-router-tailnet-verification-host host "$HOST_PLAN"`.
  Follow its [runbook](crates/tailnet-verification-host/README.md) and the
  verification skill's declared-target and allocation requirements.
- Check that driver with `cargo test -p codex-router-tailnet-verification-host`
  and `cargo clippy -p codex-router-tailnet-verification-host --all-targets -- -D warnings`.

## Upgrades And Existing Data

The new system has held the owner's real sessions, messages, threads and
workspaces since 30 November 2026 (v0.1.174). Treat every store it writes as
live, on the Mac and in Central.

- **Upgrades keep existing data.** A migration doesn't drop, hide or lock out
  existing rows unless the owner approved that exact removal beforehand. Move
  what they hold first.
- **Prove it on a filled store.** Test every migration and every stricter read
  of a stored row. Fill the store as the last production release leaves it,
  using the migrations that release shipped, then upgrade it and read the rows
  back through the real reader. When one store names records in another, such as
  a thread's creator, fill and upgrade both.
- **Never edit a migration that has shipped.** Add a new one.
- **One bad record doesn't hide the good ones on display.** Return the rows that
  can be read, and report or log the ones that can't. Never use incomplete data
  to allow an action or to restore unsafe state.
- Data from 0.1.125 is not read or migrated. That was one move, finished on
  30 November 2026.

## Where This Repository Is Going

- The Router, central and sign-in are one system. Every Router enrolls with
  central, and a session is named by machine id and session id everywhere.
- Overlapping versions stay compatible during a rollout, in the order
  [RELEASE.md](RELEASE.md) sets. After that, retired request forms are refused
  with a message that says what to send.
- Build the system the owner decided on. Don't ship an interim rule in its place.
- A call that shows no proof of who it is does nothing on its own. What needs the
  owner's say goes through the approval system.

## Release And Homebrew Distribution

- **Mandatory Cross-Repo SOP:** Every staging cutover, production Cloudflare
  deploy, GitHub release tag, and Homebrew publication MUST follow
  [RELEASE.md](RELEASE.md) (cross-repo wire-parity audit, expand-before-contract
  deploy order, non-empty real-Chromium staging gate, account-isolation guard,
  and the standing promotion authorization in `RELEASE.md` §0.1).
- A pull request is a chunk of a deliverable. Only an active P0/P1 hotfix goes
  alone. Ordinary feature PRs targeting `main` must not bump `[workspace.package] version`,
  `Cargo.lock` inheriting member versions, or `x-router-version` in
  `provider_observation.schema.json` (enforced by CI).
- When cutting a release, branch from `origin/main` and run
  `pnpm --dir verification run release:version -- <version>` in a dedicated
  pure three-file release-cut PR (fast `version_only` CI on both `pull_request`
  and `merge_group`). For schema-changing feature PRs or explicit verification,
  bless the checked-in MCP provider-observation schema snapshot with
  `BLESS_PROVIDER_OBSERVATION_SCHEMA=1 cargo nextest run -p collaboration-mcp provider_observation_schema_test::published_schema_matches_the_rust_types`
  (updates `crates/collaboration-mcp/src/mcp_server/snapshots/provider_observation.schema.json`),
  then re-run `cargo nextest run -p collaboration-mcp provider_observation_schema_test`
  without `BLESS_PROVIDER_OBSERVATION_SCHEMA` to confirm.
- After the versioned change reaches `main`, push the matching `v<version>`
  tag, then start the release from `main`:
  `gh workflow run release.yml --ref main -f tag=v<version> -f dry_run=false`.
  Pushing the tag alone starts nothing. Require `.github/workflows/release.yml`
  to publish the GitHub release artifact, update `ShravanSunder/homebrew-taps`,
  and verify the Homebrew installation.
- The release workflow's tap job waits for a second macOS runner. Once its
  build job has published the release asset, run
  `node verification/tooling/publish-homebrew-tap-local.ts` from the repository root on
  an Apple Silicon Mac instead of waiting: it verifies the tag is on `main` and
  the asset matches the release digest, updates the formula, runs the tap
  job's Homebrew checks against a real install, and pushes the tap. The CI tap
  job still runs its own validation when it gets a runner and commits nothing
  if it checks out the tap after the local push; whichever push lands second
  finds identical content. It never restarts the running production Router.
- On development machines, the installed `codex-router`, `agent-collaboration`
  and `agent-sessions` come from the Homebrew tap, the same release artifact
  users get: `brew update && brew upgrade codex-router`. Do not `cargo install`
  these binaries; a copy in `~/.cargo/bin` comes earlier on `PATH` and silently
  shadows the Homebrew one. Exercise unreleased code through `cargo run`,
  tests, or an isolated debug Host, not by installing it.
- Released executables are signed with the Developer ID Application identity
  of team `974QD84WVC`, the hardened runtime and a secure timestamp, under the
  fixed identifiers `dev.shravansunder.<executable>`. Keychain approvals belong
  to that identity, so they survive upgrades; a linker-signed build is
  identified by its hash and prompts again after every build. The release job
  imports the certificate from the `APPLE_CERTIFICATE_BASE64` and
  `APPLE_CERTIFICATE_PASSWORD` secrets and fails without them; it does not
  notarize, because Homebrew installs the tarball without quarantine.
- Local Apple Silicon `cargo run` and `cargo test`, in any profile, go
  through `scripts/cargo_debug_signing_runner.sh`, which signs every
  executable it runs with the same certificate, without a secure timestamp so
  it works offline: `codex-router`, `agent-collaboration`, `agent-sessions`,
  and `board-debug-runtime` under
  `dev.shravansunder.<executable>.debug`, and test, example and helper
  binaries under `dev.shravansunder.test.<name>`. Never execute a freshly
  built binary unsigned: macOS verifies each new ad-hoc-signed executable,
  and nextest launches every test binary. Debug and released builds are different code identities on
  purpose: the debug Router keeps its own Keychain item, and approvals given
  to one never apply to the other. A debug build another process starts
  directly, such as the `--router-binary` a debug-host binary launches,
  bypasses the runner; sign it first with
  `scripts/cargo_debug_signing_runner.sh --sign-only <executable>...` (any
  built executable). Before running anything, the runner also signs every
  executable at the top of its profile directory (the files
  `CARGO_BIN_EXE_*` names), so tests that launch bin targets or copies of
  them start signed builds.
  When signing cannot happen (no certificate in the login keychain, a locked
  keychain) the runner refuses to run the executable on a developer Mac;
  only GitHub Actions runs it linker-signed.
- **Standing promotion (`RELEASE.md` §0.1):** The owner's standing orders:
  25 Dec 2026: *"you can restart it. when I say deploy it means do the whole
  process"* and *"you don't need my approval, there is a process to follow"*
  (typing fixed); 27 Dec 2026: *"I told you that you release when promotion
  passes"* and *"follow the process of promoting staging. it was always the
  goal"* (typing fixed). Once a merged change passes every required gate in
  [RELEASE.md](RELEASE.md) (CI, paired verification, independent review, Lead
  acceptance, and 100% PASS staging verification when Cloudflare/Central/web
  Workers are touched), promote and release end-to-end without pausing to ask
  the owner — including production Cloudflare cutover, GitHub release tag,
  Homebrew tap publish, `brew upgrade`, and restarting the production Router
  on each enrolled Mac (secondary Macs first) at a quiet moment. Stop to ask
  the owner only on a change or cutover that the owner has put on hold (for
  example, PQ2 cutover), a failed gate, a missing required proof needing a
  §3.7 Owner Waiver, a new/rotated production secret or key-custody mutation,
  or a 1-way data/contract break.

## Local Debug Boundaries

- Outside a passing [RELEASE.md](RELEASE.md) promotion or a direct owner
  request for the restart, never stop, restart, or replace the production
  Codex router process (local builds, tests, or installing a binary alone
  never authorize a restart). During a passing `RELEASE.md` promotion,
  restarting the production Router on each enrolled Mac at a quiet moment is
  covered by §0.1.

- Codex session state is normal Codex state. `codex-router sessions` reads
  `$HOME/.codex/state_5.sqlite` and `$HOME/.codex/sessions/*.jsonl` read-only;
  it must not redirect to a repo-local fake Codex home in debug builds.
- Router-owned runtime state is separate. Debug `cargo run -p codex-router-cli`
  defaults router state/secrets to `$HOME/.codex-router-debug`; installed or
  home-default runs use `$HOME/.codex-router`.
- The debug Codex profile lives in normal Codex home as
  `$HOME/.codex/codex-router-debug.config.toml` and points Codex at the debug
  router port. Keep this profile/config separate from router-owned state.
- `CODEX_ROUTER_DEBUG_APP_SERVER_SOCKET` is a debug-build-only override for
  real app-server acceptance. It must be an absolute socket path inside a
  dedicated owner-controlled directory because upstream Codex makes the socket
  parent private. It isolates the endpoint, not Codex home: upstream still
  serializes app-server startup per `CODEX_HOME`.

## Cargo Build Storage

- Periodically check `target/debug` size with `du -sh target/debug`, especially
  after dependency/toolchain changes or extensive build and test runs.
- When retained artifacts have grown substantially, run
  `cargo clean --workspace --profile dev` from the repository root. First
  confirm no active builds, tests, or running debug processes depend on those
  artifacts; defer cleanup if they do. Use `--dry-run` to preview removal.
- This removes rebuildable workspace debug artifacts, not account data or
  credentials. Subsequent builds may take longer. Do not clean after every
  build or stop production processes to make cleanup possible.
- During development, default to `cargo check -p <package>` and the narrowest
  relevant `cargo test -p <package> <test>`. Reserve workspace-wide builds and
  tests for the required completion gate; preserve every required gate.

## Terminal UI Layout

- Build every terminal UI with iocraft layout primitives. Use nested
  `View`s, flex growth/shrink, gaps, margins, padding, and separate `Text`
  children for alignment and spacing. Do not simulate layout with manually
  padded formatted strings or terminal-filling child panels.
- Keep navigation, content, flexible empty space, and bottom shortcuts as
  distinct iocraft siblings. Use a flex-growing spacer to pin shortcuts to the
  bottom while allowing detail panels to remain content-sized.

## SQLite And Rust Validation

- Use SQL CHECK constraints only for boolean storage (`0` or `1`). Do not
  encode enum/tag membership, string lengths, numeric ranges, or variant
  cross-field rules in database CHECK constraints.
- Enforce those rules through Rust enums, Serde, and validated domain
  constructors, both on incoming requests and when decoding stored rows.
  Reject invalid stored values explicitly; never silently coerce them.
- Keep primary keys, foreign keys, NOT NULL constraints, and unique indexes
  for relational integrity. SQLx checked queries validate SQL/schema
  compatibility; they do not replace domain validation.
- Keep evolving domain rules out of table definitions to avoid unnecessary
  SQLite table rebuilds. This rule does not authorize removing existing
  constraints or rewriting migrations outside the requested scope.

## Servers And HTTP

- `codex-router-proxy` uses hyper and tungstenite directly (`hyper`,
  `hyper-util`, `hyper-rustls`, `hyper-tungstenite`, `tokio-tungstenite`) for
  fast pass-through of model traffic and websockets. The harness connections
  (Codex app-server and native control, ACP providers, Claude Code peer
  messaging) also use `tokio-tungstenite` directly. Work on other surfaces
  does not change the proxy or the harness connections.
- Every other server uses axum, HTTP clients use reqwest, and MCP uses rmcp
  mounted on axum.

## Upstream Workarounds

- Log each fix we carry for an upstream library's defect in
  `docs/upstream-workarounds/`, with its evidence, how to recreate it, and the
  check that says it can be removed.
- Fork an upstream dependency, or pin a fork of one, only with the owner's
  explicit approval.

## Hotfixes

- **Classify severity first:** Distinguish active production or fleet
  emergencies (**P0**) and urgent broken-path regressions (**P1**) from
  ordinary feature work.
- **Prioritize immediately for remediation:** Start a P0/P1 hotfix at once,
  ahead of other work.
- **Ground truth before edits:** Inspect live runtime state, logs, and the
  owning code path, and capture a minimal reproduction of the failing behavior
  before changing code.
- **Surgical scope with real proof:** Keep the change bounded to the root cause
  without greenfield ceremony or unrelated cleanup. Preserve independent review
  ([REVIEW.md](REVIEW.md)) and real-path verification of the failing
  reproduction ([VERIFICATION.md](VERIFICATION.md),
  [verify-codex-router](.agents/skills/verify-codex-router/SKILL.md)).
- **Deploy immediately once verified:** Deploy the hotfix immediately as soon
  as it is verified to work and solve the issue, following
  [RELEASE.md](RELEASE.md) for staging, production, and local service restart
  boundaries, and verify the reproduction passes on the deployed runtime before
  closing.
