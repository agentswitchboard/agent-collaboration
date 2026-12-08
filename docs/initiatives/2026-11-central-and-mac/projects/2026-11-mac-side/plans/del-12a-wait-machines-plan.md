> **Tables SUPERSEDED 22 November 2026.** The protocol was modelled once and its tables are final; see `del-12a-machines-from-the-model-plan.md`. Nothing is built from the tables below.

# DEL-12, first build: the Router's run id, and the two state machines of the Mac's half of approvals

Written 22 November 2026 by the Mac Lead. It builds the part of DEL-12 (rule R44 on `../index.html#DEL-12`)
whose rules are already settled in central's approvals design and need nothing else: the per-request
wait machine and the per-run link machine, as pure, declared, model-tested state machines, and the one
shared id both sides agreed on. The wiring into the harness adapters, the link driver, the parked-call
ledger and the watch come later, on the DEL-12 design page. Where this plan and the rules disagree, stop
and tell the Mac Lead.

## Base and inputs

- Start from current `origin/main` (at writing, `5bca952a8`).
- Read first, whole: `AGENTS.md` at the repository root, including "Where This Repository Is Going"
  (nothing old is kept, read or proven; no stand-in for a decided system; build by complete components).
- The rules this implements are in the approvals design page
  `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-approvals/index.html`:
  R7 (the ending is owed to the holder until the holder says what happened), R8 (a Router registers its
  run; an older run can never act again), R12 (a wait that stops while the link is down is reconciled in
  order), R17 (the Mac binds a request to the exact thing that can use the answer). Read those four and
  `#types`. The Central Lead's link ruling is section 2 of
  `/Users/shravansunder/code/projects/codex-router.collab-improvements/tmp/2026-11-19-unravel/ruling-machine-login-two-holds.md`.
- The machine library is `crates/state-machine-core`. Read how an existing machine declares its states,
  events and transition table and how its reducer is checked against the table (for example the watch
  call machine in `crates/collaboration-service/src/collaboration_application/observation_call_machine.rs`
  and a machine in `crates/provider-session-machines`). Follow that pattern exactly.
- Repository rules: every cargo command through `scripts/cargo_debug_signing_runner.sh`; no Python; no
  git stash; commits `--no-gpg-sign`, never `--no-verify`, no amend; files under 1,000 lines; no
  wall-clock waits; no source-scan tests; never touch the production Router; nothing read under home
  `.codex*` or `.codex-router*`. `CARGO_TARGET_DIR="$PWD/target"`, at most 4 jobs and 4 test threads.

## What is built

1. **`RouterRunId` in `workspace-ids`.** One checked id: a canonical UUIDv7, the value a Router mints
   when it starts and states on the link after each Welcome. Declared with the crate's existing macro,
   beside the ids already there, changing nothing that exists. The Central Lead agreed it is declared
   once, here, by this change; central's approvals types will import it.
2. **A new crate, `switchboard-approval-holder`**, holding two pure state machines and nothing else. Its
   only workspace dependencies are `state-machine-core` and `workspace-ids`. No async runtime, no I/O, no
   clock, no SQL, no harness, no link code. A transition is a function of the current state and one
   event, returning the next state and a list of effects for a driver to carry out later.

## Machine 1: one waiting request

One instance per waiting request. It owns the single step where "the waiting thing ended" and "an answer
is handed over" cannot cross: whichever event the machine takes first wins, and the other is answered
from the state it finds.

**States.**

- `Waiting { raise, told_unreachable }`, where `raise` is `NotSent`, `MayHaveArrived` or `Acknowledged`,
  and `told_unreachable` records that the agent has already been told central cannot be reached.
- `StopOwed { cause }`: the waiting thing ended locally after the raise may have reached central; a stop
  is owed to central until it acknowledges. Only the stop is sent: central accepts a stop for an id it
  has never seen and stores it as cancelled with no destinations (R12, as corrected on 22 November), so
  the raise is never sent again.
- `HandoverClaimed { ending }`: central's ending was taken; the reply is being handed to the waiting
  thing. No stop can win any more.
