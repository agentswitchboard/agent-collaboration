# DEL-14 step 1: the session start's state machine, its types and its declared interfaces

Written by the Mac Lead, Monday 23 November 2026. **Revision 4** (revision 3 plus the section "Revision 4: corrections after the code review", which overrides the tables where they differ). One independent review found 12 faults in revision 1; its one confirmation found 10 still open in revision 2 (`tmp/2026-11-23-del-14a-plan-review/` in the Mac Lead's worktree). Revision 3 does not patch those ten one by one. It removes the three things that produced them:

1. **The enrollment ending is no longer an input that can arrive at any moment.** The machine learns it only as the result of a directive. That removes the whole "draining" state and every pair it created.
2. **Any record write that is not confirmed saved ends this instance's authority to act.** One rule replaces a different guess per state.
3. **What may already have reached central is carried in every state and every outcome**, so a later "nothing was written" never erases an earlier "may have been".

Governing design: `del-14-sessions-through-central.html`. This is the first of that page's eight build steps. It does not wait on D39 or PR 380. Where it departs from the page, "Departures" says so, and the page is corrected before the build is accepted.

**For the builder:** if you meet a (state, input or result) pair this plan does not decide, stop and report it. Do not choose.

## What is built

One new crate, `crates/switchboard-session-start`:

1. One explicit state machine for one start (`state-machine-core`'s `StateMachine`), first target only: ordinary Claude and Cursor starts.
2. Its types: the envelope, inputs, directives and results, notifications, the snapshot.
3. Two declared interfaces (synchronous traits, closed error enums, no implementation): the start's record and the session secret store.

Pure: no clock, no I/O, no async runtime, no logging. Nothing calls it yet.

**Dependencies:** `fleet-identity-protocol`, `workspace-ids`, `state-machine-core`, `thiserror`, and whatever those already bring in. Dev only: `hegel` (the pin `switchboard-approval-holder` uses), `serde_json`.

## What is not built here (no type, stub, flag or timer for any of it)

Settling a start after a restart or reconnect; looking for a conversation whose launch answer was lost; an asker giving up half-way; asking central about sessions; Codex; delegate starts; a presented session secret; an end by operation id; retiring a secret; the service that carries directives out; any adapter; any way in; the controller's opening step; ending an opened session; the read of an opened association.

## The envelope: what a start is, fixed when it is first accepted

`StartEnvelope` is immutable and is in every state after `NotStarted`, every snapshot and every restored machine.

| Field | Meaning | Compared when asked again |
| --- | --- | --- |
| `scope: StartScope { enrollment, operation_id }` | Which start this is; the key of every record and secret operation | yes |
| `machine: MachineId` (`workspace_ids::MachineId`) | This Mac, from the install's own identity, never from the asker. A bind's returned address must be this plus the harness session id | yes |
| `asker: StartAsker` | `Operator` or `Session { session_id }` | yes |
| `agent_program: HarnessKind` | Claude or Cursor only | yes |
| `local_digest: LocalStartDigest` | The Mac's fingerprint of the whole request **including the launch specification**. Opaque | yes |
| `central_digest: CreateSessionDigest` | From the protocol crate's own `contents_digest` | yes |
| `launch: LaunchSpecRef` | A handle to the private launch inputs the service holds | **no**: the first accepted handle is kept; an equal request with a fresh handle is the same start |

`StartEnvelope::new(candidate) -> Result<_, EnvelopeRefusal>` is the only constructor: `NoProvableAsker`, `UnsupportedAgentProgram`, `DelegateNotInThisStep`, `DigestNotComputable`. The create sent to central is built by the machine from the envelope and the attempt: kind `Ordinary`; a `Session` asker is sent with `presented: Nothing`.

**Across enrollments.** The Mac's key is enrollment plus operation id; central's is machine plus operation id. So a create under a new enrollment can be answered with what central holds from an earlier one: `Conflict`, `Active` or `Settled`. Each has a row below and none is adopted.

## Inputs

| Input | Carries |
| --- | --- |
| `Ask` | `slot: WaiterSlot`; the candidate (an envelope, or its `EnvelopeRefusal`); `central: CentralStanding::{Ready, LinkNotReady, NotEnrolled}` as the service observed it |
| `DirectiveResult` | `id: DirectiveId`; the result for that directive's kind |

There is no other input. `DirectiveId { instance: StartInstanceId, sequence: u64 }`. `StartInstanceId` wraps a `workspace_ids::RequestId` that the **caller** mints (the crate is pure and mints nothing): `StartMachine::new(instance)` and `StartMachine::restored(instance, revision, snapshot)`. The caller gives a fresh one to every machine value, so a directive id is never reused. At most one directive is outstanding. A result whose id is not the outstanding one is refused as `StartRefusal::NotTheOutstandingDirective`: no state change, no output.

## Directives and their results

Every directive has exactly one result.

| Directive | Results |
| --- | --- |
| `Save { expected: Option<StartRevision>, snapshot }` | `Saved(StartRevision)` · `NotCommitted` · `RevisionMismatch` · `OutcomeNotKnown` |
| `SendCreate(CreateFleetSession)` | a link result with `CreateFleetSessionReply` |
| `PutSecret { issue, secret }` | `Stored` · `NotTaken(EnrollmentEnded)` · `NotStored` · `OutcomeNotKnown` |
| `Launch` | `Started { harness_session_id }` · `NotTaken(why)` · `FailedNoConversation` · `FailedDuplicateId` (a conversation exists and is held, but its id is already claimed on this Mac) · `OutcomeNotKnown` |
| `SetUp` | `Done` · `NotTaken(EnrollmentEnded \| HoldLost)` · `Failed` · `OutcomeNotKnown` (the conversation is still held in every case except `HoldLost`, where it becomes `NotKnown` and no close is issued) |
| `SendBind { session_id, harness_session_id, issue }` | a link result with `BindFleetSessionReply` |
| `CommitOpening { expected, opening }` | `Committed(StartRevision)` · `NotCommitted(EnrollmentEnded \| RevisionMismatch \| RecordUnavailable \| PreparationFailed)` · `Uncertain`. The fence falling before the take is `NotCommitted(EnrollmentEnded)` |
| `SendEnd(EndFleetSession)` | a link result with `EndFleetSessionReply` |
| `CloseConversation` | `Closed` · `CloseFailed` · `OutcomeNotKnown` |

`why` in `NotTaken` and `NotCommitted`: `LinkNotReady`, `EnrollmentEnded`, `ReservationElapsed` (launch only), `SecretUnavailable` (bind only), `HoldLost` (set-up and bind only: the private conversation is no longer held).

**Link result:** `Answered(reply)` · `NotTaken(why)` · `AnswerLost` (this call may have reached central) · `ProvenNotWritten` (central answered this call with a checked failure that proves it wrote nothing) · `Contradicted` (an exact reply that cannot answer this request: an impossible pairing, or a bind `Active` whose address is not the envelope's machine plus the harness session id) · `EnrollmentEnded` (central refused the call because the enrollment is ended; this does not claim the call was not transmitted).

**The service's duties (step 3 must meet them; this crate states them and tests against an executor that does):**

- One scoped, one-shot bridge from a directive id to exactly one link call on one connection, and back. A frame the link did not correlate to that call is never a result. A positive `Reserved` or `Active` is delivered as `Answered` only if the connection and enrollment it arrived on are still current when it is delivered; otherwise it is delivered as `AnswerLost`.
- **The fence is checked at every take.** A directive is taken only if the enrollment has not ended; otherwise its result is `NotTaken(EnrollmentEnded)`. `CloseConversation` and `Save` are the two exceptions: they are local and are always taken.
- `CommitOpening` decides the opened association, the start's result and the session's visibility in one write, and that write itself refuses an ended enrollment or a moved revision (`NotCommitted`).
- `Launch` returns `Started` only after the harness session id is exclusively claimed on this Mac.
- A `CloseConversation` taken while a set-up may still be running stops that set-up first.
- `PutSecret` is immutable per issue: the same value again is `Stored`; a different value is `NotStored`.
- A directive that was taken and then cancelled or timed out is the uncertain result, never a definite failure.

**Notifications** have no identity and no result; failing to deliver one changes nothing and stops nothing: `Tell { slot, StartAnswer }`, `ReportFault(StartFault)`.

The machine never stores a `SessionSecret`: it passes through one transition, from the "reserved" reply into `PutSecret`. `SecretIssue { enrollment, session_id, attempt }`. No snapshot or error type has a field that could hold a secret.

## What every state holds

After `NotStarted`: the envelope; the waiting slots (runtime only, never in a snapshot); the last confirmed `StartRevision`; and the **facts**, which only grow:

| Fact | Set when |
| --- | --- |
| `create_exposure: None \| MayHaveReached \| Witnessed` | `MayHaveReached` on any create `AnswerLost`; `Witnessed` on `Superseded`, `Reserved`, or a create `Contradicted` |
| `reservation: Option<{ session_id, reserved_until, attempt }>` | on `Reserved`, also when nothing further is done with it |
| `secret: None \| Stored(issue) \| PossiblyStored(issue)` | on `PutSecret`'s result |
| `pointer: None \| Committed(issue) \| PossiblyCommitted(issue)` | on the result of saving `LaunchIntended` |
| `launch: NotSent \| Sent` | when `Launch` is issued |
| `conversation: None \| Held(harness id or unknown) \| Closed \| CloseFailed \| NotKnown` | on launch and close results |
| `bind_exposure: None \| MayHaveReached \| Witnessed` | `MayHaveReached` on any bind `AnswerLost` or `Contradicted`; `Witnessed` on a bind `Active` |
| `settlement: Option<SessionSettlement>` | on any exact settlement; never rewritten |
| `end: EndLeg` | `NotDue(why) \| Due \| Settled(..) \| AlreadySettled(..) \| NoSuchStart \| NotSent(why) \| NotKnown \| AuthorityRefused` |
| `recording: Recorded \| NotRecorded \| NotKnown \| Conflict` | from the last `Save` |

Every terminal state carries the facts whole. No transition clears one.

## States

| State | Outstanding directive |
| --- | --- |
| `NotStarted` | none |
| `SavingCreate` | `Save(CreateIntended)` |
| `CreateSent` | `SendCreate` |
| `CreateUnknown` | none |
| `StoringSecret` | `PutSecret` |
| `SavingLaunchIntent` | `Save(LaunchIntended)` |
| `Launching` | `Launch` |
| `SavingHeld` | `Save(Held)` |
| `SettingUp` | `SetUp` |
| `SavingBind` | `Save(BindIntended)` |
| `BindSent` | `SendBind` |
| `BindUnknown` | none |
| `Opening` | `CommitOpening` |
| `SavingCleanUp` | `Save(CleaningUp)` |
| `Ending` | `SendEnd` |
| `Closing` | `CloseConversation` |
| `SavingOutcome` | `Save(the outcome's snapshot)` |
| `Opened`, `Failed(reason)`, `Settled`, `Fenced`, `Unknown(which)`, `Stopped(why)`, `Interrupted` | none: terminal |

A terminal state issues no directive, ever, and still answers an `Ask`. `Unknown(which)`: `AttemptCeiling`, `Launch`, `SetUp`, `Opening`, `Contradicted`. `Stopped(why)`: `RecordNotCommitted`, `RecordConflict`, `RecordNotKnown`.

## The three general rules

**Rule S (a save that is not `Saved`).** In any saving state, `NotCommitted`, `RevisionMismatch` or `OutcomeNotKnown` sets `recording` to `NotRecorded`, `Conflict` or `NotKnown` and ends this instance's authority: no create, secret, launch, set-up, bind, opening, end or further save is issued by it again. If a conversation is `Held`, exactly one `CloseConversation` is issued (state `Closing`), its result is put in `conversation`, and no save follows. Then → `Stopped(why)`; tell waiting. If the failed save was `LaunchIntended`, `pointer` becomes `None` on `NotCommitted` and `PossiblyCommitted(issue)` otherwise; a secret is called unpointed only in the first case. If the failed save was the first `CreateIntended` with `NotCommitted`, the outcome is `Failed(CouldNotSave)` instead, since nothing exists anywhere. A due end that was never sent becomes `NotSent(RecordUnavailable)`; every other fact is kept as it is.

**Rule F (the enrollment has ended).** Whenever a result is `NotTaken(EnrollmentEnded)`, `NotCommitted(EnrollmentEnded)` or the link result `EnrollmentEnded`: nothing further is sent to central or the harness except the close. For `SendEnd` the end leg becomes `NotSent(EnrollmentEnded)` on `NotTaken` (it was not transmitted) and `AuthorityRefused` on the link result; for `SendCreate` and `SendBind` the exposure fact becomes `MayHaveReached` when the result was the link result (it does not claim no transmission) and is unchanged for `NotTaken`. Then the wind-down, toward `Fenced`.

**The wind-down toward X** (used by many rows; X is a terminal state): if `conversation` is `Held` → `Closing`, `CloseConversation`, its result recorded; then → `SavingOutcome`, `Save` X's snapshot with all facts; on `Saved` → X, tell waiting; otherwise rule S (with no conversation left to close, so straight to `Stopped`, the intended outcome and all facts kept in it). When a `settlement` is held, X is `Settled` whatever the row says, except that a committed opening is always `Opened`.

A pair not listed below, and not covered by rules S and F, is refused as `StartRefusal::NotExpectedHere`: no change, no output.

## Transition table

### `Ask`, in every state, decided in this order

| # | Condition | Outcome |
| --- | --- | --- |
| 1 | the candidate is `NoProvableAsker` | `Tell(RefusedNoIdentity)`. No change. First in every state, also when central is not ready |
| 2 | any other `EnvelopeRefusal` | `Tell(Refused(it))`. No change |
| 3 | not `NotStarted`, and the candidate differs from the held envelope in any compared field | `Tell(RefusedDifferentRequest)`. No change |
| 4 | `NotStarted`, central not `Ready` | `Tell(RefusedNoCentral(which))`. Nothing saved or sent |
| 5 | `NotStarted`, central `Ready` | → `SavingCreate` (attempt 1); hold the slot; issue `Save { expected: None, CreateIntended }` |
| 6 | a state with an outstanding directive | hold the slot (not twice). No output |
| 7 | `CreateUnknown` or `BindUnknown`, central not `Ready` | `Tell(RefusedNoCentral(which))`. No change |
| 8 | `CreateUnknown`, `Ready`, a next attempt exists | → `SavingCreate` (attempt + 1); hold the slot; issue `Save { CreateIntended }` |
| 9 | `CreateUnknown`, `Ready`, no next attempt | hold the slot; wind-down toward `Unknown(AttemptCeiling)` (it issues the `Save`) |
| 10 | `BindUnknown`, `Ready` | → `SavingBind`; hold the slot; issue `Save { BindIntended }`. No create, no launch |
| 11 | a terminal state | `Tell(the stored outcome with its facts)`. A restored `Opened` tells its original result as history |

### Create

`Answered` replies are assumed already checked by the protocol crate's reply context in the service; a reply it rejects is delivered as `Contradicted`. The reducer still decides every variant. **For a `Session` asker the first two rows below that name the asker win over all others:** `NoSecret` is the ordinary failure, and every other `Answered` reply is a contradiction (if it was `Reserved`, the observed reservation is recorded in `reservation` and the secret is dropped unstored).

| State | Result | Next |
| --- | --- | --- |
| `SavingCreate` | `Saved` | `CreateSent`; issue `SendCreate` |
| `CreateSent` | `Reserved` | record `reservation`, exposure `Witnessed` → `StoringSecret`; issue `PutSecret` |
| `CreateSent` | `Superseded` | exposure `Witnessed` → save `CreateUnknown` (state `SavingOutcome`; on `Saved` enter `CreateUnknown`), tell waiting `OutcomeNotKnown` |
| `CreateSent` | `AnswerLost` | exposure `MayHaveReached` → the same |
| `CreateSent` | `NotTaken(LinkNotReady)` | → `CreateUnknown`, exposure unchanged; tell waiting `RefusedNoCentral` |
| `CreateSent` | `Refused(CreatorNotAllowed)` | wind-down toward `Failed(CreatorNotAllowed)` |
| `CreateSent` | `Conflict` | wind-down toward `Failed(Conflict)`. No end: there is no target |
| `CreateSent` | `Active { session_id, address }` | wind-down toward `Failed(ActiveWithoutLocalProof)`, the observed pair kept. No launch, no bind, **no end**, never adopted |
| `CreateSent` | `Settled { settlement }` | record it; wind-down toward `Settled` |
| `CreateSent` | `NoSecret`, asker is `Session` | wind-down toward `Failed(NoSecret)`: the ordinary outcome of every session-asked start in this step |
| `CreateSent` | `ProvenNotWritten` | wind-down toward `Failed(CentralFault)`. Exposure from earlier attempts is unchanged and is in the outcome. Nothing more is sent to central |
| `CreateSent` | `Contradicted`; or `NoSecret` for an `Operator`; `NoSuchSession`; `SessionEnded`; `WrongSecret`; `Refused(ParentNotValid)`; or any `Answered` reply other than `NoSecret` for a `Session` asker | exposure `Witnessed`; `ReportFault`; wind-down toward `Unknown(Contradicted)`. **Not retried** |
| `CreateSent` | `NotTaken(EnrollmentEnded)`, link `EnrollmentEnded` | rule F |

### Secret, launch, set-up

| State | Result | Next |
| --- | --- | --- |
| `StoringSecret` | `Stored` | `secret: Stored` → `SavingLaunchIntent`; issue `Save { LaunchIntended }`. One write records the reservation, the pointer and the intent to launch; a restart that finds it assumes a launch may have been sent |
| `StoringSecret` | `NotStored` | → `SavingCleanUp` (reason `SecretNotStored`, end `Due`) |
| `StoringSecret` | `NotTaken(EnrollmentEnded)` | rule F |
| `StoringSecret` | `OutcomeNotKnown` | `secret: PossiblyStored` → `SavingCleanUp` (end `Due`). No launch on a secret that may not exist |
| `SavingLaunchIntent` | `Saved` | `pointer: Committed`, `launch: Sent` → `Launching`; issue `Launch` |
| `Launching` | `Started { harness_session_id }` | `conversation: Held(id)` → `SavingHeld`; issue `Save { Held }` |
| `Launching` | `NotTaken(ReservationElapsed)` | `launch: NotSent`, end `NotDue(RanOutAtCentral)`; wind-down toward `Failed(ReservationRanOut)`. Central's settlement was not observed and is not claimed |
| `Launching` | `NotTaken(LinkNotReady)` | `launch: NotSent`, end `NotSent(LinkNotReady)`; wind-down toward `Failed(NotLaunched)`. The reservation may remain until its time limit |
| `Launching` | `NotTaken(EnrollmentEnded)` | `launch: NotSent`; rule F |
| `Launching` | `FailedNoConversation` | → `SavingCleanUp` (end `Due`) |
| `Launching` | `FailedDuplicateId` | `conversation: Held(unknown)` → `SavingCleanUp` (end `Due`; the wind-down closes it) |
| `Launching` | `OutcomeNotKnown` | `conversation: NotKnown`; wind-down toward `Unknown(Launch)`. No end, no close, no second launch |
| `SavingHeld` | `Saved` | → `SettingUp`; issue `SetUp` |
| `SettingUp` | `Done` | → `SavingBind`; issue `Save { BindIntended }` |
| `SettingUp` | `Failed` | → `SavingCleanUp` (reason `SetUpFailed`, end `Due`; the wind-down closes the held conversation) |
| `SettingUp` | `NotTaken(HoldLost)` | `conversation: NotKnown` → `SavingCleanUp` (reason `HoldLost`, end `Due`; no close) |
| `SettingUp` | `OutcomeNotKnown` | wind-down toward `Unknown(SetUp)` (it closes the held conversation; the close stops the set-up first). No end |
| `SettingUp` | `NotTaken(EnrollmentEnded)` | rule F |

### Bind and opening

| State | Result | Next |
| --- | --- | --- |
| `SavingBind` | `Saved` | → `BindSent`; issue `SendBind` (a new directive id; the bind is identical) |
| `BindSent` | `Active { address }` | → `Opening`; issue `CommitOpening` |
| `BindSent` | `AnswerLost` | `bind_exposure: MayHaveReached` → save `BindUnknown`; tell waiting `OutcomeNotKnown` |
| `BindSent` | `NotTaken(LinkNotReady \| SecretUnavailable)` | → `BindUnknown`, exposure unchanged; tell waiting why |
| `BindSent` | `NotTaken(HoldLost)` | `conversation: NotKnown` → `SavingCleanUp` (end `Due` only if `bind_exposure` is `None`; otherwise `NotDue(BindMayHaveReached)`) |
| `BindSent` | `Contradicted` (including a wrong address) | `bind_exposure: MayHaveReached`; `ReportFault`; wind-down toward `Unknown(Contradicted)`. No adoption, no end, **not retried** |
| `BindSent` | `AddressTaken` | → `SavingCleanUp` (end `Due`). The session occupying the address is never the target |
| `BindSent` | `WrongSecret`, `AlreadyBoundToDifferentId` | `ReportFault` → `SavingCleanUp` (end `NotDue(AssociationDisputed)`) |
| `BindSent` | `NoSuchStart` | → `SavingCleanUp` (end `NotDue(NoSuchStart)`) |
| `BindSent` | `Settled { settlement }` | record it → `SavingCleanUp` (end `NotDue(Settled)`) |
| `BindSent` | `ProvenNotWritten` | → `SavingCleanUp` (end `NotDue(CentralFault)`). Earlier bind exposure is unchanged |
| `BindSent` | `NotTaken(EnrollmentEnded)`, link `EnrollmentEnded` | rule F |
| `Opening` | `Committed(revision)` | → `Opened`; tell waiting `Started`. Already durable and readable; nothing is saved after it |
| `Opening` | `NotCommitted(EnrollmentEnded)` | rule F |
| `Opening` | `NotCommitted(PreparationFailed)` | → `SavingCleanUp` (reason `OpeningNotPrepared`, end `Due`). No address is ever told |
| `Opening` | `NotCommitted(RevisionMismatch)`, `NotCommitted(RecordUnavailable)` | rule S, as `Conflict` and `NotRecorded`: it is a record write that was not confirmed. One close, then `Stopped`. No end |
| `Opening` | `Uncertain` | → `Unknown(Opening)`, `recording: NotKnown`; tell waiting `OutcomeNotKnown`. No end, no close, no save: the session may be visible |

### Clean-up of a failure known in this run

| State | Result | Next |
| --- | --- | --- |
| `SavingCleanUp` | `Saved` | if end is `Due` → `Ending`, issue `SendEnd(CentralId, GivenUp)`; else the wind-down toward `Failed(reason)` |
| `SavingCleanUp` | not `Saved` | rule S. **No end without a saved intent** |
| `Ending` | `Answered(Settled)`, `Answered(AlreadySettled)`, `Answered(NoSuchStart)` | the end leg takes it exactly (and `settlement`, when one is given); wind-down toward `Failed(reason)` |
| `Ending` | `NotTaken(LinkNotReady)` | end `NotSent(LinkNotReady)`; wind-down. Not tried again |
| `Ending` | `AnswerLost` | end `NotKnown`; wind-down |
| `Ending` | `ProvenNotWritten` | end `NotSent(CentralFault)`; wind-down |
| `Ending` | `Contradicted`, `Answered(NotYoursToEnd)` | end `NotKnown`; `ReportFault`; wind-down |
| `Ending` | `NotTaken(EnrollmentEnded)`, link `EnrollmentEnded` | rule F (end `NotSent(EnrollmentEnded)` for the first, `AuthorityRefused` for the second) |
| `Closing` | `Closed`, `CloseFailed`, `OutcomeNotKnown` | `conversation` takes it; continue the wind-down or rule S that entered it. A failed close is never retried and never a reason to launch |
| `SavingOutcome` | `Saved` | the intended state, `recording: Recorded`; tell waiting |
| `SavingOutcome` | not `Saved` | rule S |

### After a restart

`StartMachine::restored(revision, snapshot)` gives a new instance id and:

| Snapshot | Restored as |
| --- | --- |
| `Opened` | `Opened`, its original result. History; it grants no new admission |
| `Failed`, `Settled`, `Fenced`, `Unknown` | the same state with every fact |
| `CreateIntended`, `CreateUnknown`, `LaunchIntended`, `Held`, `BindIntended`, `BindUnknown`, `CleaningUp` | `Interrupted`, holding that snapshot |

`Stopped` is never a snapshot (it exists because a save did not succeed); after a restart the record's last confirmed snapshot decides. `Interrupted` issues nothing and is never called abandoned, ended, closed or safe to launch again.

**Retention.** `StartSnapshot::must_be_retained() -> bool` is true for **every non-terminal snapshot** (every row that restores as `Interrupted`), whatever its facts: a create, bind or end may have been taken after that write and before any result. For a terminal snapshot it is true unless **all** of these hold: no create may have reached central, or central's exact settlement or `NoSuchStart` is recorded; `conversation` is `None` or `Closed`; `secret` and `pointer` are `None` or the secret is recorded as never stored. `Settled` with a close that is `CloseFailed` or `NotKnown` is retained. The clean-up of old records (later work) removes nothing for which it is true.

## Reasons and snapshots, exactly

**Every clean-up and failure keeps its own typed reason; none are combined.** `FailureReason::{CouldNotSave, CreatorNotAllowed, Conflict, ActiveWithoutLocalProof, NoSecret, CentralFault { call: Create | Bind }, ReservationRanOut, NotLaunched, SecretNotStored, SecretStoreNotKnown, LaunchFailed, DuplicateHarnessId, SetUpFailed, HoldLost { during: SetUp | Bind }, AddressTaken, AssociationDisputed(WrongSecret | AlreadyBoundToDifferentId), NoSuchStart, OpeningNotPrepared}`. Each row that enters `SavingCleanUp` or winds down toward `Failed` uses the reason that names its result: `PutSecret` `OutcomeNotKnown` is `SecretStoreNotKnown`; `Launch` `FailedNoConversation` is `LaunchFailed` and `FailedDuplicateId` is `DuplicateHarnessId`; bind `ProvenNotWritten` is `CentralFault { call: Bind }`. A bind answered `Settled` ends in `Settled`, not `Failed`.

**A snapshot is what the machine will be once that write is confirmed.** The snapshot handed to `Save` already carries the facts as they stand after the save: `LaunchIntended` carries `pointer: Committed(issue)` and `launch: Sent` (an intent that is recorded is a launch that may have been sent, which is what a restart must assume); `CreateUnknown` and `BindUnknown` carry the attempt and every fact. The live state adopts those values only on `Saved`; on any other result rule S sets them as it says. `recording` and the waiting slots are runtime only and are in no snapshot.

## Shapes the builder must not choose

- **Opaque caller-assigned values**, all newtypes with no arithmetic: `StartRevision(u64)`, `WaiterSlot(u64)`, `LaunchSpecRef(u64)`, `LocalStartDigest([u8; 32])`.
- **`StartCandidate`** (the input to `StartEnvelope::new`): `{ scope, machine: MachineId, asker: CandidateAsker::{Operator, Session { session_id }, Unprovable}, agent_program: HarnessKind, kind: CreateSessionKind, local_digest, launch }`. `Unprovable` gives `NoProvableAsker`; `kind: Delegate` gives `DelegateNotInThisStep`; the central digest is computed inside `new`.
- **`OpeningCommit`**: `{ address: SessionRef, session_id: CentralSessionId, harness_session_id: SessionId, issue: SecretIssue, opened: StartSnapshot }`, where `opened` is the `Opened` snapshot with the envelope and all facts. The stored start result is read from it.
- **`StartRecordError`** (load): `Unavailable | CorruptRecord`.
- **`StartAnswer`**, closed: `Started { address, session_id }` · `RefusedNoIdentity` · `Refused(EnvelopeRefusal)` · `RefusedDifferentRequest` · `RefusedNoCentral(CentralStanding)` (rows 4 and 7 only) · `NotSentNow { why, facts }` (a create or bind that was `NotTaken` for `LinkNotReady` or `SecretUnavailable`; it replaces the table's "tell waiting `RefusedNoCentral`" and "tell waiting why" on those rows) · `OutcomeNotKnown { facts }` · `Finished { outcome, facts, recording }` for `Failed`, `Settled`, `Fenced`, `Unknown`, `Stopped` · `Interrupted { facts }`. A restored `Opened` tells the identical `Started`; there is no history marker, because whether the session may be used is the association's question, not this answer's.
- **`StartFault`**, closed, each with the scope and the facts: `CreateContradicted { reply: Option<CreateReplyKind> }` (the reply's kind, never a secret; `None` when the link result itself was `Contradicted`) · `BindContradicted` · `BindAssociationDisputed(WrongSecret | AlreadyBoundToDifferentId)` · `EndContradicted` · `EndNotYours`.
- **`Stopped`** holds `{ why, while_saving: SnapshotKind }`: the kind of snapshot whose write was not confirmed (`CreateIntended`, `CreateUnknown`, `LaunchIntended`, `Held`, `BindIntended`, `BindUnknown`, `CleaningUp`, or a terminal kind). It is told as `Finished { outcome: Stopped { .. }, facts, recording }`.
- **`FailureReason::ActiveWithoutLocalProof { session_id, address }`** carries the observed pair on the variant.
- **Constructor order** in `StartEnvelope::new`: `NoProvableAsker`, then `DelegateNotInThisStep`, then `UnsupportedAgentProgram`, then `DigestNotComputable`.
- **What the reducer does not re-check.** An `Answered` reply has passed the protocol crate's reply context in the service; a wrong bind address or an end settled with a cause a given-up end cannot have arrives as `Contradicted`, not `Answered`. The reducer inspects neither. The one thing it does decide itself is the `Session`-asker rule above the Create table.
- **Bind exposure** has the same three values as create exposure; a bind answered `Active` sets it to `Witnessed` (so `Opening` + `Uncertain` ends with it `Witnessed`).
- **Which answer is told.** Entering any terminal state tells `Finished` (or `Started` for `Opened`), and a later equal `Ask` tells the same answer again. `OutcomeNotKnown { facts }` is told only on entering `CreateUnknown` or `BindUnknown`, which are not terminal. So `Opening` + `Uncertain` tells `Finished { outcome: Unknown(Opening), .. }`; where a table row for a terminal `Unknown` says "tell waiting `OutcomeNotKnown`", read `Finished`.
- **Directive sequence.** The sequence advances with `checked_add`. If none remains, the transition is refused as `StartRefusal::DirectiveSequenceExhausted`: no change, no output.
- **Fact operations.** The two exposure facts are ordered `None < MayHaveReached < Witnessed` and an update takes the greater; "becomes `MayHaveReached`" never lowers `Witnessed`. The end leg starts as `NotDue(NothingToEnd)`; it changes only where a row or rule names a new value, and `Fenced`, `Unknown` and `Stopped` keep whatever it was.

## Revision 4: corrections after the code review (each overrides the text above where they differ)

One independent review of the built crate at `c6808a0e8` found 2 faults in the code and 6 in this plan (`tmp/2026-11-23-del-14a-code-review/review.md` in the Mac Lead's worktree). All eight are accepted. The tables above are to be read with these changes; they will be folded into the tables once the build is accepted.

**R4-1. `Stopped` keeps where it was going.** `Stopped { why, while_saving: SnapshotKind, intended: Option<IntendedOutcome> }`. `IntendedOutcome` is secret-free: `Failed(FailureReason)` (so `ActiveWithoutLocalProof`'s pair survives), `Settled`, `Fenced`, `Unknown(which)`, or `CleaningUp(FailureReason)` when the clean-up intent's save failed. The facts, including an exact settlement, are kept as before. Told in `Finished`.

**R4-2. The reservation is recorded before the secret is stored.** New state `SavingReservation` and new snapshot `Reserved { session_id, reserved_until, issue }` (restores as `Interrupted`, always retained). The order after a create answered `Reserved` is now: `Save(Reserved)` → `PutSecret` → `Save(LaunchIntended)` → `Launch`. If `Save(Reserved)` is not `Saved`: rule S, and the secret is dropped without ever being given to the store. So a secret can be in the store only for an issue a confirmed record names. `secret` starts as `PossiblyStored(issue)` in the `Reserved` snapshot (the write may follow) and becomes `Stored` in `LaunchIntended`.

**R4-3. A secret issue that is already held with a different value.** `PutSecret` gains the result `HeldWithDifferentValue`: the existing value is kept and never treated as an empty slot; `secret` stays `PossiblyStored(issue)`; `ReportFault(SecretIssueCollision)`; → `SavingCleanUp` (reason `SecretIssueCollision`, end `Due`: the reservation is this start's). No launch.

**R4-4. The opening is taken only on the evidence it was granted on.** Two more service duties: `CommitOpening` is taken only if (a) the connection on which the bind's `Active` was delivered is still the current one, and (b) the private conversation is still held by this start instance, by the same handle the launch returned. New results: `NotCommitted(ConnectionRetired)` → `BindUnknown` (bind exposure stays `Witnessed`; a fresh ask sends the identical bind again to get a current `Active`); `NotCommitted(HoldLost)` → `conversation: NotKnown`, `SavingCleanUp` (reason `HoldLost { during: Opening }`, end `Due`: central bound this id to this start's bind, so it is this start's to give up). And stated for step 5, which owns it: everything a reader needs (route, lane, first events) is prepared privately before the commit; the visibility flag, the durable result and the two checks above are decided at one authority; every reader honours that flag; a clean-up closes only the original handle while it still belongs to this start.

**R4-5. A contradiction keeps what it safely can.** The link result is `Contradicted(ContradictionEvidence)`, secret-free: `{ reply: Option<ReplyKind>, reservation: Option<{ session_id, reserved_until }> }`. The bridge fills it from the exactly correlated reply it rejected and discards any secret. The reducer records `reservation` from it. Checking a bind's returned address against the envelope's machine and the harness session id is a **declared duty of the service's bridge** (the protocol crate has no bind reply context); a mismatch is `Contradicted`. An end by central id answered `NotYoursToEnd` is rejected by the real end reply context, so it arrives as `Contradicted` with that reply kind and is reported as `EndNotYours`; the `Answered(NotYoursToEnd)` row stays as a defence.

**R4-6. What is known about the conversation is never erased.** The fact splits in two: `harness_session_id: Option<SessionId>` (set once on `Started`, never cleared) and `conversation: None | Held | Closed | CloseFailed | NotKnown` (the disposition). `FailedDuplicateId` sets `Held` with no id. `launch` becomes `NotIntended | Intended | ProvenNotTaken(why) | Started | NotKnown`. The end leg gains `NotApplied` for an end that central answered and proved it did not write (replacing `NotSent(CentralFault)`: it was transmitted). The generated invariant compares the harness session id and both legs across every later state.

**R4-7. Across enrollments, as central really answers.** Replace the paragraph "Across enrollments" with: a caller on an old enrollment is refused for authority before any lookup (rule F). Under a new enrollment, the same operation id with a changed digest is `Conflict`; with a matching digest central returns the earlier record's exact historical settlement (`Settled`). It never returns `Active` for another enrollment's record. `Active` on a create is the same-enrollment case without local proof. The proof that central projects old records this way belongs to central's own tests; this crate's fixture does not model enrollments.

**R4-8. A stored snapshot is checked before it is believed.** `StartSnapshot`, `StartFacts` and `OpeningCommit` have private fields and validated constructors. `StartMachine::restored(instance, scope, revision, snapshot) -> Result<Self, CorruptStartRecord>` refuses a snapshot whose envelope scope is not `scope`; whose reservation, issue and attempt disagree (the issue's enrollment, session id and attempt must be the envelope's enrollment and the reservation's); or whose `Opened` association is not exactly the envelope's machine, the held harness session id, the reservation's central id and the committed issue. `OpeningCommit::new` makes the same checks. An adapter maps the refusal to `StartRecordError::CorruptRecord`; a corrupt row drives no answer and is never pruned as ordinary.

**Proof added for revision 4.** The executor gets four separate operations: take, completion of the outside effect, a change of fence or connection, and delivery of the result; a positive reply's currency is checked at delivery; a set-up still running is observable and a close that acts before it is stopped fails the test. New deterministic and generated histories: a bind completes `Active` on connection A, A is retired, then the result is delivered (must not open); the connection or the hold changes between an accepted bind and the opening's take. New wrong builds, each shown failing: a bridge that checks currency only at completion; `Stopped` without its intended outcome (the active pair, a clean-up reason, an exact settlement); `PutSecret` before `Save(Reserved)`; a collision treated as stored; an opening committed on a retired connection; a contradiction that drops an observed reservation; a close result that erases the harness session id; an end proved not written recorded as not sent; `restored` accepting each single-field mismatch.

### Revision 4, pinned further (six points the builder raised before editing)

**R4-2a. The reducer never sees a secret at all.** The bridge strips the secret from a `Reserved` reply into a one-shot, in-memory pending slot keyed by `SecretIssue`, and delivers to the reducer a secret-free `CreateAnswer` (the reply's variants, with `Reserved { session_id, reserved_until }`). `PutSecret { issue }` names only the issue; the service takes the pending secret and calls `SessionSecretStore::put`. `PutSecret` gains `NotTaken(PendingSecretMissing)`, handled as `NotStored`. A new notification, `DiscardPendingSecret(issue)`, is emitted whenever a start that received `Reserved` will not issue `PutSecret` (rule S on `Save(Reserved)`, rule F, a contradiction); the slot is memory only and also dies with the process. So `SessionSecret` appears in this crate only in the `SessionSecretStore` trait. This replaces "it passes through one transition" above.

**R4-2b. Live secret fact after the put.** `Stored` → `Stored(issue)`. `NotStored`, `NotTaken(EnrollmentEnded)`, `NotTaken(PendingSecretMissing)` → `None` (a definite no-write). `OutcomeNotKnown` and `HeldWithDifferentValue` → stays `PossiblyStored(issue)`.

**R4-4a.** `Opening` + `NotCommitted(ConnectionRetired)` saves `BindUnknown` first (`SavingOutcome`), then enters it and tells waiting `OutcomeNotKnown`; rule S applies to that save. When the hold is lost and the connection is retired at once, the service reports `HoldLost`: the hold is checked first.

**R4-5a. Contradictions are typed per call**, so evidence for one call cannot arrive on another: `LinkResult<Answer, Contradiction>` with `CreateContradiction { reply: Option<CreateReplyKind>, reservation: Option<ObservedReservation> }`, `BindContradiction { reply: Option<BindReplyKind> }`, `EndContradiction { reply: Option<EndReplyKind> }`. An observed reservation is recorded only when no reservation is held; it never replaces one.

**R4-6a.** `launch` has six values: `NotIntended | Intended | ProvenNotTaken(why) | FailedNoConversation | Started | NotKnown`. `Launch` + `FailedNoConversation` → `FailedNoConversation`. `Launch` + `FailedDuplicateId` → `Started` (a conversation exists and is held; `harness_session_id` stays `None`).

**R4-8a. Stored shapes.** The `Opened` snapshot's association is `{ address, session_id, harness_session_id, issue }`. Adapters read and write plain public-field records, `StoredFacts` and `StoredSnapshot`, and the only way into the checked types is `StartFacts::from_stored`, `StartSnapshot::from_stored(scope, stored)` and `OpeningCommit::new(envelope, facts, address)`, each returning `Result<_, CorruptStartRecord>`; inside the crate the facts change only through the reducer's own updates. `CorruptStartRecord`, closed: `ScopeMismatch`, `IssueEnrollmentMismatch`, `IssueSessionMismatch`, `IssueAttemptMismatch`, `PointerWithoutReservation`, `AssociationMachineMismatch`, `AssociationHarnessMismatch`, `AssociationSessionMismatch`, `AssociationIssueMismatch`. A reservation with no secret and no pointer (observed only) is valid.

**R4-1a.** A failed `Save(CleaningUp)` entered after an exact bind settlement has `intended: Some(Settled)`. An opening refused for a moved revision or an unavailable record has `while_saving: Opened, intended: None`.

**R4-2c. Who empties the pending slot.** The bridge stages a secret only when the `Reserved` reply passes the currency check at delivery; a reply delivered as `AnswerLost` never stages one. The bridge empties the slot itself whenever it answers `PutSecret`, whatever the result. The reducer emits `DiscardPendingSecret(issue)` only when it received `Reserved` and will never issue `PutSecret` for it.

**R4-8b. Four more `CorruptStartRecord` variants**, so each mismatch has its own name: `ReservationAttemptMismatch` (the reservation's attempt is not the snapshot's, no issue present); `SecretWithoutReservation` (a stored or possibly stored secret with no reservation); `OpenedWithoutHeldConversation` (an `Opened` record whose conversation is not `Held`); `OpenedWithoutCommittedPointer` (an `Opened` record whose pointer is not `Committed`).

**R4-9. When the bridge may say the enrollment has ended** (a duty for step 3; from the Schema Lead after PR 380, no change to the reducer). The bridge delivers `EnrollmentEnded`, as a link result or as `NotTaken(EnrollmentEnded)`, only on a typed terminal close of the **current** connection or a confirmed refresh that says the enrollment is ended. Central's `AuthorityLapsed` refusal of one call is exact for that call but its cause is advisory: by itself it is delivered as `NotTaken(LinkNotReady)` (refused before anything was applied), with earlier exposure kept and nothing sent again by itself. A close for an expired lease is not an ending: the link retries on a newer lease under the same enrollment. A close from an older socket is never evidence about the current one.

**R4-8c. One source for stored facts.** A snapshot is a phase tag plus the facts; no fact is stored twice. `Reserved`, `LaunchIntended` and the rest read the central id, the time limit and the issue through checked getters on the facts. A loaded `Reserved` whose facts have no reservation is `ReservedWithoutReservation`; one whose secret fact is not `PossiblyStored(issue)` is `ReservedWithoutSecretIntent` (two more `CorruptStartRecord` variants). `DiscardPendingSecret` is emitted on the defensive `Answered(Reserved)` for a `Session` asker; a `Contradicted` result emits none, because the bridge never staged that secret.

**R4-4b. The opening's checks are made at the write, not at the take.** If the hold is lost or the connection retires after `CommitOpening` was taken and before its one write, the write refuses: `NotCommitted(HoldLost)` first, else `NotCommitted(ConnectionRetired)`. Once the write has completed, `Committed` stands whatever happens next.

**R4-10. A close never touches a replacement.** If the original handle is gone when `CloseConversation` takes effect: `Closed` when the original is proved gone; `OutcomeNotKnown` when this start no longer owns the handle and what became of the original is not known; `CloseFailed` only when a close was attempted on the original and failed.

### Revision 5: four corrections from the confirmation (they override R4 where they differ)

The one confirmation at `b53e40f39` closed all eight earlier findings and found four new faults in this plan, none in the code (`tmp/2026-11-23-del-14a-code-review/confirmation.md`). All four accepted.

**R5-1. One check of "does this phase have the facts it must have".** A single function validates a phase tag against its facts and is the only gate for `from_stored`, `restored`, `OpeningCommit::new` and the prune question. `Opened` requires: a reservation; `secret: Stored(issue)` and `pointer: Committed(issue)` for the same issue; `launch: Started`; a harness session id; `conversation: Held`; `bind_exposure: Witnessed`; an active proof (R5-3); end leg `NotDue(NothingToEnd)`; no settlement. `Settled` requires an exact settlement, and an end leg that carries a settlement must carry the same one. New `CorruptStartRecord` variants: `OpenedWithoutStoredSecret`, `OpenedWithoutLaunch`, `OpenedWithoutWitnessedBind`, `OpenedWithSettlement`, `SettledWithoutSettlement`, `EndSettlementDisagrees`. The prune question is asked of the stored form: `StoredSnapshot::must_be_retained(scope)` is true whenever the record fails this check, so a corrupt record is never pruned as ordinary and never drives an answer.

**R5-2. Destroying the pending secret is not a notification.** Every transition returns, beside its directive and notifications, a mandatory `pending_secret: Option<DestroyPendingSecret(issue)>`. The service applies it synchronously, before it delivers any notification or takes any directive; it cannot be dropped. It is set on every transition after which the start will never issue `PutSecret` for an issue it received `Reserved` for. `DiscardPendingSecret` as a notification is removed. Two duties on the bridge stay: the secret is moved out of the slot when `PutSecret` is taken, and the slot belongs to one start instance, so dropping the machine destroys it. Proof: a failed reservation save with every notification dropped, the process and the stopped start still alive, and the slot empty.

**R5-3. A lost hold after central is known to hold this start active.** New fact `active_proof: Option<CheckedActive { address }>`, set when a bind is `Answered(Active)` and never cleared. `BindSent` + `NotTaken(HoldLost)`: the end is `Due` when `bind_exposure` is `None` **or** `active_proof` is present and no settlement is held; otherwise `NotDue(BindMayHaveReached)`. So: `Active`, connection retired before the opening's write, saved `BindUnknown`, a fresh ask, hold lost before the new bind is taken, ends this start's active session at central by its id; a bind that only may have reached central still sends no end.

**R5-4. Refused by central before anything was applied is not "never sent".** The link result gains `RefusedBeforeApply(AuthorityLapsed)`: the call was transmitted, central refused it before applying anything, and the enrollment's ending is not confirmed. R4-9 is corrected: an advisory `AuthorityLapsed` is delivered as this result, not as `NotTaken(LinkNotReady)`. Create → `CreateUnknown`, exposure unchanged, tell waiting `RefusedByCentralNow { facts }` (a new `StartAnswer`); bind → `BindUnknown`, the same; a fresh ask may send again. End → end leg `NotApplied(AuthorityLapsed)`, the wind-down continues, the end is not sent again. It never ends the enrollment and never sends by itself. Proof: the real refusal driven with earlier exposure present and absent, beside an expired lease, an old socket's close and a confirmed enrollment ending.

**R5-1a. The check, completed.** For `Opened`, three more named errors: `OpenedWithoutActiveProof`, `OpenedActiveProofAddressMismatch`, `OpenedWithEndLeg`. For the phases that restore as `Interrupted`, one error `PhaseFactMissing { phase: SnapshotKind, fact: FactName }` (`FactName` a closed enum) with these required facts: `LaunchIntended`: reservation, `secret: Stored(issue)`, `pointer: Committed(issue)`, `launch: Intended`. `Held`, `BindIntended`, `BindUnknown`: those, with `launch: Started`, a harness session id and `conversation: Held`. `CleaningUp`: its reason. `CreateIntended` and `CreateUnknown`: nothing beyond the envelope and attempt. `EndSettlementDisagrees` applies in any phase where both a held settlement and an end leg's settlement are present.

**R5-2a. Shape.** Keep `StateMachine::transition`. Its effect type is one aggregate per accepted transition, `StartOutput { directive: Option<Directive>, notifications: Vec<Notification>, pending_secret: Option<DestroyPendingSecret> }`, returned as a single-element effect list (also when all three are empty). A refused transition leaves the state unchanged and destroys nothing.

**R5-4a.** `EndLeg::NotApplied(EndNotApplied::{ProvenNotWritten, AuthorityLapsed})`. `StartAnswer::RefusedByCentralNow { reason: CentralRefusalNow::AuthorityLapsed, facts }`.

## Rulings in this plan (mine; the owner can overrule)

1. A "reserved" start that cannot be launched sends no end in this step; the reservation may remain until its time limit.
2. After central proves it wrote nothing for a call, nothing more is sent to central for that start in this step.
3. No end is sent without a saved intent to end.
4. A `Session` asker getting `NoSecret` is the ordinary failure; the other refusals of a session's own request are contradictions here.
5. A create answered `Conflict` or `Active` is never ended and never adopted: the Mac does not end a session it cannot prove it started. Cost: it stays active at central until its real owner or the enrollment ends it.
6. After a bind answered `WrongSecret` or `AlreadyBoundToDifferentId`, no end is sent: an end by central id needs no secret, so it could end someone else's session.
7. A reply that contradicts the request stops the start as not known. It is not retried: asking again cannot make contradictory evidence safe.
8. A record write that is not confirmed ends the instance's authority (rule S), whatever kind of failure it was.

## Departures from the governing page (the page is corrected to match)

- **Asking again is the only retry.** When a create or bind ends without an answer, everyone waiting is told and released; a fresh `Ask` sends again.
- **Rulings 6 and 7** replace the page's "given up" after `WrongSecret` and `AlreadyBoundToDifferentId`, and its retry after a lost bind answer where the answer was contradictory.
- **A settlement can only arrive as the answer to this start's own outstanding call.** The page's proof (V14) also names "a settlement that arrives on an older attempt". With one call outstanding and one result per call, an older attempt's frame is never delivered; that V14 case is replaced by "the answer to the current call is a settlement" and "a stale positive answer is delivered as lost".
- **The read of an opened association is not declared in this crate.** It is declared with its first consumer (step 5), in a home below both the controller and the approval service.

## Declared interfaces

Synchronous; closed error enums; no strings.

```rust
pub trait StartRecord {
    fn load(&self, scope: &StartScope) -> Result<Option<(StartRevision, StartSnapshot)>, StartRecordError>;
    /// Writes `snapshot` only if the stored revision is `expected` (`None`: no record yet).
    fn save(&self, scope: &StartScope, expected: Option<StartRevision>, snapshot: &StartSnapshot)
        -> Result<StartRevision, StartSaveRefusal>;   // NotCommitted | RevisionMismatch | OutcomeNotKnown
    /// One decision: the opened association, the start's result and the session's visibility.
    /// Refuses an ended enrollment and a moved revision inside the same write.
    fn commit_opening(&self, scope: &StartScope, expected: StartRevision, opening: &OpeningCommit)
        -> OpeningOutcome;                            // Committed(StartRevision) | NotCommitted(why) | Uncertain
}

pub trait SessionSecretStore {
    /// Immutable per issue: the same value again is Ok; a different value is `IssueAlreadyHeld`.
    fn put(&self, issue: &SecretIssue, secret: SessionSecret) -> Result<(), SecretPutRefusal>;  // IssueAlreadyHeld | NotStored | OutcomeNotKnown
    fn read(&self, issue: &SecretIssue) -> Result<SessionSecret, SecretReadError>;              // NotFound | Locked | Unavailable
}
```

`StartSnapshot` is a closed enum with one variant per row of the restart table, each holding the envelope and the facts. For D39: option A writes the snapshot into its one row, and `commit_opening` updates that row and the session record in one transaction; B and C write it to the operation record or the journal, and `commit_opening` moves the tie to the session's row in the same transaction. The crate's tests hold one in-memory implementation of each trait, only to show the signatures carry every transition.

## Proof

All in the crate's own tests; no real time; no reading of source text. They prove the machine and its declarations only.

1. **Independent model with an executor.** A table-driven model written from this plan in the test tree, sharing no code with the machine; and a test executor that separately tracks, per directive, *issued*, *taken* and *completed*, plus a "durable" snapshot kept apart from the machine's memory and a fence flag it applies at take. Hegel generates every result kind for every directive, asks from equal, different and unprovable candidates in every state, the fence falling before and after each take, and results with a wrong id. Machine and model agree on state, facts, directive and notifications at every step.
2. **Invariants on every generated history, counted on what was taken:** at most one `Launch` taken, one opening committed, one `SendEnd` taken, one `CloseConversation` taken per start; `Launch` taken only when the durable snapshot is `LaunchIntended`; `SendBind` only when it is `BindIntended`; `SendEnd` only when it is `CleaningUp` with end `Due`; nothing but `CloseConversation` and `Save` taken after the fence; after any save result other than `Saved`, nothing but at most one `CloseConversation` is ever issued; no `Tell(Started)` before `Committed`; a fact, once set, is in every later state and in the outcome; an exact settlement held is in the final state; a terminal state issues nothing; no stored outcome told to a differing envelope.
3. **Each wrong build shown failing** (break it, record the failing test and output in the hand-back, restore): opens on a result with an earlier bind's id; sends an end after a clean-up save that was not `Saved`; sends an end after `Conflict`, `Active`, `WrongSecret`, `AlreadyBoundToDifferentId` or `Contradicted`; launches after an uncertain secret put; treats `OutcomeNotKnown` on a save as not recorded; saves again after `RevisionMismatch`; retries a bind after a wrong address; drops an end leg's settlement when the close result arrives; issues a second close; loses `create_exposure` when a later attempt is `ProvenNotWritten`; calls a possibly committed pointer unpointed; tells a stored result to a differing machine or asker; restores a non-terminal snapshot as anything but `Interrupted`; restores `Settled` as `Interrupted`; lets `must_be_retained` be false for `Settled` with an unknown close.
4. **Reachability and refusals, separately.** `transitions()` lists every edge and a finite set of witnesses reaches each one. `Ask` rows 1 to 4, in that precedence, are asserted to produce exactly one `Tell` and no change. Transition errors (`NotExpectedHere`, `NotTheOutstandingDirective`) are asserted to produce no output at all.
5. **Central's answers, independently.** A fixture taken from central's reducer and reply context, not from this plan: a create at the same or a lower attempt is `Superseded`; at a higher one, the same id and time limit with a new secret; a create for an active start is `Active` with no secret; a bind checks settlement, then the secret, then the address, and the same bind again is `Active` again; an end by central id is `Abandoned(GivenUp)` when reserved and `Ended(GivenUp)` when active, else `AlreadySettled`. The machine is driven through those sequences, and each half of a wrong address (machine, session id) is driven separately.
6. **Dependencies of this crate only.** Listed in `workspace-architecture-check` with its own allowed normal and dev edges (the protocol crate's existing workspace dependencies are allowed transitively and are named in the policy, not copied from the approval holder's list); shown failing for `tokio` as a normal dependency and for a link, store or harness crate as any dependency. The wider rule stays with step 6.

## Gates before hand-back

With `CC` and `CXX` set to the llvm@22 clang: `cargo nextest run --locked -p switchboard-session-start`; `cargo clippy --locked --workspace --all-targets -- -D warnings`; `cargo fmt --all -- --check`; `cargo deny check bans`; `CARGO_TERM_COLOR=always cargo nextest run --locked -p workspace-architecture-check --run-ignored all`. Report each with its counts and exit code. No file over 1,000 lines. No new database, table, column, flag or setting.
