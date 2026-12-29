# Verification, tests, and public hygiene

Load this reference at the policy revision for `review/**`, `REVIEW.md`, `verification/**`, `crates/*-test-support/**`, `crates/node-test-fixture/**`, `crates/tailnet-verification-host/**`, `scripts/verification/tui/**`, `.agents/skills/**`, `.claude/skills/**`, `agent-skills/**`, `RELEASE.md`, `VERIFICATION.md`, `.github/**`, `scripts/**`, `docs/**`, any fallback path, or any behavioral change.

## 1. Proof matching the claim

General testing craft (choosing layers, writing falsifiable assertions, property-test reachability) lives in shared skills (`practices-testing`, `principle-write-tests-that-can-fail`). Check these repository rules here:

- **Design and feature checks ran.** Confirm [the preview](../../../../VERIFICATION.md#the-preview-first) (when applicable), the tests named by the design, and the matching [feature/component checks](../../../../VERIFICATION.md#which-features-to-check) ran against the candidate commit, with exact commands, exit codes, and observed results. A `notRun` or skipped row is never a pass; see [PROOF-REAL-01](../../../../REVIEW.md#proof-real-01-blocking-manual-rule) and [PREVIEW-01](../../../../REVIEW.md#preview-01-blocking-manual-rule).
- **Tests can fail for the wrong behavior (`D192`).** For each added or modified high-risk guard (authorization, approvals, custody, enrollment, timing, dual-host parity, stored-row validation), check that behavioral positive and negative tests exercise the real guarded boundary — static/literal scans do not prove runtime refusal. Never clone, break, recompile, and restore product code to demonstrate sensitivity (`D192`).
- **Local fixtures stay local.** Unit, Hegel/`proptest`, `turmoil`, and local `workerd` runs prove local deterministic behavior only — never hosted Cloudflare, separate-Mac, or live-provider acceptance.

## 2. Rust test layout and hygiene (`AGENTS.md`)

- Unit tests sit beside implementation in `*_test.rs`; public API tests live in `tests/integration/main.rs`; whole-process startup journeys live in `tests/e2e/main.rs`; crates set `autotests = false` with `tests/README.md`.
- Shared test helpers live in `*-test-support` (`publish = false`, `[dev-dependencies]` or another `*-test-support` crate only) or behind a non-default `test-support` feature. Never `#[path]` into another crate or widen a production API with `pub` solely for tests.
- Self-reexec child selectors derive from `module_path!` and fail loudly on zero matches. Process-journey and `workerd` runs must show zero `LEAK` lines (`CI Gate` checks this).

## 3. Automated `review/`, apparatus packages, and `verify-codex-router` upkeep

- **`REVIEW.md` and `review/**` edits:** preserve `R001`–`R004` markers and pass isolated credential-free checks (`env -u OPENROUTER_API_KEY`: `pnpm --dir review install --frozen-lockfile`, `check`, `lint`, `format:check`, `test`, and `sunstack lint --config review/sunstack.lint.json --check`). For combined policy + Rust edits, follow [REVIEW.md, Where the rules are read from](../../../../REVIEW.md#where-the-rules-are-read-from).
- **Apparatus packages (`verification/**`, `scripts/verification/tui/**`, `providers/claude-acp/**`):** confirm the matching package checks (`check`/`typecheck`, `lint`, `format:check`, `test`, plus `test:workerd` for `verification/targets/**` and `build:check` for `providers/claude-acp`). Apparatus checks prove tooling hygiene, not product behavior.
- **`verify-codex-router` upkeep:** keep feature pages under `.agents/skills/verify-codex-router/references/feature-*.md`, runnable component checks in `references/component-checks.md`, and unrun routes in `references/open-routes.md` truthful. Never drop or falsely mark closed an unrun route in `references/open-routes.md` without real-target proof.

## 4. Three-surface public/privacy hygiene and skills

- **Inspect all three surfaces:** added diff lines (`git diff <policy-revision>..<target> -U0`), commit messages (`git log --format=fuller <policy-revision>..<target>`), and the PR description (if no PR body exists yet, record PR-description hygiene as open). Run a regex scan as a lead generator **and** review manually:

  ```sh
  PATTERN='/(Users|home)/[^/ ]+/|op:/{2}|BEGIN [A-Z ]*PRIVATE KEY|\b[0-9a-f]{32}\b|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|\.workers\.dev|\.ts\.net|bearer [a-z0-9._-]{20,}'
  git diff <policy-revision>..<target> -U0 | grep -E '^\+' | grep -nEi "$PATTERN"
  git log --format=fuller <policy-revision>..<target> | grep -nEi "$PATTERN"
  ```

  - **Blocking:** local user paths, credential/secret-manager URIs, private keys, bearer tokens, Cloudflare account/database IDs, deployed private hostnames, real machine names, internal session IDs, or raw `review-checks.ts` output (absolute paths). Deterministic synthetic test UUIDs and public repo identifiers already committed in `AGENTS.md` / `scripts/cargo_debug_signing_runner.sh` are fine.
- **Skill symlinks and frontmatter (`.agents/skills/**`, `.claude/skills/**`, `agent-skills/**`):** every Claude-exposed repo skill has a Git mode `120000` relative symlink `.claude/skills/<name>` -> `../../.agents/skills/<name>` resolving strictly inside the repo, valid YAML frontmatter (`name` matches folder), and resolving links/anchors.
- **Runtime leftovers:** keep `/target/`, `/.nextest/`, `/tmp/`, `/.wrangler/`, `.cloudflare/`, `.hegel/`, `*.log`, credentials, and private evidence out of Git.
