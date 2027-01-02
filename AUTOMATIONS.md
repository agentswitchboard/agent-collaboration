# AUTOMATIONS.md

The index of automated workflows in this repository: what each job proves, what
it leaves to local proof, how a failure shows, and which skill owns diagnosis
and repair. Procedures live in the skills, not here.

**Validate changes** runs on PRs, merge groups and pushes to `main`.
Merge groups select `docs`, `ts_only`, or pure three-file `version_only` release
cuts when the diff from `merge_group.base_sha` matches those verified scopes;
any other Rust, Cargo, CI, SQL, quota, Worker or unknown input (or a
missing/invalid `base_sha`) runs in full. That `docs`/`ts_only`/`version_only`
scoping rests on the GitHub Merge Queue `ALLGREEN` merge strategy (every earlier
queued entry must pass its own required checks before anything behind it merges);
switching the queue away from `ALLGREEN` requires reverting `merge_group` to
always run in full. Pushes run in full until queue activation.
**CI Gate** checks the plan. Require it separately in the branch ruleset.
Linux CI does not exercise signed Apple Silicon debug builds, Keychain access,
live providers or hosted Cloudflare behavior.

## Validation jobs in `ci.yml`

A full run has up to 9 Wave 1 jobs and up to 10 Wave 2 jobs (6 Rust workspace
shards, 3 workerd partitions and `worker-ts`). Each archive builder
(`test-builder` and `wasm-test-builder`) finishes before its consumers start.
`worker-ts` also waits for `deploy-wasm`, so at most 6 Wave 1 jobs overlap
all 10 Wave 2 jobs, for a ceiling of **16 concurrent jobs**.
Concurrent pull requests can queue when the runner pool is smaller.
Rust jobs with a disk cleanup step skip it when the runner reports at least
45 GiB free on the root filesystem.

| Job | When it runs | What to check on failure |
| --- | --- | --- |
| Select CI plan | Every run | Path precheck and Cargo graph select `docs`, `ts_only`, `version_only`, `scoped`, `cache_warm` or `full`. On `pull_request` targeting `main`, also runs `check-release-version-pr.ts` to block mixed feature + release-version PRs. Inspect the selected packages and flags first. |
| Checks: Clippy, Lint and TS | TS or Rust | Guidance drift, verification, Claude SDK bridge, review, TUI and shell tests. Rust adds workspace fmt, shipping support warning, deny, audit, source size limits (`check-source-sizes.ts`), Clippy, TLS graphs and TUI input ownership. The size check compares growth against the base commit. Only transient advisory fetch failures retry. |
| Checks: SQLx | Rust | Check new migration filenames and query metadata against native migrations. Test plans also run SQLx compile-fail schema controls for the selected `fleet-signin` and `fleet-workspace-service` packages. `cache_warm` skips these controls. |
| Checks: Local E2E | E2E | Selected Linux process journeys reject leaks and retain `rust-local-e2e-failures` on failure. |
| Variants: Layers, Cycles and TLS | `run_variants` (scoped on PRs with `CI_MERGE_QUEUE_ACTIVE=true`) | Specta and TLS graphs, offline Central model, architecture suite including the external wasm32 client, full or edited-crate cycle ratchet. |
| Variants: Binaries, Native SQL and Quota | `run_variants` (scoped on PRs with `CI_MERGE_QUEUE_ACTIVE=true`) | Both CLI builds and their TLS artifacts, exactly one declared binary named `codex-router`, executable present, native fixture SQL exclusion, preview launcher tests and selected quota integration. This checks binary shape without installing the CLI. |
| Wire contracts and command authority doctests | Full, affected test packages or Ubicloud cache_warm checks | Standalone wire exports, TypeScript fixtures, authority and runtime crypto compile-fail doctests. Runs alongside the test builder. |
| Build workspace tests | Tests | Archive binaries and count non-empty slices. Unexpected empty suites, empty full runs and missing cutover tests fail selection. |
| Test Rust workspace (n/N) | Runnable selection | Up to six non-empty archive slices for full runs and up to four for scoped runs, with isolated default port cutover on its selected slice. Architecture runs in the cycles job. SQLx compile-fail schema controls run in **Checks: SQLx**. Offline dependency metadata still requires a fetch. |
| Build production Central Worker WASM | Worker | Standalone wasm Clippy, portable conformance and both optimized production bundles with the production guard. Runs independently of test bundles. |
| Build Central Worker test bundles | Worker | Check the bridge, build both test-support bundles and upload them with the native integration archive. |
| Central Worker workerd (n/3) | Worker test builder succeeds | Each job verifies archive digests and runs one of three hash-partitioned nextest slices for local storage conformance. A leak or surviving workerd fails the partition. |
| Test TypeScript workerd targets | Both Worker builds succeed | Verify the bundle digest and run `test:workerd` alongside the three partitions. |
| Checks: Release version cut | `version_only` (`mode == 'version_only'`) | Verifies three-file release version consistency (`set-release-version.ts --check`), runs `collaboration-mcp` `provider_observation_schema_test` with a zero-match guard, and runs `mbx check` on `codex-router-cli` and `agent-collaboration` using read-only `v2-static` cache access. |
| CI Gate | Always | Reject invalid plans, missing Rust coverage for Worker or tests, and unsuccessful required jobs in both waves. |
| Prune superseded main caches | Rust pushes to main after writers and gate | Check writer start times, replacement keys and the repository-wide 10 GB budget. |

