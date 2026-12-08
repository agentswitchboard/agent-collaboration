# Piece 2C-2 · how a session is opened: what moves to the shared crate (direction, not yet a build plan)

The Lead, 27 November 2026, 13:07 EST. Harness contract DEL-07, work item "Declare Router bookkeeping as shared state machines", second of its three parts (2C-1 the run ledger is built, pull request 468; 2C-3 the cancel wait moves with the request code). Read by me on `feat/harness-run-ledger` at `383fb06f9` (the branch 2C-2 will build on). The helper's reading at `874324e01` is `../../../evidence/2026-11-27-piece-2c-2/openings.md`.

## What I read myself, in full

`owner_acp_opening_policy.rs` (412 lines), `owner_acp_opening_row.rs` (794), `owner_acp_opening_step.rs` (701), `owner_acp_opening_effect.rs` (149), `owner_opening_instance.rs` (42), `LifecycleRoute` in `acp_transport.rs`, `acp_transport/lifecycle_routes.rs`, the head of `owner_acp_lifecycle_opening.rs` (the table: lines 40 to 150), the architecture check's rule for the shared crate (`harness_stage_policy.rs`), both crates' manifests. **Not yet read by me:** `owner_acp_opening_edge.rs` (339), `owner_acp_opening_receipt.rs` (204), the rest of `owner_acp_lifecycle_opening.rs` (476), the four workers (create, restore, activation, close), `owner_acp_opening_observations.rs`, `owner_acp_opening_setter.rs`. A search of those files for ACP-only names found none in edge and receipt.

## What is there today

1. **The opening already has a declared machine.** `OpeningPolicy` implements `state_machine_core::StateMachine`: 23 phases, 54 events, about 160 declared transitions, one macro that yields both the reducer and its inspection table. It names only contract types (`LifecycleRefusal`, `ActivationRefusal`, `HeldOpeningKind`, `WriterState`). Nothing in it is ACP's.
2. **The row is the machine's phase plus what it holds.** `OpeningState` has one variant per phase and carries the held things: the offer, the run's route instance and stop token, the held provider session, pending setters, a deferred restore, the receipt still owed. `step` picks the edge, asks the declared machine, applies the edge, then checks the result against the declaration (`DeclaredOutcome::validate`); a mismatch becomes a `StepFault` that fences and releases.
3. **ACP enters the row in five places only:**
   - the held provider session, `Box<OwnerOpenedSession>`, carried and handed on but never looked into, except by:
   - `apply_catalogue(&mut session, accepted)` (step, lines 299, 306 and 673): accept the settings catalogue and report capabilities and settings;
   - `OwnerSettingWirePlan::from_work_catalog(...)` (step, line 315): plan the write that puts one setting back on a held restore;
   - `wire.retire_opening_route(&route, &instance)` in `Release::run` and `StepFault::release` (row, lines 575 and 604), reached through `Effect::finish(wire)`;
   - the model types `CapabilityReport`, `SessionSettings`, `SkillView` (from `session-event-model`, which the shared crate may not depend on).
   Plus a test-only field (`RestoreSignal::_disposal`, `owner_opening_disposal`) used to prove payloads are dropped outside the lock.
4. **The table** (`OpeningAttempts`: creates by attempt id, runs by generation, a sticky port refusal) applies a command to the exact row and runs `effect.fence()` before the next row is stored. It is held under ACP's own mutex. `OwnerOpenings` around it owns tasks, the clock, the wire and the watchers.
5. **The tests of the row build a real ACP connection** only to make an `OwnerOpenedSession` (`owner_acp_opening_matrix_test.rs`, the fixture). The matrix, its expectations, the payload, late-receipt and worker-receipt tests otherwise name no ACP type.
6. **The shared crate may already use** `tokio` and `tokio-util` from crates.io, the contract crate, and (if D80 is answered "allow") `state-machine-core`. So the route instance (a cancellation token and an atomic flag) and the lifecycle offer (an atomic) need no new line in the layer table.

## Direction

