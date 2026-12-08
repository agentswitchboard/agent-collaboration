# Review brief · the eight approval-store guard tests

Written 10:20 EST, 27 November 2026, by the Mac Lead. For a Checker on Sol. Read-only: you change no file in the repository and push nothing.

## What you are judging

Branch `test/approval-store-uncovered-guards` at `685c1f3075f457f475ecc29f3c6148bf4a6b11c5`, one commit on main `874324e015fe7d3de16a137baea6ecee1f1ab760`. Tests only, +367/−12, six files under `crates/fleet-approvals/tests/`. No product source changed. It adds one test for each of seven store guards that had none, plus one honest test of another live holder's erased marker.

What it was asked to do, with my two rulings on guards 4 to 7: `2026-11-27-tests-for-the-seven-uncovered-store-guards.md`, beside this file.

## The intact-code review I need (no guard is disabled by you)

1. For each of the eight tests: with the product code as it is, does the test's arrangement leave the named guard as the only thing that can produce the asserted reply? Name any test where another, earlier check would give the same reply, so the test would stay green with its guard gone. Guard 1 is the one I most want a second reading on: it moves the stored run and the holder's scope to a second organization and stores a live enrollment there; read `check_holder_fence` (`approval_store_run_commands.rs:223`) and say whether anything other than line 228 refuses that raise.
2. The four doctored-cell tests change one cell of the erased-marker read inside the test transaction (`ErasedMarkerReadFault` in `native_approval_store.rs`), found by comparing the statement text with the product query file. Is that the narrowest honest way through the existing `ApprovalStoreTransaction` read port, and does the "the applying command must reach the faulted read" assertion make a silent miss impossible?
3. Anything in the fixture change that weakens an existing test: the refactor of `apply` into `fixture_reply`, the new `commit_pending_with_read_fault`, the `#[cfg(test)]` on the module, the snapshot now listing `approval_erased_requests`.
4. Repository rules: no source-scan test, no wall-clock test, every file under 1,000 lines, Arrange / Act / Assert.
5. Run at the frozen commit, in your own worktree's normal target (never a new build folder; `CC=/usr/bin/clang CXX=/usr/bin/clang++`): `cargo nextest run --locked -p fleet-approvals`, `cargo fmt --check -p fleet-approvals`, `cargo clippy -p fleet-approvals --all-targets -- -D warnings`. Counts and exit codes.

The Implementer's own guard-removal run (seven of seven red at the named assertion, tree restored clean each time) is in `/Users/shravansunder/code/projects/codex-router.feat-link-work-waits-for-registration/tmp/2026-11-27-approval-store-uncovered-guards/` (`sensitivity.log`, `check-guard-sensitivity.mts`). I repeated two of the seven by hand. You are not asked to repeat it.

## What to send back

One report, everything at once, written to `tmp/2026-11-27-guard-tests-review/report.md` in your worktree and its path sent to me: READY or NOT READY; each finding with file and line and what would have to change; the three runs. Say plainly what you did not check.