**Checks: SQLx** requires new migration filenames to use UTC timestamps
in `YYYYMMDDHHMMSS_<snake_case_slug>.sql` format. Each version must exceed
the previous maximum in its directory. Existing filenames stay valid.

After enabling the merge queue, set `CI_MERGE_QUEUE_ACTIVE=true` to warm
caches on main pushes and scope both Variants jobs on PRs. Until then,
both jobs run for every Rust PR. With the flag enabled, scoped Rust PRs
set `run_variants` for quota, CLI, `agent-collaboration`,
`codex-router-debug-hosts`, native Central production inputs, CI guards,
release targets or architecture checks. Full plans always run both Variants jobs.

**Merge Queue activation checklist**

1. Keep `CI_MERGE_QUEUE_ACTIVE=false` until the `main` ruleset requires
   `CI Gate` and enables a squash-only Merge Queue using the `ALLGREEN` merge
   strategy (`merge_group` `docs`/`ts_only`/`version_only` scoping depends on
   `ALLGREEN` requiring every earlier queue entry to pass before anything behind
   it merges; revert `merge_group` to `full`-only if ever leaving `ALLGREEN`).
2. Set `CI_MERGE_QUEUE_ACTIVE=true` after the ruleset is active.
3. Verify the first Rust `merge_group` runs the full plan and passes `CI Gate`
   (zero-Rust doc/TS merge groups select `docs` or `ts_only`, and pure
   three-file release-cut merge groups select `version_only`, with a valid
   `base_sha`).
   Verify the first `push` to `main` selects `cache_warm` and warms the caches.

In `cache_warm`, Clippy and TS, SQLx, the workspace test builder and both
Worker builds run. When `TEST_BUILDER_RUNNER` selects an allowlisted x64
Ubicloud runner, `wire-contracts-doctests` also checks every wire package
with read-only cache access. These plans skip shard selection, artifact
uploads and archive consumers.

Only a 🦁 Lead may approve an entry in
[`flake-quarantine.json`](verification/tooling/flake-quarantine.json).
Record the exact crate and test, reason, issue, approver and UTC window
of at most 14 days. In `cause`, describe the suspected root cause in 10–300
characters or write `cause unknown, being looked at`. Future start dates,
expired entries and invalid records fail every plan except `docs` and
`version_only`.

Only tests in `agent-session-tui`, `agent-router-quota-tui` and
`agent-collaboration-tui` are eligible for quarantine. All other crates,
including newly added crates, are protected by default. Even in eligible crates,
the [validator](verification/tooling/validate-flake-quarantine.ts) blocks
safety and invariant terms in test names, including inflections such as
`authenticated`, `cancels`, `receipts` and `persisted`. It matches whole
segments and adjacent pairs regardless of case.

Shard selection and blocking partitions exclude quarantined tests. Shard 1 runs
the watch step when present and reports failures as warnings.
[CODEOWNERS](.github/CODEOWNERS) requests review for CI controls. Required
code owner approval is a separate ruleset setting.

## Nightly SQLite query cost

[Nightly SQLite query-cost and 50k-row DO perf guard](.github/workflows/nightly-perf-do-cost.yml)
runs at 07:17 UTC or on manual dispatch. The default is 50,000 rows. Inspect
the JSON artifact (14 days) for plans, local workerd row counts and latency.
Use the [SQLite query-cost recipe](.agents/skills/verify-codex-router/references/sqlite-query-cost.md)
to reproduce failures. Local counters cannot establish hosted billing.

## Workspace test runner and spending guard

**Build workspace tests** (`test-builder`) defaults to GitHub Free
`ubuntu-latest`. Fork PRs always use that runner. For same-repository runs,
`TEST_BUILDER_RUNNER` accepts four x64 labels — `ubicloud-standard-2`,
`ubicloud-standard-4`, `ubicloud-standard-8` and `ubicloud-standard-16`.
Unset values, `-arm` or other non-x64 labels and unrecognized labels fall back
to `ubuntu-latest`. Clear the variable or set it to `ubuntu-latest` to switch back.

