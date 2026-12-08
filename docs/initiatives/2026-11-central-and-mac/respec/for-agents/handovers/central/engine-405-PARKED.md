# PR 405 parked

Branch `feat/engine-remove-batch-spacing`. Head `cac0cb7eca677534553f9b94f97588d01d3bc605`. Merged base `cb82bc6543ece324fe12de32308fb9606473e1ce`. The tracked worktree is clean and the branch is local. The owner paused implementation while the specification is revisited.

## Done and proven

- The four review corrections are committed. The Worker header-only route returns its original response and admits the drain after a scheduler turn. Cloudflare exposes no header-writer receipt. The body-bearing route retains its writer-based handoff. Focused tests exercised a real empty 409 and a backpressured body.
- The indexed alarm statement has no compound SELECT. The legacy timestamp predicate uses one writer-format equality. Rust classifies the damaged row. The focused two-host fixtures observed an immediate retry for one damaged notice and no pass for healthy future work alone. Canonical off-cadence deadlines are eligible at their stored time.
- Two committed receipts in one result frame earn one wake and at most 1,000 effects. The focused tests ran on both hosts, and a shared counterfactual forces fourth-pass discovery before any second callback could run. Focused native 5/5 and focused Workerd 4/4 passed before the latest main merge. [Native](2026-11-23-remove-batch-spacing/correction-2/native-directed.log) · [Workerd](2026-11-23-remove-batch-spacing/correction-2/workerd-directed.log)
- At the merged head, formatting, SQLx regeneration and both test-support Worker builds exited 0. TypeScript's main suite passed 1,463/1,463. The only migration diff against main is the added `0017_legacy_due_order.sql`. [Merged command receipts](2026-11-23-remove-batch-spacing/correction-2/merged) · [Migration diff](2026-11-23-remove-batch-spacing/correction-2/merged/migration-diff.log)
- On the earlier base, strict Clippy, ordinary architecture checks, the unblessed ratchet and the shared Rust, native and Wasm checks passed. The last complete Tokio run before the approval erasure merge passed 675/675. [Earlier receipts](2026-11-23-remove-batch-spacing/correction-2/final)

## Half done and known failures

- The complete Tokio integration suite at the merged head compiled and ran. It passed 684 of 686 and exited 100. The two incoming PR 403 scenarios encode observations after one pass per alarm callback. The erasure case expected two approval rows after the first callback and found one. The tied-cleanup case expected 250 retired markers after the first callback and found zero. The callback now performs more than one pass at the same clock mark. The intermediate-state contract and exact updated proof await the new specification. [Tokio receipt](2026-11-23-remove-batch-spacing/correction-2/merged/tokio-integration.log)
- The merged-head Workerd integration build and TypeScript Workerd invocation were interrupted when parking. The TypeScript log records 51 test passes and a pending-promise cancellation for the due-views file. It has no settled command exit receipt. [Workerd integration](2026-11-23-remove-batch-spacing/correction-2/merged/workerd-integration.log) · [TypeScript Workerd](2026-11-23-remove-batch-spacing/correction-2/merged/verification-workerd.log)

## Not started

- No approval-erasure reconciliation was written. Final merged-head production Worker builds, SQLx check mode, lint, shared Rust/Wasm checks and architecture checks had not started. Push, hosted CI and deployment have not started for this head.

## Resume

Resume only after the specification releases PR 405. Start with the known merged-head failure on the real native host. Run from the root of the parked worktree.

```sh
cd /Users/shravansunder/code/projects/codex-router.feat-engine-remove-batch-spacing
git status --short --branch
git rev-parse HEAD
env CC=/usr/bin/clang CXX=/usr/bin/clang++ CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 cargo nextest run --locked --profile ci --no-tests fail --no-fail-fast -p collaboration-central-tokio --features test-support --test integration -E 'test(/tokio_approval_erasure_batches_and_retired_markers|tokio_tied_cleanup_work_yields_the_approval_lane/)' --color never
```

The merged-head receipt directory preserves the exact commands already started. The earlier command set records the architecture, SQLx and shared gates that were still queued.
