# M2b workspace-collaboration/DEL-04 — independent verification

**Verdict: BLOCKED at `22ad94f49`; not VERIFIED.** The available Rust and local dual-host selections passed after controlled temporary-directory retries. The full verification TypeScript suite still cannot run green in this sandbox, the requested Workerd membership / Ask-to-Join lifecycle has no matching testcase, and the prebuilt Worker bundles are not independently attested to the exact Git SHA.

## Target and hygiene

- Pin: `22ad94f4973f0cbfd1abb8f347b6b6e7f93aaae3` (tree `606ccae75e4986f127c5f40ec48601904a8f37b5`), branch `feat/m2b-del04-workspace-members`, normal build root `/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/target`. Package version is `0.1.183` ([Cargo.toml](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/Cargo.toml:116)). `git tag --points-at HEAD` produced no local tag; this is a package version check, not a release receipt.
- `git rev-parse HEAD`, `git branch --show-current`, and `git status --short` exited 0; status was empty before the gates and at the final tracked-pin check. `git diff --quiet 22ad94f49 --` exited 0. The report sits under Git-ignored `tmp/`.
- Rust scope: `fe73505628cf6fa0fd0bac088437e58c549d19f7..22ad94f4973f0cbfd1abb8f347b6b6e7f93aaae3`. Both the endpoint diff (`git diff --name-only -z … -- '*.rs'`) and the union of per-commit paths (`git log --format= --name-only -z … -- '*.rs'`) gave **277** paths: 207 modified, 66 added and 4 deleted. At the pinned blob, all **273** remaining paths were **≤600** physical lines (0 exceptions). Maximum: 600 in `crates/codex-router-host/tests/integration/joined_remote_create_stack/fixture.rs`. The four deleted files had 118, 371, 426, and 354 lines at the base.
- Target host: Darwin arm64, Rust/Cargo 1.98.1, nextest 0.9.150, cargo-modules 0.28.0, Node 26.11.1. The commission identifies this as an OpenAI high-effort paired 🔬 Verifier vs. a Claude 🐒 Implementer; no independent session-routing/Implementer receipt was supplied. No external messages, escalation, product/test edits, or production `codex-router` / `askluna-production` action.

## Gate receipts

| Gate | Exit | Result |
|---|---:|---|
| Rust fmt | 0 | Passed, no formatter output. |
| SQLx `--check`, isolated exact-pin checkout | 0 | Passed with repository-pinned `cargo-sqlx 0.9.0`; all 17 configured package preparations completed, including 0028 on Central-schema preparations. First isolated setup exited **2** before preparation because only `sqlx` was linked and the bootstrap also requires `cargo-sqlx`. Retried with the existing full pinned tool directory; no tracked `.sqlx` was touched in the commissioned worktree. |
| Architecture, requested `TMPDIR=/tmp` | 100 | 132 selected; 111 run: **110 passed, 1 failed, 0 skipped**, 21 not run due to fail-fast. `crate_layers::collaboration_crate_layers_point_downward` could not create `/tmp/enrollment-shipping-…` (`PermissionDenied`). |
| Architecture, writable fixture temp | 0 | **132 passed, 0 failed, 0 skipped** (1 slow, 364.186s); includes ignored module-cycle ratchet. No blessing. |
| Native Clippy, all requested packages/targets | 0 | Passed with `-D warnings`. |
| Cloudflare Clippy, native `test-support` all-targets | 0 | Passed with `-D warnings`. |
| Cloudflare Clippy, wasm32 library | 0 | Passed with `-D warnings`. |
| Four Rust contract packages, `/tmp` | 100 | **330 passed, 280 failed, 0 skipped**, 610 run. First fixtures failed to allocate `/tmp` (`PermissionDenied`). |
| Same Rust contract suite, writable temp + pinned pnpm | 0 | **610 passed, 0 failed, 0 skipped** across six binaries. |
| Tokio integration selection, `/tmp` | 100 | **0 passed, 144 failed, 634 filtered/skipped**; fixture creation under `/tmp` denied. The identical repeat below captured the summary after initial output truncation. |
| Same Tokio selection, writable temp | 0 | **144 passed, 0 failed, 634 filtered/skipped**. |
| Tokio `person_approval_routes`, writable temp | 0 | **42 passed, 0 failed, 736 filtered/skipped**; includes all seven V4 membership cases. These are a separate selection from the 144. |
| Workerd integration selection, `/tmp` | 100 | **0 passed, 109 failed, 616 filtered/skipped**; fixture creation under `/tmp` denied. The identical repeat below captured the summary after initial output truncation. |
| Workerd integration, writable temp (adds `person_approval_routes`) | 0 | **151 passed, 0 failed, 574 filtered/skipped**; includes V4, the V6 upgrade/corruption case, both fencing cases, and the registered approval and collaboration selections. |
| `pnpm … run check`, default launcher | 1 | `ERR_PNPM_STORE_DIR_OPEN_OPERATION_LOCK`, `Operation not permitted`; compiler not reached. |
| `pnpm … run check`, existing repo-pinned pnpm 12.14.0 via PATH | 0 | Both `tsc --noEmit` and `tsc --noEmit -p tsconfig.behavior-peer.json` completed. |
| `pnpm … run test`, default launcher | 1 | Same engine-store lock denial; **0 tests ran**, not a test failure count. |
| `pnpm … run test`, pinned pnpm + writable fixture temp | 1 | **1,563 tests: 1,090 passed, 473 failed, 0 cancelled, 0 skipped, 0 todo** (TAP count). For example, `embedded-acp-00.json` failed before the fixture could run: `EPERM: operation not permitted, mkdtemp '/private/tmp/2026-12-embedded-acp-XXXXXX'`. I did not attribute every failed case independently. |
| Launcher `codesign` and SHA-256 | 0 each | `target/debug/central_sign_in_launcher: valid on disk`; `satisfies its Designated Requirement`. SHA-256 `7bd37db099bc2784375992843917eff4bcbd9237bbee9d9c4ce9023295e0ad49` at pre-check and recheck. This authenticates the local file/signature, not publication or installed activation. |

The Cargo commands printed diagnostics from upstream `workers-rs` template manifests (unsubstituted `{{project-name}}` and template syntax), and some emitted a jobserver FD warning. Those did not change the exit codes above. Nextest's host-selection «skipped» totals are the runner's reported counts outside the selected runs, not passes.

## What the available tests can establish

| Boundary | Deciding observations checked in the pinned tests | Verification limit |
|---|---|---|
| Membership and Ask-to-Join (V3/V5 and the membership V6 subcases) | Tokio [membership cases](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-tokio/tests/integration/workspace_requests/workspace_membership.rs:51) fix one row and identity across remove/re-add, show hidden equals missing, reject the last-manager loss, and pin the lost-leave replay at 24h. [Join request cases](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-tokio/tests/integration/workspace_requests/workspace_join_requests.rs:76) compare typed receipts plus stored state for list/decide/enroll, changed standing, supersede and fourteen-day expiry. [Tokio link route](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-tokio/tests/integration/workspace_link/workspace_governance.rs:94) separately crosses a person WebSocket, includes a machine-link refusal, and checks the governance replies. | The deep lifecycle cases use the real Tokio store through the runtime fixture, not the WebSocket for every action. Workerd discovery has no `workspace_membership` or `workspace_join_requests` testcase. Its shared V6 Owner adoption and collaboration-link scenarios check narrower surfaces; they do **not** demonstrate full membership and Ask-to-Join lifecycle parity. |
| Access and session fencing | [Tokio access cases](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-tokio/tests/integration/workspace_link/workspace_access.rs:234) check visible directory badges and membership-gated allowances, collaboration and bots. [Owner reattachment scenario](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-conformance/src/portable_session_scenarios/owner_membership_fencing.rs:32) holds the exact old authorization, asserts replay/claim refusals and unchanged storage after leave, leave/rejoin and a null generation, then accepts a fresh authorization. [Person create scenario](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-conformance/src/portable_session_scenarios/person_create_fencing.rs:50) receives the real machine call before changing standing, then checks no new registered session and allows a fresh valid create. Both session scenarios have Tokio and Workerd entry points. | Controlled session peers/clocks, not an installed Mac or hosted account. Workerd's [collaboration link case](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/machine_link/workspace_collaboration.rs:49) adds a machine refusal, authorized person propose/accept, zero runtime approval rows for that accept, and exact welcome order; it is not an Ask-to-Join case. |
| Approval V4 | Both hosts register the seven [V4 membership cases](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-conformance/src/signin_fixtures/approval_case_registration.rs:8) under `person_approval_routes`. They compare a joined-only page before lookahead, operator and Owner access, post-removal refusal/unchanged rows, retained retry refusal, missing provenance and bot isolation on the signed person fixture. The [shared V4 assertions](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-conformance/src/signin_fixtures/approval_routes/membership_cases.rs:65) would reject filtering after pagination and stale permission allowing a mutation. The broader `approval_calls` selection is additional regression proof, not a substitute for these seven. | Only the synthetic signed identities and fixture policy floors were exercised. |
| Schema/reopen V6 | [Tokio](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-tokio/tests/integration/organization_signin/membership_upgrade.rs:80) closes the old SQLite owner before the current host opens it; [Workerd](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/organization_signin/membership_upgrade.rs:76) supplies the old ledger to the same [oracle](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-conformance/src/workspace_membership_upgrade_scenario.rs:69). The assertions expect an appended 0028 ledger/full shape, no auto-enrollment, closed workspaces until explicit Owner adoption, and scoped corruption errors with unchanged rows at generation exhaustion ([damage matrix](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-conformance/src/workspace_membership_upgrade_scenario/damaged_rows.rs:78)). | This is synthetic 0027-to-0028 fixture evidence, not a released-data conversion, cutover, deployment or browser run. |
| Model/wire exports | The selected Rust contract suite includes `wire-export` on both protocol packages; [governance TypeScript compile test](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/central-link-protocol/src/person_link_rpc/workspace_governance_typescript_compile_test.rs:231) writes an isolated TS consumer fixture and invokes the repository toolchain. This checks typed contract closure and consumer compatibility, not application reachability. | The [Tokio generated governance history](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-tokio/tests/integration/workspace_link/approval_governance_oracle.rs:560) compares a separate model and storage after each generated step. Its Hegel test is one nextest case (configured for 60 examples with a fixed seed), not 60 independent test-run passes or proof of exhaustive transition reach. No wrong-build mutation was performed under this read-only commission. |

The test selection and expected gates are the commission's. The original M2b/DEL-04 Verification Design was not supplied and I did not find it among tracked design documents at this pin. The source and discovery anchors above establish what the exercised assertions do; they do not authorize a claim that these suites exhaust the original design, or that every offered test was sensitivity-tested. No browser, hosted Cloudflare, production Router, release/publication, installed activation, or owner acceptance was exercised.

