# Link piece 4 · the Mac answers a call from central (build plan, second writing)

**WITHDRAWN, 27 November 2026. Not an instruction. Nobody builds from this.** Its central decision (handle a call inline on the socket's loop, remember nothing) contradicts this project's own accepted design, which I had not read: Specification R7 ("handled once, even if central sends it again"; wrong build "one that runs the handler per frame") and R14 ("a handler that is slow does not stop the heartbeat or the renewal"; wrong build "a handler run on the socket's own loop"), and check V13's case for a call sent twice and handled slowly. The second review found it (`../../../evidence/2026-11-27-link-piece-4/plan-review-2.md`); I confirmed it on `../specification.html` lines 55 and 62 and `../verification.html` lines 49 and 50. Kept for the record of what was tried. What follows is the withdrawn text.

The Lead, 27 November 2026. **Status when written: not yet reviewed.** It replaces `2026-11-27-piece-4-the-mac-answers-a-call.md`, which was withdrawn after its review (`../../../evidence/2026-11-27-link-piece-4/plan-review-1.md`). The model it rests on is `2026-11-27-piece-4-model-of-one-connection.md` beside this file; read that first. Product base: main `5f8b1b96de4fe414eb120ceb3b7e4aa3fd2b3f16`.

## The requirement

R45, the owner's: "Over the connection each side can make a typed call and get a typed answer; ... a call from central is handled once and its answer is dropped with its connection." And from the same rule: the Router "keeps the connection alive, renews its token on the open link".

## The decision this plan builds (the Lead's, 27 November)

A call from central is handled **inline by the socket's own loop, under a deadline, and the link remembers nothing about it.** This mirrors how central answers the calls it receives (`collaboration-central-tokio/src/workspace_link.rs` 386 to 403) and how this loop already makes every write. The other shape, a hand-off with a record of open calls, is described in the model note and is not built.

What it costs, said once: while a handler runs, the loop does not read, ping or renew, for at most the handler's deadline; calls are answered one after another; a broken peer that repeats a correlation reaches the handler twice, exactly as a repeated call from a Mac reaches central's handler twice.

## What stays exactly as it is

- The order on a connection: welcome, then the announcement, whose flush admits the connection, then registration. No test of that order changes.
- A call before registration closes the socket. A call for a kind not announced, and a call name the Mac does not know, are refused `UnknownCall` on a registered connection.
- One writer. No new loop input, no new task, no channel.
- The wire. No new frame, field or refusal reason.

## The contract a handler is built to

New in `central-link-client` (the crate the driver and its users already share; `ReadyLinkLane` and `RegisteredConnection` live there), a new file `mac_call_handlers.rs`:

```rust
/// What this Router does with the calls central makes to it.
/// Given once, when the lane is made, and fixed for the driver's life.
pub trait MacCallHandlers: Send + Sync {
    /// The kinds announced at every welcome. A kind not listed is never handed over.
    fn handled_calls(&self) -> HandledMacCalls;

    /// Answer an ending for a request this Router holds.
    fn deliver_ending<'call>(
        &'call self,
        connection: &'call RegisteredConnection,
        target: &'call ApprovalHolderTarget,
        request: DeliverEndingRequest,
    ) -> MacCallFuture<'call, DeliverEndingReply>;

    /// Answer a notice for one of this Router's sessions.
    fn approval_notice<'call>(
        &'call self,
        connection: &'call RegisteredConnection,
        target: &'call ApprovalNoticeTarget,
        notice: ApprovalNotice,
    ) -> MacCallFuture<'call, ApprovalNoticeReply>;
}

pub type MacCallFuture<'call, Reply> =
    Pin<Box<dyn Future<Output = Result<Reply, LinkCallRefusal>> + Send + 'call>>;

/// A Router that handles no call from central. Announces the empty set.
pub struct NoMacCalls;
```

Why this form:

- **A handler cannot answer with the wrong kind or to the wrong address.** It returns the reply body for its own call; the link builds the `MacCallReply` envelope with the target that came in. The review's finding 5 (a mismatched reply variant or address) has no way to be written.
- **A handler refuses with a reason the wire already has** (`LinkCallRefusal`: `WrongTarget`, `NotPermitted` and the rest). Whether a call is for this run, this enrollment and this session is the handler's decision: the run gate owns that check (`switchboard-approval-holder`, `step_under_gate`, with the exact `RunAuthority` and `LinkAttempt`), and the link does not keep a second, partial copy of it. The link gives the handler the `RegisteredConnection` the call arrived on, which is what the gate needs to name the attempt.
- **The rule a handler lives by, written on the trait:** answer from what the Router holds, within the link's deadline; anything slower happens after the answer. The future may be dropped at any await (the connection ended, the settings changed, the Router is stopping); a dropped call is an unanswered call, and central offers its debt again on the next connection.

`MacProbe` (test feature only) gets no method: it cannot be announced, and the tests below use a real kind.

The request, reply and target types are the ones the protocol crate's two registered calls already name (`DeliverEndingRpc` and `ApprovalNoticeRpc` in `central-link-protocol/src/approval_rpc.rs`, through `MacLinkRpc`). Name them through what `central-link-protocol` exports. I have not checked that every one of them is exported under a name `central-link-client` can reach today; if one is not, say which, and do not add a dependency to reach it.

## The lane carries the handlers

`switchboard-central-link/src/link_lane.rs`: `link_lane_channel` takes `Arc<dyn MacCallHandlers>` and `LinkLaneOwner` holds it. There are twenty call sites (one in product code, `switchboard-message-system/src/message_unit.rs`; the rest in tests of the driver and of `switchboard-central-link-test`). Each passes `Arc::new(NoMacCalls)` unless its test needs a handler. No second constructor and no default argument.

Product code keeps announcing the empty set after this piece: `MessageUnit::assemble` passes `NoMacCalls`. The real handlers arrive with approvals DEL-12 (endings) and sessions DEL-14 (notices), through a parameter on the unit's build inputs that this piece does **not** add.

## The driver

`switchboard-central-link/src/link_driver_receive.rs`:

1. **The announcement** (line 110) sends `handled_calls()` of the lane's handlers in place of `HandledMacCalls::default()`. The value is read once per attempt, there.
2. **`receive_event`** (lines 310 to 317), for `ClientEvent::CallMac` on a registered connection: if the lane's handled set contains the call's kind, return a new `SocketReceive::HandleCall { correlation_id, request }`; otherwise `RefuseCall` as today. Not registered: `Close` as today. The kind of a `MacCall` is read with one exhaustive match (`DeliverEnding`, `ApprovalNotice`, and under the test feature `MacProbe`, which is never handled).
3. **`complete_receive`** gains the `HandleCall` arm, in a new file `link_driver_mac_calls.rs` (the receive file is at 320 lines; this keeps it one job):

| Step | What happens | If it fails |
| --- | --- | --- |
| 1 | take the `RegisteredConnection` for this attempt from the lane | none: close (the registration was lost between receive and here) |
| 2 | deadline = now + `MAC_CALL_HANDLER_LIMIT`, capped by the authority's end | authority already ended: close |
| 3 | await the handler under `control.during`, the lane's reply deadline (`keeping_reply_deadline`) and the deadline | interrupted: the interruption returns as it does from any write. Deadline: record the local fault `MacCallHandlerStalled` on the lane and close |
| 4 | build `DataFrame::MacCallReply { correlation_id, result }`: `Answered` with the reply in an envelope carrying the incoming target, or `Refused` with the handler's reason | cannot be encoded within the size limit: close |
| 5 | write it with `write_socket_control`, the writer the announcement and today's refusal use | not flushed, or the authority ended meanwhile: close, as that writer already does |

`MAC_CALL_HANDLER_LIMIT` is **two seconds**: under central's five (`collaboration-central-core/src/typed_link_dispatch.rs` line 19, `TYPED_LINK_CALL_TIMEOUT`), so an answer that is written can still be accepted, and under the five the loop already allows one write. It is a constant beside the other link limits in `central-link-client/src/ready_lane.rs`.

`LinkLocalFault` (`central-link-client/src/ready_lane.rs` line 459) gains `MacCallHandlerStalled`. The lane's drop then reports `ConnectionFaulted { cause }` with it, by the code that is there. Every `match` on `LinkLocalFault` is found by the compiler; list them in the hand-back.

Why closing is right when a handler stalls: central never offers a debt twice on a healthy socket (`SocketMacCallState::begin`, `AlreadyOffered`), so an unanswered call on a connection that stays up would wait for the next reconnect for no reason. Closing is that reconnect.

## What the review of the first writing asked, and where each answer is

| Finding | Answer here |
| --- | --- |
| 1 · moving the announcement after the acknowledgement would wait on itself | Nothing moves on the Mac. The order tests are untouched |
| 2 · `macProbe` cannot be announced | Tests use a counting handler for `deliverEnding` |
| 3 · the lifetime and bounds of the call record | There is no record. One call at a time; central's own limits (64 open, 96 per socket) bound what can be waiting in the socket |
| 4 · the path of a completed answer, stale completions, competing with renewal | There is no completion to route: the answer is written by the same turn of the loop that received the call, on the same attempt. It uses the control writer's bounds (authority and the write limit), like the refusal beside it. Renewal waits at most the handler's two seconds plus one write |
| 5 · request and reply boundaries | One handled set per driver, read at the announcement and at each call. Target checks are the handler's. A reply of the wrong kind or address cannot be written. A handler refuses with an existing reason. Duplicates are not remembered, by decision |
| 6 · who supplies and replaces the handlers | The lane, when it is made; fixed for the driver's life. A new holder after a restart is a new Router run, a new unit and a new lane. Replacing a holder inside one run is not built and not needed by R45 |

## Not in this piece

- **Central recovers notices only for a registered run.** Today central recovers notices at the announcement, before registration. With a Mac that announces `approvalNotice`, that call would arrive before registration and close the socket. Production announces nothing after this piece, and the tests here announce only `deliverEnding` (which central already holds back until registration), so this piece is safe alone. The central change is its own piece, on both hosts with one conformance expectation, and **must be on main before any Mac announces `approvalNotice`**. I write it next.
- The real handlers (approvals DEL-12, sessions DEL-14) and the parameter that brings them into the unit.

## Tests

All in the driver's own tests with the fake peer, manual clock, no wall clock, no source scan. The handler is a test double that counts calls, can be held and released, and answers what the test sets.

1. **Announced set.** With a handler listing `deliverEnding`, the announcement frame carries exactly that; with `NoMacCalls`, the empty array. The connection is admitted only after that frame is flushed (the existing assertion, kept).
2. **Handled and answered.** After registration, a `deliverEnding` call reaches the handler once with the connection's run and the incoming target; the reply frame has the same correlation, the reply the handler gave, and the incoming target. A later ordinary exchange on the same socket works.
3. **Refused by the handler.** The handler returns `WrongTarget`; the frame is `Refused { WrongTarget }` on that correlation; the socket stays open.
4. **Not announced.** With a handler listing only `deliverEnding`, an `approvalNotice` call is refused `UnknownCall` and the handler's notice method is never entered. The existing unknown-name case is kept.
5. **Before registration.** Kept as it is: the socket closes, no reply, the handler is never entered, now with a handler that would have accepted the call. The existing case is in `switchboard-central-link-test`, `mac_capabilities.rs` 211 to 239 by the first review's reading; I have not opened that test myself.
6. **Stalled handler.** The handler is held; the manual clock passes the limit; the socket closes, no reply frame is written, and the lane reports `ConnectionFaulted { MacCallHandlerStalled }`. Releasing the handler afterwards writes nothing.
7. **Interrupted.** A settings change, and separately a stop, while the handler is held: the attempt ends as the same interruption does during a write; the handler's future is dropped (the double observes the drop); nothing is written.
8. **Answer not flushed.** The reply write is refused by the transport double at the existing control writer seam: the socket closes and the handler was entered exactly once.
9. **Authority ends while the handler runs.** The handler is released after the authority's end: no reply is written and the socket closes.

## Wrong builds (each on a scratch copy of the files, restored, `git diff` clean)

| Wrong build | Must turn red |
| --- | --- |
| the announcement sends the empty set regardless of the handlers | test 1 |
| the handled-set check is skipped, every decodable call is handed over | test 4 |
| the handler is awaited without the deadline | test 6 |
| the reply envelope takes its target from somewhere other than the incoming call | test 2 |
| a `HandleCall` is accepted before registration | test 5 |

If a wrong build leaves everything green, say so and change nothing.

## Rules

- One pull request, branch `feat/link-mac-answers-a-call` from main, in the builder's own worktree. **Never a new cargo build folder and never a clone with its own target; before running any tool that builds, read where it puts its target.** `CC=/usr/bin/clang CXX=/usr/bin/clang++`; the signing runner as `AGENTS.md` says.
- The architecture check is the owner's. `central-link-client` already depends on the protocol crate; if the new trait needs a dependency a row does not allow, stop and tell me.
- No new table, no stored record, no new frame or refusal reason, no Python, files under 1,000 lines, no source-scan or wall-clock tests.
- Commit with `--no-gpg-sign`, never `--no-verify`, no amend, no force. Push the branch; open no pull request.
- No version step: production announces nothing new, so nothing a user can see changes.

## Stop and tell me when

- the handler cannot be awaited inside `complete_receive` without a borrow of the socket or the lane that the loop needs (say which);
- a `match` on `LinkLocalFault` outside the driver would change what a user sees;
- any existing order test changes its expectation;
- the trait needs something the two calls' types do not give (for example the organization, which `RegisteredConnection` does not hold).

## Proof to send

1. `cargo nextest run -p central-link-client -p switchboard-central-link -p switchboard-central-link-test -p switchboard-message-system` (counts, exit code); both architecture runs; `cargo fmt --check`; clippy with `-D warnings` on those crates.
2. The nine tests by name, and the five wrong builds with the test and assertion each turned red.
3. Every `match` on `LinkLocalFault` and what it now does; all twenty call sites of `link_lane_channel`.
4. Anything in this plan the code contradicts.
