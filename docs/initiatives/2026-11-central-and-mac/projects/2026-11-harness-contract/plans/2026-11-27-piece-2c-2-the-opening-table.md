# Piece 2C-2 · the opening table moves to the shared harness crate (build plan)

The Lead, 27 November 2026. First written 13:19 EST; **rewritten 13:28 EST after the plan review** (NOT READY, every finding taken; the review is `../../../evidence/2026-11-27-piece-2c-2/plan-review-1.md`); **changed again after the recheck** (NOT READY on three points, all taken; `plan-review-2.md` beside it): the row and the table now move in one commit, the cross-crate surface is listed, the order witnesses observe what the real effects do. **Third pass:** one point left (the types that public variants carry must be public), taken as the Checker worded it (`plan-review-3.md`); with it the Checker found every earlier finding closed. **Status: ready to build once D80 is answered and pull request 468 is on main.** Harness contract DEL-07, work item "Declare Router bookkeeping as shared state machines". Builds on `feat/harness-run-ledger` (`383fb06f921674d1a95eaacabcc923efd10f0e91`, pull request 468) once that is on main.

**Gate: not to be built before the owner answers D80** (may the shared crate use `state-machine-core`). If his answer is "allow", this plan stands. If it is the other home, I rewrite "Where things go" and the dependency direction first; nobody builds on a guess.

What I read and what a Checker found are in `2026-11-27-piece-2c-2-openings-design-direction.md` beside this file; read it first. This plan is the instruction.

## Governing decisions (read by me from `../design-decisions.ts` and the Mac side's)

- **D26, owner, as corrected on 22 November and shown to him on the D33 page:** each harness implements the small provider trait and keeps its own mechanics behind it; "the deciding code decides what is offered and what is withdrawn, and the check-and-send runs inside each harness under its own connection lock, written once as shared code". This piece is that sentence for openings: the table is written once and each harness holds it under its own lock. How a harness talks to its agent program (the wire, the SDK calls, the workers) stays behind its trait.
- **D33, owner:** the trait and its types are in a small crate underneath the controller and every harness; none depends on another. The shared mechanics crate depends on that contract crate only; no harness depends on another through it.
- **D9, owner:** separate crates with boundaries the build enforces. No change to the architecture check in this piece.
- **D54, owner:** the structure serves Codex over its app-server, Claude through its SDK and the ACP agents. The adapter's types must not assume ACP; the test adapter is the first second user.
- **D80, open:** where the declared machines may live.

## The one rule

**A move, not a redesign.** Every phase, transition, refusal, effect, order of side effects, lock scope and drop point stays as it is. Where this plan and the code disagree, the code wins and you stop and tell me.

## Where things go

New module in `crates/switchboard-harness-shared-mechanics/src/`, `opening/`:

