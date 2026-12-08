# Link piece 4 · the model of one connection, read before designing (not a plan)

The Lead, 27 November 2026, from main `5f8b1b96de4fe414eb120ceb3b7e4aa3fd2b3f16`. Read by me, file by file. This is the model the withdrawn plan (`2026-11-27-piece-4-the-mac-answers-a-call.md`) skipped. Nothing here is an instruction to a builder. The plan comes after this model is complete and the open points at the end are settled.

## One socket, one loop, one writer

`switchboard-central-link/src/link_driver.rs`, `serve_socket` (lines 532 to 872). One task owns the socket. Every write is made inline by that task through `write_fenced_frame` (`lane_writer.rs`). There is no second writer and no queue of outgoing frames.

Each turn of the loop: expire deadlines, apply `LinkInput::Tick`, then in order: publish the welcome to registration, write the registration if due, write a ping if due, otherwise wait for one input.

| Input (`socket_input.rs`) | From | What the loop does |
| --- | --- | --- |
| `Timer` | the earliest of the client, lease, reply, registration and stall deadlines | next turn |
| `Frame` | the socket; after admission it first reserves one slot in the events channel | `receive_text` then `complete_receive` |
| `EventSpace` | two slots became free while an admission waited | `publish_admission` |
| `Lease` | the lease source | writes the renewal frame |
| `Command` | a custody request from the message unit | `offer`, then writes it |
| `Call` | a work call to Central is ready | `write_work_call` |

The first poll rotates over frame, lease, command, call (`SocketPriority`), so no input starves another. A handler's completed answer is **not** an input today. It has to become a fifth rotating input; it cannot be a second writer.

## The life of one connection attempt

| Step | What makes it happen | Where |
| --- | --- | --- |
| Awaiting welcome | socket opened | `ReadAdmission::AwaitingWelcome` |
| Welcomed | `ClientEvent::Welcomed` accepted by the link policy | `link_driver_receive.rs` 232 to 261 |
| Announced | the `MacCapabilities` frame is flushed (`write_socket_control`) | 109 to 117 |
| Admitted | the same step: `flushed && admitted_lane.admit(admission)`. Publishes `ConnectionAdmitted`, opens the command intake, sets the `admitted` watch | `admitted_lane_socket.rs` 111 to 143 |
| Registering | the loop sees an admitted connection and no welcome in registration; writes the registration | `link_driver.rs` 589 to 615 |
| Registered | the registration reply settles; sets the `registered` watch and opens work calls | `link_driver_registration.rs` 29 to 59, `admitted_lane_socket.rs` 237 to 250 |
| Ended | `AdmittedSocketLane::drop`: closes the intake, retires the calls, clears both watches, sends the withdrawal event it reserved at admission | `admitted_lane_socket.rs` 405 to 434 |

**The announcement's flush is what admits the connection.** Moving the announcement after registration would make registration wait for itself. So the Mac's order stays, and the handled set must be known when the welcome arrives.

## A call from Central today

`link_driver_receive.rs` 310 to 317 and 62 to 67:

| Arrives | Connection registered | Not registered |
| --- | --- | --- |
| a decodable `CallMac` | answer `Refused { UnknownCall }` on the same correlation | close the socket |
| a call name the Mac does not know | the same refusal, from the decode error | close |

The Mac announces `HandledMacCalls::default()` (empty). Nothing is remembered about a refused correlation.

## What Central does on its side (so the Mac need not repeat it)

- **One attempt for one debt on one socket.** `central-link-protocol/src/socket_mac_call_capabilities.rs`: `SocketMacCallState::begin` refuses `AlreadyOffered`; at most 96 items on a socket, then it defers. A healthy Central never repeats a correlation. A repeated correlation is a broken peer.
- **At most 64 calls open at once**, and Central remembers 128 recently finished correlations: `typed_call_correlations.rs`, `TypedCallCorrelations` (`MAX_PENDING_TYPED_CALLS`, `MAX_RECENT_TYPED_CORRELATIONS`). It is generic over the waiter and lives in the protocol crate, which the driver already depends on.
- **Central waits five seconds for an answer**, then records the attempt as "never reached" or "answer lost" by whether its write started (`collaboration-central-tokio/src/machine_call_queue.rs`, `AttemptWrite`, `PendingMacCall::wait`). A late or mis-addressed answer is ignored (`answer`, `take_if` with `matches_reply`).
- **The debt stays owed in Central's store** and is offered again on the next socket.
- Central recovers endings when a run is registered, and today also notices at the announcement before any run is registered. The ruling stands: notices only for a registered run. That is a small Central change on both hosts and one conformance expectation.

## The two calls

`central-link-protocol/src/approval_rpc.rs`:

| Call | Addressed to | Carries a run |
| --- | --- | --- |
| `deliverEnding` | organization, machine, enrollment, **Router run** (`ApprovalHolderTarget`) | yes |
| `approvalNotice` | organization, machine, enrollment, **session** (`ApprovalNoticeTarget`) | no |

`macProbe` exists only under the protocol's test feature and cannot be announced.

## How Central itself answers a call it receives (the mirror)

`collaboration-central-tokio/src/workspace_link.rs` 386 to 403: a `CallCentral` frame is handled **inline** by the socket's own loop (`reply_to_typed_call` awaits the handler and writes the answer before the next frame is read). Central keeps **no** record of received correlations. A repeated call is made harmless by the handler, not by the link.

`TypedCallCorrelations` cannot serve a receiver: `register` takes a `FreshCorrelationId` and the type refuses a parsed one on purpose (its doc test is a compile failure). I first wrote that the Mac could reuse it; that was wrong.

