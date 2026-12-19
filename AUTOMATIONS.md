# AUTOMATIONS.md

The index of automated workflows in this repository: what each job proves, what
it leaves to local proof, how a failure shows, and which skill owns diagnosis
and repair. Procedures live in the skills, not here.

CI is `.github/workflows/ci.yml` (`Validate changes`) on every pull request and
every push to `main`. `Select CI plan` decides which later jobs run; `CI Gate` is
the single required check. No CI job runs the Apple Silicon debug Host, the
Keychain, signed local builds or live provider journeys; those need local proof
through `verify-codex-router`.

| Workflow and job | Trigger | Evidence and limits | Failure signal | Owning skills |
| --- | --- | --- | --- | --- |
| `ci.yml` · `Select CI plan` | Every PR and `main` push | Path precheck, then Cargo workspace graph closure (`select-ci-plan.ts`), chooses the mode (`docs`, `ts_only`, `scoped`, `full`) and the package selection. Proves no code; a wrong plan under-runs every later job. | Job fails, or `CI Gate` reports an invalid mode | `review-codex-router`, `debug-investigation` |
| `ci.yml` · `Checks, SQLx and E2E` | Plan selects TypeScript, Rust or E2E | TypeScript verification, TUI and `review/` checks. `check-agent-skills-drift.ts` checks stale guidance and top-level CLI examples on TypeScript and Rust plans. Rust checks cover fmt, clippy, file size, `cargo deny`, `cargo audit` and the test-support closure warning. The job also checks SQLx offline metadata against native migrations and runs deterministic local process E2E on Linux with a `LEAK` guard. | Failing step; `rust-local-e2e-failures` artifact | `sunstack-review-checks`, `verify-codex-router`, `debug-investigation` |
| `ci.yml` · `Variants, Native Guard and Cycles` | Plan selects Rust | Specta kept out of production graphs; crate layer boundaries; module-cycle ratchet (full, or edited crates when scoped); `codex-router` variants and install shape; native fixture-SQL guard; quota-reset terminal integration when selected. Linux host only. | Failing step names the graph, layer, cycle or guard | `review-codex-router`, `debug-investigation` |
| `ci.yml` · `Build workspace tests` | Plan selects tests | Wire-contract tests and standalone `--features wire-export` checks for selected packages; command-authority doctests and the runtime crypto ports' `compile_fail` doctest (no deterministic-nonce seal without `test-support`); nextest archive; `select-test-shards.ts` fails an unexpected empty suite, an empty full run or an empty cutover selection. | Failing step; no archive means no shards run | `review-codex-router`, `debug-investigation` |
| `ci.yml` · `Build Central Worker WASM bundles` + `Central Worker workerd (1/2, 2/2)` | Plan selects Worker | Production `--no-default-features` and `link` bundles built without test features and checked by `check-central-worker-bundle.ts production`; test-support bundles run storage boundary conformance in local `workerd`. Not hosted Cloudflare, hibernation timing or billing. | Failing step; a `LEAK` line; a surviving `workerd` process | `review-codex-router`, `verify-codex-router` |
| `ci.yml` · `Test Rust workspace (n/N)` + `CI Gate` | Runnable tests selected; gate always runs | Nextest partitions of the archive (non-empty slices only) and the isolated default Router port cutover on its shard; `CI Gate` checks every job the plan required. | Failed partition, or `CI Gate` naming the job | `sunstack-review-checks`, `debug-investigation` |
| `release.yml` · `Apple Silicon release` + `Homebrew tap` | Manual `workflow_dispatch` from `main` with `tag=v<version>` and `dry_run` | Checks the tag is on `main` and matches the version; tests the optimized provider transport; rejects test-only features; signs with the Developer ID identity; publishes the asset; updates the tap and checks the install. Never restarts the running production Router. | Failed step; missing release asset or tap update | `verify-codex-router`, `debug-investigation` |

Owning skills: [`review-codex-router`](.agents/skills/review-codex-router/SKILL.md),
[`sunstack-review-checks`](.agents/skills/sunstack-review-checks/SKILL.md),
[`verify-codex-router`](.agents/skills/verify-codex-router/SKILL.md) and
`sunstack-dev:debug-investigation`.

Changes confined to `agent-skills/`, `docs/agent-guidance/` and `.agents/skills/`,
including changes mixed with ordinary docs, select `ts_only` so the drift
check runs without Cargo. A change to the guard itself selects the Rust checks
through the workflow's guard-input routing. The two CLI crates' Rust tests
check the guard's `cli-subcommands.json` against the command dispatchers.

## Checking CI or triaging a failure

- Compare what the selected jobs prove with the proof the change requires; name
  any local Apple Silicon or live-target proof CI cannot supply.
- Load the owning skill for the failing job before diagnosing or repairing it.
- Update this file in the same change whenever a workflow job is added,
  renamed, removed or changes what it proves.
