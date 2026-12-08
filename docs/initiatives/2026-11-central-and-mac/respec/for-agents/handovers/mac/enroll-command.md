## WHAT I WAS BUILDING

I wired Mac enrollment into the Router CLI so a person can approve enrollment in their browser with `codex-router enroll` and use `codex-router enrollment status` to read the Mac’s stored enrollment and Machine ID without Keychain access.

## STATE

`feat/enroll-command` is clean at `3f319dbf27a7efb077a0df2e3f4ca3736e86c424`, matching open [PR #410](https://github.com/agentswitchboard/agent-collaboration/pull/410). The Lead merged main into the branch after my reviewed commit `06e78a30`. Main already has the underlying enrollment client and store, the scope guard (#402), and the store lifecycle work (#407). The three CLI commits remain on the PR branch. GitHub showed one workspace shard still in progress when checked.

## WHAT WORKS, AND HOW I KNOW

My signed local runs were on `06e78a30`, with LLVM 22 and offline Cargo:

- `cargo nextest run --locked --profile ci -p codex-router-cli --features keychain-test-support` — 357 passed, 3 skipped. Compiled tests cover status across a live WAL, lock errors, Machine ID and refusal of debug database aliases. Scripted approval tests distinguish definite save failure, unknown save outcome and saved-but-close-failed.
- `cargo nextest run --locked --profile ci -p switchboard-machine-core-store -p switchboard-machine-enrollment-store -p switchboard-machine-enrollment --features switchboard-machine-enrollment-store/test-support` — 217 passed, 1 skipped. The forced old WAL probe missed a committed row as expected, 1 failed. The pre-fix CLI and approval controls failed 3 and 2 respectively.
- `cargo nextest run --locked --profile ci -p workspace-architecture-check` — 122 passed, 1 skipped. `cargo nextest run --locked -p workspace-architecture-check --run-ignored only` — 1 passed, 122 skipped. Workspace and scoped Clippy, fmt and diff checks exited 0. The reviewer’s confirmation on this pin found zero must-fix issues.

## WHAT IS NOT BUILT OR NOT VERIFIED

Local rerun at `3f319dbf`, live Host contention, and signed debug enrollment against staging with native Keychain and browser approval — not run by me. The CLI approval tests use loopback sign-in and a scripted store. Compiled status uses real SQLite with inert sealed bytes and fail-closed Keychain support. The Lead owns staging and merge. Status reports stored state and the Machine ID. It does not probe central health. Ended status omits the retained sign-in origin. The debug path checks catch accidental aliases, with a known same-account check-to-open window.

## WHAT I WOULD RIP OUT OR SIMPLIFY

- [enrollment_root.rs](/Users/shravansunder/code/projects/codex-router.feat-enroll-command/crates/codex-router-cli/src/enrollment_root.rs) checks the root twice before trying to create it. Keep the recheck after creation or `AlreadyExists` and the guard immediately before each open. Rename `database_path` so callers see that it performs filesystem checks, and `from_process` so it says what it validates.
- [enrollment_attempt.rs](/Users/shravansunder/code/projects/codex-router.feat-enroll-command/crates/switchboard-machine-enrollment/src/enrollment_attempt.rs) carries an `earlier_write_unresolved` flag through the retry loop. Make the write and reconciliation phases explicit if this grows. The device flow has a reducer in [device_state.rs](/Users/shravansunder/code/projects/codex-router.feat-enroll-command/crates/switchboard-machine-enrollment/src/device_state.rs) and does not use `state-machine-core`. The neighboring worker/reaper from #407 has its own typed lifecycle in [worker_lifecycle.rs](/Users/shravansunder/code/projects/codex-router.feat-enroll-command/crates/switchboard-machine-enrollment-store/src/worker_lifecycle.rs), also outside that engine. Leave the finite CLI open/run/close sequence direct.
- The review fixes cover reproduced cases. The proposed custom SQLite VFS and directory anchoring for same-account path replacement were declined and never built.

## WHERE THINGS ARE

- Brief and discovery — [brief.md](/Users/shravansunder/code/projects/codex-router.feat-enroll-command/tmp/2026-11-23-enroll-command/brief.md), [step-zero.md](/Users/shravansunder/code/projects/codex-router.feat-enroll-command/tmp/2026-11-23-enroll-command/step-zero.md).
- Lead rulings — [Step Zero](/Users/shravansunder/code/projects/codex-router.feat-enroll-command/tmp/2026-11-23-enroll-command/lead-rulings-step-zero.md), [architecture](/Users/shravansunder/code/projects/codex-router.feat-enroll-command/tmp/2026-11-23-enroll-command/lead-ruling-architecture.md), [WAL](/Users/shravansunder/code/projects/codex-router.feat-enroll-command/tmp/2026-11-23-enroll-command/lead-ruling-status-wal.md), [after review](/Users/shravansunder/code/projects/codex-router.feat-enroll-command/tmp/2026-11-23-enroll-command/lead-rulings-after-review.md).
- [Initial handback](/Users/shravansunder/code/projects/codex-router.feat-enroll-command/tmp/2026-11-23-enroll-command/handback.md), [review correction handback](/Users/shravansunder/code/projects/codex-router.feat-enroll-command/tmp/2026-11-23-enroll-command/r2-handback.md), and [receipt directory](/Users/shravansunder/code/projects/codex-router.feat-enroll-command/tmp/2026-11-23-enroll-command). Both handbacks link the exact logs.
- [Independent review](/Users/shravansunder/code/projects/codex-router.feat-acp-cli-actions/tmp/2026-11-23-enroll-command-review/review.md), [confirmation](/Users/shravansunder/code/projects/codex-router.feat-acp-cli-actions/tmp/2026-11-23-enroll-command-review/confirmation.md), [owner cleanup rules](/Users/shravansunder/code/projects/codex-router.feat-acp-cli-actions/tmp/2026-11-23-cleanup/builders.md).

## RESIDUE

[Worktree](/Users/shravansunder/code/projects/codex-router.feat-enroll-command) and its [target](/Users/shravansunder/code/projects/codex-router.feat-enroll-command/target) remain for review and staging, about 5.1 GiB on disk. No separate wrong-build target or live fixture process was found. The two task-owned SQLite probe directories and two proven Serve fixtures were removed. `/private/tmp/crh-53474-0` and `/private/tmp/crh-55447-0` remain after automatic approval review rejected deletion on unproven ownership. Four smaller fixtures also have unverified ownership. See the initial handback for paths.
