# Plan: repair the proxy test that waits on real time

Lead: Mac Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`). Owner's authority: mac-side D27, 21 November 2026.

## The fault
`codex-router-proxy` test `tests::quota_replay_tests::selection_diagnostics_unreplayable_http_quota_error_uses_real_handler` failed once on CI with "provider quota exhaustion did not persist while serving". Diagnosis from source, with file and line references: `/Users/shravansunder/code/projects/codex-router.feat-acp-cli-actions/tmp/2026-11-21-proxy-flaky-test/evidence.md`. Read it whole first. In short: the HTTP reply is allowed to come before the SQLite commit, by design (the handler enqueues the quota write to the background writer and replies); the test helper `wait_for_durable_quota_exhaustion` (`crates/codex-router-proxy/src/proxy_tests/affinity_seed_fixtures.rs`) then polls the database 50 times, 10 ms apart, in real time. Six tests use that helper; three also use the same kind of poll for the selected account.

## What to build
Follow the evidence's first repair path, "Preserve asynchronous persistence". Do not change the order of reply and commit in the product.
1. A completion observation for the writer's quota-exhaustion command that a test can wait on: subscribe before the request, receive the same command's account, band and terminal result (committed, or the typed failure), with an early completion retained. The crate already has a test-only completion sender for the maintenance actor; follow that pattern and keep it behind the same test-only route. No production API is widened for a test.
2. The helper waits on that completion, then makes ONE fresh read and asserts. No sleep, no retry loop, no real-time bound in the test; the test runner's limit is the only backstop.
3. In the failing test, assert the 503 reply and the diagnostic independently of, and before, the database wait, so a failure says which part failed.
4. The same for the selected-account poll used with it (`wait_for_repository_selected_account`), if it can be driven by the same completion; if not, say why and leave it, do not guess.
5. If, while doing this, you find the write can FAIL after being enqueued in this scenario (the evidence's second candidate), do not hide it: stop and tell the Lead with what you saw.

Out of scope: the other timed polls in the crate that the evidence lists (about eight more tests). List them in the handback as remaining; do not touch them.

## Rules
The repository's `AGENTS.md` governs. All Rust through `scripts/cargo_debug_signing_runner.sh`. One injected clock; no wall-clock waits. No source-reading tests. Each test says in a one-line comment the wrong build it rejects. Files under 1,000 lines. Commit with `git commit --no-gpg-sign`, never `--no-verify`, never amend. Do not push. Never touch the production Router or anything under home `.codex*` / `.codex-router*`. It is a test-only change, so no version bump; say so if you find it is not test-only.

## Proof
- The six tests that use the helper pass, run 50 times each in one go through the signing runner (the evidence gives a command shape for repeated runs); report pass and fail counts.
- A deliberately wrong build fails the repaired helper: with the writer held (the crate has a blocking repository fixture and a neighbouring test that holds a SQLite lock), the wait does not return and the single read is not reached; show it once and then remove the hold.
- `cargo fmt --check`, clippy with warnings denied for the crate, the crate's whole test suite.

## Handback
Write `tmp/2026-11-21-proxy-quota-test/handback.md` in your worktree (not committed): the commits, what changed, the commands and their results, what you did not verify, and the list of remaining timed polls. Then message the Lead.