Keep `TEST_BUILDER_RUNNER` unset for **$0 recurring Ubicloud spend** until
Ubicloud is enabled. Before enabling it, set a **$32 console cutoff** in
Ubicloud because spend can grow between checks.

In [run 52655640163, attempt 2](https://github.com/agentswitchboard/agent-collaboration/actions/runs/52655640163/attempts/2),
`ubicloud-standard-8` built and archived all workspace tests from a cold
cache. The full **Build workspace tests** job took **7m 16s (436s)**,
including 4m 19s to compile and link and 6.13s to create the zstd archive.
All six `ubuntu-latest` shards unpacked the archive and passed. The same
job took **11m 05s (665s)** with a warm cache on `ubuntu-latest` in
[attempt 1](https://github.com/agentswitchboard/agent-collaboration/actions/runs/52655640163/attempts/1).

The [Ubicloud runner cap guard](.github/workflows/runner-cap-guard.yml) runs
every 15 minutes or by manual dispatch, only on upstream `main`. An invalid
`TEST_BUILDER_RUNNER` or `UBICLOUD_PREFERRED_RUNNER` produces a warning and a
failed check. Budget failover and stuck-run recovery still run. Use lowercase
for both settings. GitHub Actions ignores case when matching the allowlist,
so the guard also counts spend and detects stuck jobs for mixed-case labels.
Leave the preference empty or choose one of the four x64 labels.

The guard selects **Validate changes** runs with `created >= month start` in
UTC. It counts all attempts of those runs, rounds each started job up to whole
minutes and subtracts no credits. A rerun of a prior-month run falls outside
the new month's estimate.

**The guard assumes Ubicloud Premium is OFF.** [Ubicloud's published GitHub
Actions runner pricing](https://www.ubicloud.com/docs/about/pricing#github-actions)
(checked 2026-12-19) lists `ubicloud-standard-8` at $0.005/min with Premium
off and $0.008/min with Premium on. Labels stay the same, so enabling Premium
would understate spend. Historical jobs still count, including `-arm` jobs
at their Standard size and bare `ubicloud` at $0.00125/min. Unknown Ubicloud
labels trigger a warning and a conservative $0.010/min estimate.

Each check searches newest first for a non-expired `ubicloud-guard-ledger`
artifact. It checks up to 20 eligible runs and reads at most five pages
(100 completed guard runs), including ineligible runs. Only scheduled or
manually dispatched runs on upstream `main` with a `success` or `failure`
conclusion qualify. The guard skips missing or expired artifacts and
loads the first available ledger. Each run-list and artifact-list `gh api` call
gets up to three attempts, two seconds apart. A third failure fails the
lookup. The guard
saves `ledger.json` for two days, so repeated read-only alerts or invalid
runner settings can carry progress forward. Missing, invalid or prior-month
ledgers start empty. The guard reuses complete costs for unchanged runs.
It checks active runs first, then reads new and changed runs newest first.
It retries unchanged runs marked incomplete last.

Historical reads stop after 200 requests, when GitHub reports fewer than
`UBICLOUD_MIN_RATELIMIT_REMAINING` requests left (default 200), or when
`UBICLOUD_SOFT_DEADLINE_SECONDS` elapse (default 360). The guard retries
GETs on HTTP 502, 503 and 504 up to three attempts total. If a completed
run's `filter=all` request still fails with one of these errors, the guard
reads each attempt separately and counts each numeric job ID once.
If an attempt remains unreadable, the guard marks the run incomplete and
keeps the cost of readable attempts as a lower bound. A request limit or
deadline stops the read without replacing any saved cost for that run.
The guard saves progress by atomically replacing the ledger. Known spend
can still trigger failover. Automatic Ubicloud restoration stays paused
until the estimate is complete.

- At **85% ($27.20 of $32)** the guard switches the builder to GitHub and
  records the UTC month in `UBICLOUD_CAP_TRIPPED_MONTH`. A Ubicloud job in
  `queued`, `pending` or `requested` status at least **five minutes** after
  creation also triggers failover when checked. The guard excludes `waiting`
  because GitHub uses it for deployment environment approvals, which `ci.yml`
  does not use. Stuck `merge_group` runs still count toward spend and trigger
  failover to `ubuntu-latest`. The guard reports their IDs and fails the
  check (exit 1) even after switching runners. Queued jobs keep their assigned
  runner until GitHub Merge Queue times them out or an operator manually
  re-queues them. The guard cancels and reruns only other stuck runs.
  Check the summary for any pending cancellations or reruns that need
  manual recovery.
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
| Apple Silicon release | Manual dispatch, one macos-15 runner in the `production` environment | For a Class-1 code-only hotfix, dispatch from main with `release_kind=hotfix` and `base_tag=v<base>`. Only normal runs on main save or prune release caches. Verify the release ref, optimized transport and production features. Sign, remove temporary keychains and check identities before packaging. Dry runs retain the formula preview. Publication from main verifies the asset digest, updates the tap, checks the installation and pushes the formula on the same Mac. No production Router restart. |
| Prune superseded release caches | Successful normal main dispatch, including normal dry runs | Linux removes only older main Darwin arm64 release entries. An ambiguous hit or multiple concurrent saves leave the keys intact. |

PRs and merge groups only restore caches. Linux CI uses
`jdx/mr-boxington-action` with `mbx 2.6.1` and the GitHub backend.
Each family has one writer on pushes to `main`. Writers use the default
cache mode. The six readers set `cache-mode: read` at job level because
the runner controls cache access for the whole job. Each generation
isolates target files and source timestamps. CI disables incremental
archives (`incremental: false`) and compiler warming.

CI disables mbx hard links with `MBX_STORE_HARDLINK=0` and
`MBX_RESTORE_HARDLINK=0` so fresh and restored `target/` outputs stay
writable when `prepare-sqlx.ts` and `worker-build` invoke Cargo directly.

- **Checks: Clippy, Lint and TS** (`checks-clippy-ts`) writes `v2-static`,
  pinned Rust tools and the pnpm store keyed by all four lockfiles. SQLx,
  Local E2E, both Variants jobs and **Checks: Release version cut**
  (`checks-version-only`) read `v2-static`.
- On Rust pushes to `main`, `checks-clippy-ts` measures the pinned Rust tools
  and saves the core tools and pnpm store before checking the SQLx tools
  (`rust-tools-sqlx`) and SQLite scan-status shell (`sqlite-scan`) caches
  with `lookup-only: true`. It builds and saves each tool only on a miss.
  **Checks: SQLx** restores and verifies the SQLx tools. Workspace shards
  restore the shell or build it locally on a miss.
- **Build workspace tests** writes `v3-test`. On pushes to `main`, after the
  archive upload step (skipped in `cache_warm`), it removes linked ELF test,
  bin and example executables from `debug/deps` along with their `.d` files
  and matching `.fingerprint` directories only when every match confirms an
  executable target. It keeps external and workspace libraries, build outputs,
  build-script shims and their fingerprints.
  `wire-contracts-doctests` reads `v3-test` regardless of the builder runner. With Ubicloud, the
  builder cache stays on Ubicloud and the GitHub reader can run cold.
- **Build Central Worker test bundles** writes `v1-wasm`, worker-build and the
  pinned workerd/Miniflare directory. **Build production Central Worker WASM**
  writes `v1-wasm-release` and its own tools.

The pruning job waits for all four writers and CI Gate.
[`prune-main-caches.sh`](scripts/tooling/prune-main-caches.sh) groups
Linux mbx keys by family and payload across generations and toolchains.
A new target or sidecar retires only its own predecessors. A replacement
target also retires legacy Linux `v[01]-rust-*` entries, including `e2e`
under `static`. A sole existing target can finish an interrupted legacy
migration. Without a stable replacement, legacy entries remain. Only
`prune-release-caches.sh` manages Darwin arm64 release caches.
Actions write access also lets the runner guard recover stuck runs.

For CI failures use the review checks and investigation skills below. For
process journeys, Worker tests and release evidence use the verification skill.

Owning skills: [`review-codex-router`](.agents/skills/review-codex-router/SKILL.md),
[`sunstack-review-checks`](.agents/skills/sunstack-review-checks/SKILL.md),
[`verify-codex-router`](.agents/skills/verify-codex-router/SKILL.md) and
`sunstack-dev:debug-investigation`.

Changes confined to `docs/agent-guidance/` and `.agents/skills/`,
including changes mixed with ordinary docs, select `ts_only` so the drift
check runs without Cargo. A change of `agent-skills/` also runs the crates
that compile it in and check its text. A change to the guard itself selects the Rust checks
through the workflow's guard-input routing. The two CLI crates' Rust tests
check the guard's `cli-subcommands.json` against the command dispatchers.

## Checking CI or triaging a failure

- Compare what the selected jobs prove with the proof the change requires; name
  any local Apple Silicon or live-target proof CI cannot supply.
- Load the owning skill for the failing job before diagnosing or repairing it.
- Update this file in the same change whenever a workflow job is added,
  renamed, removed or changes what it proves.