A second harness (Claude through its SDK, Codex's app-server, a scripted one in tests) has to keep the same promises ACP keeps: one row per exact attempt, a held opening, the reply owed exactly once when the writer stops or the route is lost, a restore deferred under a close. Today it would have to write those 2,600 lines again. The promises are in the row, not in ACP.

**So the whole opening table moves to `switchboard-harness-shared-mechanics`, generic over what a harness holds, with the harness supplying a small adapter.** In ACP's place stay: the provider calls, the workers, the watchers, `OwnerOpenings`, the wire, and the two types the adapter names.

Sketch of the adapter (names to settle in the plan):

```rust
pub trait OpeningAdapter {
    /// The provider session held between the provider's answer and the reader's start.
    type OpenedSession;
    /// One prepared write that puts a setting back on a held restore.
    type SettingPlan;
    type Capabilities;
    type Settings;
    type Skills;

    fn accept_catalogue(
        session: &mut Self::OpenedSession,
        accepted: AcceptedRunSettings,
    ) -> SetupReport<Self::Capabilities, Self::Settings>;

    fn plan_setting_put_back(
        session_name: String,
        attempt: &SettingAttempt,
        held: &Self::OpenedSession,
    ) -> Result<Self::SettingPlan, LifecycleRefusal>;
}

/// What carrying out a committed effect needs from the harness's transport.
pub trait OpeningRoutes {
    fn retire_opening_route(&self, route: &LifecycleRoute, instance: &OpeningInstance);
}
```

The row, its commands and its effects become `OpeningRow<A>`, `Command<A>`, `Effect<A>`. The harness keeps holding the table under its own lock, as it holds the run ledger.

## Proposed order (one pull request, commits in this order)

1. **The pieces with no payload:** `OpeningInstance`, `OpeningOffer`, `LifecycleRoute`, `OpeningPolicy` with its phases, events and policy test. Moved as they are; ACP imports them.
2. **The row:** row, step, edge, receipt, effect, generic over the adapter; ACP's adapter implemented with today's two functions; the matrix and its companion tests move with the row and use a small test adapter instead of an ACP connection.
3. **The table:** `OpeningAttempts` and its exact-row apply and commit.

## Open points for the plan

- **`accepted_mode_fallback`** on a held restore is an ACP detail the row carries only to hand back when planning a setter. It should live inside the adapter's held session, not in the shared row.
- **The test-only disposal probe** must not become a field of a shared product type. With a test adapter the payload itself can record where it is dropped.
- **Whether the four workers have a shared part.** The reading lists local pieces (`finish_unsent_open`, `finish_create`, `require_effect`, `RestoreWorker::advance`). Not decided; my default is that workers stay in ACP in this piece.
- **Lock order** must not change: rows fence under the table's lock; the transport is cleaned after, under its own lock; notification after both. The route instance's removed flag is set under the table's lock and read without the transport's lock.
- **Seen in 2C-1 and belonging here:** after a replacement at the same key, a continuation for a tool the old session claimed resolves idle on the successor's key.
- **Depends on D80.** If the owner chooses the other home for machines, the policy and the row go there instead; the shape does not change.

## Added 13:09 EST: the rest of the row and the table, read by me

Read in full since the note above: `owner_acp_opening_edge.rs` (339), `owner_acp_opening_receipt.rs` (204), all of `owner_acp_lifecycle_opening.rs` (476). Still not read: the four workers, observations, setter.

- **Edge and receipt name nothing of ACP's.** The edge selector uses `acp_transport::ReadmitOutcome`, which since 2C-1 is a one-to-one copy of the ledger's `ReadmitOutcome`; the shared row uses the ledger's.
- **The table needs three facts from the binding, not the binding itself.** `begin_create`, `begin_restore`, `begin_vacant` and `begin_reader` take `&OwnerOpenings` only for: the owner address (to make the run key), the bound session name (a `OnceLock<String>`: read to refuse a restore for another session, set when the first restore is offered), and the parent stop token (for a run's child token). The shared table takes those as a small value, or owns the bound name itself; the plan decides which.
- **`RestoreOpening`** (run, session, restore kind, setup, requested mode) is declared in ACP's table file and carried in `Command::OpenRestore` and `Effect::OfferRestore`. Every field is a contract type; it moves with the row.
- **The lock wrapper stays with the harness.** `OpeningTableGuard` and `lock()` (with the test-only scope that proves payloads are dropped outside the lock) wrap the mutex ACP owns. Since the harness keeps holding the table under its own lock, this wrapper does not move, which also keeps the disposal probe's scope out of the shared crate.
- **`opening_failure`** (provider error to `OpeningFailure`) is ACP's and stays.

## After the challenge · 13:19 EST

Checker B read the direction against the code at `383fb06f9` (its report, source reading only, no build: `../../../evidence/2026-11-27-piece-2c-2/direction-challenge.md`). **The move is viable. "Five places only" was wrong: it is nine.** I opened the four additions in the code myself; each is there.

**Corrections to what I wrote above.**

- The declared machine has 23 phases, **55** events and **161** transitions (I had 54 and "about 160").
- ACP, or a crate the shared crate may not use, also enters at:
  6. **the readmission result** (`acp_transport::ReadmitOutcome` in the edge selector): use the ledger's; keep the re-check of the removed flag in the shared row even when the transport says reopened;
  7. **fault reporting:** `StepFault::release` logs with `tracing::error!` (row, line 572); the shared crate may not depend on `tracing`;
  8. **the table's key:** creates are keyed by `uuid::Uuid` (table, line 63) and `CreateAttempt` has no ordering; the shared crate may not depend on `uuid`;
  9. **admission and stopping:** the four `begin_*` functions consult the binding's refusal helper, which reads the table back (`opening_refusal`, lines 316 to 339), and `stop_port` in `owner_acp_opening_observations.rs` (lines 121 to 157) sets the sticky refusal and applies a stop to every row under one guard. Both are table logic sitting outside the table.
- `ProviderSettingsCatalog` is `provider-session-machines`' own type, not the contract's; it is used only inside the two adapter functions, so it stays on ACP's side of them.
- `accepted_mode_fallback` is also copied into the restore's result by the restore worker (`owner_acp_opening_restore.rs`, lines 104 to 190); wherever it lives, both uses must survive.
- **"Notification after both" was too simple.** The transport notifies the removed route after releasing its own lock but while the wire's route-edit lock is still held; `Release` and `StepFault` then notify again and cancel their stop tokens. And the three deferred-restore effects differ: `ResolveDeferredRestore` drops the milestone and sends the decision **before** release; `ResolveRestore` releases **before** sending; `CloseConfirmed` releases before signalling superseded. The move keeps each order exactly; any change is a separate behaviour decision.

**What the adapter becomes.**

```rust
pub trait OpeningAdapter {
    type OpenedSession;
    type SettingPlan;
    type Capabilities;
    type Settings;
    type Skills;
    /// The one-owner sender a restore worker waits on. ACP's keeps its test token.
    type RestoreSignal: SendRestoreDecision;

    /// Runs under the table's lock: no wire send, no re-entry into the table.
    fn accept_catalogue(
        session: &mut Self::OpenedSession,
        accepted: AcceptedRunSettings,
    ) -> SetupReport<Self::Capabilities, Self::Settings>;

    /// Takes the attempt by value (today's planner consumes the session name and the value).
    fn plan_setting_put_back(
        session_name: String,
        attempt: SettingAttempt,
        held: &Self::OpenedSession,
    ) -> Result<PlannedSetter<Self::SettingPlan>, LifecycleRefusal>;
}

/// What carrying out a committed effect needs from the harness, after the lock is released.
pub trait OpeningEffects {
    fn retire_opening_route(&self, route: &LifecycleRoute, instance: &OpeningInstance);
    fn report_step_fault(&self, fault: &StepFaultReport);
}
```

The generation comparison before planning a setter stays in the shared row. `CreateAttempt` gets an ordering in the contract crate (a derive), so the table keys by it without naming `uuid`.

**What moves with the table that I had left outside:** admission (the sticky refusal first, exact phase refusals, bound and unbound idle, session agreement, occupied slots, the create-to-run re-key only on a reader start, the untracked-generation refusal) and stop-all (set the sticky refusal, apply the stop to every exact row, return the effects to run after the lock). The bound session name stays ACP's `OnceLock`, published under the same guard through a small input.

**Tests.** Move with the row onto a test adapter: the policy, row, step and matrix tests with the expectations, payload, late-receipt and worker-receipt companions. **Stay in ACP and are re-homed there:** `owner_acp_opening_reply_envelopes_test.rs` (it is nested under the matrix today but drives the real table, wire and reply ledger), `owner_acp_opening_reply_stop_test.rs`, `owner_acp_lifecycle_refusal_test.rs`, the wire's stop, restore-selection and setting tests, and the Host's opening tests. The disposal probe's guard observer and its session and reply probes stay in ACP; the shared tests put drop probes on their own payloads.

**Commit order, revised.** (1) the pieces with no payload and the policy; (2) row, step, edge, receipt, effect, with ACP's table still the caller and the envelope test re-homed in the same commit; (3) the table with admission and stop-all. If commit 2 cannot compile without a second table, the row and the table move together and the third commit is ACP's wiring and the test re-homing.

**Not part of this piece:** the stale continuation resolving idle on a successor at the same key (`callback_router.rs`, lines 201 to 225). It is a behaviour change with its own proof, to be decided separately.
