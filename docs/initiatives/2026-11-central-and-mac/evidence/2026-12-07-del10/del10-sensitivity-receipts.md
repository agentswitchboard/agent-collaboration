# DEL-10 behavioral red/restore receipts

- **Target:** `feat/messages-del10-push-handover` at `1daa9a508` (the fix commit for review findings 1 and 2, on top of `0185c4c65`).
- **Method:** each mutation was applied to the working tree with an exact-string edit, run with the command shown, and then restored by the inverse edit. After every restore, `git diff --exit-code` exited 0. Nothing was committed during the mutations.
- **Final green run:** after the last restore, `env -u CC -u CXX cargo nextest run -p codex-router-host --lib --no-fail-fast delivery` gave 55 passed, 662 skipped. Run ID `842c4dc0-5608-471e-bba4-ea4e37d06fad`.

## M1: a definitive Codex steer refusal (review finding 1)

**Mutation:** in `crates/codex-router-host/src/codex_app_server_notice_delivery.rs`, `codex_write_verdict`, the arm `Some(_) if codex_refused_the_steer(..)` returned `CodexWriteVerdict::NotSubmitted` instead of `SteerRefused`. This is the behavior at `0185c4c65`.

**Command:** `env -u CC -u CXX cargo nextest run -p codex-router-host --lib --no-fail-fast codex_app_server_notice_delivery`. Run ID `4e61d80c-f766-46c2-a73f-ed9936eee921`.

**Red:** 7 passed, 3 failed.

| Test | Expected | Observed |
| --- | --- | --- |
| `a_steer_codex_refuses_or_finds_no_turn_for_is_a_final_cannot_steer` (`_test.rs:432`) | `Handled(Ok(Refused(CannotSteer)))` | `Handled(Ok(Deferred))` |
| `a_notice_whose_steer_codex_refuses_is_definitely_not_written` (`_test.rs:444`) | `DefinitelyNotWritten(CannotSteer)` | `DefinitelyNotWritten(RejectedBeforeTake)` |
| `the_composite_settles_a_refused_codex_steer_without_reaching_the_terminal` (`_test.rs:483`) | `Ok(Refused(CannotSteer))` | `Ok(Deferred)` |

**Restore:** the inverse edit was applied, and `git diff --exit-code` exited 0.

## M2: precedence for a real managed ACP owner over a writable terminal record of the same id (review finding 2)

**Mutations,** applied together:

- `external_provider_supervisor/provider_notice_delivery.rs`: the `SessionTurn::Cancelling` arm returned `Err(NoticeDeferred::NotOpen)` instead of `WaitingForSession`. A cancelling live owner then reads as not open, so the notice falls through.
- `external_provider_supervisor/provider_wake_delivery.rs`: `ManagedAcpWakeAdapter::offer_wake` returned `WakeTierOutcome::NotMine` for every resolve deferral or refusal, instead of `Handled(Ok(outcome))`. A busy or cancelling live owner then reads as absent.

**Command:** `env -u CC -u CXX cargo nextest run -p codex-router-host --lib --no-fail-fast a_live_managed_owner`. Run ID `d1567ed2-1fcc-489c-b882-9266275e9d00`.

**Red:** 1 passed, 2 failed. The passing test is `a_session_without_a_live_managed_owner_is_left_to_the_next_harness`, which correctly stays green.

| Test | Expected | Observed |
| --- | --- | --- |
| `composite_notice_delivery::tests::a_live_managed_owner_keeps_its_notice_from_its_writable_terminal_record` (`composite_notice_delivery_test.rs:233`) | `Err(WaitingForSession)` | `Ok(DefinitelyNotWritten(RejectedBeforeTake))` |
| `composite_wake_delivery::tests::a_live_managed_owner_keeps_its_wake_from_its_writable_terminal_record` (`composite_wake_delivery_test.rs:241`, message `Queue`) | `Ok(Deferred)` | `Ok(Accepted { .. })` |

In the notice case, the cancelling owner's notice fell through to the Codex tier. In the wake case, the busy owner's Queue wake fell through to the Codex tier.

**Restore:** both inverse edits were applied, and `git diff --exit-code` exited 0.

## M3: the generation guard and suppression of replay after an uncertain wake

**Mutations,** applied together in `crates/codex-router-host/src/composite_wake_delivery.rs`:

- `check_generation`: `Ok(Some(_) | None) => Ok(())` instead of `Err(Refused(UnknownSession))`. A stale or missing Central proof is let through.
- `CompositeWakeDeliveryPort::deliver_wake`: `WakeTierOutcome::NotMine | WakeTierOutcome::Handled(Err(_)) => {}`. An uncertain answer falls through to the next harness, which replays the wake.

**Command:** `env -u CC -u CXX cargo nextest run -p codex-router-host --lib --no-fail-fast composite_wake_delivery`. Run ID `6d6e84b4-49a8-41ed-8671-1899246a05df`.

**Red:** 3 passed, 3 failed.

| Test | Expected | Observed |
| --- | --- | --- |
| `a_stale_generation_guard_refuses_the_wake_before_any_harness_is_asked` (`composite_wake_delivery_test.rs:105`) | `Ok(Refused(UnknownSession))` | `Ok(Accepted { .. })` |
| `guarded_wakes_require_the_current_central_session_and_distinguish_unavailability` (`composite_wake_delivery_test.rs:75`) | `Err(Refused(UnknownSession))` | `Ok(())` |
| `the_first_harness_that_runs_the_session_answers_for_the_wake` (`composite_wake_delivery_test.rs:156`) | `Err(WakeHandoverUncertain)` | `Ok(Accepted { .. })` |

In the first case the stale guard was let through to a harness. In the third, the uncertain Codex answer was replayed to the terminal.

**Restore:** both inverse edits were applied, and `git diff --exit-code` exited 0.

## Environment note

Node fixture-agent tests need `pnpm --dir verification install --frozen-lockfile` (AGENTS.md "Verification Tooling"). Before it was run in this worktree, every scripted ACP binding failed with `Initialize("provider connection closed before initialization")`. That was the cause of the three `shipping_host_*` startup failures reported earlier, which were wrongly attributed to the base commit. With the dependencies installed, `cargo nextest run -p codex-router-host --lib --no-fail-fast collaboration_runtime` gave 40 passed, 0 failed. That run includes `shipping_host_wake_from_persisted_session_reaches_seen`, which goes through the production composite wake wiring.
