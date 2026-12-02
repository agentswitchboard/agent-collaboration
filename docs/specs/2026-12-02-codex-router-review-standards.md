# Design Specification: `REVIEW.md` Extension & `review-codex-router` Skill (`codex-router`)

- **Date:** 2026-12-02
- **Branch:** `feat/review-standards` (from `origin/main` @ `17e3897c2540eb8f07ec6c59cd5dc1817a3d8d50`)
- **Governing Sources:**
  - `AGENTS.md`
  - `REVIEW.md` (existing `@sunstack/sdk` automated rulebook with `<!-- R001 -->`..`<!-- R004 -->`)
  - `review/README.md`, `review/sunstack.lint.json`, `review/rules/review.rules.json`
  - `.agents/skills/sunstack-review-checks/SKILL.md`
  - `.agents/skills/verify-codex-router/SKILL.md`
  - `.github/workflows/ci.yml`
  - `Cargo.toml`, `architecture/README.md`, `architecture/module-cycle-baseline.json`
  - `docs/upstream-workarounds/uw-21-croner-jiff-0-2-seam.md`
- **Allowed Write Scope (Strict Non-Overlap):**
  - `REVIEW.md` (preserving ALL existing `<!-- R001 -->`..`<!-- R004 -->` rule statements, markers, examples, and `review/` sections intact!)
  - `.agents/skills/review-codex-router/SKILL.md`
  - `.agents/skills/review-codex-router/references/**`
  - `.claude/skills/review-codex-router` (Git mode `120000` relative symlink `../../.agents/skills/review-codex-router`)
  - `docs/specs/2026-12-02-codex-router-review-standards.md`
- **Forbidden Paths:** Zero edits to `crates/**`, `review/**`, `verification/**`, `.agents/skills/verify-codex-router/**`, `.agents/skills/sunstack-review-checks/**`, `.github/**`, `Cargo.toml`, `Cargo.lock`, `AGENTS.md`, `.sqlx/**`, or any other worktree.

---

## 1. Architecture & Responsibility Split

