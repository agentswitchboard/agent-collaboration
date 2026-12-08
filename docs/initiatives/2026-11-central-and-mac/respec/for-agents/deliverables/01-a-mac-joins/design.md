# Delivery 1 · A Mac joins: design

Written by the Lead, 23 November 2026, 22:33 EST. Governed by `../../plan.md`. Read from pull request 412's head `253abc5ad` (which has main `e95c23b32`).

## What the owner watches

With the debug Router **running and not enrolled**: the status command says "not enrolled". He runs the enroll command and approves the Mac in the browser. Without restarting anything, status goes to "enrolled, connecting" and then "enrolled, connected". He restarts the Router: it comes back to "enrolled, connected". **Ending an enrollment is NOT in the watched run:** no person-facing way exists today (the Router's command line has only `enrollment status`; sign-in has a cookie-only route `POST /api/auth/organization-admin/revoke-machine-enrollment`, needing `machine:revoke` and a second factor from the last 15 minutes, with no page control and never run on staging). The ended-enrollment path is proven by the journey against the test central. A revoke control is a person call for deliveries 5 and 6; no command is built for the demonstration.

## As it is

There are two owners of start and stop.

| | `switchboard-message-system` (on main since 401) | `switchboard-message-unit` (pull request 412) |
| --- | --- | --- |
| What it is | a pure state machine on `state-machine-core`: `Supervisor`, `machine.rs`, `teardown.rs`, `transition_table.rs` (40 rows), 1,115 lines, 1,742 lines of tests | the real parts and a hand-written start and stop: `message_unit.rs` (build), `message_runtime.rs` (read enrollment once, start or refuse), `unit_shutdown.rs` (stop in order) |
| States | Observing, Opening, Running, Quiescing, Faulted, ClosedWithOutstanding, Closed | an enum `Running | Refusing` |
| Who runs it | **nothing** | the Router, once per collaboration runtime |
| What it cannot do | touch anything real | notice an enrollment made or ended while the Router runs; restart a part that exits |

The machine already says everything the hand-written code decides, and more:

| The machine's effect | Meaning |
| --- | --- |
| `ScheduleMetadataRead { read, after }` | read the enrollment row after this long (it polls every 15 seconds; 5 seconds after a restart) |
| `StartUnit { generation, pair, retired_enrollments }` | build the parts for this enrollment |
| `StopAndJoin { target, budget }` | stop one part (driver, outbox-and-inbox logic, settings, lease, enrollment store) and join it within a budget |
| `PublishFront(Front)` | what a tool call gets: forwarding, or refusing with a reason |
| `ReportFault(Fault)` | say what went wrong |
| `ReleaseInputs` | stop listening |

| The machine's event | Who can produce it |
| --- | --- |
| `MetadataObserved { read, metadata }` | a read of the enrollment row |
| `BuildFinished` / `BuildFailed` | the build of the parts |
| `PieceExited { piece }` / `EnrollmentStoreExited` | a part ending by itself (the exit observations added in 407, 408, 409) |
| `StopFinished(StopReport)` | a stop and join completing or timing out |
| `Close` | the Router shutting down |

A third attempt exists and is NOT used: branch `feat/message-executor` (paused at `5dcf6830f`). Its own builder's handover says it is too heavy: it wrapped the machine in a second hand-written lifecycle (`Work`, `LaunchSlot`, `PreparationSlot`, `Lifecycle`) and a diagnostics renderer task.

## The design

**One owner of start and stop: the `Supervisor` state machine. One crate: `switchboard-message-system`.**

By the owner's rule of 21 November, a state machine lives in the crate that drives it. So the real parts move to the machine, not the other way:

1. `switchboard-message-system` gains an **interpreter**: one task that feeds the machine events and carries out its effects with the real parts.
2. The build of the real parts (`message_unit.rs`) moves into `switchboard-message-system`.
3. `message_runtime.rs` and `unit_shutdown.rs` are **deleted**: the machine decides when to start, what to stop and in which order. The crate `switchboard-message-unit` is deleted.
4. Branch `feat/message-executor` is not merged. Nothing is copied from it except, if useful, an adapter that turns one real part's stop into a `StopReport`.

### Types first

The whole surface the Router sees:

```rust
/// The message system of one Router: its enrollment store, link, outbox and inbox.
/// Starting never fails; "not enrolled" is a state a caller can read.
pub struct MessageSystem { /* the interpreter task, the front, the status */ }

impl MessageSystem {
    pub fn start(
        roots: MessageRoots,                               // state folder and secret folder
        clock: Arc<dyn RuntimeClock>,
        recipients: Arc<dyn RecipientSessionDirectory>,    // who is on this Mac
        events: MessageSystemEvents,
    ) -> Self;

    /// What a tool call uses. Forwards while Running; otherwise a typed refusal.
    pub fn front(&self) -> MessageFront;

    /// For the status command.
    pub fn status(&self) -> watch::Receiver<MessageSystemStatus>;

    /// Feeds `Close` and waits for the machine to reach Closed or ClosedWithOutstanding.
    pub async fn close(self) -> CloseReport;
}

/// Exactly what the status command prints. A closed set.
pub enum MessageSystemStatus {
    Starting,            // Observing, before the first read of the enrollment row
    NotEnrolled,
    EnrollmentEnded,
    EnrollmentUnreadable,
    Connecting,          // Opening, or Running with the link not yet welcomed
    Connected,           // Running and the link welcomed by central
    Stopping,            // Quiescing, for any reason
    Restarting,          // Observing, cooling down after a part ended
    EnrollmentMismatch,  // Faulted: a different organization than the one this Router started with
    Stopped,             // Closed or ClosedWithOutstanding
}
```

`MessageSystemStatus` is a function of the machine's state and the link's existing status value. It is not a second state machine and stores nothing.

### The interpreter, in full

```
state  = Supervisor::new(budgets)
events = one queue
loop:
    event   = next of: the queue | the one armed timer firing | a running part ending | Close requested
    effects = machine.step(&mut state, event)      // a refusal is logged with its tag and dropped
    for effect in effects:
        ScheduleMetadataRead -> arm the one timer; when it fires, read the enrollment row and queue MetadataObserved
        StartUnit            -> build the parts; queue BuildFinished or BuildFailed
        StopAndJoin          -> ask that part to stop, join it within the budget on the injected clock, queue StopFinished
        PublishFront         -> set the front
        ReportFault          -> one log line with the fault's class
        ReleaseInputs        -> close the queue
    until the state is Closed or ClosedWithOutstanding
```

### Rules for the interpreter

- **It decides nothing.** It holds handles only: the built parts, the one timer, the joins in flight. No enum of its own, no flags, no second queue, no diagnostics task. If it needs to remember something to choose what to do, that is a missing state or event in the machine: stop and bring it to the Lead.
- **Made refusable, not just said (the checker's condition, 23 November):** the interpreter is ONE exhaustive `match` over `Effect` with no wildcard arm. It holds only handles, the one timer and the event queue: no enum, bool or `Option` that records progress. The moment the builder needs to remember something between two effects, that is a missing machine state and it comes back to the Lead.
- **`MessageSystemStatus` is computed by one free function** `(machine state, link status) -> MessageSystemStatus`, exhaustive over `State` with no wildcard arm, unit-tested as a table. Nothing else writes it. It derives `Serialize` and `Deserialize` because the Router's existing status reply carries it.
- **Types first:** the builder's first commit is the public surface only (`MessageSystem`, `MessageSystemStatus`, the status function with its table test), pushed, so the status command can be built against it.
- **The status command** asks the running Router through the EXISTING private Host socket and its EXISTING `Status` request; the reply (`HostSnapshot`) gains ONE optional field carrying `MessageSystemStatus`. No new socket, request, frame or protocol version. When the Router is not running, the command says so and prints what is stored (enrolled or not), as it does today.
- One timer. Time comes from the injected clock.
- Every event it can produce is in the table above. Every effect it can receive is in the table above.
- A part's build and a part's stop are the existing functions of the parts. No change to the outbox, inbox, link, lease or enrollment store beyond what an adapter needs.
- No new table, column, stored form, flag or setting.

## Rulings on the builder's step zero (23 November, 22:42 EST)

The builder read the machine against the real parts and found five places the first version of this page did not cover. Each is ruled here so the machine stays the owner.

| # | Question | Ruling |
| --- | --- | --- |
| 1 | The machine starts in "observing, awaiting the first read"; the status set had no word for it. A drain had none either | Two values added: `Starting` and `Stopping`. Ten values in all. `Restarting` is the cool-down after a part ended |
| 2 | The machine identity or the enrollment store can fail to open before any store exists | It is `MetadataObserved(ReadFailed)`: the machine retries at its own pace and status says `EnrollmentUnreadable`. "Read the enrollment row" means "open the store if it is not open, then read". A stop of a store that never opened reports joined, which is true. It is NOT `EnrollmentStoreExited`, which would close for good |
| 3 | `Close` can arrive while the parts are being built; the machine then asks to stop a driver that may not exist yet | The build runs **inline**: the interpreter finishes `StartUnit` and queues its result before it takes the next event. No cancellation and no new event. Named limit: closing waits for a build in flight, which is local store opens and task starts, not network |
| 4 | The outbox-and-inbox logic's "first member exited" signal is private; its join can wait behind a sibling | Expose the existing signal as one public observation on the existing handle; the interpreter turns it into `PieceExited(Custody)`. The join stays separate, under `StopAndJoin`. No behaviour change in that crate |
| 5 | `EnrollmentMayHaveChanged` has rows in the machine and no producer in this design | Wire the enrollment store's existing change watch to it: one more input to the interpreter's wait. Polling stays, because the enroll command is another process and only polling sees its write |

So the events the interpreter can produce are all eight the machine declares, and it waits on: the queue, the one timer, a part ending, the enrollment store's change watch, and a close request.

## What is ripped out

| What | Why |
| --- | --- |
| `switchboard-message-unit/src/message_runtime.rs`, `unit_shutdown.rs`, and the crate | the hand-written second owner |
| branch `feat/message-executor` | the heavy third attempt |
| `HostMessageRoots::start` as an async method on a pair of paths, and the link-status value nothing reads (`codex-router-host/src/collaboration_runtime/message_startup.rs`) | the Router passes the paths to `MessageSystem::start` and reads `status()` |

**Kept, and now justified:** the stop, join and exit protocols added to the enrollment store, the outbox-and-inbox logic and the lease on 23 November. They are exactly what `StopAndJoin` and `PieceExited` need. My earlier note that they might be removed was wrong once the machine is the owner.

**Still to check in this delivery, separately and small:** whether the lease's "only one holder" part duplicates the Router's instance lock (`codex-router-host/src/host_singleton_authority.rs`).

## Proof

| Claim | How |
| --- | --- |
| The interpreter adds no decisions | the existing 1,742 lines of machine tests are untouched and pass; the interpreter has no state type |
| Enrolling while the Router runs connects without a restart | a journey in `switchboard-central-link-test` against the real test central on a manual clock: start not enrolled, front refuses `NotEnrolled`; write the enrollment; advance one poll; front forwards and status is `Connected` |
| Ending the enrollment stops the link | same journey: end it; advance; every part reports joined; front refuses `EnrollmentEnded` |
| A part that exits is restarted | make the driver exit; the machine quiesces, cools down, reopens |
| Close stops everything | `close()` returns with every part joined |
| Each new test can fail | each is shown failing on one deliberately wrong build |

Not proven by automation and left for the watched run: real sign-in, the browser approval, staging.

## Size

One change, about 25 files: the interpreter and its tests in `switchboard-message-system`; the move of `message_unit.rs`; the Router's startup and shutdown call sites; the deletion of the unit crate; the journey. If it passes about thirty files of the builder's own, it is split at "interpreter with a stand-in part" and "the real parts".
