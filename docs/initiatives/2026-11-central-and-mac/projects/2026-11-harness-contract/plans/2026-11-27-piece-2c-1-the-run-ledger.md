# Piece 2C-1 · the run ledger: the Router's record of work offers, the close mark and turn membership, as shared code

Written by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 27 November 2026, 10:25 EST. **Revised 10:33 EST after the plan review** (`NOT READY`, report at `codex-router.verify-person-approvals-cli/tmp/2026-11-27-piece-2c-1-plan-review/report.md`); what the review changed is the last section. A build plan with its types. Everything quoted from code was read by me at `origin/main` `874324e015fe7d3de16a137baea6ecee1f1ab760`; the readings are in `2026-11-26-piece-2c-first-reading.md`, beside this file.

Short names for files used below: **T** `crates/acp-client-runtime/src/acp_transport.rs`, **L** `acp_transport/lifecycle_routes.rs`, **S** `acp_transport/restore_registration.rs`, **C** `callback_router.rs`.

## What changes, in one paragraph

Today ACP's transport keeps three things under one short lock: what work is on offer to the writer, which runs are open or closing, and which turn of a run may own requests from the agent. None of it is ACP's. It is the Router's own book-keeping, and Codex and Claude's SDK need exactly the same record. This piece lifts those three into one plain record, the **run ledger**, in the crate every harness shares, written as three declared state machines in the house form, with generated tests. ACP's transport then holds a ledger where it holds three maps today. No call changes its answer.

## What it does not change

- The route **instance** (`LifecycleRoute`), the lifecycle offer (`OpeningOffer`), the held attempts and their rows. They stay in ACP's crate. That is part 2C-2.
- The cancel wait. It moves with the request code. That is part 2C-3.
- The lock and the bounded writer, and the type that crosses it (`OrderedOutput<Frame>` stays where it is, at its public path). The ledger has no lock, no channel, no clock and no task.
- Tool claims, the in-folder grant, accepted settings, the restore registration. ACP's, keyed by the same run, kept in ACP's wrapper.
- The wire above the transport (`owner_wire.rs`): its route-edit guard, its Cursor plan cache, its reader map and its order of calls at `:384-407` and `:676-685` are untouched.
- Any public call of `AcpTransport`, any result or error type a caller names, any test hook, any existing test.

## Where it lives

`crates/switchboard-harness-shared-mechanics/src/run_ledger/`. The accepted program design names this crate ("the local work is written once, as shared code in the contract's companion crate").

**One thing here is the owner's, and the build does not wait for it.** The architecture check says in two places what that crate may use: its row in the layer table (`workspace-architecture-check/tests/integration/workspace_boundaries.rs:77-81`, the contracts crate only) and the stage rule (`harness_stage_policy.rs:18`, which lists the contracts crate, `tokio`, `tokio-util` and, for tests, `hegeltest`). Declared machines need `state-machine-core`, a library whose own dependencies are `serde` and `thiserror`. The branch makes that one edge allowed, together with the manifest and lockfile lines it needs, as the **first** commit, so every later commit passes the architecture check. Adding the name to the stage rule's list is not enough by itself: its declared and resolved classifiers recognise only the contracts crate as a workspace package today, so `state-machine-core` would be classed `Other` (`harness_stage_policy.rs:18-34, 51-74, 81-120`). Both classifiers are extended to recognise that exact workspace package (by path where declared, by package id where resolved) and to allow it only as a normal dependency of the shared-mechanics crate. No match by name alone, and `Other` keeps its meaning. The layer row already serves the declared and reachable checks. **The pull request is not merged until the owner has said yes to that commit.** If he says no, the files move to the home he names and that commit is dropped; nothing else in the branch depends on the crate's name.

## The types

All identifiers are the contract's: `TransportRun`, `DispatchAuthorization`, `AuthorizationTarget`, `TurnId`, `TurnMembership`, `CloseAttempt`, `SlotEvidence`, `DispatchResult`, `InputId`, `OwnerEvidence`, `OwnerInputEvidence`, `OwnerIncarnation`, `SessionGeneration` (`switchboard-harness-contracts`). The ledger adds no identifier.

### Three machines

Each is a `state_machine_core::StateMachine` with `#![deny(clippy::wildcard_enum_match_arm)]`, an exhaustive match over `(state, event)` and a declared `transitions()` table. Effects are `()`: what the caller must do comes back from the ledger's calls as values. A missing entry, an insert and a removal are operations on the ledger's maps, not states.