| New file | Comes from (`crates/acp-client-runtime/src/`) | Commit | Change |
| --- | --- | --- | --- |
| `opening/opening_instance.rs` | `owner_opening_instance.rs` | 1 | `OpeningInstance`, `OpeningOffer` and their methods become `pub` |
| `opening/lifecycle_route.rs` | `LifecycleRoute`, `RouteLifetime` in `acp_transport.rs` | 1 | `pub`, including the `run` field ACP's call sites read. `mark_removed` and `notify_removed` stay two calls |
| `opening/opening_policy.rs` (+ test) | `owner_acp_opening_policy.rs`, `_policy_test.rs` | 1 | `pub`, including `OpeningPhase::refusal` and `activation_refusal`, which ACP still calls; imports name the contract crate directly |
| `opening/opening_row.rs` (+ test) | `owner_acp_opening_row.rs`, `_row_test.rs`; `RestoreOpening` from `owner_acp_lifecycle_opening.rs` (the row's command and effect carry it) | 2 | generic over the adapter |
| `opening/opening_step.rs` (+ tests) | `owner_acp_opening_step.rs`, `_step_test.rs`, the matrix test with its expectations, payload, late-receipt and worker-receipt companions | 2 | generic; the two adapter calls |
| `opening/opening_edge.rs` | `owner_acp_opening_edge.rs` | 2 | uses `run_ledger::ReadmitOutcome` |
| `opening/opening_receipt.rs` | `owner_acp_opening_receipt.rs` | 2 | generic only |
| `opening/opening_effect.rs` | `owner_acp_opening_effect.rs` | 2 | `finish` takes `&impl OpeningEffects` |
| `opening/opening_table.rs` (+ test) | `OpeningAttempts` in `owner_acp_lifecycle_opening.rs`; the table logic in `owner_acp_lifecycle_close.rs` (lines 27 to 45) and `owner_acp_opening_observations.rs` (lines 61 to 76 and 121 to 157) | 2 | see "The table" |

Files stay under 1,000 lines; split by responsibility if a moved file with its generics would pass 900.

**The readmission result.** ACP's own `ReadmitOutcome` (`acp_transport/lifecycle_routes.rs`, lines 11 to 29) is deleted in commit 2; the transport returns `run_ledger::ReadmitOutcome` itself (it already builds one and converts it), constructing `RouteLost` directly where it answers that today. All four meanings pass through unchanged.

## What a harness supplies

```rust
/// What one harness holds while a session is being opened. The table never looks inside these.
pub trait OpeningAdapter: Sized {
    /// The provider session between the provider's answer and the reader's start.
    type OpenedSession;
    /// One prepared write that puts a setting back on a held restore.
    type SettingPlan;
    type Capabilities;
    type Settings;
    type Skills;
    /// The single-owner sender a restore worker waits on. The table only receives, keeps,
    /// sends or drops it; it never makes one. Dropped unsent, the worker sees a closed channel.
    type RestoreSignal: SendRestoreDecision;

    /// Called under the table's lock. Must not send on the wire or re-enter the table.
    fn accept_catalogue(
        session: &mut Self::OpenedSession,
        accepted: AcceptedRunSettings,
    ) -> SetupReport<Self::Capabilities, Self::Settings>;

    /// Called under the table's lock, only after the shared row has found the setting's
    /// generation equal to the restore's. Takes the attempt by value, as today's planner
    /// consumes its catalogue and its value. The row copies the restore and setting
    /// identities (both `Copy`) before the call. Same rule: no wire, no re-entry.
    fn plan_setting_put_back(
        session_name: String,
        attempt: SettingAttempt,
        accepted_mode_fallback: Option<String>,
    ) -> Result<Self::SettingPlan, LifecycleRefusal>;
}

pub trait SendRestoreDecision {
    fn send(self, decision: RestoreDecision);
}

/// What carrying out a committed effect needs from the harness. Called after the lock is released.
pub trait OpeningEffects {
    fn retire_opening_route(&self, route: &LifecycleRoute, instance: &OpeningInstance);
    /// Called first in `StepFault::release`, before the old run is cleaned up.
    fn report_step_fault(&self, fault: &StepFaultReport);
}

/// The four values today's log line carries. ACP adds its fixed message text.
pub struct StepFaultReport {
    pub phase: OpeningPhase,
    pub edge: OpeningEvent,
    pub declared: OpeningPhase,
    pub actual: Option<OpeningPhase>,
}
```

ACP's adapter (`AcpOpening`, in `acp-client-runtime`): `OpenedSession = OwnerOpenedSession`, `SettingPlan = OwnerSettingWirePlan`, the three model types from `session-event-model`, `RestoreSignal` = today's `RestoreSignal` wrapper (it stays in ACP with its test-only disposal token; `RestoreWorker::advance` still makes it). `accept_catalogue` is today's `apply_catalogue` body. `plan_setting_put_back` is today's `OwnerSettingWirePlan::from_work_catalog` call with its exact mapping of `WorkOfferRefusal` to `LifecycleRefusal` (step, lines 322 to 338). `OwnerAcpWire` implements `OpeningEffects`: `retire_opening_route` is its existing method, unchanged (it is where the transport's own notification and the replay registration's retirement happen); `report_step_fault` is the existing `tracing::error!` with the same text. Call sites that hold an `Arc<OwnerAcpWire>` pass `wire.as_ref()`.

Everything that carries a payload takes the adapter as its parameter: `OpeningRow<A>`, `OpeningState<A>`, `Command<A>`, `Effect<A>`, `Release<A>`, `StepFault<A>`, `Rejected<A>`, `Refused<A>`, `HeldCreate<A>`, `HeldRestore<A>`, `RoutedRestore<A>`, `PendingSetter<A>`, `SetterPlan<A>`, `SetterWrite<A>`, `ReaderHandoff<A>`, `RestoreMilestone<A>`, `DeferredRestore<A>`, and the helpers that pass them (the `Step` alias, `DeclaredOutcome::validate`, `store`, `finish`, `withdraw_setters`). `accepted_mode_fallback: Option<String>` stays a field of the held restore, exactly as now (the restore worker also copies it into the restore's result).

**What is public across the crate line** (the row and the table move in the same commit, so nothing is made public for one commit only):

- the table and its methods below; `Slot` and `Slot::for_attempt`;
- on the row: `attempt`, `instance`, `phase`, `held`, `removed_route`. `apply` and `vacant` are called only by the table and stay crate-private;
- on the effect: `faulted` and `finish`. **`fence` stays crate-private**: only the table calls it, inside `apply`;
- what ACP builds and hands in: `OpenCreateRequest` (its three fields), `RestoreOpening` (its five fields; ACP also takes it apart), the `Command<A>` variants, `RestoreMilestone<A>` with `held(...)`, `ReaderEnd`;
- what ACP is handed and takes apart: `CreateStart`, `RestoreStart`, `ReaderHandoff<A>`, `SetterWrite<A>` (fields), `RunResources` (`route`, `stopped`, and its constructor, which the table uses), the `Effect<A>` variants its workers match, `RestoreDecision`;
- `Rejected<A>`: `reason` is readable; the command it carries stays owned inside it, and ACP drops the whole value after its guard is released, as today. `Refused` is internal to the shared crate.

- **Types a public variant carries are public types with private fields and no public constructor:** `PendingSetter<A>` (ACP's `require_effect` binds the list in `Effect::WithdrawSetters` and drops it before the successor, `owner_acp_opening_create.rs`, lines 275 to 289), `OpenRestoreRequest`, `HeldRestore<A>`, `StepFault<A>`, `Release<A>`, `DeferredRestore<A>`. A public enum makes its variants' field types visible; leaving these crate-private would fail the build's private-interface lint.

The state enum, `fence`, `Refused`, the rejected command, the payload structs' fields and the table's maps stay private.

In the contract crate: `CreateAttempt` gains `PartialOrd, Ord` derives so the table can key by it (the ordering is the UUID's, so creates iterate as they do today). No `Hash`. That is the only contract change.

## The table

```rust
pub struct OpeningTable<A: OpeningAdapter> {
    creates: BTreeMap<CreateAttempt, OpeningRow<A>>,
    runs: BTreeMap<SessionGeneration, OpeningRow<A>>,
    port_refusal: Option<LifecycleRefusal>,
}
// `Default` written by hand, so the adapter need not be `Default`.
```

It is a plain value. **The harness keeps it inside its own mutex**, as it keeps the run ledger; ACP's `lock()` wrapper with its test-only scope does not move. Methods, each today's code moved:

| Method | Today |
| --- | --- |
| `get(slot) -> Option<&OpeningRow<A>>` | `OpeningAttempts::get`. Configure, close, readmission and retirement take their first exact instance from it. `take_retired` on a missing slot keeps answering "idle, by binding" even when other rows or a sticky refusal exist: that logic stays in its caller on top of `get` |
| `exact(slot, &instance)`, `targeted(attempt)` | the same two lookups; `targeted` still finds a create that has been re-keyed to its run |
| `apply(slot, &instance, command) -> Result<Effect<A>, Rejected<A>>` | `apply` and `commit`: exact slot and instance, the row applied, **`effect.fence()` before the next row is stored**, a refused non-vacant row put back |
| `begin_create(bound, attempt, request)` | `begin_create` |
| `begin_restore(bound_session: Option<&str>, owner, request, stopped)` | `begin_restore`. Publishing the bound session name stays ACP's: when this returns `Effect::OfferRestore`, ACP sets its `OnceLock` **while still holding the same guard**, as `begin_vacant` does today |
| `begin_reader(bound, owner, setup, parent_stop)` | `begin_reader`, including the re-key from the create slot to the run slot only when the effect is `StartReader`, and the untracked-generation refusal |
| `refusal_for(attempt, bound) -> LifecycleRefusal` | `OwnerOpenings::opening_refusal` with `idle_phase` |
| `close_target(generation, bound) -> Result<OpeningInstance, LifecycleRefusal>` | the decision at the top of close in `owner_acp_lifecycle_close.rs`, lines 27 to 45 (opened by me), moved as it is, answering the exact row to close or why not: the sticky refusal; the first create's phase if the run slot is absent; bound or unbound idle if there are no runs; else attempt mismatch; a present run with no bound name refuses with that row's phase. **Not** `refusal_for`: that one follows an exact attempt |
| `removed_routes() -> (Vec<(Slot, OpeningInstance, LifecycleRoute)>, Option<LifecycleRefusal>)` | the health snapshot in `owner_acp_opening_observations.rs`, lines 61 to 76: for each run in generation order, what `row.removed_route()` answers, which is the route **only if its removed flag is set and the row is not already in the route-lost phase**; with the sticky refusal sampled under the same guard. Not a scan of the flag alone. The caller delivers each removal after releasing the guard, as now |
| `stop_all(refusal) -> Option<Vec<Result<Effect<A>, Rejected<A>>>>` | the under-lock half of `stop_port` (lines 121 to 157): nothing if the port is already refused for retirement, or for the same reason; otherwise set the sticky refusal, snapshot every exact row (creates in key order, then runs in generation order) and apply the stop to each **under the one guard**. A writer stop followed by a connection retirement **upgrades** the refusal and applies the second event; after retirement every further stop does nothing. The harness consumes the results in that order after unlocking, rejected ones included |
| `port_refusal()`, `runs_is_empty()`, `phase_of(generation)` | the reads ACP's remaining tests make of the fields today (`owner_acp_lifecycle_refusal_test.rs`, `owner_acp_opening_reply_stop_test.rs`). Those tests' read expressions change to these; their assertions do not |

**ACP keeps, around the table:** the create worker's bind: it takes the provider id before the guard, applies the exact `Created`, and sets the bound-name `OnceLock` under that guard only when the result is `Ok` and `!effect.faulted()`; the effect and the created fact follow the unlock (`owner_acp_opening_create.rs`, lines 98 to 119). And `opening_is_held`: one snapshot; after health passes, an already-held exact row wins over the table's fallback refusal.

Before writing the table, list every place outside `owner_acp_lifecycle_opening.rs` that touches `creates`, `runs` or `port_refusal`. The review found: close 27, 31, 33; observations 64 to 71 and 124 to 140; the two test files above. Each becomes one of the methods. **If you find one that needs something else, stop and tell me.**

## What stays in ACP

`OwnerOpenings` (owner, wire, bound-name `OnceLock`, clock, tasks, stop tokens, the mutex), `open`, `opening_is_held`, `opening_failure`, the four workers (create, restore, activation, close), the setter worker, the watchers and health checks in observations, every provider call, the lock wrapper and the disposal probe (`owner_opening_disposal.rs`), the `RestoreSignal` wrapper, `SessionLifecycleFact` and `SessionLifecyclePort` (they specialise the contract's generics with model types).

## Orders that must come out exactly as they go in

1. A row's effect is fenced under the table's lock before the next row is stored or the deletion is visible. Carrying out the effect happens after unlock. `DropSignal`, `DiscardAfter` and `ReleaseBefore` fence only their successor; `WithdrawSetters` withdraws its claims under the lock; `CloseConfirmed` has no blanket retirement fence.
2. `apply` first checks the exact instance, then seals the offer for writer stop and connection retirement, for a reader stop on a row with a live reader, and for the removal of the row's own route, before the step runs.
3. **`Release::run`:** only when `retire` is set: retire the route through the harness, `notify_removed`, cancel the run's stop token, then the per-state cancels. Outside that branch, whatever `retire` says: a deferred restore held under an offered close is sent "superseded". **`StepFault::release`:** report the fault first; then, if there was a previous run, retire, notify, cancel; then run any rejected release; then drop the faulted effect **without carrying it out**. Inside the harness's `retire_opening_route` the transport may already have notified the removed route once (after its registry lock, while the wire's route-edit lock is held) and the replay registration is retired even when the transport no longer names the route; `Release` and `StepFault` then notify again. Keeping ACP's hook unchanged keeps this; do not merge the notifications into one.
4. `ResolveDeferredRestore`: drop the milestone, send the decision, then release. `ResolveRestore`: release (if any), then send. `CloseConfirmed`: a non-retiring release, then "superseded". When carried out, `DropSignal`, `DiscardAfter` and `ReleaseBefore` drop what they own before their successor runs; `WithdrawSetters` drops its payloads before its successor.
5. Readmission: the attempt must match before any result is read. **Reopened and marker-absent** both lose the route if its removed flag is set; a different marker is its own failure edge; route lost removes. Close still commits `Readmitting` under the guard, calls the transport outside it, and commits the exact reply under a new guard; the removed-flag check is in that second commit.
6. A discarded command or a rejected payload is dropped outside the lock. **One exception that exists today and is kept, found by the builder on 27 November and confirmed by me at main `d17154cc7`:** `begin_reader` (`owner_acp_lifecycle_opening.rs` 252 to 261) runs under the table's guard held by `activate` (`owner_acp_lifecycle_activation.rs` 19 to 20) and turns a rejected `Activate` into a refusal with `map_err(|rejected| ...)`, so the rejected command, which owns freshly made `RunResources` (a route and a child stop token, no reader), is dropped inside the guard. The row's own comment says a rejection is dropped outside the lock; this path does not. This piece is a move: the drop stays where it is. Whether it should move is logged as a finding, not changed here.

**A staging note for commit 1 (ruled 27 November):** the policy's `ALL` lists are test-only and visible to the parent module today, and ACP's matrix test, which moves only in commit 2, enumerates them. In commit 1 they become plain `pub` constants so ACP's tests compile against the shared crate; commit 2, which moves the matrix, returns them to test-only with the narrowest visibility the shared crate's own tests need. No feature flag for one commit. The pull request is squash-merged, so main never holds the wider form.

## Tests

- **Move with the row**, onto a test adapter defined in the shared crate's tests: policy, row, step, matrix, expectations, payloads, late receipts, worker receipts. The test adapter supplies: small owned payloads with drop probes; a deterministic setting plan and setup report in place of ACP's planner and catalogue; an exact identity for the held-session assertion; fake signal and reserved-reply values with disposal witnesses. Identifier values come from contract constructors with fixed values parsed from text, so the tests name no `uuid`. No ACP connection, no model crate. Assertions unchanged; list every assertion you had to change and why.
- **The matrix's lock.** Today the matrix takes the real table's guard only to call `row.apply` under it and watch where things are dropped. After the move it uses a test-owned guard witness that proves the same thing. It does **not** prove the table's commit, fence or admission; the table's own tests do.
- **Re-home in ACP** in the same commit: `owner_acp_opening_reply_envelopes_test.rs` (nested under the matrix today; it uses the matrix's fixture through `super::*`, so it gets ACP-side fixture inputs of its own; it keeps the real bounded wire, pause hooks and reply ledger).
- **Stay in ACP, still passing, read sites edited only as the table's reads require:** `owner_acp_opening_reply_stop_test.rs`, `owner_acp_lifecycle_refusal_test.rs`, the wire's stop, restore-selection and setting tests. **Untouched:** the Host's opening tests under `crates/codex-router-host/src/external_provider_runtime/tests`.
- **New, in the shared crate, against the real `OpeningTable`:** `stop_all` (sticky precedence; creates then runs in order, with a table-local fixture that seeds both kinds, since public admission never mixes them; an equal second stop does nothing; a retirement after a writer stop upgrades and applies; nothing after retirement); the re-key on reader start; `close_target`'s refusals (with the idle one both bound and unbound) and its one success; `removed_routes`: generation order, the sampled refusal, and **a row already route-lost with its flag set is left out**.
- **New, in the shared crate: three order witnesses for order 4**, because the review found no existing test that would notice them swapped. Each carries out the effect the real step builds and records the sequence:
  - `ResolveRestore` with a retiring release present: the harness's retire hook is called before the signal is sent;
  - `ResolveDeferredRestore`, with a drop-probed milestone: the milestone is dropped, then the decision is sent, then the retire hook is called;
  - `CloseConfirmed`: its release does **not** retire (so no hook and no cancel to observe); use an origin that holds a drop-probed payload (a held session under a publishing-replay origin) and show the origin is dropped before "superseded" is sent. Do not fabricate a retiring release for it.
- **New, beside the moved `successful_reopen_receipt_cannot_revive_an_invalidated_route`:** its twin for a marker-absent reply on a route whose removed flag is set. The review found nothing that would notice that half of order 5.

## Commits, in one pull request

1. `OpeningInstance`, `OpeningOffer`, `LifecycleRoute`, the policy and its test move, with the exports ACP's call sites need; ACP imports them. `CreateAttempt` gets its two derives.
2. **The row and the table together:** row (with `RestoreOpening`), step, edge, receipt, effect and the table with admission, `refusal_for`, `close_target`, `removed_routes` and `stop_all`, all generic; ACP's adapter and `OpeningEffects`; ACP's shell calls the shared table; ACP's duplicate `ReadmitOutcome` removed; moved tests on the test adapter with the guard witness; the table's tests; the order witnesses and the marker-absent twin; the envelope test re-homed; the staying tests' read sites.

Each commit compiles and passes on its own. Two commits, not three: keeping ACP's own table for one commit would have needed `fence`, the refused row and the rejected command made public across the crate line and narrowed again a commit later.

## Rules

- Branch `feat/harness-opening-table` from main after pull request 468 is merged, in your own worktree. **Never a new cargo build folder and never a clone with its own target.** `CC=/usr/bin/clang CXX=/usr/bin/clang++`; the signing runner as `AGENTS.md` says.
- The architecture check is the owner's. This piece needs no change to it (the shared crate already may use tokio, tokio-util, the contract crate and, by D80, `state-machine-core`). **If the build wants another dependency in the shared crate, stop and tell me.** No `tracing`, no `uuid`, no `session-event-model`, no `provider-session-machines` there.
- No behaviour change, no new mechanism, no renaming beyond dropping `owner_acp_` from moved file names. No source-scan tests, no wall-clock tests, no Python, files under 1,000 lines.
- Commit with `--no-gpg-sign`, never `--no-verify`, no amend, no force. Push the branch; open no pull request.

## Stop and tell me when

- a moved function needs a type from a crate the shared crate may not use, beyond the nine entries the direction note lists;
- an order in the list above cannot be kept;
- a moved test needs a real ACP connection for something other than building a payload;
- the adapter needs a third function, or `OpeningEffects` a third method;
- a place touches the table's fields that the method list does not cover.

## Proof to send

1. `cargo nextest run -p switchboard-harness-shared-mechanics -p acp-client-runtime -p codex-router-host` (counts, exit code); both architecture runs (`cargo nextest run -p workspace-architecture-check` and with `--run-ignored only`); `cargo fmt --check`; clippy with `-D warnings` on the three crates.
2. The list of moved items with old and new path, and of every place that touched the table's fields and the method it now calls.
3. Four wrong builds, numbered and recorded separately, each on a scratch copy, restored after, `git diff` clean. For each, the test that turns red and its assertion:
   - the `effect.fence()` call left out of the shared table's `apply` (the path production takes): expected red in the Host's `restore_setter_claim_test.rs`, `preparation_fences_the_setter_at_the_actual_writer_take`;
   - `ResolveRestore` sending before it releases: expected red in the new order witness;
   - the removed-flag re-check dropped from the readmitted edge: expected red in the moved `successful_reopen_receipt_cannot_revive_an_invalidated_route`; dropped only for marker-absent: expected red in the new twin.
   **If a wrong build leaves everything green, say so and change nothing.**
4. Every assertion changed in a moved test, every read site edited in a staying test, and anything in this plan the code contradicts.
5. The branch and the two commits.
