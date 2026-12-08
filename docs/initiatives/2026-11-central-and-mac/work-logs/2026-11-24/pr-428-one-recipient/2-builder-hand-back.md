# Managed Claude recipient and refusal text

> Historical packet for `616ef190a`. The current receipts are in [ONE-RECIPIENT-3](../2026-11-24-one-recipient-3/handback.md).

Branch `fix/router-run-claude-session-is-one-recipient`, based on `42df582208cf39974f1a9d255715512abcf582ae`. Commit `616ef190aff502a0966fe20d8fa59e00c32f3e8c`, pushed as [draft PR #428](https://github.com/agentswitchboard/agent-collaboration/pull/428). The draft's head matches the local commit. The parked person client remains on `feat/person-link-client` at `d686f50538c5256f3c6218c7e5dc162322d9fcf4`.

## Change

- The ACP connection exposes its own child PID for the life of the connection. The Host samples the Claude adapter's displayed process start before publishing its binding. The provider supervisor returns that incarnation only for the exact live session on the Claude endpoint.
- The terminal census retains its registry PID/start check. It classifies a record as the managed session's worker only when one process-table snapshot corroborates both incarnations and a strict descendant chain, and a second supervisor read confirms the same live ownership. The combined directory joins the two observations of that managed session once while retaining the cardinality of independent claims. A denied or unavailable read leaves the prior count or incomplete result.
- The shared sender status text names both typed refusal reasons. CLI and MCP use the same formatter. The change adds no dependency, feature flag, runtime file, or durable field.
- The Lead confirmed that the staging incident's structured reason was `ambiguousSession`. The [initial investigation](../2026-11-24-managed-claude-recipient-refusal.md) records the separate qualified-adapter observation and the pre-fix inbox red.

## Wrong builds

All Rust commands used the repository signing runner when executing binaries, with `CC=/opt/homebrew/opt/llvm@22/bin/clang` and `CXX=/opt/homebrew/opt/llvm@22/bin/clang++`. Each wrong build used `cargo nextest run --locked --lib --no-fail-fast` with the package and filter selection below. Temporary product mutations were restored after each run.

| Wrong build | Packages and tests | Result and deciding observation |
| --- | --- | --- |
| [Count the worker and hide the reason](count-worker-and-hide-reason.patch) | `codex-router-host` and `collaboration-protocol`. `managed_claude_stays_one_recipient_when_its_worker_is_registered` and `accepted_write_words_report_what_central_has_confirmed`. | 0 passed, 2 failed, 481 skipped, exit 100. Real inbox returned `Refused(AmbiguousSession)`. Status text hid the unknown-session reason. [Receipt](count-worker-and-hide-reason.log) |
| [Assume ownership](assume-ownership.patch) | `codex-router-host` and `claude-code-peer-messaging`. `adapter_retirement_between_claim_reads_preserves_ambiguity`, `denied_ancestry_keeps_the_verified_registry_claim`, and `requires_a_strict_descendant_and_matching_endpoint_incarnations`. | 0 passed, 3 failed, 490 skipped, exit 100. Retirement was incorrectly accepted, denied inspection incorrectly produced a managed alias, and the wrong adapter start was accepted. [Receipt](assume-ownership.log) |
| [Collapse the independent claim](collapse-independent-claim.patch) | `codex-router-host` and `switchboard-message-custody`. Retained `managed_and_terminal_claims_share_no_authority_to_deduplicate` and `the_same_managed_claude_claim_counts_once_across_read_orders`. | 0 passed, 2 failed, 504 skipped, exit 100. The existing test became inconclusive and the complete independent-collision case became known once. [Receipt](collapse-independent-claim.log) |
| [Forget the managed claim](forget-managed-claim.patch) | `codex-router-host`. `managed_claude_is_kept_only_with_a_conclusive_codex_miss`. | 0 passed, 1 failed, 463 skipped, exit 100. The test's live lookup missed the saved managed claim and the inbox returned `Refused(UnknownSession)`. [Receipt](forget-managed-claim.log) |

## Final checks

- `cargo fmt --all -- --check`, exit 0. [Receipt](format.log)
- `cargo check --locked -p acp-client-runtime -p claude-code-peer-messaging -p collaboration-protocol -p codex-router-host -p switchboard-message-custody`, exit 0. [Receipt](check.log)
- Same package selection for `cargo clippy --locked --all-targets -- -D warnings`, exit 0. [Receipt](clippy.log)
- `cargo nextest run --locked -p codex-router-host --lib --no-fail-fast -E 'test(recipient_session_inventory::) | test(recipient_terminal_inventory::)'`. 35 passed, 0 failed, 429 filtered out, exit 0. [Receipt](recipient-host-final.log)
- `cargo nextest run --locked -p acp-client-runtime -p claude-code-peer-messaging -p collaboration-protocol -p switchboard-message-custody --no-fail-fast`. 481 passed, 0 failed, 0 skipped, exit 0. [Receipt](package-tests-final.log)
- `cargo nextest run --locked -p codex-router-host --lib --no-fail-fast -E 'test(managed_claude_notice_is_written_on_take_before_the_provider_turn_ends) | test(retired_custody_cannot_take_a_managed_claude_notice)'`. 2 passed, 0 failed, 462 filtered out, exit 0. [Receipt](managed-notice.log)
- `cargo nextest run --locked -p workspace-architecture-check --run-ignored only --no-capture`. 1 passed, 0 failed, 122 filtered out, exit 0. Scanned 101 packages and 106 targets. [Receipt](architecture.log)

Before the fixture dependencies were installed, the Host selection returned 34 passed and 1 fixture startup failure, exit 100. The broader run returned 430 passed and 51 failures, exit 100. The fixture exited at its import of `lossless-json` in the worktree. `pnpm --dir verification install --frozen-lockfile` restored the pinned dependencies, exit 0, and both full selections then passed. [Host first run](recipient-host.log), [packages first run](package-tests.log), [install](fixture-dependencies.log)

## Proof limits

The regression uses the composite recipient directory, real managed storage and inbox, real local kernel process observations, and a scripted Codex list. The live-owner port in this test is a fixture so it can deterministically retire between reads. The separate prior offline provider run proves the real SDK's registry shape. This implementation run has no live Router, provider, or staging journey. The notice-route tests drove the Host adapter against a scripted ACP fixture, including one written notice and the retired-custody fence. The Lead owns the staging rerun through custody and the actual recipient notice. GitHub CI started on the draft and was still running at verification of PR creation.

The ancestry snapshot adds the parent-chain constraint to the existing PID/start check. Displayed-second start times still cannot distinguish reuse of the same PID within that second if the relevant ancestry also agrees. If an adapter's incarnation cannot be observed during binding startup, it contributes no managed-overlap proof for that binding.