**Each machine has two kinds of test.** `check_state_machine_transitions` proves the accepted moves are exactly the declared table; it discards refusals (`state-machine-core/src/transition_check.rs:58-62`). So each machine also has plain assertions for every refused row: the refusal's tag, the state left as it was, and "same turn" against "another turn" (or attempt) where the row depends on it.

**`OfferSlotMachine`** (`offer_slot_machine.rs`). One authorization's place in the writer's queue.

| From | Event | To | Otherwise refused as |
| --- | --- | --- | --- |
| `Offered` | `HandOver` | `Taken` | |
| `Offered` | `Revoke` | `Revoked` | |
| `Taken` | either | | `AlreadyTaken` |
| `Revoked` | either | | `AlreadyRevoked` |

A refusal tag is the machine's own word, not the answer a caller gets. The ledger maps: hand-over on `AlreadyTaken` answers `DispatchResult::AlreadyTaken`, on `AlreadyRevoked` answers `DefinitelyUnsent`; revoke on `AlreadyTaken` answers `AlreadyTaken`, on `AlreadyRevoked` answers `Revoked` again.

**`RouteCloseMachine`** (`route_close_machine.rs`). Whether a run still takes new work. Not terminal: a closing run can be admitted again.

| From | Event | To | Otherwise refused as |
| --- | --- | --- | --- |
| `Open` | `CloseSent { attempt }` | `Closing { attempt }` | |
| `Closing { attempt }` | `Readmit { attempt }`, same attempt | `Open` | |
| `Closing { .. }` | `CloseSent { .. }` | | `AlreadyClosing` |
| `Closing { .. }` | `Readmit { .. }`, another attempt | | `DifferentMarker` |
| `Open` | `Readmit { .. }` | | `MarkerAbsent` |

**`TurnMembershipMachine`** (`turn_membership_machine.rs`). Which turn of a run may own requests from the agent. It does not look at the close mark; the two are independent, as today.

| From | Event | To | Otherwise refused as |
| --- | --- | --- | --- |
| `Loading` | `Activate` | `Idle` | |
| `Idle` | `Begin { turn }` | `Provisional { turn }` | |
| `Idle` | `ObserveEligible { turn }` | `ProviderStarted { turn }` | |
| `Provisional { turn }` | `TakeNew { turn }`, same turn | `Eligible { turn }` | |
| `Provisional { turn }` | `RemoveOnRevoke { turn }`, same turn | `Idle` | |
| `Eligible { turn }` or `ProviderStarted { turn }` | `End { turn }`, same turn | `Idle` | |
| any but `Loading` | `Activate` | | `AlreadyLive` |
| `Loading` | `Begin`, `ObserveEligible` | | `NotLive` |
| a state holding a turn | `Begin`, `ObserveEligible` | | `TurnAlreadySet` |
| any | `TakeNew`, `RemoveOnRevoke`, `End` not matching a row above | | `NotThatTurn` |

Today each refused row is a silent `if` that does nothing (C `:133-176`). The answers stay the same: the ledger reports the refusal and ACP's wrapper ignores it exactly where the `if` did. `AlreadyLive` answers `true` from `activate_run`. An `End` cannot clear a provisional turn and a `RemoveOnRevoke` cannot clear an eligible one. Readers must be able to tell `Idle` from "a turn that is not yet eligible" and `ProviderStarted` from `Eligible` (C `:83-109`, `:259-301`).

### The record

```rust
/// One connection's record of its runs and of the work on offer to its writer.
/// Plain data: the harness holds it under its own lock, beside its own writer.
pub struct RunLedger<Frame> {
    runs: BTreeMap<TransportRun, RunRecord>,
    offers: BTreeMap<DispatchAuthorization, OfferRecord<Frame>>,
}

struct RunRecord {
    session: String,                    // the agent's own name for the session on this run
    close: RouteCloseState,
    membership: TurnMembershipState,
}

/// The frame exists exactly while the offer stands. Offers outlive their run:
/// retiring or replacing a run never touches them; only `forget` removes one.
enum OfferRecord<Frame> {
    Offered { frame: Frame, new_turn: Option<TurnId> },
    Taken,
    Revoked,
}

pub struct RetiredRun { pub run: TransportRun, pub session: String }
```

