# Verification pyramid, guard proofs, and public hygiene

Load this reference from `<merge-base>` when a change touches any test (`*_test.rs`, `crates/*/tests/**`), test-support or harness crate (`crates/*-test-support/**`, `codex-router-debug-hosts`, `codex-router-quota-reset-test-harness`, `node-test-fixture`, `switchboard-central-link-test`, `tailnet-verification-host`), `review/**`, `REVIEW.md`, `verification/**`, `scripts/verification/tui/**`, `providers/claude-acp/**`, `.agents/skills/**`, `.claude/skills/**`, `agent-skills/**`, `.github/**`, `scripts/**`, `protocol-schemas/**`, `docs/**`, or any fallback path. Also load it for **any behavioral or guarded product change**, even when no test or driver file was edited.

## 1. The five-tier verification pyramid

All five tiers must be **declared up front in the design before implementation**. Map the PR's behavioral claims across **all five tiers** below. Every tier must be explicitly accounted for as observed proof at that real boundary, a justified N/A with applicability rationale (for example, a pure state-machine slice with no host wiring yet), or a named tool/platform/real-entry/generated-E2E/cold-start gap. Silently omitting a tier or moving real-boundary coverage into a mocked layer is Blocking.

| Tier | What it proves | Live mechanism on `origin/main` | Primary lane |
| --- | --- | --- | --- |
| 1. Thin core unit | Pure domain rules, encoders/decoders, error handling, edge boundaries | Colocated `*_test.rs` beside each implementation module | `cargo nextest run -p <crate> --lib` / `Build workspace tests` + `Test Rust workspace (k/N)` |
| 2. Pure PBT (`hegel` / `proptest`) | State-machine invariants, boundary math, and sequence rules over generated inputs with zero host | `hegel = { package = "hegeltest", version = "=0.52.6", features = ["static-engine"] }` (e.g., `crates/fleet-schedules/src/s4b_run_machine_property_test.rs`, `crates/fleet-wakes/src/s4a_wake_machine_property_test.rs`) and `proptest = "1.11.0"` | `cargo nextest run -p <crate>` / `Build workspace tests` + `Test Rust workspace (k/N)` |
| 3. Stateful integration PBT, `turmoil` sim & local conformance | Stateful `hegel`/`proptest` campaigns over **real SQLite + Tokio**, deterministic `turmoil` network/WS/eviction/wake/notice simulation, and Tokio vs `workerd` conformance parity | Stateful `hegel`/`proptest` integration suites in `tests/integration/main.rs` over real SQLite + Tokio, `turmoil = "=0.7.2"` (`acp-client-runtime`, `switchboard-approval-holder`, `switchboard-central-link-test`), `collaboration-central-conformance` | `Test Rust workspace (k/N)`, `Build Central Worker WASM bundles` + `Central Worker workerd (1-2/2)` (zero `LEAK`) |
| 4. Real built-entry multi-process E2E, generated E2E & multi-Mac/staging E2E | Real built-entry multi-process journeys entering the product at its contractual door, generated/randomized E2E scenarios, and separate-Mac / Tailnet / staging interactions (a single-Mac change with a real built public entry cannot be marked Tier 4 N/A merely because no staging or second Mac is involved — check whether local E2E enters the built product at the contractual door vs fixture-only proof, and name missing real-entry or generated E2E as explicit gaps) | `agent-collaboration` `tests/e2e/main.rs`, `codex-router-debug-hosts` `e2e`, `codex-router-tailnet-verification-host` (`crates/tailnet-verification-host/README.md`), `verification/run.ts --staging-message` | `Checks, SQLx and E2E` step `Run deterministic local process journeys` (zero `LEAK`), explicit commissioned staging/Tailnet runs (never implied by local fixtures) |
| 5. Cold-start `verify-codex-router` journeys | Declared signed debug Router + owning Host + real provider/TUI/SQLite reopen/cleanup driven **cold** before closing an affected journey's shipped scope (record any unrun cold-start proof as an explicit gap) | `verification/observations/**`, `scripts/verification/tui/**`, `.agents/skills/verify-codex-router/SKILL.md` | Separate Verifier run with private evidence |

## 2. Hegel / `proptest` campaign reachability and `turmoil` simulation