- `ReportOwed { report }`: the handover is finished, or was impossible; the same report is owed to
  central until it acknowledges.
- `Ended { how }`: final. `how` is `NeverRaised`, `Stopped(standing)`, `Reported(report)` or
  `AuthorityEnded`. `standing` is what central says stands for that request when it acknowledges the stop:
  `Cancelled(reason)`, `TimedOut` or `DecidedEarlier`, where `reason` is an opaque type parameter (central
  may have cancelled it for a reason of its own, such as the session ending, before the stop arrived). Central records the delivery as gone before
  handover itself, so nothing more is owed after the acknowledgement.

**What is carried.** `cause` is `TurnStopped`, `SessionClosed`, `ProviderConnectionLost` or `CallWithdrawn`
(the names central's stop request uses; the first three are for an agent's request, the last for a
parked call only). `ending` is `Decided`,
`Cancelled` or `TimedOut` with an opaque payload type parameter for the answer, so this crate names no
wire type. `report` is `GoneBeforeHandover`, `ReplyWrittenEffectNotConfirmed`, `DeliveryUnknown` or
`Applied`.

**Events.** `RaiseSent`, `RaiseAcknowledged`, `EndingOffered(ending)`, `LocalStop(cause)`,
`HandoverFinished(result)` where `result` is `ReplyWritten`, `Unknown` or `AppliedWithEvidence`,
`ReportAcknowledged`, `StopAcknowledged(standing)`, `CentralUnreachable`, `CentralReachable`, `AuthorityEnded`.

**Effects.** `SendRaise`, `SendStop(cause)`, `HandOver(ending)`, `SendReport(report)`,
`TellAgentCentralUnreachable`, `ReleaseBinding`.

**Transitions** (anything not listed is refused by the table and leaves the state unchanged):

| From | Event | To | Effects |
| --- | --- | --- | --- |
| `Waiting{NotSent}` | `RaiseSent` | `Waiting{MayHaveArrived}` | none |
| `Waiting{MayHaveArrived}` | `RaiseAcknowledged` | `Waiting{Acknowledged}` | none |
| `Waiting{NotSent}` | `LocalStop(c)` | `Ended{NeverRaised}` | `ReleaseBinding` |
| `Waiting{MayHaveArrived or Acknowledged}` | `LocalStop(c)` | `StopOwed{c}` | `SendStop(c)`, `ReleaseBinding` |
| `Waiting{MayHaveArrived or Acknowledged}` | `EndingOffered(e)` | `HandoverClaimed{e}` | `HandOver(e)` |
| `Waiting{any, told_unreachable: false}` | `CentralUnreachable` | same with `told_unreachable: true` | `TellAgentCentralUnreachable` |
| `Waiting{any, told_unreachable: true}` | `CentralUnreachable` | same | none |
| `Waiting{any}` | `CentralReachable` | same | `SendRaise` if `NotSent` or `MayHaveArrived` |
| `StopOwed{c}` | `RaiseAcknowledged` | same | none (a late acknowledgement changes nothing) |
| `StopOwed{c}` | `StopAcknowledged(standing)` | `Ended{Stopped(standing)}` | none |
| `StopOwed{c}` | `EndingOffered(e)` | same | none (only the stop is sent; no report, no handover; central records the delivery as gone before handover when it applies the stop) |
| `StopOwed{c}` | `CentralReachable` | same | `SendStop(c)` |
| `HandoverClaimed{e}` | `LocalStop(c)` | same | none (the claim already won) |
| `HandoverClaimed{e}` | `EndingOffered(e)` again | same | none (never a second handover) |
| `HandoverClaimed{e}` | `HandoverFinished(ReplyWritten)` | `ReportOwed{ReplyWrittenEffectNotConfirmed}` | `SendReport(..)`, `ReleaseBinding` |
| `HandoverClaimed{e}` | `HandoverFinished(Unknown)` | `ReportOwed{DeliveryUnknown}` | `SendReport(..)`, `ReleaseBinding` |
| `HandoverClaimed{e}` | `HandoverFinished(AppliedWithEvidence)` | `ReportOwed{Applied}` | `SendReport(..)`, `ReleaseBinding` |
| `ReportOwed{r}` | `EndingOffered(e)` again | same | `SendReport(r)` (the same report, no handover) |
| `ReportOwed{r}` | `CentralReachable` | same | `SendReport(r)` |
| `ReportOwed{r}` | `ReportAcknowledged` | `Ended{Reported(r)}` | none |
| any state but `Ended` | `AuthorityEnded` | `Ended{AuthorityEnded}` | `ReleaseBinding` if still held |

