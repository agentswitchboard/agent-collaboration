# Build piece · tests for the seven approval-store guards that no test covers

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 10:04 EST. Deliverable: approvals DEL-03, its last open issue ("Guard and write set map for every change"). **Tests only: no product code changes.**

## Why

A run on 27 November took each guard of central's approval store away in turn and ran the crate's tests. Eight removals made a test fail. Seven made none fail, so nothing proves those seven guards exist. Results: `codex-router.verify-central-signed-approvals-removed/tmp/2026-11-27-approval-guards-removed/`; the guard map: `../evidence/2026-11-27-central-approval-guard-map.md`.

## The seven, read by me at `origin/main` `874324e015fe7d3de16a137baea6ecee1f1ab760` in `crates/fleet-approvals/src/`

| # | Where | The guard | What it must answer |
| --- | --- | --- | --- |
| 1 | `approval_store_run_commands.rs`, `check_holder_fence` | the scope's organization is this transaction's organization | `RunRefusal::RunNotRegistered` for a scope naming another organization |
| 2 | same file, `enrollment_refusal` | an enrollment whose standing is unavailable | `RunRefusal::RunNotRegistered` (not served) |
| 3 | `approval_store_holder_commands.rs`, `holder_binding_matches`, the Stop arm | a stop is bound to the run that raised the request | `RunRefusal::RunRetired` for a stop naming another run |
| 4 | `approval_retention.rs`, the erased-approval lookup | the stored request id equals the one asked for | a corrupt-store failure naming `approval_erased_requests.request_id` |
| 5 | same lookup | the stored run equals the scope's run | `ErasedApprovalLookup::OtherHolder` |
| 6 | same lookup | the stored machine equals the scope's machine | `ErasedApprovalLookup::OtherHolder` |
| 7 | same lookup | the stored enrollment equals the scope's enrollment | `ErasedApprovalLookup::OtherHolder` |

## What to build

One test per guard, in the crate's existing integration tests (`crates/fleet-approvals/tests/integration/`; read `tests/README.md` and follow the fixtures and helpers already there; guards 4 to 7 belong beside `approval_retention_boundary.rs`). Each test:

- drives the store through its real entry (the same calls the existing integration tests use), with the one input that only that guard refuses, every other input valid;
- asserts the exact answer in the table, and that nothing was written (use the helper the atomicity tests use);
- is named for the rule it proves, in plain words.

No source-scan tests, no wall-clock tests, no new test-only seam in product code. If a guard cannot be reached through the real entry, stop and tell me which and why; do not add a seam.

## Rules

- New branch `test/approval-store-uncovered-guards` from `origin/main` in your worktree (your last branch is merged; your worktree is clean at `7193e842c`). Commit with `--no-gpg-sign`, never `--no-verify`. Push the branch; open no pull request, I open it after reading.
- `CC=/usr/bin/clang CXX=/usr/bin/clang++` for cargo on this Mac. Build only in the worktree's normal `target`; never a new cargo build folder. Narrowest runs: `cargo nextest run -p fleet-approvals` for the new tests, then the crate whole.
- No Python. Files under 1,000 lines. Follow the repository's `AGENTS.md`.

## Proof to send

1. The seven test names, each with the guard it proves.
2. The crate's run: counts and exit code.
3. For each test, the line it fails on when its guard is taken away. Make each removal on a scratch copy of the one file, run only that test, restore the file from git, and show `git diff` clean afterwards. This is the ordinary "a wrong build must turn a named test red" proof our briefs use; it changes no committed code.
4. The branch and commit.

One message to the Lead with those four, and a line confirming it shows as delivered.

## Ruling, 10:07 EST: guards 4, 6 and 7 cannot fire with honest storage

The Implementer stopped, correctly (message `01a21d8b-83c1-7a20-b1b9-66f7fc30588e`). Read by me after its message: `queries/read_erased_approval.sql` returns `marker.request_id` from the column its WHERE fixes, so guard 4 can never see a different id; guards 6 and 7 compare the machine and enrollment of the same run row the holder fence has already compared (`check_holder_fence`), so they cannot differ once guard 5's run comparison passes. The three are decode checks against a store that disagrees with itself.

Ruled: tested with a fixture-only fault. `apply_holder_command` stays the entry; one doctored cell is returned through the existing `ApprovalStoreTransaction` read port by a test implementation under `tests/` that wraps the real one. No product source changes, no `cfg(test)` in product code, no new trait method; if that is not possible, stop again. The guard map records the three as "reachable only when storage disagrees with itself". Guards 1, 2, 3 and 5 go through honest storage as briefed.

## Ruling, 10:08 EST: guard 5 as well

The Implementer showed (message `01a21d8c-4798-7060-bbbf-344a358526cf`) that guard 5 cannot be isolated with honest storage either: a second live run with the same machine and enrollment is forbidden by the unique index `approval_router_runs_active_scope`, and with a different enrollment guards 6 and 7 answer the same. Ruled: the doctored cell extends to `router_run_id`; no fixture with the index removed. The set is: guards 1, 2, 3 through honest storage; one honest test that a marker of a second live run under another enrollment answers other holder; guards 4, 5, 6, 7 by one doctored cell each.
