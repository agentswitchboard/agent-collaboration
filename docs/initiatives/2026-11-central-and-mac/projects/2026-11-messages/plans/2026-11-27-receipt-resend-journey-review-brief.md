# Review brief · the receipt resend journey

Written 10:32 EST, 27 November 2026, by the Mac Lead. For a Checker on Sol. Read-only, intact code: you disable nothing, change no repository file and push nothing. One report, everything at once.

## What you are judging

Branch `test/receipt-resend-joined-journey` at `4a15475bffbe7bed0104cc4c3e9ae1d986d347e1`, one commit on main `874324e015fe7d3de16a137baea6ecee1f1ab760`. Tests and fixture only (+485/−99, six files under `crates/switchboard-central-link-test/tests/`). It was asked for by `2026-11-27-receipt-resend-proved-in-one-joined-journey.md`, beside this file. It closes the last open item of messages DEL-02 ("Receipt frames with resend").

Two new tests in `simulated_link/receipt_resend_journey.rs`; one older test removed from `loss_cases.rs` (`lost_receipt_result_retries_the_durable_decision_without_a_reoffer`); the read probe in `simulated_link.rs` can now discard one matching read.

## Questions

1. **Is it the real path?** Does the journey run the Mac's real custody worker, link lane and driver, a saved SQLite inbox and the Tokio Central, with only the clock and the network between them controlled? Name anything that is a stand-in for product code.
2. **Is anything the removed test proved now unproved?** Compare its assertions one by one with the two new tests.
3. **The three wrong answers** (an earlier connection's answer, a correlation never issued, too few results): does each reach the real driver's read path, and with the product code as it is can each be refused by exactly the guard the test names? Note that the lane (`switchboard-central-link/src/admitted_lane_policy.rs:254-262`) and custody (`switchboard-message-custody/src/receipt_delivery.rs:191-195`) both check; say which one refuses in each step.
4. **The read probe's change**: can `discard_matching_read` or the new `note_read` change what any existing test observes? Read the callers.
5. **Rules**: no wall-clock wait (every `Duration` must be simulated time), no source scan, files under 1,000 lines, Arrange / Act / Assert.
6. Run at the frozen commit in your own worktree's ordinary target (`CC=/usr/bin/clang CXX=/usr/bin/clang++`; never a new build folder): `cargo nextest run --locked -p switchboard-central-link-test`, `cargo fmt --check`, `cargo clippy -p switchboard-central-link-test --all-targets -- -D warnings`. Counts and exit codes.

The Implementer's two wrong-build runs are in `/Users/shravansunder/code/projects/codex-router.feat-person-approvals-cli/tmp/2026-11-27-receipt-resend-joined/`. I ran a third myself (the length guard alone removed in both layers: the journey fails at "ShortResults must not acknowledge any row"). You are not asked to repeat them.

## What to send back

`tmp/2026-11-27-receipt-resend-journey-review/report.md` in your worktree, its path sent to me. READY or NOT READY, each finding with file and line and what would have to change, the three runs, and what you did not check.