### The calls: what the ledger does, by run key only

The ledger knows runs by their key and nothing about instances or whether a session name is unique. Every rule about an instance is the wrapper's, in the next section.

| Call | What it does | Returns | Replaces |
| --- | --- | --- | --- |
| `open_run(run, session)` | Inserts a record (`Loading`, `Open`) if the key is absent. An existing key is left wholly as it is, session included | `RunOpening::{Opened, AlreadyOpen}` | T `:261-268` |
| `replace_run(run, session)` | Removes the record at the key if there is one, then inserts a fresh one (`Loading`, `Open`). **Every offer keyed to that run stays** | `Option<RetiredRun>`, the old record's session | the insert in L `:64-71` |
| `retire_run(run)` | Removes the record. Offers stay | `Option<RetiredRun>` | T `:429-438`, L `:91-96` |
| `activate_run(run)` | `false` if the key is absent or the run is closing; otherwise `Activate`, and `true` whether it moved or was `AlreadyLive` | `bool` | T `:270-277` |
| `apply_membership(incarnation, change)` | One `TurnMembership` change on the exact run. Never looks at the close mark | `MembershipOutcome::{Applied, Ended { run, turn, session }, Retired(RetiredRun), Ignored(TurnMembershipRefusal), NoSuchRun}` | T `:387-446` |
| `offer(authorization, new_turn, frame)` | In this order: key absent → `RouteUnavailable`; closing → `Closing`; new-turn work without a new turn or the reverse → `WorkDoesNotFitAuthorization`; **any** slot on record with this run, input and sequence → `AuthorizationSequenceOnRecord`, even if another offer stands; another offer standing for this run and input → `OtherAuthorizationOffered`; then insert `Offered`. It does not look at membership or whether the run is live | `Result<(), OfferRefusal>` | T `:483-536` |
| `check_hand_over(&authorization)` | By the whole authorization, target included. Absent → `Err(NoSuchOffer)`. `Taken` → settled `AlreadyTaken`. `Revoked` → settled `DefinitelyUnsent`, without looking at the run. Offered and the run absent or closing → **revokes** (and clears the offer's own provisional turn if it is still that turn), settled `DefinitelyUnsent`. Offered and the target stale, or its new turn no longer the run's provisional turn → **revokes** the same way, settled `StaleTarget`. Otherwise `Ready` | `Result<HandOverCheck<'_, Frame>, NoSuchOffer>` | T `:554-587` |
| `ReadyHandOver::commit(self, still_requested)` | `false`: revokes, clears the matching provisional turn, and answers exactly `Unsent(DispatchResult::DefinitelyUnsent(authorization))`. `true`: the slot becomes `Taken`, the checked new turn becomes eligible, the frame comes out | `HandOverCommit::{Send { run, frame }, Unsent(DispatchResult)}` | T `:596-616` |
| `revoke(&authorization)` | Absent → `None`. Offered → `Revoked`; the frame is dropped there, inside the call, before the matching provisional turn is cleared (it is never handed back to be dropped later). `Revoked` → `Revoked` again. `Taken` → `AlreadyTaken`. Works whether or not the run still exists | `Option<DispatchResult>` | T `:768-778` |
| `revoke_incarnation(incarnation)` | Every slot of that incarnation, all its runs, in key order, each by the same rule as `revoke`: offers withdrawn, `Taken` and `Revoked` kept; other incarnations untouched | `Vec<(DispatchAuthorization, SlotEvidence)>` | T `:673-688` |
| `give_up_owner(incarnation, &asked)` | First the full withdrawal above (unasked inputs too), then exactly one answer per asked input: no slot → `NeverOffered`; any taken → `Taken`; all revoked → `Withdrawn`; else `NoEvidence`. **Each answer carries every slot of that input, across generations, in the scan's key order**, the just-revoked ones included; keeping only the taken slot gives the right variant and the wrong answer. It retires no run | `OwnerEvidence` | T `:638-671` |
| `forget(&authorization)` | Removes that one slot, taken or not. Clears no turn. After it the key and its sequence can be offered again | nothing | T `:701-703` |
| `check_takes_requests(run)` | Key absent → `RouteUnavailable`; closing → `Closing` | `Result<(), RouteRefusal>` | the checks in T `:705-715` and L `:143-159` |
| `begin_close(run)` | The same two checks | `Result<ReadyClose<'_>, RouteRefusal>` | T `:726-742`, L `:122-140` |
| `ReadyClose::mark(self, attempt)` | `CloseSent` | nothing | `route.closing = Some(attempt)` |
| `readmit(run, attempt)` | `Readmit` | `ReadmitOutcome::{Reopened, RouteLost, MarkerAbsent, DifferentMarker}` (`RouteLost` when the key is absent) | T `:745-750`, L `:161-182` |
| reads | `current_turn`, `provider_started_turn`, `membership`, `session_of`, `runs_named(session)` (every key with that name, in key order), `runs_of(incarnation)`, `owner_sessions` (key order, duplicates kept), `sole_eligible_turn` (over every run, closing ones included), `closing_marker` | values | T `:280-322`, `:691-697`, C `:259-268` |

### The hand-over, and why it is two calls

Today's order, under one guard (T `:554-617`): the slot is looked up; a gone or closing run revokes; a stale target revokes; **then room is reserved in the writer; then the caller's last question is asked once**; then the slot becomes taken, a new turn is taken, and the frame is sent on the reserved room. A full or stopped writer leaves the offer and its turn exactly as they were and the question is never asked.

Room and the question are the harness's, so the ledger cannot make them. It gives the harness a value that proves the checks passed and that nothing else can touch the ledger until it is used:

```rust
pub enum HandOverCheck<'ledger, Frame> {
    /// Already decided; any revocation is already recorded.
    Settled(DispatchResult),               // AlreadyTaken, DefinitelyUnsent, StaleTarget
    Ready(ReadyHandOver<'ledger, Frame>),
}

/// Holds the ledger's only mutable borrow and its own copy of the authorization.
/// Dropping it changes nothing.
pub struct ReadyHandOver<'ledger, Frame> { /* &'ledger mut RunLedger<Frame>, DispatchAuthorization, Option<TurnId> */ }
```

ACP's hand-over becomes, with the two test pause points where they are today (T `:588-605`):

```rust
let mut state = self.state();
let ready = match state.ledger.check_hand_over(authorization)? {       // NoSuchOffer
    HandOverCheck::Settled(result) => return Ok(result),
    HandOverCheck::Ready(ready) => ready,
};
let permit = self.ordered.try_reserve().map_err(/* WriterFull | WriterStopped */)?;   // ready dropped: nothing changed
self.handover_test.reach(BeforeQuestion, authorization);               // only after room was reserved
let still = still_requested();                                          // once
if still { self.handover_test.reach(BeforePublication, authorization); }   // never after a "no"
match ready.commit(still) {
    HandOverCommit::Send { run, frame } => { permit.send(OrderedOutput { run, frame }); Ok(DispatchResult::Taken(authorization.clone())) }
    HandOverCommit::Unsent(result) => Ok(result),                       // permit dropped: no frame
}
```

`BeforeOffer` stays before the guard is taken and `AfterOffer` after a successful insert and after the guard is dropped (T `:489-532`). The instance is not looked at again between the check and the commit, as today.

`begin_close` and `ReadyClose::mark` have the same shape, so a writer that refuses the close frame, or a lifecycle claim that was already taken or withdrawn, leaves the run open.

## The wrapper: which lookup each call uses

```rust
struct TransportState<Frame> {
    ledger: RunLedger<Frame>,
    routes: BTreeMap<TransportRun, AcpRoute>,   // instance, restore registration, folders, settings
    claims: ToolClaims,                          // CallbackRouter without its membership
}
```

There are several different lookups in today's code, and each call keeps its own. Mixing them changes answers: a "not removed" filter on a keyed call would refuse an offer that is accepted today, and dropping the exact check would let a stale close land on a successor at the same key. Every method of the transport is in exactly one row.

| Lookup | What it tests | Used by |
| --- | --- | --- |
| **By the authorization's slot, then perhaps the run** | The exact slot first. The run is looked at only for an offered slot | `hand_over_work` and its delegates `take` and `take_when`: an absent authorization on a gone run is `NoSuchOffer`, and a taken one on a gone or closing run is still `AlreadyTaken` |
| **By slot or by owner, never by run** | `revoke` and `forget` take the exact slot. `revoke_incarnation` and `give_up_owner` scan every slot of the owner across all its generations, retired runs included. No run has to exist. `revoke` and the two owner calls then clear a matching provisional turn by run key if there is one | `revoke`, `forget`, `revoke_incarnation`, `give_up_owner` |
| **By key** | The run is in the map. A run whose instance was marked removed from outside the lock still counts | Writes: `open_route` (an insert, not a test), `activate_route`, `apply_membership`, `offer` and `offer_work`, `install_folders`, `accept_settings`, `enqueue_request`, `enqueue_close`, `reopen_route`, `observe_tool`. Reads: `current_turn`, `provider_started_turn`, `session_for_route`, `catalogue`, `tool_in_current_turn`, `runs_of`, `routed_owner_sessions`, `router_auto_grant_for_test`, `closing_marker_for_test`, `replace_closing_marker_for_test` (compares the keyed mark), `opening_route_is_registered_for_test` (keyed, and an instance exists, removed or not) |
| **By exact instance** | The entry at the key holds this very instance (pointer) **and** the instance is not marked removed | `activate_lifecycle_route`, `install_lifecycle_folders`, `offer_lifecycle_close`, `enqueue_lifecycle_request`, `reopen_lifecycle_route` (which answers `RouteLost` otherwise), `attach_restore_registration` when given an instance. `has_lifecycle_route` too, **with its "not removed" read taken before the guard, as today** (L `:29-36`); do not move that read under the guard. `retire_lifecycle_route` tests the pointer only, so it can retire an already-removed matching instance. `offer_lifecycle_open` tests the instance only when given one and never tests the close mark |
| **By key, plain entries only** | The entry at the key has no instance | `attach_restore_registration` when given no instance (S `:38-41`) |
| **By key and the registration's own identity** | The entry holds this very registration, whatever its instance's flag | `clear_restore_registration` (S `:50-58`) |
| **By session name** | Exactly one run has this name among entries whose instance is not marked removed; a plain route counts. It does not require the run to be live or open | `route_for_session`, `current_scope`, `allows_explicit_tool_request`, `select_restore_registration` |
| **Mixed: key, then name, then turn** | The run by key; not closing; the session's name resolves to **that same run**; the run's current turn is the given turn; the tool passes the explicit-request test; then accepted settings grant auto and a folder grant exists | `select_in_folder_permission` (T `:344-367`) |
| **By tool claim first** | A tool never seen: every run's eligible turn, closing and removed-but-keyed runs included, and exactly one must exist. A tool seen before: its retained claim, ambiguity and tombstones kept, live membership by key, idle only for a continuation on a truly idle run. Never the session name | `resolve_callback` (C `:259-301`) |
| **No lookup** | The guard only orders the send, or the channel is used directly | `enqueue_control` (guard, no test), the lifecycle claim's reserve-take-send helper, `writer_has_stopped`, `writer_stopped`, `hold_ordered_capacity` (real permits from the channel; it reads neither the ledger nor the routes) |

Each wrapper call does its own lookup, then calls the ledger, then updates ACP's parts from what came back, under the one guard and in today's order:

- **Installing an instance** (L `:47-79`): refuse if the incoming instance is marked removed, or if the key holds a plain route or an instance not marked removed. Otherwise `ledger.replace_run`; with the returned old session, retire the old run's tool claims (their tombstones stay); start an empty observed set; replace the route entry with a fresh one (no folders, settings or registration carried over); answer `Ok(true)` if a run was replaced, `Ok(false)` if the key was free. Notify the displaced instance after the guard is dropped.
- **Retiring, two orders, both kept**: by membership (`TurnMembership::Retire`, T `:427-444`) any entry at the key goes, the claims are swept and then the instance is marked removed; by exact instance (L `:81-99`) only a matching pointer goes, the instance is marked removed and then the claims are swept. Both notify after the guard is dropped. The removed flag is read outside the guard, so the two orders are not interchangeable.
- **Membership**: `Ended` and `Retired` feed the tool claims with the session and turn the ledger returned. `Ignored` and `NoSuchRun` do nothing.
- **The test-only replacement of a close mark** (`replace_closing_marker_for_test`, L `:197-214`, used by the Host's `opening_readmission_test.rs`): under one guard, `readmit(run, previous)` and, if that reopened, `begin_close(run)` then `mark(replacement)`. No frame, and no reader can see the run open in between. Every test hook keeps its signature and its lookup from the table above.

One invariant ties the two maps: **after every wrapper call, `routes` and the ledger's runs have exactly the same keys.** Tool-claim tombstones and offers deliberately outlive both. The wrapper states the invariant in a debug assertion at the end of each call that inserts or removes.

## Order of work, one branch, one pull request

1. The architecture check's one-name change with the manifest and lockfile. Held for the owner.
2. The three machines, each with its table test and its refusal assertions. Unused.
3. `RunLedger` with its generated tests. Unused.
4. `AcpTransport` holds the ledger. `callback_router.rs` keeps tool claims only.

After each step the crate's suites and the architecture check pass. After step 4 these pass **with no edit to any existing test or test hook**: the eleven tests of `acp_transport_test.rs`, and the whole of `acp-client-runtime`, `codex-router-host`, `collaboration-service`, `provider-session-machines` and `switchboard-harness-shared-mechanics`, in the feature sets CI uses for each (the pause points and the marker hook need `test-observation`). A test that has to change is a finding to bring back, not an edit to make.

## Generated tests (hegel, in the house form of `queue_line_machine_test.rs`)

Generated sequences over two incarnations, two runs each, three inputs, of: open, **replace**, activate, each `TurnMembership` change, offer, check then drop, check then commit with yes or no, revoke, revoke the incarnation, give up with a set of asked inputs, close then mark or close then drop, readmit with the same or another attempt, retire, forget. After each step the test compares typed answers and reads, not counts.

| Property that must hold for every sequence | The wrong ledger it must catch, and the sequence that shows it |
| --- | --- |
| Between an offer and its `forget`, a frame comes out at most once for that authorization, only from `commit(true)`, and it is the frame that was offered | `commit` that does not mark the slot taken: offer, commit, check again |
| A `Ready` that is dropped changes nothing: the same offer and the same provisional turn are there afterwards. (A check that settles may revoke; that is tested as its own row) | a check that revokes when it returns `Ready`: offer, check, drop, check again must be `Ready` |
| A settled check on a gone or closing run, or a stale target, revokes the offer, clears only that offer's own provisional turn, and answers `DefinitelyUnsent` or `StaleTarget` | a hand-over that skips the close mark: offer, close and mark, check must settle unsent with no frame |
| Until `forget`, a taken slot is answered `AlreadyTaken` by hand-over and revoke, `Taken` by the incarnation's revoke, and `Taken` at give-up when its input is asked, also after its run is retired or replaced | `revoke` that overwrites `Taken`; and, as a separate wrong ledger, give-up that answers `NeverOffered` for a taken input |
| Retiring or replacing a run changes no slot: an offer made before is still withdrawn on demand, a taken one still answers taken, and its sequence is still on record | a retire that removes the run's slots: offer, retire, revoke must answer `Revoked`, not `None` |
| A closing run accepts no offer | `offer` that skips the close mark |
| While a slot is on record its sequence cannot be offered again for that run and input, whatever its state, and that refusal wins over "another offer stands"; two different sequences cannot both stand; other runs and inputs are unaffected; after `forget` the key is free | two wrong ledgers run separately: `offer` that skips the sequence scan; `offer` that skips the standing-offer scan |
| `readmit` opens a run only for the attempt that closed it, and answers `MarkerAbsent`, `DifferentMarker` and `RouteLost` each in its own case | `readmit` that ignores the attempt: after it a keyed read must still say closing |
| A `Begin` or `ObserveEligible` over a held turn leaves that turn and its kind as they were; only the provisional turn named by the checked offer becomes eligible; `End` clears only its own eligible or provider-started turn | a hand-over check that skips "is this still the run's provisional turn": begin turn A, offer new-turn work for A, remove A, begin B, check must settle `StaleTarget` with no frame. (A `TakeNew` accepted from `Idle` inside the machine cannot be reached through the ledger; that wrong machine is caught by the machine's own refusal assertions.) |
| Give-up answers each asked input exactly once, withdraws unasked offers of that incarnation too, and leaves other incarnations untouched | an answer map built from the slots: ask for an input with no slot while an unasked input has an offer |

**The forced sequences.** A generated run may never reach a given wrong ledger, so each one also has a fixed sequence that must, written as an ordinary test beside the generated ones. Every one asserts the typed answer and the state read back, not a count.

| Wrong ledger | The sequence that reaches it, and what it must read |
| --- | --- |
| `commit` does not mark the slot taken | Session work on an open run: offer, commit(true), check again → exactly `AlreadyTaken`, the original frame out once. Then forget, offer again, commit → a second frame is correct |
| A `Ready` check revokes | Begin turn A; offer new-turn work for A; check; drop; read the slot (still offered) and the run's provisional turn (still A); check again → `Ready` |
| `commit(false)` drifts | Ready, commit(false) → exactly `Unsent(DefinitelyUnsent(authorization))`, no frame, the slot revoked, the matching provisional turn cleared |
| A hand-over skips the close mark | Offer, then close and mark, then check → settled `DefinitelyUnsent`, slot revoked, no frame |
| A hand-over skips a gone run | Offer, retire the run, check → settled `DefinitelyUnsent` |
| A hand-over skips the stale target | An existing-turn offer whose turn has ended and been succeeded → settled `StaleTarget`; the successor's turn untouched |
| A hand-over skips "still the run's provisional turn" | Begin A, offer new-turn work for A, remove A, begin B, check → settled `StaleTarget`, no frame, B still provisional |
| `revoke` overwrites `Taken` | Take, then revoke that authorization → `AlreadyTaken`; repeat after retiring and after replacing the run |
| Give-up answers `NeverOffered` for a taken input | Take, then give up asking for that input → `Taken` with its slot |
| Give-up builds its answers from the slots | One owner, two generations, the **same** asked input: one slot taken, one offered; plus an unasked offer and another owner's offer → one `Taken` answer carrying both slots in order (the offered one now revoked), the unasked offer withdrawn, the other owner untouched, and an asked input with no slot answered `NeverOffered` |
| Retire removes the run's slots | Offer, retire, revoke → `Revoked`, not `None` |
| Replace removes or resets the run's slots | Offered, taken and revoked slots on a run; replace the run; each slot reads as before, and offering one of their sequences again is refused as on record |
| `offer` skips the close mark | Open, close and mark, then an otherwise valid offer → exactly `Closing`, no slot inserted |
| `offer` skips the sequence scan | Take sequence 1; offer sequence 2 for the same run and input; offer sequence 1 again → `AuthorizationSequenceOnRecord` (without the scan it reads `OtherAuthorizationOffered`). Also with no offer standing, and free again after forget |
| `offer` skips the standing-offer scan | While sequence 1 stands, offer sequence 2 for the same run and input → `OtherAuthorizationOffered`; another run or input is unaffected |
| `readmit` ignores the attempt | Close and mark with attempt X; readmit with Y → `DifferentMarker` and the mark still X; an open run → `MarkerAbsent`; an absent run → `RouteLost` |
| Membership loses a turn's kind or identity | On a live idle run `ObserveEligible` reads as started by the agent, not as taken locally; a matching `RemoveOnRevoke` never clears an eligible or agent-started turn; a wrong turn's `RemoveOnRevoke` or `End` leaves a successor's turn and kind as they were |

Each wrong ledger is shown to fail its sequence: the build makes the change on a working copy, runs the one test, restores from git and shows a clean tree, as in our other briefs.

**What a generated test of the ledger cannot see, and the wrapper cases that cover it**, each through the real guard, the real permit and the real lifecycle claim, as new tests beside the existing eleven: a run whose instance was marked removed from outside the lock (still accepts an offer and a hand-over; no longer found by session name; a stale instance cannot close, request on or readmit its successor); the same key replaced after such a removal (old offers and their evidence intact, old claims retired, the old pointer refused); a full and a stopped writer at hand-over and at close; a lifecycle claim withdrawn before the close frame is taken; the two pause points firing exactly where they do today: a "no" to the last question skips `BeforePublication`, and a failed reservation skips both pause points and the question itself (the existing stopped-writer test, `acp_transport_test.rs:147-169`, already fails if the question is asked, and stays unedited).

## Rules for the build

- Rust only. Load `domain-rust` and the principles `types-are-communication`, `separate-the-concerns`, `write-tests-that-can-fail` before writing.
- No new build folder: the worktree's normal `target`, with `CC=/usr/bin/clang CXX=/usr/bin/clang++`.
- Files under 600 lines where the split is natural, never 1,000. Sibling `_test.rs` files, as `reply_carrier_test.rs`.
- No wall-clock test, no source-scan test, no new dependency beyond `state-machine-core`.
- The public repository rule: no home path, hostname, account or machine id in code, commit or pull request text.
- Anything the ledger cannot answer the way the transport does today is a stop: say what the code does, what the plan assumed, and wait for a ruling.

## Proof to send

1. The machines' table tests and refusal assertions, and the generated tests: counts, exit codes.
2. Each property's wrong-ledger run, red at the property's assertion.
3. The untouched suites after step 4: `git diff --stat origin/main -- '**/*_test.rs' 'crates/*/tests'` showing only added files, and each crate's counts.
4. `cargo fmt --check`; `cargo clippy --workspace --all-targets -- -D warnings`; **both** architecture runs: the ordinary one (`cargo nextest run -p workspace-architecture-check`, which holds `collaboration_crate_layers_point_downward` and the stage rule) and the ignored module-cycle one (`--run-ignored only`). The commit that changes the check is named.
5. The branch and commit. No pull request is merged by the builder.

## Not decided here

- Part 2C-2 (openings): to be read and planned by me next.
- Whether Codex's and Claude's implementations need anything from the ledger that ACP does not use. To be asked of whoever builds them when they start, not guessed.

## What the review changed

The review read the code at the same commit and found the split and the two-call hand-over sound, and the plan not ready on seven points. I opened its decisive citations myself (`transition_check.rs:58-62`, `owner_wire.rs:384-407` and `:676-685`, `owner_wire/owner_opening_offers.rs:40-48`, `handover_test_control.rs`, the users of `OrderedOutput`) before changing anything.

| Finding | What the plan says now |
| --- | --- |
| "Check the instance where it does today" hid three different lookups; a common filter would change answers | The section "which lookup each call uses", call by call |
| Replacing a run at the same key was not written: it must keep every slot, retire the old claims with the old session, and carry nothing over | `replace_run` in the calls table and "installing an instance" in the wrapper section |
| The sketch dropped the two test pause points | The sketch places both, with the rule for each |
| The test-only replacement of a close mark was missing | Written as readmit, begin close and mark under one guard |
| Two generated properties contradicted the code: a settled check may revoke, and `forget` makes a key reusable | Both rewritten; every property now names the sequence that shows its wrong ledger |
| The table check discards refusals | Each machine has refusal assertions as well |
| Moving `OrderedOutput` would have edited an existing test; the proof named only the ignored architecture run | The type stays where it is; both architecture runs are required, and the check's change is the first commit |

**The recheck (same reviewer, same commit of the code, 10:40 EST)** found the big points closed and the plan still short on detail a builder would otherwise guess. All taken, after I opened T `:344-386` and `:447-472` and re-read L and S for the rows it named:

| Recheck finding | What the plan says now |
| --- | --- |
| The lookup table left out or misplaced methods: hand-over looks at the slot first; revoke, forget and the two owner calls never need a run; the in-folder choice is a mixed lookup; `resolve_callback` is by claim first; restore registration has a plain-entry form and its own identity; `has_lifecycle_route` reads "not removed" before the guard; `hold_ordered_capacity` uses only the channel | The table has a row for each, and every method of the transport is in exactly one row |
| `commit(false)` had no exact result; give-up's payload was not stated | Both exact in the calls table |
| Several wrong ledgers had no sequence that reaches them | The table of forced sequences |
| Adding a name to the stage rule cannot work: its classifiers know only the contracts crate | The first commit extends both classifiers for that exact package and that one edge |
| Keeping `OrderedOutput` in ACP | Accepted by the reviewer as sound |

## Amendment during the build · 27 November 2026, 11:10 EST: a refused offer hands its frame back

Found by the Implementer before commit 4, and a gap in this plan: it said where a revoked frame is dropped and nothing about a refused one. Today (T `:483-536`) the frame is an argument and the guard a local, so on every refusal the guard is released first and the frame is dropped outside the lock. A ledger `offer` that takes the frame and returns only a refusal would drop it inside the call, under the harness's guard, which matters for any frame whose drop reaches back into the transport.

**Ruling:** the ledger never drops a frame it did not accept. `offer` returns `Result<(), RefusedOffer<Frame>>`, where `RefusedOffer { refusal: OfferRefusal, frame: Frame }`. One entry, no second method. The wrapper lets the guard go before the returned frame. This replaces the row for `offer` in the calls table.

**Drops that stay inside the call, under the guard, as today:** `revoke`, the two settled checks that revoke, `commit(false)`, `forget`.

**Proof added:** a frame that counts its drops shows each of the five refusals hands back the same frame undropped, and each of the four calls above drops it inside the call.
