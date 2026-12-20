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
Wave 2 starts up to four workspace shards, four workerd partitions and
`worker-ts`. Plan for roughly 13 concurrent runners during overlap. Concurrent
pull requests can queue when the available runner pool is smaller.

| Job | When it runs | What to check on failure |
| --- | --- | --- |
| Select CI plan | Every run | Path precheck and Cargo graph select docs, TS only, scoped or full. Inspect the selected packages and flags first. |
| Checks: Clippy, Lint and TS | TS or Rust | Guidance drift, verification, Claude ACP, review, TUI and shell tests. Rust adds workspace fmt, shipping support warning, deny, audit, file size, Clippy, TLS graphs and TUI input ownership. Only transient advisory fetch failures retry, at most three attempts. |
| Checks: SQLx and Local E2E | Rust or E2E | Rust checks query metadata against native migrations. Selected Linux process journeys reject leaks and retain `rust-local-e2e-failures` on failure. |
| Variants: Layers, Cycles and TLS | Rust | Specta and TLS graphs, offline Central model, architecture suite including the external wasm32 client, full or edited-crate cycle ratchet. |
| Variants: Binaries, Native SQL and Quota | Rust | Both CLI builds and their TLS artifacts, exactly one declared binary named `codex-router`, executable present, native fixture SQL exclusion and selected quota integration. This checks binary shape without installing the CLI. |
| Wire contracts and command authority doctests | Full or affected test packages | Standalone wire exports, TypeScript fixtures, authority and runtime crypto compile-fail doctests. Runs alongside the test builder. |
| Build workspace tests | Tests | Archive binaries and count non-empty slices. Unexpected empty suites, empty full runs and missing cutover tests fail selection. |
| Test Rust workspace (n/N) | Runnable selection | Up to four archive slices, with isolated default port cutover on its selected slice. Architecture runs in the cycles job. Offline dependency metadata still requires a fetch. |
| Build production Central Worker WASM | Worker | Standalone wasm Clippy, portable conformance and both optimized production bundles with the production guard. Runs independently of test bundles. |
| Build Central Worker test bundles | Worker | Check the bridge, build both test-support bundles and upload them with the native integration archive. |
| Central Worker workerd (n/4) | Worker builder succeeds | Four nextest partitions verify archive digests and run local storage conformance. A leak or surviving workerd fails the partition. |
| Test TypeScript workerd targets | Worker builder succeeds | Verify the bundle digest and run `test:workerd` alongside the four partitions. |
| CI Gate | Always | Reject invalid plans, missing Rust coverage for Worker or tests, and unsuccessful required jobs in both waves. |
| Prune superseded main caches | Rust pushes to main after writers and gate | Check writer start times, replacement keys and the repository-wide 10 GB budget. |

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
cache. Wire contracts and doctests restore the workspace builder's `test` cache.
Other jobs read those caches. Only the Linux pruning jobs have Actions write
permission. The two pruning scripts manage disjoint key families.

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