- For bounded state, inspect a reached limit and the first overflow. Compare the result with an independent oracle. A campaign shorter than the capacity needs a populated starting state.

- **Campaign reachability is mandatory.** In stateful or multi-branch `hegel` (`#[hegel::test]`, `hegeltest = "=0.52.6"`) and `proptest` suites, generators can starve rare transitions (e.g., stale-attempt delivery, expiry edge, retry-window cutoff, exclusive-thread refusal) so a green suite silently tests only trivial branches.
  - Require **campaign-recorded reachability observations** from the configured generated campaign itself proving generated sequences actually hit each claimed rule and its accepting, timing, fault, and refusal boundaries.
  - **Standalone deterministic witnesses do NOT substitute for campaign reachability.** Unit/example tests (like `s4b_run_machine_window_test.rs` alongside `s4b_run_machine_property_test.rs`) are targeted oracles, not proof that the property campaign reaches those states.
  - When adding branches or rules to an existing property machine, check that existing rules are not starved below meaningful reachability.
- **Deterministic simulation (`turmoil = "=0.7.2"`).** Network, WebSocket, disconnect, lease/approval holder, and link-custody simulations must drive `turmoil` and injected `RuntimeClock` deterministically — zero wall-clock sleeps (`R001`–`R002`).
- **Local fixtures stay local.** Passing Tiers 1–3 with controlled Central, fake/fixture ACP providers, or local `workerd` never proves hosted Cloudflare, separate-Mac Tailnet, or live Claude/Codex/Cursor provider behavior.

## 3. Behavioral red/restore for added or modified high-risk guards

For [custody, signing and session changes](di-and-pq-cryptography.md), identify each affected guard and its failing and restored observations. Match the executed case names to the production feature set.

- **Static checks are not behavioral proof.** Distinguishing evidence classes is mandatory:
  - *Static / stored-literal checks* (grep scans, constant-equality tests, `check-rust-file-size.ts`, `check-central-worker-bundle.ts`, `prepare-sqlx.ts --check`, `crate_layer_policy.rs`) prove structural properties or literal values — not runtime rejection of bad behavior.
  - *Behavioral mutants* keep literals/schemas intact while mutating the runtime check or guard (e.g., dropping a deadline check, skipping an authorization/custody/lease check, weakening a stored-row validation error into coercion, or omitting a replay/dedup check) and prove the claimed test suite fails with the expected behavioral assertion.
- **Requirement.** For **each distinct added or modified high-risk guard (or equivalent failure class)** (authorization, approval holding, secret/keychain custody, machine enrollment, schedule/wake deadlines, exclusive-thread ownership, handover fairness, dual-host parity, or stored-row validation), require **observed behavioral red** at the expected assertion and **green restore** back to the clean tree. Changing two independent guards (for example, a schedule deadline guard and an exclusive-thread guard) requires challenging both failure paths; a single witness may cover multiple guards only if its receipt demonstrates each distinct changed failure path.
  - For approval guards covered by the repository witness harness, use `verification/tooling/verify-approval-guards.ts` and `verification/tooling/approval-guard-witnesses.json` (the manifest on `<target>` is the source for its groups and sites, including `sealed_by_invariant` and distinct fault-model sites; re-run affected guard groups whenever those files or guarded sites change). Because the harness can exit `0` with `sealed_by_invariant` rather than an observed failing test, always inspect the per-site receipt against the actual behavioral red/restore requirement.
  - `scripts/tooling/rust-diagnostics.sh mutants <package> <file>` accepts **only** `codex-router-selection` or `collaboration-protocol` in mutation mode (other packages — including `codex-router-state`, `fleet-schedules`, or `switchboard-message-custody` — exit `2`). For packages outside that two-package allowlist, use `verify-approval-guards.ts` when covered or run a focused manual scratch behavioral mutant + clean restore.
  - A setup error, compile error, wrong assertion, or zero executed tests does not count as an observed red. A behavioral guard claim backed only by static/stored-literal checks is Blocking.

## 4. Rust test layout, ownership, and process-leak hygiene

Check against `AGENTS.md` ("Rust Test Layout" and "Test Ownership And Proof"):

