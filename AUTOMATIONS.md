# AUTOMATIONS.md

The index of automated workflows in this repository: what each job proves, what
it leaves to local proof, how a failure shows, and which skill owns diagnosis
and repair. Procedures live in the skills, not here.

Every pull request and push to `main` starts **Validate changes**. Pushes to
`main` run the full plan. **CI Gate** checks the selected jobs inside the
workflow. Requiring it in the branch ruleset is a separate configuration step.
Linux CI does not exercise signed Apple Silicon debug builds, Keychain access,
live providers or hosted Cloudflare behavior.

## Validation jobs in `ci.yml`

A full run starts up to eight jobs in Wave 1. As the two archives arrive,
Wave 2 starts up to six Rust workspace test shards, six workerd partitions
and `worker-ts`. With `test-builder` on Ubicloud, that gives Wave 2 up to
13 GitHub Free jobs (6+6 plus `worker-ts`). Plan for roughly 15 concurrent
jobs total when the waves overlap. Concurrent pull requests can queue when
the available runner pool is smaller.

| Job | When it runs | What to check on failure |
| --- | --- | --- |
| Select CI plan | Every run | Path precheck and Cargo graph select docs, TS only, scoped or full. Inspect the selected packages and flags first. |
| Checks: Clippy, Lint and TS | TS or Rust | Guidance drift, verification, Claude ACP, review, TUI and shell tests. Rust adds workspace fmt, shipping support warning, deny, audit, file size, Clippy, TLS graphs and TUI input ownership. Only transient advisory fetch failures retry, at most three attempts. |
| Checks: SQLx and Local E2E | Rust or E2E | Rust checks query metadata against native migrations. Selected Linux process journeys reject leaks and retain `rust-local-e2e-failures` on failure. |
| Variants: Layers, Cycles and TLS | Rust | Specta and TLS graphs, offline Central model, architecture suite including the external wasm32 client, full or edited-crate cycle ratchet. |
| Variants: Binaries, Native SQL and Quota | Rust | Both CLI builds and their TLS artifacts, exactly one declared binary named `codex-router`, executable present, native fixture SQL exclusion and selected quota integration. This checks binary shape without installing the CLI. |
| Wire contracts and command authority doctests | Full or affected test packages | Standalone wire exports, TypeScript fixtures, authority and runtime crypto compile-fail doctests. Runs alongside the test builder. |
| Build workspace tests | Tests | Archive binaries and count non-empty slices. Unexpected empty suites, empty full runs and missing cutover tests fail selection. |
| Test Rust workspace (n/N) | Runnable selection | Up to six non-empty archive slices for full runs and up to four for scoped runs, with isolated default port cutover on its selected slice. Architecture runs in the cycles job. Offline dependency metadata still requires a fetch. |
| Build production Central Worker WASM | Worker | Standalone wasm Clippy, portable conformance and both optimized production bundles with the production guard. Runs independently of test bundles. |
| Build Central Worker test bundles | Worker | Check the bridge, build both test-support bundles and upload them with the native integration archive. |
| Central Worker workerd (n/6) | Worker builder succeeds | Six nextest partitions verify archive digests and run local storage conformance. A leak or surviving workerd fails the partition. |
| Test TypeScript workerd targets | Worker builder succeeds | Verify the bundle digest and run `test:workerd` alongside the six partitions. |
| CI Gate | Always | Reject invalid plans, missing Rust coverage for Worker or tests, and unsuccessful required jobs in both waves. |
| Prune superseded main caches | Rust pushes to main after writers and gate | Check writer start times, replacement keys and the repository-wide 10 GB budget. |

## Workspace test runner and spending guard

Only **Build workspace tests** (`test-builder`) reads `vars.TEST_BUILDER_RUNNER`.
It defaults to GitHub Free `ubuntu-latest`. External fork PRs always use that
runner. Set the repository or organization variable to `ubicloud-standard-8`
(8 vCPU, 32 GB) and set a **$32 console cutoff** in Ubicloud. A 3.5–4.5 minute
build is the expected target. It has not yet been measured live on Ubicloud.
To return to GitHub without a commit, set `TEST_BUILDER_RUNNER` to `ubuntu-latest`.

