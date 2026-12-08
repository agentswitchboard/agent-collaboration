# Piece 2C · the Router's own book-keeping · first reading of the evidence

Written by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 26 November 2026, 17:37 EST. **Not a design and not a plan.** It records what the evidence says and the shape I see in it, so the design can start from it. Evidence: `../../../evidence/2026-11-26-piece-2c/book-keeping.md` (a helper's reading at main `104d18139`; I read its sections 1 to 5 and "Interactions and locks", and none of the code behind them yet).

## What the five are today

| Item | Where | States | Transitions | Written as | Names of ACP in it |
| --- | --- | --- | --- | --- | --- |
| The offer record | `AuthorizationSlot` in `acp_transport.rs` (783 lines), keyed by `DispatchAuthorization` | Absent, Offered (holds the frame), Taken, Revoked | 10 | By hand | Only the frame, and `AcpTransport` is already generic over the frame's type |
| The close mark | `ConnectionRoute.closing` in the same transport state | Route absent, Unmarked, Marked (a close attempt's id) | 9 | By hand | None in the mark; the close frame is beside it |
| Turn membership | `CallbackRouter` (`callback_router.rs`, 325 lines) | Absent, Loading, Live idle, Provisional, Eligible, Provider started | 9 | By hand | None in the membership; tool claims and the Cursor plan cache sit beside it |
| The cancel wait | `OwnerCancelDrainExecutor.pending` (`approval_turn_cancellation.rs`, 731 lines) | No entry, Pending | 4, and two ways its worker ends | By hand | The response barrier it waits on uses ACP's request cancellation |
| The held attempts | `OpeningPolicy` over `OwnerOpenings` rows (`owner_acp_opening_row.rs`, 794 lines) | 23 | 161 | **A declared state machine already** | Its rows own ACP's opened-session payloads |

## The shape I see

1. **Three of the five are one thing.** The offer record, the close mark and turn membership live under one lock (the transport's state) and change together: a hand-over changes the offer and the membership in one step; installing a route creates the mark and the membership; retiring a route removes both. Treating them as three machines would need them to agree across calls; today nothing needs that because one guard holds all three. So the candidate is **one declared machine for a run's route**, whose state is the route's mark, its membership and its offers, with the frame as a type parameter. The existing type is already written that way in everything but name: `AcpTransport<Frame>`.
2. **The cancel wait is small and stands apart**: a map from an authorization to a pending wait, changed only through the binding's own calls, with a worker that ends one of two ways. One thing in the evidence to read in the code before designing: a second `begin_cancel` for the same authorization replaces the map's entry without checking for the first (transition W2).
3. **The held attempts need no new machine.** They need their payloads to become type parameters so the declared machine can leave ACP's crate.
4. **Not book-keeping, and staying with the harness:** the frames, the ordered writer, the request ids, the response barrier, tool claims decoded from the agent's updates, Cursor's plan cache.

## Where the machines can live, by the architecture check as it is

Read: `workspace-architecture-check/tests/integration/workspace_boundaries.rs:77-81` and `crate_layer_policy.rs:124`.

| Crate | May depend on (of ours) | So |
| --- | --- | --- |
| `switchboard-harness-shared-mechanics` | the contracts crate only | A declared machine needs `state-machine-core`; that is not allowed there today |
| `provider-session-machines` | `state-machine-core` and the contracts crate | Declared machines are what this crate is for; ACP's crate already depends on it |

The identifiers these records use (`DispatchAuthorization`, `TransportRun`, `TurnId`, `CloseAttempt`) are in the contracts crate. **So the machines go to `provider-session-machines` and no rule of the check changes.** The shared-mechanics crate keeps what it has (the reply carrier and the work observation). This reads the program design's "shared code" as "code every harness uses", not as that crate's name.

## What the design has to settle

- One machine for the route, or three that are stepped together: decided by reading every place two of them change in one step (the evidence lists them; I have not read the code).
- What the machine returns for the harness to do (enqueue this frame, drop that one, notify a removed route): its effects, as a closed set.
- How the writer's capacity enters a transition (a hand-over reserves it before it asks the caller's last question).
- The refusals each contract call returns from each state, as a table checked against reachable states.
- The model tests: what is generated, and the wrong machine each must fail.
- The order of work, so that ACP's behaviour is unchanged at each step and Codex and Claude's SDK can start as soon as the machines exist.

## Second reading, from the code · 26 November 2026, 17:43 EST

Read by me at `2b65f1139`: `acp_transport.rs` lines 36 to 262 and 483 to 620 (the state, `offer_work`, `hand_over_work`), `state-machine-core/src/state_machine.rs:70-79`, and the head of `owner_acp_opening_policy.rs:163`. Three things in the first reading change.

1. **The transport's own comment already says what the first reading guessed:** "The same short lock protects route, slot, callback membership and enqueue. It never spans I/O" (`acp_transport.rs:214`). The state is `TransportState<Frame> { routes, slot, callbacks }`. Confirmed.
2. **What "a declared state machine" means in this repository.** The trait is `transition(state: &State, event) -> Result<(State, effects), refusal>` with a declared table `transitions()` of (from, event, to), over **tags**: states and events carry no payload. `OpeningPolicy` is that for the held attempts: its state is `OpeningPhase`, its effect type is empty, and the rows that own ACP's sessions live outside it. **So the held attempts' machine needs no type parameters; it is already free of payload.** What stays to check is whether its file names anything of ACP.
3. **So the question is not "one machine or three".** By the house form, each of the four hand-written records becomes a small declared policy over tags (offer: absent, offered, taken, revoked; close mark: no route, unmarked, marked; membership: absent, loading, live idle, provisional, eligible, provider started; cancel wait: none, pending), and one keyed record applies them together under one lock, holding the frames. The record is today's `TransportState<Frame>`.

**The hand-over has a step inside it that a pure transition cannot make** (`hand_over_work`, `:554-617`): after the offer and the route are checked it reserves room in the writer, then asks the caller's last question once, then takes the slot, makes a provisional turn eligible and sends, all under the one guard. A full writer leaves the offer as it was. The record therefore needs the hand-over as two calls under one guard (check; then commit with "room was reserved" and the caller's answer), or the room and the answer passed in as values. To be designed.

**Where the code may live is the open boundary question, and it is yours.** The policies are tables over tags: they fit `provider-session-machines` with no rule changed. The keyed record and its lock-and-queue shell are what "a harness writes only its wire calls" needs to be shared. Their natural home by name is `switchboard-harness-shared-mechanics`, which today may depend only on the contracts crate, so it can name neither `state-machine-core` nor the machines crate. Either that row of the architecture check gains a dependency, or the record lives somewhere else. I will bring this as one decision with the options drawn, once the record's types are sketched; I am not asking now.

## Third reading, the whole transport · 27 November 2026, 10:09 EST

Read by me at `origin/main` `874324e015fe7d3de16a137baea6ecee1f1ab760`: all of `crates/acp-client-runtime/src/acp_transport.rs` (783 lines) and the declarations of `callback_router.rs`. Not yet read: the bodies of `callback_router.rs:133-200` (begin, take, observe-eligible, revoke, end, retire) and the cancel wait in `approval_turn_cancellation.rs`.

**What in `TransportState<Frame>` is the Router's own book-keeping, and what is ACP's.**

| In the transport today | Whose | Why |
| --- | --- | --- |
| `slot: BTreeMap<DispatchAuthorization, AuthorizationSlot<Frame>>` (offered with its frame and optional new turn, taken, revoked) | The Router's | Keys and answers are contract types (`DispatchAuthorization`, `SlotEvidence`, `DispatchResult`, `HandOverRefusal`, `OwnerEvidence`); the frame is already a type parameter |
| `ConnectionRoute.closing: Option<CloseAttempt>` and the route's existence | The Router's | `CloseAttempt`, `TransportRun` are contract types |
| Turn membership in `CallbackRouter` (`Membership`: provisional, eligible, provider started; open, activate, begin, take, observe eligible, revoke, end, retire) | The Router's | Only `TransportRun` and `TurnId` |
| `ConnectionRoute.session` (the agent's session name for the run) | Shared | Every harness has one; it is a string here |
| `LifecycleRoute` (removed flag and its notification), `restore_registration` | The Router's, with a tokio token inside | The notification is an effect, not state |
| `ConnectionRoute.folders` (`InFolderGrant`), `.settings` (`AcceptedRunSettings`), `select_in_folder_permission` | ACP's today | ACP permission option ids and ACP's settings shapes |
| Tool claims in `CallbackRouter` (`RouteTools`, `ToolClaim`, `observe`, `resolve`) | ACP's | Decoded from ACP tool updates |
| The bounded `mpsc` writer and `try_reserve` | The shell | I/O capacity, not state |

**How the operations use it (the order that must not change).**

- `offer_work`: route exists and is not closing; the work fits the authorization's target; no slot with the same sequence for the same run and input; no other offer standing for that run and input; then insert Offered.
- `hand_over_work`, all under one guard: slot must exist (Taken answers already taken; Revoked answers definitely unsent); route gone or closing revokes and answers definitely unsent; a stale target or a new turn that can no longer be taken revokes and answers stale target; **then room is reserved in the writer (full or stopped refuses and leaves the offer as it was); then the caller's last question is asked once (no revokes and answers definitely unsent); then** the slot becomes Taken, a new turn is taken in the membership, and the frame is sent on the reserved room.
- `revoke`, `revoke_incarnation`, `give_up_owner`: Offered becomes Revoked and removes its provisional turn; Taken stays Taken and is reported as such; `give_up_owner` answers each asked input from the same guarded ledger (never offered, taken, withdrawn, no evidence).
- `enqueue_close` sends the close frame and then sets the mark; `reopen_route` clears it only for the same attempt; `Retire` removes the route, retires its membership, marks the lifecycle removed and notifies after the guard is dropped. Slots survive retirement until `forget` ("removing one would make an earlier offer look never offered at hand-back").

**Design skeleton to finish (types first; not a design yet).**

1. Three tables over tags in `provider-session-machines`, in the house form (`state-machine-core`): the offer (absent, offered, taken, revoked), the close mark (no route, open, closing), the turn membership (no route, loading, idle, provisional, eligible, provider started).
2. One keyed record that applies them together, generic over the frame, holding what the tables cannot (the frames, the keys, the session name): call it the run ledger. Its calls are the list above with the same answers, as plain functions over `&mut self` returning values: no lock, no channel, no clock.
3. The hand-over as two calls on the record so the shell keeps today's order under its one guard: `check_hand_over(authorization) -> AlreadyTaken | DefinitelyUnsent | StaleTarget | Ready`, the shell reserves room and asks the last question, then `commit_hand_over(authorization, still_requested) -> Send { run, frame } | DefinitelyUnsent`.
4. Effects as a closed set returned to the shell: send this frame on this run; notify that this route was removed. Nothing else leaves the record.
5. ACP keeps a thin wrapper: the lock and bounded writer, the folders grant, the accepted settings, the tool claims and the in-folder permission choice, all keyed by the same run.
6. Model tests in the house form: generated sequences of offer, check, commit with room or without, revoke, give up, close, reopen, retire and forget; properties: a frame is sent at most once per authorization; a full writer never changes a slot; a taken slot is never reported as unsent; a retired route's taken slots still answer at give-up; a closing route takes no new offer. Each with the wrong record it must catch.

**The boundary question, re-read.** The owner's word of 21 November is that machines live with their logic. `provider-session-machines` may already depend on `state-machine-core` and the contracts crate, and ACP's crate already depends on it. So the tables **and** the run ledger can live there with no row of the layer table changed, and I see no decision for the owner in that. To confirm before building: that crate's stated job in the owner's crate design covers a keyed record, not only tables; and that nothing in the ledger needs tokio (the removed-notification stays in the shell).

**Order of work, each step leaving ACP's behaviour unchanged:** (a) the three tables with their tests, unused; (b) the run ledger with model tests, unused; (c) `AcpTransport` holds a run ledger in place of `routes`' mark, `slot` and the membership part of `CallbackRouter`, its public calls unchanged, the existing transport tests green without edits; (d) Codex's and Claude's implementations take the ledger as it is.

**Still to read before this becomes a plan:** the membership bodies in `callback_router.rs:133-200`; the cancel wait (a second begin replacing the first, transition W2) and whether it belongs in the ledger or stays beside it; every test in `acp_transport_test.rs` that would have to keep passing unedited.

**Correction to "the boundary question, re-read", 10:09 EST: I had his word backwards.** I opened my note of his words after writing the paragraph above. On 21 November he said: "we have a state machine crate which is the library. where do the actual state machines live they should live in the service or crate which actually is related to their logic." My note of that day adds: a machine's file lives in the crate that drives it; a crate named for a kind of thing ("machines") hides who owns the logic; if two crates use a machine, the logic's home crate is missing, and I say so instead of parking it in the shared machines crate.

So `provider-session-machines` is the wrong home for the run ledger and its three tables, whatever the layer table allows. Every harness drives this logic, so its home is the crate for what every harness shares: `switchboard-harness-shared-mechanics`. That crate may depend only on the contracts crate today, so it cannot name `state-machine-core`. **Putting the ledger where it belongs therefore needs one row of the owner's layer table to change, and that is his decision**, to be shown with a picture: the shared-mechanics crate gains `state-machine-core` (the library) as an allowed dependency, and nothing else. The first reading's lean to the machines crate is withdrawn.

## Fourth reading, the rest of the transport and the cancel wait · 27 November 2026, 10:24 EST

Read by me at `origin/main` `874324e015fe7d3de16a137baea6ecee1f1ab760`: `acp_transport/lifecycle_routes.rs` and `acp_transport/restore_registration.rs` (whole), `callback_router.rs` (whole), `owner_opening_instance.rs:1-45`, `approval_turn_cancellation.rs:395-470, 536-731`, the contracts in `harness_dispatch.rs`, `harness_identity.rs`, `harness_owner_recovery.rs`, the trait in `state-machine-core/src/state_machine.rs`, and the layer row at `workspace-architecture-check/tests/integration/workspace_boundaries.rs:77-81`. The third reading had skipped the transport's two submodules. They change the size of this piece.

**What I had assumed, and what the code says.**

| I assumed | The code |
| --- | --- |
| A route is one entry keyed by its run, changed only under the transport's lock | A route also has an **instance** (`LifecycleRoute`, compared by pointer) with a "removed" flag that the held attempts' rows set **outside** the transport's lock (`owner_acp_opening_row.rs:427, 564`). An entry whose instance was removed stays in the map, is skipped when a session's route is looked up, and may be replaced by `install_lifecycle_route` |
| One offer record | Two. Work (prompt, steer, cancel, setting) uses the authorization slots. Lifecycle frames (open, load, close) use `OpeningOffer`, a lock-free flag (unclaimed, taken, withdrawn) that the writer and a local retirement race for (`owner_opening_instance.rs:20-44`) |
| The cancel wait is a two-state map that could sit in the ledger | Its value is ACP's own drain over the response barrier, generic over ACP's request payloads (`OwnerApprovalDrain<P>`). It belongs with the request code, not with routes and offers |
| A machine's state is a bare tag | The trait allows payload in states and events (`State: Clone + StateTag`). Frames still stay outside: `transition` takes `&State`, so a frame held in a state would be cloned on every move |
| The ledger's identifiers are in the contracts crate | Confirmed for all of them: `DispatchAuthorization`, `DispatchResult`, `TurnId`, `TurnMembership`, `SlotEvidence`, `TransportRun`, `CloseAttempt`, `HandOverRefusal`, `OwnerEvidence` |

**What it means: piece 2C is three parts, not one.** This is a change of size inside a piece whose direction stands; the order is mine.

| Part | What moves | Inventory rows it serves | State of my reading |
| --- | --- | --- | --- |
| 2C-1 · the run ledger | The work offer record, the close mark, turn membership, and the answers at give-up | 3, 12, 13, 14, 15 (offer and hand over), 16 | Read in full. Plan: `2026-11-27-piece-2c-1-the-run-ledger.md` |
| 2C-2 · openings | The route instance, the lifecycle offer, the held attempts' rows (the declared `OpeningPolicy` stays as it is) | 1, 8, 10 | Not read by me beyond the files above. Needs its own reading: `owner_acp_opening_row.rs` (794 lines) and its neighbours |
| 2C-3 · the cancel wait | The wait for open requests before a cancel | 7, 19 | Read. It moves with the request code (the controller's move, DEL-06), not with this piece |

**The split leaves the route instance where it is.** In 2C-1 the ACP wrapper keeps, per run: the instance, the restore registration, the folders, the settings and the tool claims. It checks the instance and then calls the ledger, all under its one lock, as today. The ledger knows only the run.

**Where the ledger lives is already written down.** The program design, accepted: "The local work is written once, as shared code in the contract's companion crate." That crate is `switchboard-harness-shared-mechanics`. Its row in the layer table allows only the contracts crate, so declared machines there need one addition to that row: `state-machine-core`, a crate with no dependencies of ours. That addition is the owner's.

**Seen while reading, not part of this piece.** A second `begin_work` for the same authorization while the first wait stands replaces the map's entry and starts a second worker, each holding its own reserved reply (`approval_turn_cancellation.rs:657-693`). I have not checked whether the controller can ask twice. To check when the cancel wait moves.