The order contract for the driver: effects of one transition are sent on the link in the order listed.
A stopped wait sends only its stop, never its raise again: raising again only to stop would make the
request appear Waiting and open a window in which someone answers a request that is already over.

A stop stays owed until central acknowledges it or the Router's authority ends: it is sent again on
every reconnect, and no other frame is ever sent for a stopped wait.

Notes that are part of the contract: an `EndingOffered` while `Waiting{NotSent}` is refused (central
cannot know a request that was never sent); a `Waiting{NotSent}` request that stops is never raised; a
stopped wait never hands over; `HandOver` is emitted at most once in the life of an instance;
`ReleaseBinding` is emitted at most once.

## Machine 2: one Router run on the link

One instance per connection lifetime of a run. It gates approval frames.

**States.** `Disconnected`, `AwaitingWelcome`, `RegisteringRun`, `Registered`, `EnrollAgain` (final),
`Superseded` (final).

**Events.** `Connected`, `WelcomeReceived`, `RunRegistrationAcknowledged`, `TransportLost`,
`CentralUnavailable`, `EnrollmentEnded` (a terminal close, code 4101 Revoked or 4103 Inactive, or the typed
not-active answer to a renewal; no Welcome on connect; a stored ending always wins and the close code is
the authority if the refusal is lost), a lapsed link deadline on a machine that is still enrolled
(close code 4102) is `TransportLost`: reconnect and carry on, `RunRetired` (central refuses a registration or a frame because a newer run of this machine
and enrollment has registered; R8).

**Effects.** `SendRunRegistration`, `AllowApprovalFrames`, `HoldApprovalFrames`, `ReconnectLater`,
`ReportEnrollAgain`, `ReportSuperseded`, `EndEveryWait` (which the driver delivers to every request machine as
`AuthorityEnded`), `TellWaitsUnreachable`, `TellWaitsReachable`.

**Transitions.** `Disconnected` + `Connected` -> `AwaitingWelcome`. `AwaitingWelcome` + `WelcomeReceived`
-> `RegisteringRun` with `SendRunRegistration`. `RegisteringRun` + `RunRegistrationAcknowledged` ->
`Registered` with `AllowApprovalFrames` and `TellWaitsReachable`. From `AwaitingWelcome`,
`RegisteringRun` or `Registered`, `TransportLost` or `CentralUnavailable` -> `Disconnected` with
`HoldApprovalFrames`, `TellWaitsUnreachable` and `ReconnectLater`. From any state but the two final ones,
`EnrollmentEnded` -> `EnrollAgain` with `ReportEnrollAgain` and `EndEveryWait`; nothing leaves
`EnrollAgain`, and it never emits `ReconnectLater`. From any state but the two final ones, `RunRetired` ->
`Superseded` with `ReportSuperseded` and `EndEveryWait`; nothing leaves `Superseded`, it never
reconnects and never registers that run id again. An approval frame is never allowed before
`Registered`.

## Rules for every test

- A wrong build must **fail at an assertion under the ordinary runner, in seconds**. A hang or a compile
  error is not a red. These machines are pure, so nothing can hang.
- Each machine's reducer is checked against its declared table by the library's check, as existing
  machines do.