## Time limits already in the loop

| Limit | Value | Where |
| --- | --- | --- |
| one inline write | 5 s | `central-link-client/src/ready_lane.rs`, `FRAME_WRITE_LIMIT` |
| ping interval | 20 s | `link_state.rs`, `PING_INTERVAL` |
| Central's wait for a Mac's answer | 5 s | the review's reading of Central's typed call timeout; not re-read by me |
| a stalled delivery consumer | 5 s or a quarter of the remaining authority, then the connection is closed as a local fault | `link_driver.rs`, `delivery_stall_deadline` |

The loop already stops reading for up to five seconds on any write, and already closes the connection when a local consumer stalls.

## Two shapes, both without a wire change

| | A · handled inline, bounded | B · handled outside the loop |
| --- | --- | --- |
| In one sentence | The loop hands the call to the handler and waits for its answer under a deadline shorter than Central's five seconds, then writes the answer; a handler that misses the deadline is a local fault and closes the connection | The loop hands the call off and goes on; the answer comes back as a fifth rotating input and is written if the same attempt is still registered |
| State the link keeps | none: one call at a time, nothing remembered | a record of open calls and recently finished correlations per socket, with bounds and what happens at each bound |
| What it mirrors | Central's own receiving side, and the delivery stall rule | the Mac's outgoing work calls (`CallPolicy`) |
| Cost | Reading, pings and renewal pause while a handler runs, bounded by the deadline. Calls are answered one after another | The review's findings 3, 4 and most of 5: lifetime and bounds of the record, the completion's path, stale completions, duplicates |
| When Central recovers many debts at once | handled in arrival order; each waits for the one before | handled side by side, up to the bound |
| If it turns out wrong | replace the inline wait by the hand-off; the handler's interface does not change | remove the record |

**WITHDRAWN the same evening: A is ruled out by this project's accepted design, and was never mine to decide.** `../specification.html` R14: "A handler that is slow does not stop the heartbeat or the renewal"; `../verification.html` line 50 names the wrong build: "a handler run on the socket's own loop". R7: "A call from central is handled once, even if central sends it again"; wrong build "one that runs the handler per frame". `../program-design.html` lines 237, 242 and 276 name the component (the handler table) and its two open gaps: how one effect is remembered across a repeat, and where a handler runs. I read R45 in `design.ts` and none of these three pages before deciding. **The shape is B**, and the two gaps are closed in the program design before a plan is written. The reading above (the loop, the life of an attempt, central's side, the limits) stands; the paragraph below is kept only as the record of the mistake.

~~Decided by the Lead, 27 November: A.~~ It can be undone in days and changes nothing on the wire, so it is mine to decide; it goes on the owner's page as decided without him when the plan is written. Reasons, on the rule "start from what already exists": the loop is already one inline writer with five-second waits, Central already answers its received calls this way, and R45 asks for "handled once, answer dropped with its connection", which A gives with no record at all. A missed deadline closing the connection is also what makes Central offer the debt again, since it never repeats a debt on a healthy socket.

What A leans on: a handler answers quickly from what the Router holds in memory. Checked as far as the code goes today: the holder's answer to an ending is the result of one pure step (`step_under_gate` returns the reply as an effect), and the service that will own the holder on the Mac is not built (approvals DEL-12, its issue "Custody service against a scripted link and harness"; main has the two machines only). So this piece fixes the contract that service is built to: **a handler is given the call and the connection it arrived on, and must answer within the link's deadline; work that takes longer happens after the answer.** What would reopen it: a call kind whose answer needs a slow or remote step before it can be given.

Under either shape:

1. The handled set is fixed for the life of the driver's run; the same value is announced at the welcome and consulted when a call arrives.
2. A call for a kind not announced, or an unknown call name, keeps today's `UnknownCall` refusal. A call before registration keeps today's close.
3. An ending addressed to another run is refused by the link before any handler sees it; which refusal is open (the wire has `WrongTarget` per the review; not re-read by me).

## Where the pieces are supplied (read)

- The driver is built in `switchboard-message-system/src/message_unit.rs`, `MessageUnit::assemble` (the `LinkDriver { .. }` literal near line 205), with the lane from `link_lane_channel()` (`switchboard-central-link/src/link_lane.rs` 54 to 78). The lane already carries, between the unit and the socket's task: custody commands, delivery events, the outgoing work calls and the `admitted` and `registered` watches. The handled set and the handler belong on that lane, given when it is made.
- `RegisteredConnection` (`central-link-client/src/ready_lane.rs` 92 to 113) holds the admitted connection and the Router run. It does not hold the organization or the enrollment.
- The holder's gate is a pure step: `switchboard-approval-holder/src/waiting_request/gate_access.rs`, `step_under_gate`, which takes the exact `RunAuthority` and `LinkAttempt` and returns the ending's reply as an effect. That is approvals DEL-12's; this piece hands it the call with the connection it arrived on.
- The Mac's outgoing calls have a declared machine (`central_call_policy.rs`, `CallPolicy`: queued, writing, written, settled). Shape B would give incoming calls the mirror of it; shape A needs none.

## Still to read before a plan

- Central's typed call timeout and the `WrongTarget` refusal, at their source.
- The order tests the review lists (`control_write_test.rs`, `registration_write_test.rs`), to confirm an unchanged Mac order leaves them untouched.

## Open points (mine unless marked)

- The handler's deadline, and which local fault a miss records.
- How a handler refuses: the reply type cannot carry `TypedCallResult::Refused` today.
- **Owner's, if it comes to it:** any new refusal reason or frame on the wire. Neither shape needs one.