## Blockers and closure evidence

1. **Environment — full pnpm test gate.** The standalone Darwin fixture helper [selects `/private/tmp` directly](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/verification/test-support/fixture-directory.ts:9) and intentionally has no `TMPDIR` fallback for socket cases. The writable-temp retry therefore does not close this gate. A run with the pinned pnpm on an authorized runner with writable short Darwin socket-fixture paths must record the complete suite pass/fail counts. No escalation requested. Supplemental attempts with pinned pnpm while retaining effective `/tmp` did not provide terminal receipts; I ended their polling cells once the bounded writable-temp run captured the failure. I do not claim a terminal shell exit or process settlement for those supplemental attempts.
2. **Proof coverage — Workerd membership and Ask-to-Join.** Compiled discovery of the two selectors, alongside V4/V6/fencing selectors, returned 45 matches: 42 person-approval, one migration, and two fencing; **zero** matching `workspace_membership` or `workspace_join_requests`. Workerd does observe Owner adoption, but not the requested dedicated general member and Ask-to-Join lifecycle. A real Workerd counterpart that drives these calls and compares returned receipts and persisted rows, including changed standing/supersede/expiry, would close this gap. No test was added or altered.
3. **Provenance — Workerd Wasm.** The Workerd Rust runner was built from the unchanged exact commit, and the bridge actually exercised the local test-support bundles below. Both pre-existing bundle manifests say 0.1.183, and both Wasm binaries contain the new `seedBeforeWorkspaceMembers` marker. Their mtimes predate the commit timestamp, which is compatible with a pre-commit build but is not an attestation of source bytes. I did not overwrite or independently rebuild the named bundles. To close exact-SHA provenance, supply a matching build receipt or regenerate both test-support variants from the pinned source and drive the same local observations.

## Commands and reproducibility

All primary commands started with `TMPDIR=/tmp env -u CC -u CXX`. Commands used the repository root unless noted. Retrying via a private writable fixture temporary directory is a separately labeled observation, not a green result for the exact `/tmp` environment.

```sh
TMPDIR=/tmp env -u CC -u CXX git rev-parse HEAD
TMPDIR=/tmp env -u CC -u CXX git branch --show-current
TMPDIR=/tmp env -u CC -u CXX git status --short
TMPDIR=/tmp env -u CC -u CXX git rev-parse 'fe7350562^{commit}'
TMPDIR=/tmp env -u CC -u CXX rg -n "^\[workspace.package\]|^version = " Cargo.toml
TMPDIR=/tmp env -u CC -u CXX git diff --name-status fe7350562..22ad94f49 -- '*.rs'
TMPDIR=/tmp env -u CC -u CXX git diff --name-only -z fe7350562..22ad94f49 -- '*.rs'
TMPDIR=/tmp env -u CC -u CXX git log --format= --name-only -z fe7350562..22ad94f49 -- '*.rs'
TMPDIR=/tmp env -u CC -u CXX git ls-tree -rz --name-only 22ad94f49
# For each surviving path: git show 22ad94f49:<path>, count physical lines.
TMPDIR=/tmp env -u CC -u CXX cargo fmt --all -- --check
# Run SQLx in the disposable detached checkout at the pin, with both locally
# installed sqlx tool executables available from the existing tmp/rust-tools.
TMPDIR=/tmp env -u CC -u CXX node verification/tooling/prepare-sqlx.ts --check
TMPDIR=/tmp env -u CC -u CXX cargo nextest run -p workspace-architecture-check --run-ignored all --status-level fail --final-status-level fail
TMPDIR=/tmp env -u CC -u CXX cargo clippy -p workspace-model -p central-link-protocol -p approval-request-protocol -p fleet-signin -p fleet-approvals -p collaboration-central-core -p collaboration-central-conformance -p collaboration-central-tokio --all-targets -- -D warnings
TMPDIR=/tmp env -u CC -u CXX cargo clippy -p collaboration-central-cloudflare --features test-support --all-targets -- -D warnings
TMPDIR=/tmp env -u CC -u CXX cargo clippy -p collaboration-central-cloudflare --target wasm32-unknown-unknown --lib -- -D warnings
TMPDIR=/tmp env -u CC -u CXX cargo nextest run -p workspace-model -p central-link-protocol -p approval-request-protocol -p fleet-approvals --features central-link-protocol/wire-export,approval-request-protocol/wire-export --no-fail-fast --status-level fail --final-status-level fail
TMPDIR=/tmp env -u CC -u CXX cargo nextest run -p collaboration-central-tokio --test integration -E 'test(/membership_upgrade|workspace_membership|workspace_join_requests|owner_membership_fencing|person_create_session_fencing|approval_calls|workspace_governance|org_workspace_settings|workspace_access|approval_governance_oracle/)' --no-fail-fast --status-level fail --final-status-level fail
TMPDIR=/tmp env -u CC -u CXX cargo nextest run -p collaboration-central-cloudflare --features test-support --test integration -E 'test(/membership_upgrade|workspace_membership|workspace_join_requests|owner_membership_fencing|person_create_session_fencing|approval_calls|machine_link::workspace_collaboration/)' --no-fail-fast --status-level fail --final-status-level fail
TMPDIR=/tmp env -u CC -u CXX pnpm --dir verification run check
TMPDIR=/tmp env -u CC -u CXX pnpm --dir verification run test
TMPDIR=/tmp env -u CC -u CXX codesign --verify --verbose=2 target/debug/central_sign_in_launcher
TMPDIR=/tmp env -u CC -u CXX shasum -a 256 target/debug/central_sign_in_launcher
```

Workerd and Tokio original `/tmp` selections were repeated with identical test args, filtering **output only** to retain the summary and first errors after the full tool output was truncated. The command exit was preserved from the nextest child, not the filter.

```sh
# Each fixture_tmp was separately allocated using:
# TMPDIR=/tmp env -u CC -u CXX mktemp -d "$HOME/.cache/del04.XXXXXXXX"
# pnpm_1214_bin was the installed 12.14.0 cache bin (verified with pnpm --version).
TMPDIR=/tmp env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p workspace-architecture-check --run-ignored all --status-level fail --final-status-level fail
TMPDIR=/tmp env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p collaboration-central-tokio --test integration -E 'test(/membership_upgrade|workspace_membership|workspace_join_requests|owner_membership_fencing|person_create_session_fencing|approval_calls|workspace_governance|org_workspace_settings|workspace_access|approval_governance_oracle/)' --no-fail-fast --status-level fail --final-status-level fail
TMPDIR=/tmp env -u CC -u CXX TMPDIR="$fixture_tmp" PATH="$pnpm_1214_bin:$PATH" cargo nextest run -p workspace-model -p central-link-protocol -p approval-request-protocol -p fleet-approvals --features central-link-protocol/wire-export,approval-request-protocol/wire-export --no-fail-fast --status-level fail --final-status-level fail
TMPDIR=/tmp env -u CC -u CXX TMPDIR="$fixture_tmp" PATH="$pnpm_1214_bin:$PATH" cargo nextest run -p collaboration-central-tokio --test integration -E 'test(/person_approval_routes/)' --no-fail-fast --status-level fail --final-status-level fail
TMPDIR=/tmp env -u CC -u CXX TMPDIR="$fixture_tmp" PATH="$pnpm_1214_bin:$PATH" cargo nextest run -p collaboration-central-cloudflare --features test-support --test integration -E 'test(/membership_upgrade|workspace_membership|workspace_join_requests|owner_membership_fencing|person_create_session_fencing|approval_calls|machine_link::workspace_collaboration|person_approval_routes/)' --no-fail-fast --status-level fail --final-status-level fail
TMPDIR=/tmp env -u CC -u CXX PATH="$pnpm_1214_bin:$PATH" pnpm --version
TMPDIR=/tmp env -u CC -u CXX PATH="$pnpm_1214_bin:$PATH" pnpm --dir verification run check
TMPDIR=/tmp env -u CC -u CXX TMPDIR="$fixture_tmp" PATH="$pnpm_1214_bin:$PATH" pnpm --dir verification run test
TMPDIR=/tmp env -u CC -u CXX TMPDIR="$fixture_tmp" PATH="$pnpm_1214_bin:$PATH" NODE_OPTIONS=--test-reporter=tap pnpm --dir verification run test
TMPDIR=/tmp env -u CC -u CXX cargo nextest list -p collaboration-central-cloudflare --features test-support --test integration -E 'test(/membership_upgrade|workspace_membership|workspace_join_requests|owner_membership_fencing|person_create_session_fencing|person_approval_routes/)' --message-format json
```

The SQLx clone used `git clone --shared --no-checkout --local`, detached at the pin, and its own Cargo target. [The check implementation](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/verification/tooling/prepare-sqlx.ts:146) uses `cargo clean` and replaces metadata even inside `--check`; isolating it prevented that from affecting concurrent verification or tracked files in the live checkout. The private fixture roots and both SQLx snapshots were scoped temporary data, removed by the owning wrappers; normal worktree build artifacts and pre-existing bundles were held. Confirmed snapshot/fixture roots absent at the end. Worktree filesystem free space was 134 GiB before testing and 132 GiB at final inspection (rounded, shared volume; not attributed solely to this batch). No source edits or additional report files.

### Nextest summary lines

```
arch: Nextest run ID 3c570e55-ffae-4382-a26a-b324a56b435c with nextest profile: default
  Summary [   5.222s] 111/132 tests run: 110 passed, 1 failed, 0 skipped (exit 100)
arch_tmp: Nextest run ID 131a5cff-f22c-45db-91f4-01818447cb48 with nextest profile: default
  Summary [ 364.186s] 132 tests run: 132 passed (1 slow), 0 skipped (exit 0)
contracts: Nextest run ID 124cda43-7072-4805-aaf8-6a2b0e7e85c2 with nextest profile: default
  Summary [  26.082s] 610 tests run: 330 passed, 280 failed, 0 skipped (exit 100)
contracts_tmp: Nextest run ID f0687f5c-97ac-4337-9705-3b1ef11f62eb with nextest profile: default
  Summary [  26.162s] 610 tests run: 610 passed, 0 skipped (exit 0)
tokio_count: Nextest run ID f37adb86-e2ac-445f-859e-964ea1d477d0 with nextest profile: default
  Summary [   4.463s] 144 tests run: 0 passed, 144 failed, 634 skipped (exit 100)
tokio_tmp: Nextest run ID 1f223894-38ca-4089-aada-0a467c9a1972 with nextest profile: default
  Summary [  68.664s] 144 tests run: 144 passed, 634 skipped (exit 0)
tokio_v4_tmp: Nextest run ID b5582e8f-4cd1-4ecf-9cbe-a22c853cf8bb with nextest profile: default
  Summary [   3.775s] 42 tests run: 42 passed, 736 skipped (exit 0)
workerd_count: Nextest run ID 6a6da6d4-8502-4641-bac3-49f208144317 with nextest profile: default
  Summary [  21.409s] 109 tests run: 0 passed, 109 failed, 616 skipped (exit 100)
workerd_tmp: Nextest run ID 03e2e766-c886-46bd-8649-8ed5717b8d71 with nextest profile: default
  Summary [ 287.410s] 151 tests run: 151 passed, 574 skipped (exit 0)
```