- Generated tests use Hegel with a small **independent** model (not a second call through the reducer):
  for machine 1, the model tracks only "has a handover been emitted", "has the binding been released",
  "did the wait stop before any ending was taken" and what is owed. Properties over arbitrary event
  orders, including repeats and events after the end: at most one `HandOver`; no `HandOver` after any
  `LocalStop` that was taken while `Waiting`; no `HandOver` from `Waiting{NotSent}`; at most one
  `ReleaseBinding`; a repeated `EndingOffered` never produces a second `HandOver` and, once a report
  exists, always produces that same report; `Ended` absorbs every event with no effect;
  `TellAgentCentralUnreachable` at most once; after `AuthorityEnded` nothing is ever sent; no `SendRaise` is ever
  emitted after a `LocalStop` was taken; in `StopOwed` an offered ending produces no effect, in either
  order with the stop acknowledgement, and a lost acknowledgement followed by a reconnect sends the same
  stop again; a stop acknowledged with `Cancelled(reason)` for a reason other than this stop ends the
  instance the same way, with one binding release, no handover and no report. For machine 2:
  `AllowApprovalFrames` only on entering `Registered`; `EnrollAgain` and `Superseded` are absorbing and never reconnect;
  every loss while connected holds frames.
- Each property also has one fixed, named example, so a required red cannot be missed by generation.
- Show each property failing on its wrong build with the assertion text, then passing, and record both.

## Slices. Each is one commit that builds with the real lockfile and passes its own checks

1. **`RouterRunId` and `ApprovalRequestId`.** Both are canonical UUIDv7 ids declared with the crate's
   existing macro; the Central Lead asked for both in this one change so two branches do not edit the
   same lines. This slice is its own commit and becomes its own small pull request: stop after it and
   message the Mac Lead before going on. Added to `workspace-ids` with its tests (canonical form accepted; a non-v7 UUID, an
   upper-case form and a wrong length refused). Central's crates build unchanged, including the wasm and
   schema-export builds CI runs for that crate; run them. Wrong build: accept a v4 UUID.
2. **The crate and machine 1.** Manifest, workspace entry, lockfile, the declared table, the reducer, the
   table check, the fixed examples and the generated properties. Wrong builds, one per property above
   (for example: let `LocalStop` after `HandoverClaimed` emit a stop; let a repeated `EndingOffered` in
   `ReportOwed` emit `HandOver`; let `Waiting{NotSent}` accept an ending).
3. **Machine 2.** The same, for the run machine. Wrong builds: allow frames in `RegisteringRun`; let
   `EnrollAgain` reconnect on `TransportLost`.
4. **Build rules.** The new crate in the closed dependency comparison and the declared-dependency
   scanner with exactly `state-machine-core` and `workspace-ids`, for normal, build and dev
   declarations, including optional ones off by default; a made-up graph adding an async runtime and one
   adding the ACP client are each refused with the edge named.

## The gate, on the final head

A real `--locked` workspace build; the Rust workspace tests (4 threads; a wide failure under load is
rerun narrowly and named); `cargo fmt --all -- --check`; the architecture check; the module-cycle ratchet
run normally, no bless; `cargo clippy --workspace --all-targets -- -D warnings` on macOS **and in a Linux
x86-64 container**; every other step of the Static validation job in `.github/workflows/ci.yml`. No live
journey is owed: nothing the Router serves changes.

## Stop and message the Mac Lead if

- a rule in R7, R8, R12 or R17 cannot be expressed by the tables above, or two of them conflict;
- the machine library's pattern cannot express a state with data without a change to the library;
- adding `RouterRunId` changes anything existing in `workspace-ids` or breaks one of central's builds;
- a dependency other than the two named is needed.

## Handback

Kept current in `tmp/2026-11-22-del-12a-build/handback.md` in the worktree: per slice, what was added,
the commit, commands with counts and exit codes, each wrong-build run with its assertion text, and what
stays unverified. Commit locally; do not push. Message the Mac Lead after slice 2 and at the end.

## Rulings after the code review of 22 November (these override the tables above where they differ)

