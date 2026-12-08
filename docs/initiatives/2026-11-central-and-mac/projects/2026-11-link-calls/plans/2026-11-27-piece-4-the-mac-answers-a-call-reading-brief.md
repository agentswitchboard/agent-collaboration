# Reading brief · link piece 4: the Mac answers a typed call from Central, once

Written 14:04 EST, 27 November 2026, by the Mac Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`). A reading, not a build. You change no product file and push nothing. Execution thread: board coordination thread `01a21031-9430-7bd4-8331-e3c6a65a78f4`.

## Why

Link deliverable DEL-13 (the Mac's connection to central) has one unbuilt work item: "Typed calls from Central answered once". It is the last thing between the link and the approval core on the Mac (approvals DEL-12), whose two handlers are the only real calls Central makes to a Mac. I need the facts to write its build plan with types.

## What the design says (read by me, `../design.ts`)

- **Rule R45:** "a call from central is handled once and its answer is dropped with its connection."
- **Check V13, its sixth case:** given "a call from central sent twice, sent with no handler, sent to another run, handled slowly while the heartbeat and a renewal continue, and with the connection dropped after the handler acted and before its answer", expect "the handler runs once; unknown and wrong-target refusals; the link stays alive; no answer is written on a later connection, central records answer lost, and the handler's own record shows one effect".
- **Its eighth case:** "the same run after a reconnect, and the approval-holding part of the Host replaced inside one process": "the same run id registered again; then a new run id, with no handler of the old run reachable".

So: no stored record of answered calls on the Mac; once per connection; the handler's own state gives "one effect" across connections.

## What I read at `origin/main` `6d72014860aed6ce77fd33a04d82299bfdeda109`

- `central-link-protocol/src/link_typed_calls.rs`: two calls to the Mac, `deliverEnding` and `approvalNotice`, and a test-only `macProbe`; `LinkCallRefusal` has `UnknownCall`, `WrongTarget`, `NotPermitted`, `AuthorityLapsed`, `SessionProofNotAccepted`, `CentralFault`.
- `central-link-protocol/src/mac_call_capabilities.rs`: the Mac announces `HandledMacCalls` once after Welcome.
- `central-link-client/src/link_state.rs` 150 to 153 and 505 to 511: a `CallMac` frame becomes `ClientEvent::CallMac { correlation_id, request }` ("The Host owns typed-call dispatch and correlation on this connection").
- `switchboard-central-link/src/link_driver_receive.rs` 20 to 320: today the driver announces `HandledMacCalls::default()` (line 111) and answers every `CallMac` on a registered connection with `UnknownCall` (lines 118 to 127 and 310 to 312); on an unregistered one it closes.

## What to find out

1. **The driver's loop and its writer.** How a reply to Central would be written from work that finishes later than the frame that asked for it: what feeds the loop today (`socket_input.rs`, `link_lane.rs`, `link_driver.rs`), how the Mac's own calls to Central get their frames written and their answers matched (`central_call_lane.rs`, `central_call_policy.rs`, `link_driver_calls.rs`), and which of that a call in the other direction can reuse. Where the heartbeat and the renewal are driven, and what would block them if a handler ran inline.
2. **Where "this connection" is known.** The value that names a connection attempt, how a late answer for an earlier connection is refused today for the Mac's own calls, and what would make "no answer is written on a later connection" true for calls from Central.
3. **Where "this run" is known.** How the driver knows the run it registered on this connection (`run_registration.rs`, `link_driver_registration.rs`), what in a `deliverEnding` or `approvalNotice` request names its target run, and where `WrongTarget` would be decided.
4. **Where a handler could be supplied.** The driver's type parameters and constructor, who builds the driver in the Host, and the crate rule: what `switchboard-central-link` may depend on in the architecture check (quote its row and any rule that reads it in the other direction), so I know which crate can declare the handler trait and which can implement it. The approval holder's crate (`switchboard-approval-holder`) and what it exposes today for an ending delivered and for a notice.
5. **What Central does on its side** when a call to a Mac gets no answer before the connection drops, and when it sees the same Mac again (`collaboration-central-conformance/src/mac_call_ledger_scenarios.rs`, `collaboration-central-tokio/src/machine_call_queue.rs`): does it send the same correlation again on the next connection, a new one, or wait for the Mac to ask? That decides what "sent twice" means on the Mac.
6. **The tests that exist** for the Mac's side of calls from Central (the `UnknownCall` refusal, the capability announcement), and which simulated-link fixture a new test would use (`switchboard-central-link-test`).
7. **Anything on main or on an unmerged branch** that already builds part of this. I found none: `feat/mac-call-lane` was the Mac's calls to Central and is merged as piece 3.

## What to send back

One file in the design tree, `evidence/2026-11-27-link-piece-4/the-mac-answers-a-call.md`, at most 200 lines (write it there; commit nothing): each of the seven as a short section with file and line for every claim, what you read and what you infer marked apart, and at the end what you did not read. No design proposal; if two facts pull against each other, say so.

## Rules

Your own worktree, detached at the commit above; read with git or the editor; build nothing unless a fact needs it, and then only in the worktree's normal `target`. **Never a new cargo build folder and never a clone with its own target.** Do not read anything under the home `.codex*` or `.codex-router*` folders. One message to the Lead with the path, and a line confirming it shows as delivered.
