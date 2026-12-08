# Link piece 4 · the Mac answers a typed call from Central, once (build plan)

The Lead, 27 November 2026, 14:15 EST. Link deliverable DEL-13, work item "Typed calls from Central answered once". **Not reviewed yet; nobody builds from this before a plan review says ready.**

Evidence: `../../../evidence/2026-11-27-link-piece-4/the-mac-answers-a-call.md` (a helper's source reading at `6d72014860aed6ce77fd33a04d82299bfdeda109`, nothing run). Opened by me in the code: `link_driver_receive.rs` 20 to 320, `link_driver.rs` 589 to 612, `link_state.rs` 150 to 153 and 505 to 511, `link_typed_calls.rs` (the two calls and the refusal reasons), `mac_call_capabilities.rs`, `mac_call_address.rs` 45 to 72, Central's `workspace_link.rs` 255 to 292 and 349 to 385, the Mac's `mac_capabilities.rs` test at 205 to 242. The rest of the reading I take as its account, marked where I rely on it.

## What the design asks (`../design.ts`)

- **R45:** "a call from central is handled once and its answer is dropped with its connection."
- **V13, sixth case:** a call "sent twice, sent with no handler, sent to another run, handled slowly while the heartbeat and a renewal continue, and with the connection dropped after the handler acted and before its answer" gives "the handler runs once; unknown and wrong-target refusals; the link stays alive; no answer is written on a later connection, central records answer lost, and the handler's own record shows one effect".
- **V13, eighth case:** the same run after a reconnect; a new run when the approval-holding part is replaced, "with no handler of the old run reachable".

So the Mac keeps **no stored record** of answered calls. "Once" is per connection. One effect across connections is the handler's own business (the approval holder already answers an identical, already-claimed ending as received without a second claim: the reading, section 4).

## What is there today

The Mac announces that it handles nothing, right after Welcome, and answers every call from Central on a registered connection with "unknown call"; on a connection not yet registered it closes without a reply. Central's two calls are `deliverEnding` (addressed to a run) and `approvalNotice` (addressed to a session), plus a test-only `macProbe`. The handlers for the two real calls belong to approvals DEL-12, which waits on this piece. No branch builds any of it.

## One thing that does not fit, and the ruling

**Found by the reading, opened by me.** Central recovers owed **notices** as soon as the Mac announces that it handles them (`workspace_link.rs`, the capabilities branch), without waiting for the run's registration; owed **endings** it recovers only for a registered run. The Mac announces right after Welcome, before it registers, and closes on any call that arrives while it is registering (pinned by `either_call_while_registering_closes_without_a_mac_reply`). The day the Mac announces "I handle notices", an owed notice can arrive before registration and close the link, again on every reconnect.

**Ruled (mine; inside R45, which says a Mac is connected only when its run's registration is acknowledged on that connection):** the Mac announces what it handles **after** its registration is acknowledged on that connection, once per connection, and not before. Central accepts the announcement in either order today (when it arrives after registration it recovers both endings and notices at once), so nothing changes on Central in this piece. Closing on a call before registration stays as it is. Central recovering notices for an unregistered connection is recorded as a difference from R45 on Central's side; it becomes harmless with this ruling and is not changed here.

## The shape

All of it in `switchboard-central-link`, which may already use everything needed (`central-link-protocol`, `central-link-client`, `router-clock`, `state-machine-core`, `switchboard-run-gate`, `workspace-ids`, `workspace-model`, tokio). **No change to the architecture check.**

```rust
/// What the driver is given so it can answer calls from Central.
/// Declared here; implemented by whoever builds the driver.
pub trait MacCallHandlers: Send + Sync + 'static {
    /// The call kinds announced on each connection once its run is registered.
    fn handled(&self) -> HandledMacCalls;

    /// Begin one call. Returns at once; the answer goes through `answer`.
    /// Called at most once for a correlation on a connection.
    fn begin(&self, call: IncomingMacCall, answer: MacCallAnswer);
}

pub struct IncomingMacCall {
    /// The run registered on the connection the call arrived on.
    pub registered_run: RouterRunId,
    pub request: MacCall,
}

/// The one chance to answer. Dropped unanswered, nothing is written and Central
/// sees the call as lost when the connection ends or its own limit passes.
pub struct MacCallAnswer { /* connection attempt, correlation, sender to the driver */ }

impl MacCallAnswer {
    pub fn send(self, reply: MacCallReply);
}
```

**In the driver, per connection:** a small table of calls from Central, keyed by correlation, written as a declared machine on `state-machine-core`:

| State | Event | Next | What happens |
| --- | --- | --- | --- |
| (absent) | call arrives, kind handled, target fits | `Running` | `begin` is called once |
| (absent) | call arrives, kind not handled | (absent) | reply "unknown call", as today |
| (absent) | `deliverEnding` whose run is not this connection's registered run | (absent) | reply "wrong target"; the handler is not called |
| `Running` | the same correlation arrives again | `Running` | nothing: no second `begin`, no reply |
| `Running` | the handler answers | `Answered` | one `MacCallReply` written through the existing control writer and its fences |
| `Answered` | the same correlation arrives again | `Answered` | nothing: no second reply for one correlation |
| any | the connection ends | table dropped | an answer that comes later finds no table for its attempt and is dropped |

- **The answer's way back** is a channel the socket loop already knows how to poll beside frames, the heartbeat and the renewal (the reading, section 1: the loop rotates among its inputs and writes through one writer). A handler never runs inside the receive path.
- **"No answer on a later connection"** holds because the answer carries the connection attempt it was begun on (`ConnectionAttempt`, minted per dial) and the writer compares it with the live one; the run id cannot do this, a reconnect keeps its run.
- **A new run** gets a new driver and so a new table and a new handler set; nothing of the old run is reachable through the link (eighth case).
- **How many at once:** bounded like the Mac's own calls to Central (eight). **Open for the review:** what the Mac answers to a ninth; no refusal reason in the protocol says "busy", and adding one is a protocol change I do not want in this piece. My default: do not `begin`, write nothing, let Central's own limit turn it into a lost answer; say if that is wrong.
- **What the driver checks for target:** for an ending, the run. Machine and organization where the driver holds them. The finer checks (enrollment, the held request, the gate) are the handler's, which owns that state.
- **Production today:** `switchboard-message-system` builds the driver (`MessageUnit::assemble`) and passes a handler set that handles nothing. On the wire the only change is that the empty announcement moves from after Welcome to after the registration is acknowledged.

## Tests (driver tests with the fake peer, and the simulated link with the real Central)

Using a test handler set for `macProbe` that counts its effects and can be held:

1. Announcement: none before registration is acknowledged; exactly one after; again on the next connection.
2. The same correlation sent twice: one `begin`, one reply.
3. A kind not handled: "unknown call", link stays up.
4. An ending for another run: "wrong target", `begin` not called, link stays up.
5. A held handler while two heartbeats and a renewal go through (injected clock): all three complete; then the answer is written.
6. The connection dropped after the handler acted and before its answer: on the next connection no reply for the old correlation is written; the handler's count is one; with the real Central in the simulated link, Central records the answer as lost and offers again with a fresh correlation.
7. A call while registering still closes without a reply (the existing test, unchanged).

Existing tests that pin "empty announcement right after Welcome" change their expected order and nothing else; list each one changed.

## Rules for the builder

Branch `feat/link-mac-answers-central` from `origin/main` in your own worktree. Never a new cargo build folder and never a clone with its own target; `CC=/usr/bin/clang CXX=/usr/bin/clang++`. No change to Central's crates, to the protocol crate or to the architecture check: **if the build wants one, stop and tell me.** No wall-clock tests, no source-scan tests, no Python, files under 1,000 lines. Commit with `--no-gpg-sign`, never `--no-verify`, no amend, no force. Push; open no pull request.

## Proof to send

`cargo nextest run -p switchboard-central-link -p switchboard-central-link-test -p switchboard-message-system` (counts, exit code); both architecture runs; fmt; clippy with `-D warnings`. For tests 2, 4 and 6, the wrong build that turns each red (the table not consulted; the run not compared; the attempt not compared at the writer), each on a scratch copy and restored. Every existing test whose expectation changed, with before and after.

## Plan review, 14:22 EST: NOT READY TO BUILD. This plan is withdrawn as an instruction until it is redesigned

The review (`../../../evidence/2026-11-27-link-piece-4/plan-review-1.md`, source reading, nothing run) **confirms the ruling** (Central takes the announcement in either order on both hosts and requires nothing right after Welcome) and finds six things this plan does not settle. They are not wording; the model is incomplete:

1. **Announcing after registration is tangled with admission.** Today the successful flush of the announcement is what admits the connection, and registration itself needs the admitted lane. Moving the announcement after the acknowledgement as written would wait for itself. Admission and announcement have to be split, with the order of status, ordinary writes and the announcement stated, and what an interrupted or held announcement withdraws. About a dozen existing tests pin today's order and its failure paths (listed in the review).
2. **The test probe cannot reach the handled path.** `macProbe` has no kind a Mac can announce and the driver's test feature does not switch on the protocol's. Tests must use a counting handler for a real kind.
3. **The table's lifetime and bounds are not defined:** what frees a running entry when the answer is dropped or never sent; how long answered keys are kept; what "eight" bounds; what a call beyond the bound gets and whether Central would ever offer that work again on a healthy connection (the review infers it would not until a reconnect, so silence is not a safe stand-in for "busy").
4. **The answer's path is not defined:** who owns the completion receiver, its bound, its precedence against timers and close, whether "answered" means accepted by the writer or flushed, what a refused or partial write does (never moved to another connection), which write boundary deferred replies use against the renewal, and where the handler runs so that `begin` itself cannot block the loop.
5. **The request and reply boundaries are not defined:** one snapshot of what is handled per connection; which refusal wins; whether refused correlations are remembered; a reused correlation with a different name or payload; how a handler refuses (the sketch's `send` cannot carry a refusal) or answers with the wrong variant; and what a real holder needs that the sketch does not pass (the run's authority and the link attempt).
6. **Who builds and replaces handlers is not defined:** the injection seam in the driver's constructor and its fixtures, and the owner whose lifetime guarantees a fresh run and handler set when the approval-holding part is replaced in one process (the design's eighth case), or an explicit hand-over of that part to approvals DEL-12.

**What I do next (mine):** model first, then a plan. The entities (a connection attempt, its admission, its announcement, a call from Central with its correlation, a handler's answer), each lifecycle as a machine, and the boundary with the approval core on the Mac (DEL-12) drawn before any types. The seven tests are rewritten from the review's assessment, which says for each what would and would not turn red.

## The ruling is changed, 14:27 EST: Central waits for registration; the Mac's announcement stays where it is

Opened by me after the review: `admitted_lane_socket.rs` 30 to 170 and 225 to 255. The successful flush of the announcement is the step that admits the connection (`admit`, `publish_admission`), and the registration exchange reads the admitted connection. Moving the announcement behind the acknowledgement means splitting admission from it and re-pinning about a dozen tests of today's order and its failure paths. That is a large change on the side that already follows the rule.

The side that departs from R45 is Central: it recovers owed notices at the announcement, before the run is registered. **New ruling:** Central recovers notices the way it recovers endings, only for a connection whose run is registered: at the announcement if the run is already registered, and at registration if the Mac has announced notices. That is a few lines in each host's link (`workspace_link.rs`, `workspace_typed_link.rs` on Tokio; the two matching places on Workerd) and one conformance scenario whose expectation changes (a notice offered on a replacement socket that has not registered). The Mac's announcement, admission and its close on a call before registration stay exactly as they are, with every test that pins them.

This removes finding 1 of the review. Findings 2 to 6 stand and are answered by the model I owe before a new plan.
