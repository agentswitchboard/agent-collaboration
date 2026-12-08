# Central stored times parked

Branch `fix/central-stored-times-as-milliseconds`. Local head `a20a0bf04988ef4cd70457f64e4cbe9d9ac51d84`. Base main `cb82bc6543ece324fe12de32308fb9606473e1ce`. No push. Source checkpoint contains only the approved legacy notice and drain due-time unit. Work is stopped pending the renewed specification.

## Done and proven

- The completed read-only inventory covers 139 columns across the two schemas and the then-pending erasure changes. [Inventory](stored-times-inventory/INVENTORY.md)
- The production codec, the two owner writes and reads, the indexed alarm SQL, the two diagnostic view replacements and migration 0018 are in the local checkpoint. A narrow production compile finished with exit 0 during development. The checked source differed from the parked commit in one late notice-range guard. This is a development receipt. [Cargo check](stored-times-inventory/unit1-dev-check.log)
- On fresh in-memory SQLite 3.53.4, I applied the Central catalog on the current main base plus 0018, confirmed both due columns are INTEGER, and queried the reconstructed unified due view. Both SQLx query descriptors generated before cancellation match the changed statements. These observations cover SQLite and checked-query descriptions.

## Half done

- Rust host fixture adaptations, migration assertions and paired corrupt-row tests are draft working-tree changes. They are also preserved in [a reverse-checked patch](stored-times-inventory/unit1-fixtures-draft.patch). Keep these changes when resuming. The checkpoint commit and the draft patch together preserve all work.
- Negative observation cases now target one damaged due value per owner. Tests for cadence and numeric fixture values still require a pass against actual results. Several fixtures were mechanically translated and may still contain stale TEXT assertions or binds. The codec unit tests are committed beside their module. Neither those tests nor the host draft have run.
- SQLx regeneration was interrupted with exit 130. Two new descriptors are committed. The old entries are still in the tree until the official regeneration completes. An earlier attempt stopped when the configured Homebrew compiler was missing. The resumed tool command uses system Clang. [First attempt](stored-times-inventory/unit1-dev-sqlx.log) · [Interrupted retry](stored-times-inventory/unit1-dev-sqlx-retry.log)
- Main at parking ends in 0015. The pending 0016 and 0017 dependencies must land before the final integration. The staged 0018 migration tolerates the absence of interim indexes during development. It has no trigger, CHECK, backfill or edits to historical migrations.

## Not started

- Whole native or Worker host suites, focused host proof, proof that valid item fire times match pre-change main, and deliberate failure controls.
- Final SQLx check, Wasm checks, unblessed module-cycle ratchet, full verification TypeScript suite, PR title and body. The 38 subsequent timing columns remain at inventory stage.

## Resume after authorization

Resume in this worktree. Confirm the incoming specification and final main migration order before resolving the PR 405 overlap or completing drafts. The following reruns checked-query generation and starts the smallest compiled proof on the retained state. The fixture patch is already present in this worktree. Use `git apply tmp/stored-times-inventory/unit1-fixtures-draft.patch` only on a clean copy of the parked commit.

```sh
git status --short
git diff --check
CC=/usr/bin/clang CXX=/usr/bin/clang++ CARGO_TARGET_DIR="$PWD/target/sqlx-unit1" CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=3 node verification/tooling/prepare-sqlx.ts
CC=/usr/bin/clang CXX=/usr/bin/clang++ CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=3 cargo nextest run --locked -p central-storage -p fleet-engine -p fleet-notices -p fleet-storage-schema -p collaboration-central-core --no-tests fail
```