**The guard assumes Ubicloud Premium is OFF.** It prices `ubicloud-standard-8`
at $0.005/min. Premium raises the real rate to $0.008/min without changing
runner labels, so the guard would underestimate spend.

On the upstream repository, [Ubicloud runner cap guard](.github/workflows/runner-cap-guard.yml)
runs every 2 hours or by manual dispatch. It estimates UTC month-to-date
spend from GitHub Actions runs of **Validate changes**, counting all attempts,
rounding each started job up to whole minutes and subtracting no credits.
The guard prices the bare `ubicloud` label at $0.00125/min and warns when it
uses $0.010/min for an unknown Ubicloud label. The console cutoff still
matters because spend can grow between checks.

Each check looks through the 20 most recent successful guard runs and loads
`ubicloud-guard-ledger` only from the latest scheduled or manual run on
upstream `main`. It reuses costs for completed CI runs whose update times match,
checks active runs first, then fills in new and changed runs newest first.
Missing, invalid or prior-month ledgers start empty. The guard saves
`ledger.json` for two days even on a read-only alert. The next check selects
only a successful run, so it may repeat work after an alert.

Backfill stops after 200 historical job requests or when GitHub reports
fewer than `UBICLOUD_MIN_RATELIMIT_REMAINING` requests left (default 200).
A partial estimate can still trigger failover. Restoration waits for a
complete estimate.

- At **85% ($27.20 of $32)** the guard switches the builder to GitHub and
  records the UTC month in `UBICLOUD_CAP_TRIPPED_MONTH`. A Ubicloud job
  queued for **five minutes** at a check also triggers failover. The guard
  cancels and reruns affected workflows. Check the summary for any pending
  cancellations or reruns that need manual recovery.
- Without the optional `CAP_GUARD_GH_TOKEN` secret, the guard reports the spend
  and fails the check when intervention is needed. A budget alert clears once
  the builder is on GitHub, including by default. Stuck jobs still alert.
  For automatic changes, give the token repository Variables write access.
  The workflow uses `GITHUB_TOKEN` for Actions reads, cancellations and reruns.
- Set `UBICLOUD_PREFERRED_RUNNER` to `ubicloud-standard-8` to opt into
  restoration after a budget trip. In a later UTC month, with no active trip,
  spend below half the cap and the builder still on `ubuntu-latest`, the guard
  restores the preference and clears the month. Clear the month when switching
  manually to keep GitHub selected. Queue failover alone sets no month.

Repository variables `UBICLOUD_MONTHLY_CAP_USD`, `UBICLOUD_GUARD_FRACTION` and
`UBICLOUD_STUCK_QUEUE_SECONDS` override the defaults of 32, 0.85 and 300.

## Release and cache ownership

| Job in `release.yml` | When it runs | What to check on failure |
| --- | --- | --- |
| Apple Silicon release | Manual dispatch, one macos-15 runner | Verify the release ref, optimized transport and production features. Sign, remove temporary keychains and check identities before packaging. Dry runs retain the formula preview. Publication from main verifies the asset digest, updates the tap, checks the installation and pushes the formula on the same Mac. No production Router restart. |
| Prune superseded release caches | Successful main dispatch, including dry runs | Linux removes only older main Darwin arm64 release entries. An ambiguous hit or multiple concurrent saves leave the keys intact. |

PR jobs restore caches only. On main pushes the Clippy job saves the static
Rust cache, pinned Rust tools and the pnpm store keyed by all four lockfiles.
SQLx owns its tools. The workspace builder saves the test cache and the first
workspace slice saves the pinned SQLite shell. The Worker test builder saves
the `wasm` cache, worker-build and the pinned workerd/Miniflare directory.
**Build production Central Worker WASM** owns the separate `wasm-release`
cache. On Ubicloud the builder's transparent 30 GB NVMe cache is isolated
from GitHub's 10 GB cache. `wire-contracts-doctests` therefore owns its own
`wire-contracts` family on GitHub, saved only on main pushes. Pruning waits
for both writers. When the builder saves no new `test` key on GitHub, pruning
retires older GitHub keys in other families. Existing GitHub `test` keys
remain until GitHub expires them after 7 days without use.
The two pruning scripts manage disjoint key families. Actions write access
also lets the runner guard recover stuck runs.

For CI failures use the review checks and investigation skills below. For
process journeys, Worker tests and release evidence use the verification skill.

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