The one full code review (`tmp/2026-11-22-approval-machines-review/review.md` in the Mac Lead's worktree)
found faults in the tables themselves. The Central Lead ruled what each of central's replies means
(`/Users/shravansunder/code/projects/codex-router.collab-improvements/tmp/2026-11-19-unravel/ruling-approval-replies-for-the-mac.md`).

**Machine 1, one waiting request**

1. **Endings keep their full content.** An ending is `Decided(D)`, `Cancelled(R)` or `TimedOut`, with `D`
   and `R` opaque, complete and comparable for equality. `HandoverClaimed` and `ReportOwed` hold the
   ending that was taken. An offered ending equal to the one held is a replay (no second `HandOver`; in
   `ReportOwed` the same report is sent again). An offered ending that differs is refused: state
   unchanged, no `HandOver`, no `SendReport`, one effect `SurfaceDefect(ConflictingEnding)`. `StopOwed`
   ignores every offered ending.
2. **A handover known never to have been written.** `HandoverFinished(KnownNotWritten)`:
   `HandoverClaimed` -> `ReportOwed{GoneBeforeHandover}` with `SendReport` and `ReleaseBinding`.
3. **The first raise.** There is no `RaiseSent` event. The transition that emits `SendRaise` advances the
   raise in the same step: `Waiting{NotSent}` + `CentralReachable` -> `Waiting{MayHaveArrived}` with
   `SendRaise`. `Waiting{MayHaveArrived}` + `CentralReachable` and `Waiting{Acknowledged}` +
   `CentralReachable` both send the raise again and keep their state (after an outage the same run
   replays the raise of every wait it still holds; central answers with the first receipt again, or one
   of the refusals below). A stop before any `SendRaise` was emitted ends `NeverRaised` with no stop; a
   stop after it owes only the stop.
4. **A raise central refuses.** Event `RaiseRefused(kind)`, `kind` one of `ContentsDiffer`,
   `AlreadyStopped`, `AlreadyEnded`: from `Waiting{MayHaveArrived or Acknowledged}` ->
   `Ended{CouldNotBeRaised(kind)}` with effects `HandOverRefusal(kind)` (one negative reply to the waiting
   thing) and `ReleaseBinding`; NO stop and NO report. `ContentsDiffer` and `AlreadyStopped` also emit
   `SurfaceDefect`; `AlreadyEnded` does not (after a long outage it is expected). `HandOverRefusal` and
   `HandOver` are each emitted at most once and never both.
5. **A raise central defers.** Event `RaiseDeferred` (central's `TooManyOutstanding`: nothing was written
   and its hour has not started): `Waiting{MayHaveArrived}` -> `Waiting{NotSent}`, no effect. The driver
   feeds `CentralReachable` again after any report or stop of that run is acknowledged and after a
   reconnect.
6. **A report central does not record.** Event `ReportClosedWithoutReceipt(kind)`, `kind` one of
   `NoHandoverOwed`, `ReportDiffers`, `NotVisible`: `ReportOwed{r}` -> `Ended{Reported(r)}` keeping the
   report the Mac recorded; `ReportDiffers` and `NotVisible` also emit `SurfaceDefect`.
7. **A stop central cannot see.** Event `StopNotVisible`: `StopOwed{c}` -> `Ended{StopClosedNotVisible}`
   with `SurfaceDefect` (the id belongs to another holder).

**Machine 2, one Router run on the link**

8. **One instance for the life of the run**, across reconnects. `Connected(n)`, `WelcomeReceived(n)` and
   `RunRegistrationAcknowledged(n)` carry an opaque connection number; `Connected(n)` makes `n` current;
   a welcome or registration acknowledgement whose number is not current is refused with no effect.
9. **The gate closes first.** `EnrollmentEnded` and `RunRetired` emit `HoldApprovalFrames`, then their
   report, then `EndEveryWait`.
10. **A run central does not know yet.** Event `RunNotRegistered`: `Registered` -> `RegisteringRun` with
    `HoldApprovalFrames` and `SendRunRegistration`; nothing is lost and no wait ends.

**The proof.** The model tracks which ending and which report are held as facts derived from the inputs,
compares exact states including payloads and reasons, and generates correlated equal and conflicting
offers. Refusals have exact effect assertions. Every wrong build is re-run at the corrected head.