Initial direct Tokio and Workerd receipts before output truncation: run IDs `d687b9d5-4bce-4a08-a083-be9cda69599e` and `b93aa9a3-d37a-442b-b357-2a39fa739ff2`, exit 100 each. Their count-preserving reruns are identified above.

TypeScript test TAP: `1..1563`, `# pass 1090`, `# fail 473`, `# cancelled 0`, `# skipped 0`, `# todo 0` (exit 1).

### Local Worker artifact inventory

Miniflare 5.20261012.0-beta, workerd 1.20261012.1; bridge reads the existing `build-test-support` and `build-link-test-support` paths. The hashes below identify those local artifacts, not a deployed Worker.

```
50f58a2094deb426764fb419b76c97ec1a302e5d8e8a432b756e333b531f10e2  crates/collaboration-central-cloudflare/build-test-support/index.js
a46f3ec81e12d5b64656914e7aa757571ca56bf7669eb57adf0bc0294b277709  crates/collaboration-central-cloudflare/build-test-support/index_bg.wasm
dbbf9d6461b47c79562cb604bb14da56e3fd46004a5afaf4838f25e7afea4792  crates/collaboration-central-cloudflare/build-link-test-support/index.js
1803ab00dbde21db210e6e4daec31c3db585547a0821e973e4c8020602a8d9af  crates/collaboration-central-cloudflare/build-link-test-support/index_bg.wasm
```

## Delta re-verification — `59f3b2300`

**VERIFIED at `59f3b2300` for the commissioned delta.** The Workerd governance proof and the prior exact-source Worker provenance gap are closed. The local macOS full-TypeScript boundary is covered by the successful exact-head hosted TypeScript step, not by a local rerun. The rest of hosted CI was still running; no full-CI or merge-readiness verdict.

### Pin and local gates

- Observed `59f3b230016b8854d2bfcd71b00a5d15f9dad864` on `feat/m2b-del04-workspace-members`, package `0.1.183`. The delta to `22ad94f49` is Slice 4b `351b0ca3c` plus `59f3b2300`. Initial and final `git status --short` were empty; the only persistent verifier write was this appended report. No escalation or production operation.
- Both the per-commit Rust-path union and endpoint diff contained **10** Rust files. All are present at the new pin and **≤600 lines**; maximum **536** in `crates/collaboration-central-tokio/tests/integration/workspace_requests.rs`. `git diff --check 22ad94f49..59f3b2300` returned 0.
- The actual single-file schema restamp is [the provider observation snapshot](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-mcp/src/mcp_server/snapshots/provider_observation.schema.json:1), not a file under `contracts/`: only `x-router-version: 0.1.182 → 0.1.183`. The [unblessed checks](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-mcp/src/mcp_server/provider_observation_schema_test.rs:110) compare generated JSON **and** exact export bytes. `BLESS_PROVIDER_OBSERVATION_SCHEMA` was unset.

| Local gate | Exit | Observation |
|---|---:|---|
| `cargo fmt --all -- --check` | 0 | No formatter findings. |
| Cloudflare Clippy, native `test-support`, all targets | 0 | Passed `-D warnings`. |
| Cloudflare Clippy, wasm32 library | 0 | Passed `-D warnings`. |
| Tokio Clippy, all targets | 0 | Passed `-D warnings`. |
| Workerd governance selection, commissioned checkout | 0 | **10 passed, 0 failed, 725 outside selection**. |
| Tokio governance selection | 0 | **10 passed, 0 failed, 770 outside selection**. |
| MCP provider-observation schema | 0 | **5 passed, 0 failed, 218 outside selection**. Both previously red tests ran. |
| Workerd governance selection, isolated exact pin with newly built bundles | 0 | **10 passed, 0 failed, 725 outside selection**. |

Cargo again emitted pre-existing `workers-rs` unexpanded template diagnostics; native nextest builds also emitted jobserver/linker diagnostics. They did not change the outcomes above. The tests used distinct private temporary directories under the worktree's `tmp/`, with `CC` and `CXX` unset.

### Assertions inspected (Workerd)

The [fixture client](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workspace_governance_support.rs:294) sends typed calls through the local workerd bridge; its [owning-store reader](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workspace_governance_support.rs:242) does real row queries. The [test-only route](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/src/workspace_raw_controls.rs:84) calls the object's [runtime](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/src/workspace_governance_fixture.rs:68) and actual `execute_workspace_membership` / `execute_workspace_join_request` / settings service. It does not mock these outcomes. It supplies identity, permission and 2FA freshness as fixture inputs, so policy and storage results are verified; public Person WebSocket routing or browser sign-in is not proved by these tests.

- **Add/re-role/remove/re-add/generation** — [membership lifecycle](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workspace_membership.rs:55) asserts typed add/repeat/conflict/remove and valid re-role receipts, one creator event, same membership ID on re-add, and stored generation 2 with no removal timestamp. The last manager's Leave and Remove are refused (lines 144–152); valid demotion only occurs after a second manager. The comment mentions last-manager demotion, but this specific test does not drive a denied demotion or a raw row read after the positive re-role.
- **Visibility, role checks, 2FA, and archive** — [hidden vs missing](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workspace_membership.rs:199) compares the same typed `NotMember` result for add/remove/leave/list at both targets and distinguishes explicit Owner self-join. It rejects a foreign-workspace cursor; after archive it rejects add and confirms Leave and List remain available (lines 243–292; not an archived re-role check). [administrative 2FA](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workspace_membership.rs:130) rejects unfresh Add with the 900-second policy. Ask-to-Join rejects an unfresh decision (lines 175–192) while allowing a fresh one.
- **Paging and caller-first mutual removal** — [pagination](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workspace_membership_order.rs:14) checks cursor workspace/last ID, terminal page and ascending unique coverage of all three members. [mutual removal](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workspace_membership_order.rs:71) tests both serialized orders. First remove gives the precise `Removed` receipt; the removed caller gets `NotMember` on its second call. Exact SQL rows record survivor active, loser removed, and the survivor as removal actor. This proves both observed orderings, not a simultaneous scheduler race.
- **24h lost Leave** — [Leave replay](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workspace_membership.rs:296) injects post-apply answer loss on the operation, then observes exact `Left` replay, changed-intent conflict while the caller can act, stale membership refusal, success at 24h−1s, and `NotMember` at 24h. This is the real runtime recovery route with a fixture loss hook, not forced network disconnect or restart. The same file's [damaged-role case](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workspace_membership.rs:366) sets a bad stored value and requires `Corrupt(workspace_members.role)`.
- **Ask-to-Join** — [request/list/approve/enroll](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workspace_join_requests.rs:79) checks refusal/role/cursor/duplicate/2FA behavior, exact pending persisted envelope, approved state/decider, and active enrolled role/origin/generation 1, with no live approval-lifecycle row. [changed standing](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workspace_join_requests.rs:263) advances the requester floor and checks a decline receipt, stored reason and no member row. [supersede](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workspace_join_requests.rs:314) checks direct enrollment's raw superseded state and actual direct role, then archive's visible terminal reason and refusal of a new ask. [expiry and replay](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workspace_join_requests.rs:386) checks pending at 14d−1ms, expiry exactly at 14d, a stored system-clock audit event, a new request ID, and the stored withdrawal state. The Ask retry checks exact original receipt and changed-intent conflict, not a separate Ask 24-hour cutoff test.

The paired host sources register the same ten names (four membership, two order, four Ask-to-Join); these are complementary role/ordering/clock/storage checks. No test, oracle, or production setting was modified; no wrong-build sensitivity run was commissioned.


### Hosted and sandbox boundary