1. **`REVIEW.md` (repo root, extended without disturbing `@sunstack/sdk` markers):**
   - Resolved from the trusted base revision (`<merge-base>` / `origin/main`) together with `AGENTS.md`, `.agents/skills/review-codex-router/SKILL.md`, `.agents/skills/review-codex-router/references/*.md`, `review/sunstack.lint.json`, and `review/rules/review.rules.json` (`git show <merge-base>:<path>`), so a PR cannot lower its own bar or execute candidate-owned review tooling with reviewer credentials.
   - Enumerates changed paths via `git diff --no-renames --name-only <merge-base>..<target>` so cross-crate moves retain source-crate lenses and gates.
   - **Preserves verbatim** all four existing rule statements and hidden markers (`<!-- R001 -->`, `<!-- R002 -->`, `<!-- R003 -->`, `<!-- R004 -->`), their Good/Bad/Not-flagged examples, `What a nudge means`, `Running the checks`, and `Adding a rule` so `review/` tests and `sunstack lint --config review/sunstack.lint.json --check` remain 100% green.
   - Adds concise base-branch rubric locking, proposed-policy & first-introduction handling, a unified changed-path routing table covering all 104 crates under `crates/` plus `prototypes/ux_prototype` (105 workspace members) + all non-crate surfaces + a catch-all fallback row, core blocking invariants summary, required proof report checklist, intentional non-findings, two worked historical routing examples (`0464cf2e0` PR #498 and `17e3897c2` PR #499), and Blocking vs Non-blocking severity criteria.
2. **`.agents/skills/review-codex-router/SKILL.md` + 3 focused `references/`:**
   - Valid portable YAML frontmatter (`name: review-codex-router`, double-quoted concise trigger `description`).
   - Clean authority boundary: `role-reviewer` retains check selection, independence, and final report ownership; `sunstack-review-checks` owns running `node review/src/review-checks.ts` and evaluating nudges; `verify-codex-router` owns driving live debug-target journeys. Conflicts are reported explicitly.
   - Surface-aligned loader in `SKILL.md` routing to 3 focused references (loaded from `<merge-base>`):
     - `references/architecture-and-runtime.md`: Time/determinism (`R001`–`R003`, `RuntimeClock`, `jiff 1.0.1` + `jiff-tzdb = "=1.0.0"` + `UW-21` `croner_seam.rs`), host thinness (`R004`), module-cycle ratchet & crate layer policies, Rust/Clippy/file-size/UUIDv7/HTTP/no-Python/clean-start rules, workspace feature-unification hazard (`keychain-test-guard`), debug signing & production-Router safety, and `iocraft` TUI layout + input-ownership gates.
     - `references/storage-and-central-parity.md`: SQLite boolean-only `CHECK` + Rust domain validation on ingress & stored-row decode, `.sqlx/**` offline metadata (`prepare-sqlx.ts --check`), clean-start migrations, Tokio vs Cloudflare Worker/DO dual-host parity (`collaboration-central-core`, `wasm32-unknown-unknown`, `check-central-worker-bundle.ts`, `check-central-native-artifacts.ts`, `workerd` conformance + `LEAK`/surviving-process checks), and `wire-export` TypeScript contract parity (keeping `specta` out of production graphs).
     - `references/verification-and-hygiene.md`: Full 5-tier verification pyramid (explicit accounting for all 5 tiers with proof, justified N/A, or named gap), Hegel (`hegeltest = "=0.52.6"`) / `proptest` campaign reachability vs standalone witnesses, `turmoil = "=0.7.2"` simulation, behavioral red/restore for added or modified high-risk guards, Rust test layout & ownership (`*_test.rs`, `autotests = false`, `tests/integration/main.rs`, `tests/e2e/main.rs`), `verify-codex-router` upkeep (preserving open/draft journeys), `review/` automated checks discipline, and privacy/redaction hygiene across diff, commit messages, and PR description.
3. **`.claude/skills/review-codex-router`:**
   - Relative symlink `../../.agents/skills/review-codex-router` matching `.claude/skills/sunstack-review-checks` and `.claude/skills/verify-codex-router`, resolving strictly inside the repository.

---

## 2. Ground-Truth Anchor Contract (Base `origin/main` @ `17e3897c2` + HEAD Self-References)

Every pre-existing file path, crate name, CI job/step, script name, and contract literal cited in `REVIEW.md` and `.agents/skills/review-codex-router/**` MUST genuinely exist on `origin/main` (`17e3897c2540eb8f07ec6c59cd5dc1817a3d8d50`), and every head self-reference (`REVIEW.md`, `.agents/skills/review-codex-router/**`, `.claude/skills/review-codex-router`) MUST resolve at `HEAD` — never cite unmerged branch files as already present:

- **Automated review rulebook & tooling:**
  - `REVIEW.md` (`<!-- R001 -->`..`<!-- R004 -->`), `review/README.md`, `review/sunstack.lint.json`, `review/rules/review.rules.json`, `review/src/review-checks.ts`, `review/package.json` (`check`, `lint`, `format:check`, `test`), `.agents/skills/sunstack-review-checks/SKILL.md`
- **Time, architecture & crate boundaries:**
  - `crates/router-clock`, `crates/agent-automation/src/timing_calculation/croner_seam.rs` (`docs/upstream-workarounds/uw-21-croner-jiff-0-2-seam.md`, `jiff = "=1.0.1"`, `jiff-croner = { package = "jiff", version = "=0.2.37" }`, `jiff-tzdb = "=1.0.0"`)
  - `crates/codex-router-host`, `crates/workspace-architecture-check/tests/integration/crate_layers.rs`, `architecture/module-cycle-baseline.json`, `architecture/README.md`
  - `verification/tooling/check-rust-file-size.ts` (`maximumPhysicalLines = 1000`)
  - `verification/tooling/check-tui-input-ownership.ts` (`agent-session-tui`, `agent-router-quota-tui`, `agent-collaboration-tui`)
  - `crates/codex-router-cli/Cargo.toml` (`keychain-test-support`, dev-dep `codex-router-secret-store` with `keychain-test-guard`), `crates/codex-router-secret-store/src/data_key_custody.rs` (`#[cfg(not(any(test, feature = "keychain-test-guard")))]`), `scripts/cargo_debug_signing_runner.sh` (`--sign-only`)
- **Storage, SQLx, Central parity & wire contracts:**
  - `.sqlx/`, `verification/tooling/prepare-sqlx.ts` (`--check`)
  - `crates/collaboration-central-core`, `crates/collaboration-central-tokio`, `crates/collaboration-central-cloudflare`, `crates/collaboration-central-conformance`, `crates/sqlx-durable-object-core`, `crates/sqlx-durable-object`, `crates/central-storage`, `crates/fleet-storage-schema`, `crates/fleet-store-sqlx`
  - `verification/tooling/check-central-worker-bundle.ts`, `verification/tooling/check-central-native-artifacts.ts`
  - `.github/workflows/ci.yml` jobs: `static` (`Static validation`), `architecture` (`Workspace module cycles`), `metadata` (`SQLx metadata validation`), `variants` (`Rust binary variants and install shape`), `test` (`Test Rust workspace (1-4/4)`), `e2e` (`Rust local end-to-end`), `wasm` (`Central Worker build and local workerd conformance (1-2/2)`), `prune-caches`
- **Verification & historical dry-run targets:**
  - `hegeltest = "=0.52.6"` (`hegel` alias), `proptest = "1.11.0"`, `turmoil = "=0.7.2"`
  - `crates/fleet-schedules/src/s4b_run_machine_property_test.rs`, `crates/fleet-wakes/src/s4a_wake_machine_property_test.rs`
  - `verification/`, `scripts/verification/tui/`, `providers/claude-acp/`, `.agents/skills/verify-codex-router/SKILL.md`
  - Historical merged M2 commits on `origin/main`: `0464cf2e0` (PR #498 `notices/DEL-01`, 62 paths) and `17e3897c2` (PR #499 `schedules-and-runs/DEL-02`, 18 paths)

---

## 3. Verification Criteria

1. Every cited pre-existing file path, crate name, CI job, script name, and contract literal matches `origin/main` (`17e3897c2`) verbatim, and every head self-reference resolves at `HEAD`.
2. Existing `REVIEW.md` markers (`<!-- R001 -->`..`<!-- R004 -->`) and automated rulebook semantics remain intact, and ALL `review/` checks exit `0`:
   - `pnpm --dir review install --frozen-lockfile`
   - `pnpm --dir review run check`
   - `pnpm --dir review run lint`
   - `pnpm --dir review run format:check`
   - `pnpm --dir review run test`
   - `sunstack lint --config review/sunstack.lint.json --check`
   *(No workspace-wide `cargo build` or `cargo test --workspace` — disk conservation guard.)*
3. `.claude/skills/review-codex-router` is Git mode `120000` relative symlink `../../.agents/skills/review-codex-router` resolving strictly inside the repository, and `.agents/skills/review-codex-router/SKILL.md` has valid portable YAML frontmatter.
4. Public/privacy redaction scan + manual review across the full diff, all commit messages, and the proposed PR description returns zero actionable disclosures.
5. Historical `--no-renames` source dry runs against `0464cf2e0` (PR #498, 62/62 paths) and `17e3897c2` (PR #499, 18/18 paths) — plus 104/104 crate coverage and rubric/verification/rename spot-checks — route every changed path cleanly to real invariants without false positives or unsatisfiable proof demands.
