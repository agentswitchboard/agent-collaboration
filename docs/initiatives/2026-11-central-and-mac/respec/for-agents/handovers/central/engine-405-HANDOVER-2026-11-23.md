## WHAT I WAS BUILDING

PR 405 lets Central answer requests before draining overdue work, so agents can keep using the link while Central processes up to four batches per wake and leaves unfinished work to the durable alarm.

## STATE

`feat/engine-remove-batch-spacing` at `cac0cb7eca677534553f9b94f97588d01d3bc605`. The tracked tree is clean. Main `cb82bc654`, including PR 403 approval erasure and its migration 0015, is merged into the branch. PR 405's current correction is local and parked. Its only migration difference from main is the addition of `0017_legacy_due_order.sql`. PR 404 has 0016 reserved.

## WHAT WORKS, AND HOW I KNOW

- The focused `cargo nextest run` invocations recorded five native passes and four Workerd passes before the latest main merge. They exercised the real empty Worker 409 and body backpressure, the damaged notice and healthy future notice, one wake for two receipts with a 1,000-effect cap, and the no-compound alarm statement. The adjacent `.command` files give the exact filters.
- At the parked head, `cargo fmt --all -- --check`, SQLx regeneration and both `worker-build` test-support commands exited 0. `pnpm --dir verification test` passed 1,463 of 1,463. The full Tokio `cargo nextest run --locked --profile ci --no-tests fail --no-fail-fast -j 4 -p collaboration-central-tokio --features test-support --test integration --color never` passed 684 of 686 and exited 100.

## WHAT IS NOT BUILT OR NOT VERIFIED

- The two incoming approval-erasure tests still observe one pass per callback. One expected two approval rows and found one. The other expected 250 retired markers and found zero. The new specification needs to settle which intermediate states are contractual.
- Full Workerd integration and TypeScript Workerd were interrupted. The TypeScript log shows 51 passes and a cancelled due-views file. Final-head lint, shared Rust and Wasm checks, architecture, SQLx check mode, production Worker builds and hosted CI were not run. The empty Worker HTTP path proves a returned response followed by a scheduler turn. Header acceptance and hosting costs are unverified.

## WHAT I WOULD RIP OUT OR SIMPLIFY

- Drop text deadline parsing when the two legacy deadlines move to integer milliseconds. `crates/fleet-engine/src/queries/read_indexed_alarm_inputs.sql` and `crates/fleet-storage-schema/migrations/central/0017_legacy_due_order.sql` repeat the same expression for SQLite's index planner. Writer-generated data needs one storage rule and one damaged-row witness. Further malformed spelling tests or SQL cadence checks would add a second validator for data the writer controls.
- Replace the ambient callback in `crates/fleet-runtime/src/reply_due_work.rs` and the weak-owner closure in `crates/collaboration-central-core/src/reply_due_work.rs` with an explicit per-response value. The request already knows which response it is building. The transport needs one thing to consume at handoff. A receipt frame currently repeats preflight for each applied receipt before the scope discards extra callbacks.
- Simplify the Worker header-only lifecycle in `crates/collaboration-central-cloudflare/src/workspace_reply_due_work.rs`. Its mutex and one-shot sender form a small implicit state machine for staging a task and receiving a later transfer. The real drain already uses the common machine library in `crates/central-engine-model/src/due_drain_machine.rs`. Keep one place for claim and transfer, and keep socket enumeration and mail delivery out of the reply scheduler. The current name `WorkerReplyDueWork` hides that it does both.
- Keep the Tokio flush boundary only if the new spec needs it. `crates/collaboration-central-tokio/src/workspace_reply_due_work.rs` wraps the listener, socket and body to deliver that one acknowledgement. In `crates/fleet-runtime/src/due_batch_state.rs`, rename `DueBatchState` to describe its role as the drain claim holder. It owns the callback and drives the machine.

## WHERE THINGS ARE

- Worktree and resume command in [PARKED.md](/Users/shravansunder/code/projects/codex-router.feat-engine-remove-batch-spacing/tmp/PARKED.md).
- [Lead rulings](/Users/shravansunder/code/projects/codex-router.collab-improvements/tmp/2026-11-19-unravel/ruling-spacing-removed-review.md) and [review](/Users/shravansunder/code/projects/codex-router.feat-engine-remove-batch-spacing/tmp/2026-11-23-remove-batch-spacing/review.md).
- [Work trace](/Users/shravansunder/code/projects/codex-router.feat-engine-remove-batch-spacing/tmp/2026-11-23-remove-batch-spacing/work-trace.md), [first handback](/Users/shravansunder/code/projects/codex-router.feat-engine-remove-batch-spacing/tmp/2026-11-23-remove-batch-spacing/correction/handback.md) and [second correction receipts](/Users/shravansunder/code/projects/codex-router.feat-engine-remove-batch-spacing/tmp/2026-11-23-remove-batch-spacing/correction-2).

## RESIDUE

The parked worktree retains `target/`, the Worker bundles under `crates/collaboration-central-cloudflare/build*`, the receipt folder and `tmp/rust-tools/`. Drafts and the timing helper remain under `/Users/shravansunder/.codex-router/scratch/session-01a20139-f795-7943-95e2-9b9e6bcb3c3a/pr405-*`. The validation jobs were stopped and the self-wake is cancelled.
