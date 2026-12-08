## WHAT I WAS BUILDING

C6 lets a Router start a Fleet session for a named project or inherit its parent’s project, and lets Central record the session’s permanent workspace before the Router launches it.

## STATE

PR #404, branch `feat/central-session-project-and-workspace`, clean at `b52ca96bc09342ee267854d7d83b39b0a4b01e5b`. Main `cb82bc6543ece324fe12de32308fb9606473e1ce` includes PR #403’s erasure migration 0015 and is the merge’s second parent. The remote PR branch ends at second correction `531becc8e`. The parked merge is local. C6 and migration 0016 are pending merge to main.

## WHAT WORKS, AND HOW I KNOW

- `cargo nextest run --locked -p collaboration-central-tokio --features test-support --no-tests fail --no-fail-fast` passed 684/684. The real-link test proves that admission checks the owning project and that both migrations and the session coordinates survive reopen. The erasure real-link case also passed.
- `cargo nextest run --locked -p fleet-storage-schema --features test-support --lib --no-tests fail` passed 1/1. The catalog has migrations 1–16, followed by probe 17 in test support. `git diff --name-status HEAD^2 HEAD -- crates/fleet-storage-schema/migrations` shows only the addition of `0016_session_project_workspace.sql`.
- `pnpm --dir verification run test` passed 1,463/1,463. `pnpm --dir verification run test:workerd` passed 59/59. `cargo nextest run --locked -p collaboration-central-cloudflare --features test-support --lib --no-tests fail --no-fail-fast` passed 8/8.
- `bash tmp/2026-11-23-session-project-and-workspace/run-final-pr403.sh worker-builds` passed seven commands, including wasm Clippy, all four bundles, and both production guards.
- At second correction `531becc8e`, `cargo nextest run --locked -p fleet-actor-identity --no-tests fail --no-fail-fast` passed 15/15. After rotation, matching Create attempts 1, 2, and 3 leave the entire expired reservation row unchanged. Bind can persist its projected settlement. `cargo test --locked -p fleet-runtime-ports --doc` passed the private-proof compile-fail case.

## WHAT IS NOT BUILT OR NOT VERIFIED

The full Workerd Rust integration run was stopped by order after 119 passes, two interrupted cases, and 543 selected cases unreached. The Workerd session-project reopen case was not run on the merged head. The full run used `bash tmp/2026-11-23-session-project-and-workspace/run-final-pr403.sh worker`. The isolated storage fixtures can supply a positive membership result through test support. The real-link fixtures use the actual workspace read. No product stub is known. Independent observation, hosted CI on this head, deployment, and the installed Mac start flow were not run. The Mac tool’s project input and returning the workspace to its caller belong to the Mac work. The new specification was not started.

## WHAT I WOULD RIP OUT OR SIMPLIFY

- Cut the one-line runtime wrapper in `crates/fleet-runtime/src/session_start_project.rs` and move the lookup into the Create route. Right now `crates/collaboration-central-core/src/typed_link_dispatch.rs`, `typed_link_application.rs`, and `crates/central-link-call-composition/src/organization_dispatch.rs` pass `project_lookup` through the generic dispatcher. Bind, End, and approvals have no use for it. Give Create the narrow owner-read capability directly.
- Put the Create decision in one place. `crates/fleet-actor-identity/src/session_service.rs` decides whether to get a secret, and `session_machine.rs` decides again whether to rotate it. The latter is an explicit Central engine machine using the shared transition vocabulary. The former still carries part of the lifecycle in ordinary control flow. I would make the machine own the distinction between create, rotate, and readback, with the service performing only the requested I/O. Keep the deadline projection in `session_state.rs` visible in that model. The Mac start reducer already implements `state_machine_core::StateMachine`.
- Keep the two allowance reads around the owner-store call, but share their row decoding in `crates/fleet-machine-login/src/session_enrollment_reads.rs`. A withdrawal or archive between those reads is real and tested. The two different adapters for the same query make the rule harder to see.
- Rename `NamedProjectMembership` in `crates/fleet-runtime-ports/src/session_project_lookup.rs`. It also holds a missing row or a store error. Call it `ProjectOwnerRead`. Keep the private scope check. I would cut any plan to seal `WorkspaceStores` for the review’s hypothetical forged transport. Replacing that transport requires composing Central, which already grants the caller the store capabilities. The ruling disposed that finding. It also disposed equalizing the query timing of withdrawn and absent allowances within one organization. No timing padding or trait seal was added.

## WHERE THINGS ARE

- Brief, C6 contract, review brief, and rulings are in `/Users/shravansunder/code/projects/codex-router.collab-improvements/tmp/2026-11-19-unravel/`. Start with `brief-session-project-and-workspace.md`, `contract-c6-session-start-names-project.md`, `brief-session-project-review.md`, and `ruling-session-project-review.md`.
- Parked state and exact resume command are in `/Users/shravansunder/code/projects/codex-router.feat-central-session-project-and-workspace/tmp/PARKED.md`.
- Review, checkpoints, original type and ready handbacks, both correction handbacks, final suite runner, and final PR draft are in `/Users/shravansunder/code/projects/codex-router.feat-central-session-project-and-workspace/tmp/2026-11-23-session-project-and-workspace/`. Read `review.md`, `merge-checkpoint.md`, `handback-corrected-2.md`, and `run-final-pr403.sh` first. Draft files are `pr-final-title.txt` and `pr-final-body.md`.
- Final commands, head pins, exit codes, and the preserved interrupt log are in `/Users/shravansunder/code/projects/codex-router.feat-central-session-project-and-workspace/tmp/2026-11-23-session-project-and-workspace/final-pr403/`. The interrupted log is `parked-worker-whole.log`. Earlier correction evidence is in the sibling `corrected-pin`, `correction`, and `corrected-2` directories.

## RESIDUE

The parked worktree is `/Users/shravansunder/code/projects/codex-router.feat-central-session-project-and-workspace`. It holds the receipt tree and four generated Worker bundle directories under `crates/collaboration-central-cloudflare`. The remaining Cargo targets are `/private/tmp/session-project-and-workspace.target.GzAGfo`, `/private/tmp/c6-final-host-tests.IgqKY4`, and `/private/tmp/c6-final-sqlx.1qKvc7`. The scan-status SQLite tool is in `/private/tmp/c6-session-sqlite-scan.kJRgwj`. Intermediate PR drafts also remain under `/private/tmp/session-project-pr-*`. The C6 Workerd test runner exited on the park order, and its self-wake was cancelled. No C6 process is known to be active.