- [PR #530](https://github.com/agentswitchboard/agent-collaboration/pull/530) head matched the pin. The earlier [Checks, SQLx and E2E job, run 47745638970](https://github.com/agentswitchboard/agent-collaboration/actions/runs/47745638970/job/146386905502) was **success** at `22ad94f49`. Its host log shows the actual `pnpm --dir verification test` invocation and **1,566 total: 1,562 passed, 0 failed, 4 skipped, 0 cancelled, 0 todo**. The earlier [Rust shard log](https://github.com/agentswitchboard/agent-collaboration/actions/runs/47745638970/job/146390239472) shows **4,963 passed, 2 failed**; the two reds were the schema JSON/byte assertions from one underlying snapshot stamp mismatch. This is the earlier SHA, not full current-SHA Actions evidence. Fetching logs with the default `gh` cache was denied; re-fetch via an owned `XDG_CACHE_HOME` under `tmp/` exited 0.
- [Exact-head run 47749597971, Checks job 146399454818](https://github.com/agentswitchboard/agent-collaboration/actions/runs/47749597971/job/146399454818) had the **TypeScript test step completed / success** at 2026-12-07 04:34:50 UTC, with `Checks, SQLx and E2E` and the overall run still `in_progress`. The exact-head job-log command exited 1 because the job was still running, so no exact-head TypeScript counts are claimed. `status reported`, not a whole-CI watch or merge-readiness check.
- **Local full pnpm suite not rerun in this delta, by commission.** Darwin socket fixtures can use a hard-coded `/private/tmp` even when `TMPDIR` is private and writable. Hosted CI is the delegated proof surface for that suite, not a local test failure on this pin. No verification-package or workflow file changed across this delta. This verdict does not cover hosted Cloudflare deployment, installed binaries, browser/provider authorization, release, or PR merge readiness.

### Worker bundle provenance

The original checkout's Workerd run exercised updated cached bundles (both v0.1.183 and containing `raw-workspace-governance`):
```text
50f58a2094deb426764fb419b76c97ec1a302e5d8e8a432b756e333b531f10e2  crates/collaboration-central-cloudflare/build-test-support/index.js
eaefb7ef18b5c783ed7dd222090fb3bb4c6b230eae40ac091294f0f83a347d11  crates/collaboration-central-cloudflare/build-test-support/index_bg.wasm
dbbf9d6461b47c79562cb604bb14da56e3fd46004a5afaf4838f25e7afea4792  crates/collaboration-central-cloudflare/build-link-test-support/index.js
93fa75d3e9df48e77f69bee59455941ce072bc88ba8a71310e05d5be8b17f8a0  crates/collaboration-central-cloudflare/build-link-test-support/index_bg.wasm
```

Both `worker-build` 0.8.7 test-support variants rebuilt successfully from the clean pin in a disposable output root, but all four compared JS/Wasm files differed from the cached bundle bytes. The compare command exited 0 because it records rather than fails on differences; no byte-equivalence claim is made. To close provenance, I rebuilt both variants into the bundle paths of a disposable detached checkout of the **same exact pin** (the two fresh builds agreed byte-for-byte by SHA-256). Nextest in that isolated checkout built its native harness from the isolated source, used the snapshot-local bridge and newly built bundles, and passed **10/10**. It used the normal worktree `target` cache and installed verification dependencies, not the original bundle paths. The source root in the runner receipt was `tmp/d4wb.lci7kk/source`.

```text
b07a713489e74950fc2499d82a2fcf5dc866dc562cdc9a0d10aee29ab42146d7  crates/collaboration-central-cloudflare/build-test-support/index.js
15b2fdb27d62e4ef3d732bbf20e01753d1d669492945883d85ac6c41d0f8aa86  crates/collaboration-central-cloudflare/build-test-support/index_bg.wasm
904b7e4ce1399ada41c6c0b51b1e5475dd4fdea08b12ec6846efe97a14bf4882  crates/collaboration-central-cloudflare/build-link-test-support/index.js
209b315fd515f9dc8df09783b89c9731d684fa781c8cdf570a9ac85e56317860  crates/collaboration-central-cloudflare/build-link-test-support/index_bg.wasm
```

Build and isolated-run commands (first comparison used the same two Worker invocations with `tmp/d4w.*/public` and `tmp/d4w.*/link` output directories, followed by `shasum -a 256` and `cmp -s` against the cached paths):
```sh
# From the commissioned checkout; root=$PWD, proof_tmp and fixture_tmp are owned mktemp dirs below root/tmp.
env -u CC -u CXX git clone --quiet --shared --local --no-checkout "$root" "$proof_tmp/source"
env -u CC -u CXX git -C "$proof_tmp/source" checkout --quiet --detach 59f3b230016b8854d2bfcd71b00a5d15f9dad864
env -u CC -u CXX ln -s "$root/verification/node_modules" "$proof_tmp/source/verification/node_modules"
# output_root is the path from the Worker crate to "$proof_tmp/source/crates/collaboration-central-cloudflare".
env -u CC -u CXX TMPDIR="$fixture_tmp" CARGO_TARGET_DIR="$root/target" CARGO_PROFILE_DEV_OPT_LEVEL=1 worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir "$output_root/build-test-support" -- --locked --features test-support
env -u CC -u CXX TMPDIR="$fixture_tmp" CARGO_TARGET_DIR="$root/target" CARGO_PROFILE_DEV_OPT_LEVEL=1 worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir "$output_root/build-link-test-support" -- --locked --no-default-features --features link,test-support
# From "$proof_tmp/source"; hashes above are from these fixture paths.
env -u CC -u CXX shasum -a 256 crates/collaboration-central-cloudflare/build{,-link}-test-support/{index.js,index_bg.wasm}
env -u CC -u CXX TMPDIR="$fixture_tmp" CARGO_TARGET_DIR="$root/target" cargo nextest run -p collaboration-central-cloudflare --features test-support --test integration --no-fail-fast --status-level fail --final-status-level fail -E 'test(/workspace_membership|workspace_join_requests/)'
```

Both builds and isolated nextest exited 0. All owned verifier scratch directories were absent after the run; the existing bundles were not overwritten.

### Commands and receipts

From the commissioned worktree unless noted (the wrapper was `env -u CC -u CXX zsh -c ...`; each gate had its own directory):

```sh
env -u CC -u CXX git rev-parse HEAD
env -u CC -u CXX git branch --show-current
env -u CC -u CXX git status --short
env -u CC -u CXX git diff --name-status 22ad94f49..59f3b2300
env -u CC -u CXX git diff --check 22ad94f49..59f3b2300
env -u CC -u CXX git log --format= --name-only 22ad94f49..59f3b2300 -- '*.rs'
# Count each path from its git show "59f3b2300:$path" blob with awk 'END{print NR}'.
fixture_tmp=$(mktemp -d "$PWD/tmp/d4v.XXXXXX")
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo fmt --all -- --check
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo clippy -p collaboration-central-cloudflare --features test-support --all-targets -- -D warnings
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo clippy -p collaboration-central-cloudflare --target wasm32-unknown-unknown --lib -- -D warnings
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo clippy -p collaboration-central-tokio --all-targets -- -D warnings
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p collaboration-central-cloudflare --features test-support --test integration --no-fail-fast --status-level fail --final-status-level fail -E 'test(/workspace_membership|workspace_join_requests/)'
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p collaboration-central-tokio --test integration --no-fail-fast --status-level fail --final-status-level fail -E 'test(/workspace_membership|workspace_join_requests/)'
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p collaboration-mcp -E 'test(/provider_observation_schema_test/)' --status-level fail --final-status-level fail
env -u CC -u CXX gh pr view 530 --json number,headRefOid,url,statusCheckRollup
env -u CC -u CXX gh run view 47745638970 --json databaseId,headSha,status,conclusion,url,jobs,event,workflowName
env -u CC -u CXX gh run list --commit 59f3b230016b8854d2bfcd71b00a5d15f9dad864 --limit 15 --json databaseId,headSha,status,conclusion,url,workflowName,event
# gh log cache redirected under owned tmp, pipeline exit preserved.
env -u CC -u CXX XDG_CACHE_HOME="$ci_tmp" gh run view 47745638970 --job 146386905502 --log
env -u CC -u CXX XDG_CACHE_HOME="$ci_tmp" gh run view 47745638970 --job 146390239472 --log-failed
env -u CC -u CXX gh run view 47749597971 --json headSha,status,conclusion,jobs
```

```text
cloud_nextest: Nextest run ID 79831d40-6dc1-462a-8b13-527c0c106edc with nextest profile: default
  Summary [  14.533s] 10 tests run: 10 passed, 725 skipped (exit 0)
tokio_nextest: Nextest run ID ed331718-1672-49c2-9bc9-32bcb55ad785 with nextest profile: default
  Summary [   0.969s] 10 tests run: 10 passed, 770 skipped (exit 0)
schema_nextest: Nextest run ID ca287b0b-3261-431c-bffb-d2d883ab8c1a with nextest profile: default
  Summary [   0.269s] 5 tests run: 5 passed, 218 skipped (exit 0)
workerd_rebuilt: Nextest run ID dfeb96d0-4a6e-4d50-89dc-4b900a7c4840 with nextest profile: default
  Summary [   8.902s] 10 tests run: 10 passed, 725 skipped (exit 0)
```

## Final remediation re-verification — `73ae2ffd1`

**BLOCKED at `73ae2ffd1` for the complete requested verification matrix.** The targeted F1–F8 remediation evidence passed on the applicable local routes, including both freshly rebuilt Worker variants. Five selected cases remain unverified: two Person-link disposable Keychain cases, one broader joined-Host socket case, and two Workerd launcher lifecycle cases. These are test-environment or harness blockers, not observed failures of the targeted remediation behavior.

### Target and static gates

- Exact HEAD: `73ae2ffd1e2accbb0bea3a30fa38be4332de827a`, branch `feat/m2b-del04-workspace-members`, package `0.1.183`. The requested delta is `59f3b2300..73ae2ffd1`, with the two commits `66147b512` (F1–F5/F7) and `73ae2ffd1` (F6/F8). Initial and final commissioned-worktree status were empty. `git diff --check` exited 0.
- Both the endpoint Rust path list and union across the two commits contained **78** Rust paths. All 78 present at the exact pin were **≤600 physical lines**, **0 exceptions**, max **600** (`crates/collaboration-central-conformance/src/portable_session_scenarios.rs`). Counted exact tracked blobs via `git show`, not worktree approximation.
- All permanent writes are confined to this append. No production `codex-router` or `askluna-production` operation, no tracked-file edit in the commissioned checkout, no scope or test assertion change, and no escalation. Scratch fixture data was kept private under the worktree's `tmp`. For the short Unix-socket retries a private pathname alias under already-writable `/private/tmp` pointed to an owned worktree `tmp` directory; it did not move fixture storage outside the requested root.

| Gate | Exit | Observation |
|---|---:|---|
| Rust fmt | 0 | `cargo fmt --all -- --check` passed. |
| Isolated exact-pin SQLx | 0 | Checked all 17 configured package preparations, including migration 0028 on Central schemas, with repository SQLx CLI 0.9.0. Detached source and separate Cargo target; `git diff --exit-code "$pin" -- .sqlx` returned 0. The snapshot's only status entry was the verifier-created dependency symlink. |
| Clippy, touched native crates | 0 | All 12 native packages of the delta, all targets, `-D warnings`. |
| Clippy, Cloudflare native | 0 | `--features test-support --all-targets -- -D warnings`. |
| Clippy, Cloudflare Wasm | 0 | `--target wasm32-unknown-unknown --lib -- -D warnings`. |
| Architecture, including ignored module-cycle ratchet | 0 | **132 passed, 0 failed, 0 skipped** (1 slow). `cargo-modules` 0.28.0; no blessing. |
| CLI initial discovery | 0 | **2 passed, 0 failed, 423 skipped/outside selection**. This caught the compiled-binary module but missed the source module's actual Rust name. |
| CLI corrected discovery | 0 | **4 passed, 0 failed, 421 skipped/outside selection**: both membership-handler tests and both compiled-binary cases with `keychain-test-support`. |
| Person-link client full (direct and short spelling) | 100 each | On each run: **47 passed, 2 failed, 0 skipped** out of 49. Both failures stop in disposable Keychain creation before assertions. |
| Person-link membership-focused | 0 | **5 passed, 0 failed, 44 skipped/outside selection**; does not close the whole-package Keychain gate. |
| Joined Host, direct worktree temporary path | 100 | **0 passed, 35 failed, 298 skipped/outside selection**. The served control socket hit `SUN_LEN` at fixture setup; the short spelling below was a separate retry. |
| Joined Host, short socket spelling | 100 | **34 passed, 1 failed, 298 skipped/outside selection**; of the 35 selected, one still failed connecting to a canonicalized socket path. |
| Joined Host, explicit F1 attribution case | 0 | **1 passed, 0 failed, 332 skipped/outside selection**; direct PASS names the remote-create attribution test. |
| Tokio, broad selection | 0 | **248 passed, 0 failed, 539 skipped/outside selection**. |
| Tokio, extra F8/V4 Owner-decision replay | 0 | **1 passed, 0 failed, 786 skipped/outside selection**. |
| Workerd, broad selection, isolated exact-pin rebuild | 100 | **240 passed, 2 failed, 500 skipped/outside selection**. Both reds are launcher lifecycle fixtures, not membership/approval/fencing tests. |
| Workerd, extra F8/V4 Owner-decision replay, same fresh bundles | 0 | **1 passed, 0 failed, 741 skipped/outside selection**. The Owner-decision case is under approval calls, not under the broad person-approval route module. |
| Workerd, explicit decisive cases, same fresh bundles | 0 | **13 passed, 0 failed, 729 skipped/outside selection**. Overlaps the broad selection; these are not 13 additional distinct cases. |
| Focused dispatcher/wire/storage/registration package cases | 0 | **11 passed, 0 failed, 648 skipped/outside selection** across eight binaries. |
| Local Central launcher signature and SHA-256 | 0 each | `valid on disk`, `satisfies its Designated Requirement`; observed and expected SHA-256 both `c6bdad6ff1cca6ed4ca7e19e6eaa3bac70c6b5c22cc1dcab1f92f4667bb173cc` at preflight and recheck. |

Cargo printed upstream `workers-rs` unexpanded template-manifest diagnostics and some native compile jobserver/linker warnings. They did not fail the format/Clippy/SQLx gates. Nextest's skipped totals include tests outside each selection; they are not passed cases.

### Remediation proof inspected

- **F1 (final handoff and attribution):** the [shared Person CreateSession fixture](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-conformance/src/portable_session_scenarios/person_create_fencing.rs:182) cuts after registration, before the machine reply leaves the held boundary. Leave and leave/rejoin refuse the Person response without deleting the committed session; a lapsed Person link receives the Reconnect close with no handle. [Owning Central rows](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-conformance/src/portable_session_scenarios/person_create_fencing.rs:474) prove the retained session is attributed to that Person. The [Host integration assertion](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/codex-router-host/tests/integration/joined_remote_create_stack/hardening_cases.rs:228) independently compares the persisted `created_by` and `approver` to `central-person:<id>` and rejects the target Mac's configured Owner for both.
- **F2–F3 (no disclosure through wrong scope):** the paired workspace-collaboration fixtures exercise fresh and retained Accept/Revoke under the wrong pair; they require the same not-found category and unchanged collaboration rows, with valid same-pair progression as a control. The [shared owner reattachment case](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-conformance/src/portable_session_scenarios/owner_membership_fencing.rs:104) compares hidden active/ended/missing semantics after removal and checks the stored state, then validates that fresh authority can still reattach when allowed.
- **F4 (stored membership corruption):** the [Workerd exhausted-generation case](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workspace_join_request_guards.rs:110) and its Tokio counterpart check a pending join that would reactivate an exhausted row: structured corruption, with request and membership state retained. The focused [workspace decoder](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/workspace-model/src/workspace_membership/stored_membership_test.rs:38), [owner-create registration](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/fleet-actor-identity/tests/integration/owner_create_membership_decoding.rs:36) and [person-approval scope](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/fleet-approvals/tests/integration/person_membership_decoding.rs:38) checks make a malformed persisted cell fail closed at each consumer, rather than inferring a valid role or effective authority.
- **F5 (lost committed CreateWorkspace answer):** [Tokio recovery](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-tokio/tests/integration/organization_signin/setup/recovery.rs:14) and [Workerd recovery](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/organization_signin/setup/recovery.rs:10) require an unanswered 1011 close, then exact retry after reopen/crash, not a fake refusal. The owning snapshots include the exact creator member and event and compare pre/post replay effects.
- **F6 (membership CLI/client):** the [command lifecycle](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/codex-router-cli/src/central_command/workspace_members_test.rs:114) drives the actual CLI command handler and Person client over local Tokio Central: parsed subcommands, retained same-ID response, conflict/refusal, typed JSON, and text/list results. [Signed compiled-binary cases](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/codex-router-cli/tests/integration/central_workspace_membership_cli.rs:10) run help, invalid-role rejection, and target-file dispatch with a fixture HOME and no production config/network. They do not claim a compiled-binary login/network lifecycle. The [client tests](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/central-person-link-client/src/person_link_client/membership_calls_test.rs:116) separately check first replies and preservation of the operation ID and `PossiblyApplied` for unanswered or authority-refused replay paths.
- **F7 (withdrawal binds the requester):** the [Workerd guard case](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workspace_join_request_guards.rs:47) and its Tokio twin require outsider fresh/exact-retained operations to remain hidden and compare durable rows before/after, while the actual requester can withdraw/replay.
- **F8 (edge evidence):** the paired [membership races](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workspace_membership_races.rs:25) compare both outcomes and exact survivor/removal state. [Floor-loss fixture](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-conformance/src/portable_session_scenarios/person_create_fencing.rs:239) verifies an unchanged membership row and no registered session; [dispatcher test](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/central-link-call-composition/src/session_create_dispatch_test.rs:456) holds the issued grant to reach registration's own floor check. The [removed-manager fixture](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-conformance/src/portable_session_scenarios/removed_manager_refusals.rs:71) compares fresh and retained refusal/row effects for collaborations, bots and allowances with a third-workspace control. [Owner decision replay](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-conformance/src/signin_fixtures/owner_decision_removal.rs:65) checks byte-identical `notFound` and unchanged proposal/work-log snapshots. Signed-link [machine pagination](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-conformance/src/signin_fixtures/person_link/joined_machine_page.rs:68) supplies over-budget hidden rows and checks the visible cursors against an Owner control; [workspace pagination](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-conformance/src/signin_fixtures/person_link/directory_walk_membership.rs:28) drops a membership revoked mid-walk.


### Remaining verification boundaries

- **Person-link full suite:** `login_keychain::tests::using_the_node_service_would_read_and_change_the_node_item` and `login_keychain::tests::keychain_update_that_ignores_the_expected_value_would_overwrite_a_newer_item` never reach their behavior assertions. Both hit macOS error **−25294**, “The specified keychain could not be found,” at [disposable Keychain creation](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/central-person-link-client/src/login_keychain_test.rs:5), with the same result under the short spelling. This is a fixture-setup blocker, not a demonstrated product regression or a login-Keychain observation.
- **Broader joined Host:** `interactive_admission_cases::admitted_interactive_sessions_prove_themselves_start_delegates_and_survive_restart` still failed at [the CLI-route socket connection](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/codex-router-host/tests/integration/joined_remote_create_stack/interactive_admission_cases.rs:351) with `InvalidInput: path must be shorter than SUN_LEN`. [The production client](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-client/src/collaboration_client.rs:228) canonicalizes the path, so the alias cannot shorten the effective client path. Attempting the alternate `mktemp -d "$HOME/.cache/v73.XXXXXX"` exited 1 (`Operation not permitted`) before nextest started. This leaves that case unverified; the independent signed Host attribution case above did execute and pass. The two pre-existing ignored subprocess CLI cases requiring a separately declared `AGENT_COLLABORATION_BINARY` were not enabled.
- **Broader Workerd launcher lifecycle:** `launcher_command_error_settles_real_bridge_before_returning` hit `PermissionDenied` / OS error 1 at [the fixture's `/bin/ps` call](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workerd_lifecycle_test.rs:35). The exact subprocess preflight `env -u CC -u CXX /bin/ps -axo pid=,ppid=,comm= >/dev/null` was independently denied (exit 126). `launcher_panic_disposes_real_workerd` hit "child selector never reached real readiness" ([parent](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workerd_lifecycle_test.rs:199)); [the child](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/organization_signin/launcher_controls.rs:78) calls the same process witness before the Ready marker. The shared denied prerequisite explains why this route is unqualified; no claim about panic cleanup or the child's uncaptured stderr. The focused and separate Owner-decision runs do not substitute for these two cases.
- The run demonstrates local, synthetic-sign-in governance and owning-store behavior. No hosted Worker deployment, production credentials or browser/provider auth, release, installation, or merge/readiness claim. Full verification TypeScript and hosted Actions were not requested or rechecked on this pin. Local launcher `codesign` is not deployment or code-signature provenance of a release artifact.

### Rebuilt Worker identity

Both public and private-link `test-support` bundles were built with `worker-build` 0.8.7 from this exact HEAD, with `CARGO_PROFILE_DEV_OPT_LEVEL=1`, into the bundle directories of a fresh detached source snapshot at the same pin (`tmp/vw.fM26al/source`). The native harness compiled from that snapshot; the target runner was the snapshot's signing script and the bridge used the snapshot's bundle paths and installed verification dependencies (symlink). No cached original Worker bundle was used or overwritten. The broad, separate Owner-decision, and focused runs used the same artifact hashes. Normal Cargo target cache was shared; SQLx used its own target so its package cleans could not remove these binaries.

```text
b07a713489e74950fc2499d82a2fcf5dc866dc562cdc9a0d10aee29ab42146d7  crates/collaboration-central-cloudflare/build-test-support/index.js
b7465fa2dee8f67df7a1f950e27a170c0e66a402927bd81853da980c5bf63dca  crates/collaboration-central-cloudflare/build-test-support/index_bg.wasm
904b7e4ce1399ada41c6c0b51b1e5475dd4fdea08b12ec6846efe97a14bf4882  crates/collaboration-central-cloudflare/build-link-test-support/index.js
40ea4963f4b0758402467524d7997c74336ba11d536db6d339958bb7b9fef643  crates/collaboration-central-cloudflare/build-link-test-support/index_bg.wasm
```

### Commands and receipts

All command batches used `env -u CC -u CXX`, separate mode-0700 fixture temporary directories, and no escalation. Main checkout commands:
```sh
env -u CC -u CXX git rev-parse HEAD
env -u CC -u CXX git branch --show-current
env -u CC -u CXX git status --short
env -u CC -u CXX git diff --name-status 59f3b2300..73ae2ffd1
env -u CC -u CXX git log --format= --name-only 59f3b2300..73ae2ffd1 -- '*.rs'
env -u CC -u CXX git diff --check 59f3b2300..73ae2ffd1
# Count each surviving path from its git show "73ae2ffd1:$path" blob with awk 'END{print NR}'.
fixture_tmp=$(mktemp -d "$PWD/tmp/v.XXXXXX")
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo fmt --all -- --check
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p workspace-architecture-check --run-ignored all --status-level fail --final-status-level fail
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo clippy -p central-link-call-composition -p central-link-protocol -p central-person-link-client -p codex-router-cli -p codex-router-host -p collaboration-central-conformance -p collaboration-central-core -p collaboration-central-tokio -p fleet-actor-identity -p fleet-approvals -p switchboard-session-registration -p workspace-model --all-targets -- -D warnings
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo clippy -p collaboration-central-cloudflare --features test-support --all-targets -- -D warnings
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo clippy -p collaboration-central-cloudflare --target wasm32-unknown-unknown --lib -- -D warnings
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p codex-router-cli --features keychain-test-support --no-fail-fast --status-level fail --final-status-level fail -E 'test(/workspace_members_test|central_workspace_membership_cli/)'
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p central-person-link-client --no-fail-fast --status-level fail --final-status-level fail
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p codex-router-host --test integration --no-fail-fast --status-level fail --final-status-level fail -E 'test(/joined_remote_create_stack/)'
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p collaboration-central-tokio --test integration --no-fail-fast --status-level fail --final-status-level fail -E 'test(/person_create(_session)?_fencing|owner_membership_fencing|workspace_collaboration|workspace_membership|workspace_join_request|organization_signin|person_approval_routes|workspace_access|removed_manager/)'
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p central-link-call-composition -p central-link-protocol -p fleet-actor-identity -p fleet-approvals -p workspace-model -p switchboard-session-registration --no-fail-fast --status-level fail --final-status-level fail -E 'test(/session_create_dispatch|session_create_rpc|owner_create_membership_decoding|person_membership_decoding|stored_membership|remote_create_registration/)'
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p codex-router-cli --features keychain-test-support --no-fail-fast --status-level fail --final-status-level fail -E 'test(/workspace_members::tests|central_workspace_membership_cli/)'
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p central-person-link-client --no-fail-fast --status-level fail --final-status-level fail -E 'test(/membership_calls::tests/)'
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p collaboration-central-tokio --test integration --no-fail-fast --status-level fail --final-status-level fail -E 'test(/record_owner_decision_rolls_back_and_replays/)'
env -u CC -u CXX codesign --verify --verbose=2 target/debug/central_sign_in_launcher
env -u CC -u CXX shasum -a 256 target/debug/central_sign_in_launcher
env -u CC -u CXX /bin/ps -axo pid=,ppid=,comm= >/dev/null
```

For the direct-vs-short fixture-path comparison, created the displayed `fixture_storage` with `mktemp -d "$PWD/tmp/vh.XXXXXX"` (Host; `vk` for client) and `private_alias` with `mktemp -d /private/tmp/vh.XXXXXX` (respectively `vk`). Only the symlink was in the short path:
```sh
env -u CC -u CXX ln -s "$fixture_storage" "$private_alias/t"
env -u CC -u CXX TMPDIR="$private_alias/t" cargo nextest run -p codex-router-host --test integration --no-fail-fast --status-level fail --final-status-level fail -E 'test(/joined_remote_create_stack/)'
env -u CC -u CXX TMPDIR="$private_alias/t" cargo nextest run -p codex-router-host --test integration --no-fail-fast --status-level pass --final-status-level fail -E 'test(=joined_remote_create_stack::hardening_cases::remote_created_sessions_enforce_d76_settings_authority_and_reject_missing_target_machine_id)'
env -u CC -u CXX TMPDIR="$private_alias/t" cargo nextest run -p central-person-link-client --no-fail-fast --status-level fail --final-status-level fail
env -u CC -u CXX mktemp -d "$HOME/.cache/v73.XXXXXX" # denied before the targeted Host retry
```

Both exact-pin copies used the local shared clone below and a verifier-created symlink to installed verification dependencies. SQLx additionally linked the existing pinned `tmp/rust-tools` and unset `CARGO_TARGET_DIR`, keeping the check's package cleans confined to its detached checkout.
```sh
# From the commissioned worktree; root=$PWD and proof_tmp is an owned mktemp dir under root/tmp.
pin=73ae2ffd1e2accbb0bea3a30fa38be4332de827a
env -u CC -u CXX git clone --quiet --shared --local --no-checkout "$root" "$proof_tmp/source"
env -u CC -u CXX git -C "$proof_tmp/source" checkout --quiet --detach "$pin"
env -u CC -u CXX ln -s "$root/verification/node_modules" "$proof_tmp/source/verification/node_modules"
# SQLx copy only, then run inside that copy:
env -u CC -u CXX ln -s "$root/tmp/rust-tools" "$proof_tmp/source/tmp/rust-tools"
env -u CC -u CXX TMPDIR="$proof_tmp" node verification/tooling/prepare-sqlx.ts --check
env -u CC -u CXX git diff --exit-code "$pin" -- .sqlx
# Worker build in the original pinned source; output_root points from the Worker crate into the detached copy.
env -u CC -u CXX TMPDIR="$fixture_tmp" CARGO_TARGET_DIR="$root/target" CARGO_PROFILE_DEV_OPT_LEVEL=1 worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir "$output_root/build-test-support" -- --locked --features test-support
env -u CC -u CXX TMPDIR="$fixture_tmp" CARGO_TARGET_DIR="$root/target" CARGO_PROFILE_DEV_OPT_LEVEL=1 worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir "$output_root/build-link-test-support" -- --locked --no-default-features --features link,test-support
# Worker tests from the detached copy with that pair of fresh bundles:
env -u CC -u CXX shasum -a 256 crates/collaboration-central-cloudflare/build{,-link}-test-support/{index.js,index_bg.wasm}
env -u CC -u CXX TMPDIR="$fixture_tmp" CARGO_TARGET_DIR="$root/target" cargo nextest run -p collaboration-central-cloudflare --features test-support --test integration --no-fail-fast --status-level fail --final-status-level fail -E 'test(/person_create(_session)?_fencing|owner_membership_fencing|workspace_collaboration|workspace_membership|workspace_join_request|organization_signin|person_approval_routes|workspace_access|removed_manager/)'
env -u CC -u CXX TMPDIR="$fixture_tmp" CARGO_TARGET_DIR="$root/target" cargo nextest run -p collaboration-central-cloudflare --features test-support --test integration --no-fail-fast --status-level fail --final-status-level fail -E 'test(/record_owner_decision_rolls_back_and_replays/)'
env -u CC -u CXX TMPDIR="$fixture_tmp" CARGO_TARGET_DIR="$root/target" cargo nextest run -p collaboration-central-cloudflare --features test-support --test integration --no-fail-fast --status-level pass --final-status-level fail -E 'test(/owner_membership_fencing|person_create_session_fencing|removed_manager_write_refusals|joined_machine_page_hides|directory_walk_drops|lost_create_answer_recovers|last_ledger_statement_failure|bilateral_lifecycle_governance|withdrawal_binds_its_requester|approval_over_an_exhausted_generation|competing_self_leaves|concurrent_mutual_removal|0027_store_with_workspaces/)'
```

Both Worker bundle builds exited 0. The final pin/signature check at 2026-12-07 07:28:23 UTC exited 0. Owned scratch directories and the short aliases were cleaned; the ordinary `target` cache and pre-existing Worker bundles were left in place.

```text
arch: Nextest run ID 05344c1d-1083-4505-903f-dfb45cbb8afb with nextest profile: default
  Summary [ 593.374s] 132 tests run: 132 passed (1 slow), 0 skipped (exit 0)
cli: Nextest run ID 58be8151-3f22-4350-a581-e6fcbaf7abae with nextest profile: default
  Summary [   0.506s] 2 tests run: 2 passed, 423 skipped (exit 0)
cli_complete: Nextest run ID 1a5f10ce-ae6c-4d44-b4da-d6a343ac1603 with nextest profile: default
  Summary [   0.882s] 4 tests run: 4 passed, 421 skipped (exit 0)
person_client: Nextest run ID 7fcbe6fb-9d67-4540-8991-2863fd3d4c42 with nextest profile: default
  Summary [   7.758s] 49 tests run: 47 passed, 2 failed, 0 skipped (exit 100)
client_short: Nextest run ID 3b939621-0d44-4fae-bd9e-8a6337f61bb9 with nextest profile: default
  Summary [   6.488s] 49 tests run: 47 passed, 2 failed, 0 skipped (exit 100)
client_membership: Nextest run ID 3db54bc5-516c-4748-ac66-a99d6a47404e with nextest profile: default
  Summary [   2.762s] 5 tests run: 5 passed, 44 skipped (exit 0)
host: Nextest run ID 646294e3-f9a8-4ef1-86f9-89ca0caf0aef with nextest profile: default
  Summary [   5.944s] 35 tests run: 0 passed, 35 failed, 298 skipped (exit 100)
host_short: Nextest run ID 17b71f89-4ea6-4f6a-bc1a-f62276a11005 with nextest profile: default
  Summary [  15.251s] 35 tests run: 34 passed, 1 failed, 298 skipped (exit 100)
host_attribution: Nextest run ID 7979312d-1dbf-4500-9bb8-91e18686d178 with nextest profile: default
  Summary [   1.873s] 1 test run: 1 passed, 332 skipped (exit 0)
tokio: Nextest run ID 77579f8a-413e-49dd-9957-96b99aea87bc with nextest profile: default
  Summary [  59.602s] 248 tests run: 248 passed, 539 skipped (exit 0)
tokio_v4: Nextest run ID 02f6987a-fbb6-4a55-b614-7a968488546d with nextest profile: default
  Summary [   0.504s] 1 test run: 1 passed, 786 skipped (exit 0)
workerd: Nextest run ID 70f5ee8f-8dfb-4fb1-8cf9-daff7e344d44 with nextest profile: default
  Summary [ 487.415s] 242 tests run: 240 passed, 2 failed, 500 skipped (exit 100)
workerd_v4: Nextest run ID 2f463aec-e59d-4c06-bb46-9efd23c1abcb with nextest profile: default
  Summary [   3.072s] 1 test run: 1 passed, 741 skipped (exit 0)
workerd_focused: Nextest run ID 0c3a216a-4456-4c9e-9dc1-0fdf5b7d81e9 with nextest profile: default
  Summary [  21.191s] 13 tests run: 13 passed, 729 skipped (exit 0)
focused: Nextest run ID 7d4dbfe9-5e18-4542-b179-3ed8966f64b6 with nextest profile: default
  Summary [   1.945s] 11 tests run: 11 passed, 648 skipped (exit 0)
```

## Remediation 3 delta re-verification — `7b2fb87a2`

**VERIFIED at `7b2fb87a2` for the commissioned Remediation 3 delta.** All requested local gates passed. This verdict credits the independent exact-head green observations; it is not a new whole-PR or sensitivity-rerun receipt.

### Target and receipts

- Exact pin `7b2fb87a22c2162b6ff96ef2c24c8c86e7f2dd04`, tree `2d1b9e232dec571756909eaec19541ecb37a8693`, branch `feat/m2b-del04-workspace-members`; only Remediation 3 in `73ae2ffd1..7b2fb87a2`. Initial and final tracked/worktree status were clean; `git diff --check` exited 0.
- The endpoint diff and per-commit union had the same **11** Rust paths. All 11 exact pinned blobs were **≤600** physical lines; **0 exceptions**, maximum **594** in `crates/collaboration-central-tokio/tests/integration/workspace_requests/workspace_collaboration.rs`.
- Command fixtures used private `TMPDIR` roots below the worktree's `tmp/`; `CC` and `CXX` were unset. No tracked files were edited, no production `codex-router` or `askluna-production` was touched, and no escalation was used. Only this report append was retained.

| Gate | Exit | Observed result |
|---|---:|---|
| Rust formatting | 0 | `cargo fmt --all -- --check`, no findings. |
| Clippy, native packages | 0 | switchboard-central-link, collaboration-central-core, codex-router-cli with `keychain-test-support`, collaboration-central-conformance, collaboration-central-tokio; `--all-targets -- -D warnings`. |
| Clippy, Cloudflare native | 0 | `--features test-support --all-targets -- -D warnings`. |
| Clippy, Cloudflare Wasm | 0 | `--target wasm32-unknown-unknown --lib -- -D warnings`. |
| switchboard-central-link full package | 0 | **87 passed, 0 failed, 0 skipped**, including notice-cap cases. |
| CLI membership handler and compiled binary | 0 | **4 passed, 0 failed, 421 skipped/outside selection**. |
| Tokio, collaboration and Owner membership fencing | 0 | **7 passed, 0 failed, 780 skipped/outside selection**. |
| Workerd, same selection, freshly rebuilt at exact pin | 0 | **7 passed, 0 failed, 735 skipped/outside selection**. |
| Local launcher signature + SHA-256 | 0 each | `valid on disk`, `satisfies its Designated Requirement`; both initial and post-run digests matched `07f4c5b73bca33e49652784c9954ae602212882d43d0d6c7721ff23d930bea06`. |

The upstream `workers-rs` unexpanded template messages and native debug linker warnings in the tool output did not change the gate exit codes.

### Remediation assertions checked

- **F2 — pair before retained log.** The [guard in Central](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-core/src/workspace_collaboration_requests.rs:182) runs before the digest and request-log lookup. The [Tokio helper](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-tokio/tests/integration/workspace_requests/workspace_collaboration_support.rs:197) and [Workerd helper](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-cloudflare/tests/integration/workspace_requests/workspace_collaboration_support.rs:190) first assert that the conflicting ID really has a retained row. They then drive wrong-pair and missing IDs, fresh and reused, and require the corresponding `CollaborationNotFound` rather than `RequestIdReused` or a retained success. Before/after snapshots compare both `workspace_collaborations` and `runtime_request_log`; same-pair replay and changed-intent controls remain.
- **F6 — closed, paged JSON.** The [Tokio-backed CLI handler test](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/codex-router-cli/src/central_command/workspace_members_test.rs:110) strips the newline, decodes the exact output into `WorkspaceMembershipReply::MembersPage`, and compares serialization bytes. It requires the discriminator and the `next` field even for the terminal page. The [limit-one case](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/codex-router-cli/src/central_command/workspace_members_test.rs:358) follows the exact cursor with `--after`, sees the terminal page, and verifies text mode still walks both pages. The [compiled binary cases](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/codex-router-cli/tests/integration/central_workspace_membership_cli.rs:57) verify the real signed binary exposes the flags, not a compiled-binary production-login journey.
- **F8 — migrated-null Person replay.** The shared [owner membership fencing fixture](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-conformance/src/portable_session_scenarios/owner_membership_fencing.rs:187) models a migrated row by clearing the stored authorization generation, then replays the original Person issuing operation. It requires `NotPermitted` and exact unchanged rows before checking that the Mac claim returns `OwnerStandingChanged` and also leaves rows unchanged. This pins both checked entry points, not a migration run from a released store.
- **Notice-cap fixture.** [CreateSession fixture](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/switchboard-central-link/src/mac_call_notice_cap_test.rs:77) decodes the typed Person creator rather than the retired Owner value. The full package includes the [registered notice-cap module](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/switchboard-central-link/src/mac_call_lane.rs:506), so the two capacity cases named in the notes and the other non-ignored cases ran.

### Sensitivity and review notes

Read all 98 lines of [the Implementer receipt](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/tmp/del04-sensitivity-and-review-checks.md:1) (SHA-256 `848bbd1003cce0c9bb8df27202582f87a3934b8054d95012189e18a902091a5b`, preserved). The current assertions match the reported F2, F6, and F8 red oracles. The note distinguishes the rebuilt Workerd F2 red from the Tokio-only migrated-null/race reds and reports the notice-cap red as earlier hosted evidence, not as a deliberate mutation. I independently ran the restored green paths above; I did not reproduce mutants, validate historical CI logs, or count reported reds as independent observations.

The note's automated review run was **exit 1 / incomplete**, with 2 R004 pieces unavailable for credentials and 0 evaluated; R001–R003 selected no pieces. Its manual dispositions are not an automated green. Spot checks corroborate the stated facts: the assertions file is reached through a `#[cfg(test)]` module, and the PR-base diff of `provider_remote_create.rs` is exactly three lines removed (the owner lookup). I did not rerun model-backed review checks or obtain credentials. The exact Git commit is unsigned (`%G? = N`); this is separate from the valid launcher executable signature.


### Workerd artifact provenance and verification boundary

Both Worker variants were freshly built (exit 0 each) with `worker-build` 0.8.7 from the commissioned exact pin, with outputs directed into the separate detached same-pin worktree `tmp/r7w.gx61WR/source`. The Rust integration harness and bridge resolved to that detached source root and its new bundle directories, not the ordinary checkout's pre-existing Worker bundles. The original Cargo target was only a build cache and the verifier linked installed verification dependencies into the detached checkout. The snapshot's final tracked diff was empty. The exact-head/signed-launcher recheck at **2026-12-07 08:28:40 UTC** exited 0; the sensitivity receipt hash was unchanged and no owned fixture or detached-copy directories remained.

```text
b07a713489e74950fc2499d82a2fcf5dc866dc562cdc9a0d10aee29ab42146d7  crates/collaboration-central-cloudflare/build-test-support/index.js
2455fc26ae1666f3e6716066faf20dcf0be547052cb20b30406208cdcac7bc36  crates/collaboration-central-cloudflare/build-test-support/index_bg.wasm
904b7e4ce1399ada41c6c0b51b1e5475dd4fdea08b12ec6846efe97a14bf4882  crates/collaboration-central-cloudflare/build-link-test-support/index.js
1c334c0153b3990cde287932cccd5fd77ffab0da392818a125766ba804f99268  crates/collaboration-central-cloudflare/build-link-test-support/index_bg.wasm
```

This is a targeted Remediation 3 result. No full Workerd suite, earlier broad Host/Keychain/lifecycle fixture gate, broad architecture/SQLx/TypeScript suite, hosted CI, release, installed activation, or merge readiness was reverified or closed. The prior report sections remain their own receipts.

### Commands and nextest receipts

From the commissioned worktree unless stated otherwise. Each run above got its own `fixture_tmp`:
```sh
env -u CC -u CXX git rev-parse HEAD
env -u CC -u CXX git branch --show-current
env -u CC -u CXX git status --short
env -u CC -u CXX git diff --name-status 73ae2ffd1..7b2fb87a2
env -u CC -u CXX git diff --check 73ae2ffd1..7b2fb87a2
env -u CC -u CXX git log --format= --name-only 73ae2ffd1..7b2fb87a2 -- '*.rs'
# Count the endpoint blob for each touched Rust path via git show "7b2fb87a2:$path" | awk 'END{print NR}'.
fixture_tmp=$(mktemp -d "$PWD/tmp/r7.XXXXXX")
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo fmt --all -- --check
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo clippy -p switchboard-central-link -p collaboration-central-core -p codex-router-cli -p collaboration-central-conformance -p collaboration-central-tokio --features codex-router-cli/keychain-test-support --all-targets -- -D warnings
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo clippy -p collaboration-central-cloudflare --features test-support --all-targets -- -D warnings
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo clippy -p collaboration-central-cloudflare --target wasm32-unknown-unknown --lib -- -D warnings
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p switchboard-central-link --no-fail-fast --status-level fail --final-status-level fail
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p codex-router-cli --features keychain-test-support --no-fail-fast --status-level fail --final-status-level fail -E 'test(/workspace_members::tests|central_workspace_membership_cli/)'
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p collaboration-central-tokio --test integration --no-fail-fast --status-level fail --final-status-level fail -E 'test(/workspace_collaboration|owner_membership_fencing/)'
env -u CC -u CXX codesign --verify --verbose=2 target/debug/central_sign_in_launcher
env -u CC -u CXX shasum -a 256 target/debug/central_sign_in_launcher
env -u CC -u CXX shasum -a 256 tmp/del04-sensitivity-and-review-checks.md
env -u CC -u CXX nl -ba tmp/del04-sensitivity-and-review-checks.md
```

Isolated Worker run (same checked source pin for both builds, followed by testing from the detached source against only those freshly generated bundle paths):
```sh
root=$PWD
fixture_tmp=$(mktemp -d "$root/tmp/r7t.XXXXXX")
proof_tmp=$(mktemp -d "$root/tmp/r7w.XXXXXX")
pin=7b2fb87a22c2162b6ff96ef2c24c8c86e7f2dd04
env -u CC -u CXX git clone --quiet --shared --local --no-checkout "$root" "$proof_tmp/source"
env -u CC -u CXX git -C "$proof_tmp/source" checkout --quiet --detach "$pin"
env -u CC -u CXX ln -s "$root/verification/node_modules" "$proof_tmp/source/verification/node_modules"
# output_root was the crate-relative path "../../tmp/${proof_tmp:t}/source/crates/collaboration-central-cloudflare" in zsh.
env -u CC -u CXX TMPDIR="$fixture_tmp" CARGO_TARGET_DIR="$root/target" CARGO_PROFILE_DEV_OPT_LEVEL=1 worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir "$output_root/build-test-support" -- --locked --features test-support
env -u CC -u CXX TMPDIR="$fixture_tmp" CARGO_TARGET_DIR="$root/target" CARGO_PROFILE_DEV_OPT_LEVEL=1 worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir "$output_root/build-link-test-support" -- --locked --no-default-features --features link,test-support
# From "$proof_tmp/source":
env -u CC -u CXX shasum -a 256 crates/collaboration-central-cloudflare/build{,-link}-test-support/{index.js,index_bg.wasm}
env -u CC -u CXX TMPDIR="$fixture_tmp" CARGO_TARGET_DIR="$root/target" cargo nextest run -p collaboration-central-cloudflare --features test-support --test integration --no-fail-fast --status-level fail --final-status-level fail -E 'test(/workspace_collaboration|owner_membership_fencing/)'
env -u CC -u CXX git diff --exit-code "$pin" --
```

```text
switchboard: Nextest run ID 1256c9bb-7b33-41f6-9448-8c2a4e390089 with nextest profile: default
  Summary [   8.768s] 87 tests run: 87 passed, 0 skipped (exit 0)
cli: Nextest run ID d0aea976-70d1-406a-b14f-75a043c7fe50 with nextest profile: default
  Summary [   0.835s] 4 tests run: 4 passed, 421 skipped (exit 0)
tokio: Nextest run ID d4f24ea0-59d6-4dcf-9367-ecb3a561e439 with nextest profile: default
  Summary [   2.133s] 7 tests run: 7 passed, 780 skipped (exit 0)
workerd: Nextest run ID 27ab5d22-333e-425c-a16e-d1c40e5de903 with nextest profile: default
  Summary [  15.153s] 7 tests run: 7 passed, 735 skipped (exit 0)
```

## Remediation 4 CLI delta verification at `77c988ab1`

**VERIFIED at `77c988ab1`.** All three commissioned CLI gates passed.

### Checkout and commands

HEAD was `77c988ab116cc2b3f91e4522c7f010443d9248c0` on `feat/m2b-del04-workspace-members`. The working tree was clean before and after the runs. `git diff --check 7b2fb87a2..77c988ab1` exited 0. The delta contains these three CLI Rust paths, with line counts from their pinned blobs.

| Path under `crates/codex-router-cli/` | Lines |
|---|---:|
| `src/central_command/workspace_members.rs` | 500 |
| `src/central_command/workspace_members_test.rs` | 439 |
| `tests/integration/central_workspace_membership_cli.rs` | 169 |

Each gate used its own private directory under `$PWD/tmp`. All three directories were removed after the runs.

```sh
# Allocate a separate fixture_tmp for each gate.
fixture_tmp=$(mktemp -d "$PWD/tmp/r77.XXXXXX")
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo fmt --all -- --check
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo clippy -p codex-router-cli --features keychain-test-support --all-targets -- -D warnings
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p codex-router-cli --features keychain-test-support --status-level fail --final-status-level fail -E 'test(/workspace_members::tests|central_workspace_membership_cli/)'
shasum -a 256 tmp/del04-sensitivity-and-review-checks.md
```

| Gate | Exit | Result |
|---|---:|---|
| Format | 0 | Empty formatter output |
| CLI Clippy with `keychain-test-support` | 0 | All targets passed with `-D warnings` |
| CLI membership nextest selection | 0 | 5 passed, 0 failed, 421 outside selection |

```text
Nextest run ID 26d010f1-c104-463b-9719-37d642b32349 with nextest profile: default
Starting 5 tests across 4 binaries (421 tests skipped)
Summary [   1.390s] 5 tests run: 5 passed, 421 skipped
```

Cargo printed cached `workers-rs` template-manifest diagnostics during Clippy and nextest. The nextest command also printed jobserver and debug link warnings. Both commands completed with exit 0.

### Cursor assertions

- The CLI parses `--after` as a typed `MembershipCursor` and forwards the supplied workspace ID and membership ID in the Central request. Central compares the cursor's workspace to the requested workspace before fetching the page. [CLI request construction](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/codex-router-cli/src/central_command/workspace_members.rs:189) [Central cursor guard](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/collaboration-central-core/src/workspace_governance/membership_requests.rs:137)
- The Tokio-backed CLI test continues Workspace A with the printed `next` object, then reuses that cursor while requesting Workspace B, where the caller is a manager. It requires exit code 3 and the typed `InvalidCursor` reply from Central. This assertion detects a CLI that substitutes Workspace B's ID into the cursor. [CLI lifecycle test](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/codex-router-cli/src/central_command/workspace_members_test.rs:404)
- The compiled binary returns exit code 2, an `--after` diagnostic, and empty stdout for a bare ID, malformed JSON, a missing workspace ID, an extra field, and an invalid workspace ID. A valid object reaches the missing Fleet target-file check. [Compiled binary assertions](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/codex-router-cli/tests/integration/central_workspace_membership_cli.rs:136)

The sensitivity receipt SHA-256 was `eaac4113932a49c621b4e169ae1fa23a4484f775b29bcab6e5fcd587c039632d` before and after the gates. Its R4-1 row attributes the cursor-rewrite mutation and observed red to the Implementer. The current assertion matches that reported failure condition. This verification covered the committed CLI gate runs and source inspection. [Sensitivity receipt](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/tmp/del04-sensitivity-and-review-checks.md:36)

## Approval guard delta verification at `d3a5e2a`

**VERIFIED at `d3a5e2a`.** All four requested gates passed. The supplied receipts record `proven` for all 13 surviving sites across eight guard groups.

### Checkout and gate results

HEAD was `d3a5e2a5f46475f17f3717693ea0b01030f57f17` on `feat/m2b-del04-workspace-members`. Git status was clean before and after the runs. The complete diff from `77c988ab1` was `crates/fleet-approvals/tests/integration/scope.rs` and `verification/tooling/approval-guard-witnesses.json`. The pinned `scope.rs` blob was 350 lines. `git diff --check` exited 0.

| Gate | Exit | Observation |
|---|---:|---|
| Format | 0 | Empty formatter output |
| fleet-approvals Clippy | 0 | All targets passed with `-D warnings` |
| fleet-approvals nextest | 0 | 329 passed, 0 failed, 0 skipped |
| Verification TypeScript check | 0 | pnpm 12.14.0 ran the main and behavior-peer type checks |

Every gate used a separate private directory under `$PWD/tmp`. All four directories were removed. Cargo printed upstream template-manifest diagnostics and nextest printed a build-script jobserver warning. The gates completed with the exit codes shown.

```sh
env -u CC -u CXX git rev-parse HEAD
env -u CC -u CXX git status --short
env -u CC -u CXX git diff --name-status 77c988ab1..d3a5e2a
env -u CC -u CXX git diff --check 77c988ab1..d3a5e2a
git show d3a5e2a:crates/fleet-approvals/tests/integration/scope.rs | awk 'END{print NR}'
# Each gate received a separate directory as fixture_tmp.
fixture_tmp=$(mktemp -d "$PWD/tmp/rd3.XXXXXX")
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo fmt --all -- --check
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo clippy -p fleet-approvals --all-targets -- -D warnings
env -u CC -u CXX TMPDIR="$fixture_tmp" cargo nextest run -p fleet-approvals --status-level fail --final-status-level fail
pin_bin="$HOME/Library/pnpm/package-manager-store/v11/links/@/pnpm/12.14.0/fa4b6de714eee5e41198578d37b51a0becbe0643d80916ccfc693ffd9491d0c0/bin"
env -u CC -u CXX TMPDIR="$fixture_tmp" PATH="$pin_bin:$PATH" pnpm --version
env -u CC -u CXX TMPDIR="$fixture_tmp" PATH="$pin_bin:$PATH" pnpm --dir verification run check
shasum -a 256 tmp/del04-sensitivity-and-review-checks.md tmp/del04-approval-guards-{batch1,batch2,g13}.json
```

```text
Nextest run ID 18f9d75e-eb3a-4734-ba49-6cb647ffe9de with nextest profile: default
Starting 329 tests across 2 binaries
Summary [  12.687s] 329 tests run: 329 passed, 0 skipped
```

### Receipt checks

Parsed the three JSON receipts and checked each selected guard and removal against its source manifest. The check matched site names, files, packages, test targets, selectors, and expected failure signals. It also reconciled the receipts' group and removal counts, confirmed empty overlay lists, and rejected duplicate sites.

| Receipt | Recorded source | Surviving sites recorded as `proven` |
|---|---|---|
| batch1 | `77c988ab1` | G18 ×1, G21 ×1, G22 ×2 |
| batch2 | `77c988ab1` | G23 ×2, G40 ×2, G47 ×2, G64 ×2 |
| g13 | `d3a5e2a` | G13 ×1 |
| Total | | **13 unique sites in 8 guard groups** |

Batch 1 also preserves the earlier G13 `wrong_signal` result from the store-level witness. The dedicated G13 receipt records the new reducer witness at the full requested SHA and captures the manifest's required failure message and the erroneous raise receipt where `SessionEnded` was expected. All 12 other selected manifest entries matched across the two commits. The historical receipt statuses are recorded evidence from their respective source commits. The independent runs for this section exercised the unmodified checkout. [G13 assertion](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/crates/fleet-approvals/tests/integration/scope.rs:91) [Manifest entry](/Users/shravansunder/code/projects/codex-router.feat-m2b-del04-workspace-members/verification/tooling/approval-guard-witnesses.json:371)

SHA-256 output matched before and after the gates.

```text
77e55e2fd218884200ab62c6b5d18f3f3b5dbb75bb2e2c383e84aeb5af55dca2  tmp/del04-sensitivity-and-review-checks.md
1e2597633318baf9415fc383746b5a62be0eb42030731cf533e91d85919ee1e1  tmp/del04-approval-guards-batch1.json
9c8752adab4850f50c7d7e084a075bea9c1c2162a4598a45192f600f6526de5d  tmp/del04-approval-guards-batch2.json
7ec33b8b98341627df64d42d286af79dd178d486d49ac257168b256162e0f275  tmp/del04-approval-guards-g13.json
```

**Carry-forward at `133259393`** — VERIFIED at `133259393` for the requested local delta. Full HEAD `133259393f5dbdc5f888378993209f2a416fb0f4` matched and the tree was clean. `git diff --stat d3a5e2a..133259393` showed only `Cargo.lock` (`serde_json` 1.0.150 → 1.0.157) and `central_workspace_membership_cli.rs` (platform-specific stderr assertion), with 12 insertions and 7 deletions. `cargo fmt --all -- --check`, `cargo clippy -p codex-router-cli --features keychain-test-support --all-targets -- -D warnings`, and `cargo nextest run -p codex-router-cli --features keychain-test-support --test integration --status-level fail --final-status-level fail -E 'test(/central_workspace_membership_cli/)'` each exited 0 with private worktree temporary directories and `CC`/`CXX` unset. Nextest passed 3/3 on macOS, with 30 outside the selection (`ccf9fd24-8ab5-4f8d-8a42-b462b50fb58a`). Linux coverage is assigned to the exact-SHA CI run. Its planner had passed and the workspace test build was queued when checked. [Linux CI run](https://github.com/agentswitchboard/agent-collaboration/actions/runs/47802526241)
