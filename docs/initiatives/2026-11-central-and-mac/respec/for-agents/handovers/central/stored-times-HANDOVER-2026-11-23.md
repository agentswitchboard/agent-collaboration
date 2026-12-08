## 1. WHAT I WAS BUILDING

Central notice windows and workspace drains would store checked Unix milliseconds so a user’s notices and workspace updates still arrive at the same times on both hosts.

## 2. STATE

`fix/central-stored-times-as-milliseconds` at `a20a0bf04988ef4cd70457f64e4cbe9d9ac51d84`, based on main `cb82bc6543ece324fe12de32308fb9606473e1ce`. That base includes approval erasure PR 403. The stored-time unit has no PR and is local. The tree has 52 draft fixture paths, preserved in place and as a patch.

## 3. WHAT WORKS, AND HOW I KNOW

- A Node `node:sqlite` inventory applied both schemas and the pending schema deltas. The column check matched 139 entries once each across 47 tables. [Inventory](/Users/shravansunder/code/projects/codex-router.fix-central-stored-times-as-milliseconds/tmp/stored-times-inventory/INVENTORY.md)
- `cargo check -p central-storage -p fleet-notices -p fleet-engine -p collaboration-central-core` exited 0 for four selected packages. The parked source adds a notice range guard after that run. [Compile receipt](/Users/shravansunder/code/projects/codex-router.fix-central-stored-times-as-milliseconds/tmp/stored-times-inventory/unit1-dev-check.log)
- A separate in-memory Node SQLite run applied 0018 over the Central migrations, found two INTEGER due columns and queried the rebuilt view. SQLx produced two matching query descriptions before I stopped it with exit 130. [SQLx receipt](/Users/shravansunder/code/projects/codex-router.fix-central-stored-times-as-milliseconds/tmp/stored-times-inventory/unit1-dev-sqlx-retry.log)

## 4. WHAT IS NOT BUILT OR NOT VERIFIED

Codec tests, exact-head compile, both host suites, equal fire times, one damaged row per owner, SQLx check, lint, Wasm, the cycle ratchet and verification TypeScript were not run. Fixture binds and expectations may still assume TEXT. SQLx still has stale entries. Integrate 0016 and 0017 and recheck PR 405’s alarm query before final verification. The other 38 timing columns are inventory only.

## 5. WHAT I WOULD RIP OUT OR SIMPLIFY

- Retire the `all` retry subjects for individual notices and drains once each row has an explicit machine. Today a window goes from collecting to sent by deleting its row. A drain moves between pending and caught up by setting or clearing a nullable deadline. Neither lifecycle uses `state-machine-core`. Keep a group-level failure for an unavailable store. [Window unit](/Users/shravansunder/code/projects/codex-router.fix-central-stored-times-as-milliseconds/crates/fleet-notices/src/window_unit.rs:18) · [Drain owner](/Users/shravansunder/code/projects/codex-router.fix-central-stored-times-as-milliseconds/crates/collaboration-central-core/src/workspace_drain.rs:58)
- Stop reading every window whenever one workspace drains. Its planner needs the windows for its recipients. Give the cadence request a one-recipient read. The parked `notification_windows` name hides that it also validates, reads cadence and emits an observation. [Planner](/Users/shravansunder/code/projects/codex-router.fix-central-stored-times-as-milliseconds/crates/fleet-notices/src/workspace_notice_plan.rs:39) · [Window reader](/Users/shravansunder/code/projects/codex-router.fix-central-stored-times-as-milliseconds/crates/fleet-notices/src/window_rows.rs:36)
- Keep the count of persisted attempts honest. My parked helper emits `EngineItemFailed` with count zero to report a rejected row. The observer needs the row key and reason. The attempt ledger owns counts. Name those two facts separately in the observation contract. [Observer helper](/Users/shravansunder/code/projects/codex-router.fix-central-stored-times-as-milliseconds/crates/fleet-runtime/src/fleet_runtime.rs)
- Drop the redundant erasure cutoff column when the approval ending is numeric. Keep the checked ending and the engine’s indexed occurrence. I would keep the small saturation policy while the clock has a ceiling. I would leave out special host or paging behavior for 2262. The Lead explicitly disposed of both final-mark findings. [Retention](/Users/shravansunder/code/projects/codex-router.fix-central-stored-times-as-milliseconds/crates/fleet-approvals/src/approval_retention.rs:79) · [Erasure ruling](/Users/shravansunder/code/projects/codex-router.collab-improvements/tmp/2026-11-19-unravel/ruling-approval-erasure-review.md)

## 6. WHERE THINGS ARE

[Brief](/Users/shravansunder/code/projects/codex-router.collab-improvements/tmp/2026-11-19-unravel/brief-stored-times-as-milliseconds.md) · [Unit 1 ruling](router://0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89/push/01a20b7e-4998-7302-a1ce-30b9a5df8991) · [Inventory, scope and SQL sources](/Users/shravansunder/code/projects/codex-router.fix-central-stored-times-as-milliseconds/tmp/stored-times-inventory/INVENTORY.md) · [Resume commands](/Users/shravansunder/code/projects/codex-router.fix-central-stored-times-as-milliseconds/tmp/PARKED.md) · [Fixture patch](/Users/shravansunder/code/projects/codex-router.fix-central-stored-times-as-milliseconds/tmp/stored-times-inventory/unit1-fixtures-draft.patch) · [Merged erasure proof](/Users/shravansunder/code/projects/codex-router.feat-central-approval-erasure/tmp/2026-11-23-approval-erasure/correction-2/HANDOFF.md)

## 7. RESIDUE

[Stored-time worktree](/Users/shravansunder/code/projects/codex-router.fix-central-stored-times-as-milliseconds), [SQLx target](/Users/shravansunder/code/projects/codex-router.fix-central-stored-times-as-milliseconds/target/sqlx-unit1), [local SQLx tools](/Users/shravansunder/code/projects/codex-router.fix-central-stored-times-as-milliseconds/tmp/rust-tools), [inventory scratch](/private/tmp/central-time-inventory.mUczeF) and the [previous erasure worktree](/Users/shravansunder/code/projects/codex-router.feat-central-approval-erasure) remain. I stopped the SQLx run and cancelled the self-wake.