- **Placement & aggregates.**
  - Private implementation tests live in sibling `*_test.rs` files.
  - Public API tests live in `tests/integration/main.rs`; whole-process startup journeys live in `tests/e2e/main.rs`.
  - Every crate sets `autotests = false`, declares at most one nonempty `integration` target and one nonempty `e2e` target (zero loose `tests/*.rs` targets and zero empty aggregates), and keeps `tests/README.md` describing each target's contract.
  - Test files obey the 1000-line physical file limit (`check-rust-file-size.ts`).
- **Shared test code & production isolation.**
  - Code shared by two or more crates lives in a `*-test-support` crate (`publish = false`) or behind the owning crate's non-default `test-support` feature.
  - Never `#[path]` into another crate.
  - **Named `*-test-support` crates (`publish = false`)** may appear only in `[dev-dependencies]` or inside another crate whose own name ends in `-test-support` (`AGENTS.md`, `test_support_policy.rs`; a general debug-apparatus crate such as `codex-router-debug-hosts` does not qualify for a normal or optional dependency on a named `*-test-support` crate).
  - See the [test-feature rules and exception in REVIEW.md](../../../../REVIEW.md#core-blocking-invariants). Never widen a production API with `pub` solely for a test.
- **Self-reexec & process cleanup.**
  - Self-reexec child test selectors derive from `module_path!`, and relaunched child tests fail loudly when their selector matches nothing using the child's actual success signal.
  - `Checks, SQLx and E2E` (`Run deterministic local process journeys` covering `agent-collaboration` `e2e` and `codex-router-debug-hosts` `signin-test-support` `e2e`) and `Central Worker workerd` integration runs must report zero `LEAK` lines.
  - Moving or refactoring tests must preserve all ignores, scheduling groups, priorities, deadlines, per-case process isolation, and zero-match checks.

## 5. Automated `review/` checks, apparatus packages, and `verify-codex-router` upkeep

- For a nextest timeout increase, compare the same case and profile on base and target before attributing a slowdown to infrastructure. Check the diagnostics wrapper's environment, including `CCACHE_DISABLE=1` where required, before interpreting absent output.
- Reconstruct ordering from the full CI run, including setup, cancellation and skipped steps. Failed-only excerpts cannot establish which gate ran first. Separate credential-free apparatus results from keyed nudges.

- **Automated `review/` checks (`review/**`, `REVIEW.md`).**
  - Any edit to `REVIEW.md` or `review/**` must preserve all four rule markers (`R001`–`R004`), their rule statements, and examples (unless a rule is deliberately revised via the measured process in `REVIEW.md#adding-a-rule`) and pass:
    ```sh
    pnpm --dir review install --frozen-lockfile
    pnpm --dir review run check
    pnpm --dir review run lint
    pnpm --dir review run format:check
    pnpm --dir review run test
    sunstack lint --config review/sunstack.lint.json --check
    ```
  - **Authoritative Rust `R001`–`R004` review (two-branch rule):**
    - On **normal Rust PRs** (`REVIEW.md`, `review/**`, and `.agents/skills/sunstack-review-checks/**` unchanged), confirm `node review/src/review-checks.ts` ran (via `<merge-base>`'s `sunstack-review-checks`) and every `finding`, `uncertain`, `unavailable`, `incomplete`, and `not reached` item has an explicit reviewer decision and rationale.
    - On **combined policy/runner + Rust PRs** (`REVIEW.md`, `review/**`, or `.agents/skills/sunstack-review-checks/**` modified alongside Rust files under `crates/`), this branch **replaces and supersedes** the normal candidate-checkout command gate (taking precedence over `REVIEW.md`'s preserved `## Running the checks`). **Never execute candidate-owned `review/**` tooling with reviewer credentials (`OPENROUTER_API_KEY`).** Satisfy authoritative Rust `R001`–`R004` coverage with either (a) the trusted `<merge-base>` runner/rulebook/instructions or (b) a complete manual audit of every changed Rust file against `<merge-base>`'s `R001`–`R004`, producing a manual audit receipt plus explicit candidate command `N/A` (superseded by trusted-base policy); scope candidate `review/**` validation strictly to isolated credential-free apparatus checks (`env -u OPENROUTER_API_KEY`), and report trusted-base coverage separately from the proposed-policy check.
- **Apparatus packages (`verification/**`, `scripts/verification/tui/**`, `providers/claude-acp/**`).**
  - Report the matching package checks (`check`/`typecheck`, `lint`, `format:check`, `test`, plus `test:workerd` for `verification/targets/**` and `build:check` for `providers/claude-acp`).
  - Apparatus checks prove tooling hygiene only — never product behavior.
- **`verify-codex-router` upkeep.**
  - When a runnable journey or driver changes, update its row and reference under `.agents/skills/verify-codex-router/`. Drive any affected living journey **cold** against the declared target before closing its shipped scope; record any unrun cold-start proof as an explicit gap rather than marking shipped scope closed.
  - **Never drop or falsely mark closed any open or draft journey** when closing an unrelated slice. Preserve the explicit draft/open/unavailable status of unverified surfaces in `.agents/skills/verify-codex-router/SKILL.md` (including draft `Schema audit`, `D1 auto mode`, `Restore recovery`, `Ordinary MCP control`, `Private Tailnet`, `Selected-machine actions (R16)`, `Native Claude background launch (R15)`, `Durable Object hibernation` C2 target, unexecuted `Codex vs Router comparison (O5)`, unavailable `Cross-machine`, open `Codex ACP` cases, and staging-only `Central staging` obligations) until shipped behavior and declared-target proof exist together.

## 6. Three-surface public/privacy hygiene, skills, and runtime leftovers

- Match PR counts and timings to the tested head SHA. Check the diff, commit messages, PR text and attached screenshots for private repository names, deployment labels, organization identifiers and hostnames.

- **Redaction across ALL THREE surfaces.** Inspect:
  1. **Added diff lines:** `git diff <merge-base>..<target> -U0`
  2. **Commit messages:** `git log --format=fuller <merge-base>..<target>`
  3. **Proposed PR description** (when reviewing a branch before a PR description exists, record PR-description review explicitly as an **open hygiene check** rather than marking PR hygiene complete).

  Run the regex scan as a lead generator **and** perform mandatory manual review (arbitrary machine hostnames, internal account labels, or private URLs do not match one fixed pattern):

  ```sh
  PATTERN='/(Users|home)/[^/ ]+/|op:/{2}|BEGIN [A-Z ]*PRIVATE KEY|\b[0-9a-f]{32}\b|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|\.workers\.dev|\.ts\.net|bearer [a-z0-9._-]{20,}'
  git diff <merge-base>..<target> -U0 | grep -E '^\+' | grep -nEi "$PATTERN"
  git log --format=fuller <merge-base>..<target> | grep -nEi "$PATTERN"
  ```

  - **Blocking:** local user paths, credential/secret-manager URIs, private keys, bearer tokens, Cloudflare account/database IDs, deployed private hostnames, real machine names, personal data, internal agent/session IDs, or raw `review-checks.ts` output (which prints absolute local paths) in any of the three surfaces.
  - Synthetic test UUIDs (e.g., deterministic test fixtures) and public repo identifiers already committed in `AGENTS.md` / `scripts/cargo_debug_signing_runner.sh` are acceptable when intentional.
- **Skill symlinks & frontmatter (`.agents/skills/**`, `.claude/skills/**`, `agent-skills/**`).**
  - Every repo skill under `.agents/skills/<name>` exposed to Claude Code has a Git mode `120000` relative symlink `.claude/skills/<name>` targeting `../../.agents/skills/<name>` and resolving strictly inside the repository:
    ```sh
    readlink .claude/skills/<name>
    [ "$(realpath .claude/skills/<name>)" = "$(realpath .)/.agents/skills/<name>" ] && echo intended-link
    ```
    An absolute link, a link escaping the repo, or a copied directory is Blocking.
  - `SKILL.md` frontmatter parses cleanly with YAML (`name` matches folder name, `description` is a valid YAML string trigger sentence, quoted or plain). Every pre-existing file path, crate, CI job, script, or literal cited in a skill must exist at `<merge-base>` (`origin/main`), and every head self-reference must resolve at `<target>`.
- **Runtime leftovers.** Keep `/target/`, `/.nextest/`, `/tmp/`, `/.wrangler/`, `.cloudflare/`, `.hegel/`, `*.log`, credentials, and private verification screenshots/evidence outside Git (`.gitignore`).
