# Link project · piece 3 · A session or an approval can call central, and learns exactly how the call ended

Written by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026, 21:47 EST. Base: product main `3c8dd21f1620c25b78f4c8f4de67593f070e6c83`.

## Governing sources (read these; they win over this plan where they differ)

- The link project's Specification `../specification.html`: R5 (a call ends as exactly one of five), R6 (when a connection ends each unanswered call ends then; none is carried over), R9 (a reply that does not fit settles nothing), E5 (call), E8 (refusal).
- Its Program Design `../program-design.html`: the verdict on the unmerged call lane (the row for `feat/mac-call-lane` under "What we take, what we change, what we cut"), the table of frames before "registered", and the table "When things go wrong, for calls" (`#failure`).
- The plans and reviews of pieces 1 and 2 beside this file, for how the driver, the registered signal and the fence work on main today.

## What exists, read by the Lead

| Thing | Where | What it is |
| --- | --- | --- |
| The unmerged call lane | Branch `feat/mac-call-lane`, one commit `56b56700d` on `5675aa0a2` (23 November); 22 files, +1,471/−56. **Never reviewed.** | `switchboard-central-link/src/central_call_lane.rs`: a handle with eight slots and `call(call, deadline)`; an admission gate that is unavailable, open for one connection, or "enrollment ended". `central_call_policy.rs`: a declared state machine per call (offered, writing, written, settled) and the outcomes (answered, refused before apply, not sent with a reason, answer lost, contradicted, enrollment ended). `link_driver_calls.rs`: the driver's side. `central-link-client/src/ready_lane.rs`: `CentralReplyExpectation::from_call`, which matches a reply's variant and target for ten call kinds. Tests against native central |
| The driver on main | `switchboard-central-link/src/` after pieces 1 and 2 | Registers the run itself on each connection; publishes "registered" for the exact connection; `LinkLaneHandle::handoff` refuses custody's work until then; a call from central before registration closes the connection |
| The pinned dependency tables | `crates/workspace-architecture-check/tests/integration/central_link_dependency_policy.rs` (`CLIENT_NORMAL`, `DRIVER_NORMAL` and the rest) | The exact edges the client, the driver and their tests may have |

## What this piece is, in one paragraph

Bring the call lane to today's main, corrected in five ways the design names, and give callers one typed way in that ends every call in exactly one of the five ways of rule R5. No session or approval code calls it yet; those are other projects' pieces. This piece ends with the lane proven against native central.

## Assignment

- Task guidance: **Designed Outcome**. Span: **Cross-domain** (the link client, the driver, the message system's way in, the joined tests).
- Not a merge or a rebase of the branch: it predates pieces 1 and 2. Re-apply its files on today's driver, reading each against what main has become.
- **No new dependency edge** in `central-link-client` or `switchboard-central-link`, and no change to the pinned tables. The pinned policy file has no outbound table for `switchboard-message-system` (the plan's first version said it had; it does not). The message system already depends on `central-link-protocol`, the driver and `router-clock`, and the layer policy allows those. None of the client, the driver or the message system may gain a direct edge to `fleet-rpc` or `fleet-identity-protocol`: what they need from those (building a request, wrapping and taking a reply, the request-dependent reply checks) comes through a Rust-only addition to `central-link-protocol`, which already has that edge. Write in your entries which existing edges you used. If the piece needs an edge that is not allowed, stop; do not edit a policy.

## Rules added by the plan review (they win over the sections below where they differ)

The review is `../../../evidence/2026-11-25-reading-and-checks/review-link-piece-3-plan.md`: not ready, seven findings. The Lead checked findings 1, 2, 3, 5 and 6 in the code (the branch's `central_call_lane.rs:30-135, 200-240` and `link_driver_calls.rs:55-170`; main's `link_typed_calls.rs:265-284` and `session_lifecycle_rpc.rs:33-125`) and accepts all seven. Read the review whole; its file and line references are part of this plan. What each adds:

**A. A fitting reply is one that is valid for the request that was sent (R9, finding 1).** Matching the call kind and the echoed target is not enough.
- `CreateFleetSessionRpc` and `EndFleetSessionRpc` on main are `CorrelatedRpc`: they define `reply_context(request)` and `check_reply(context, reply)`. Build that context from the request before the request moves to the writer, and keep it with the waiting call.
- Run the check **before** the waiter is removed or the caller is woken. A reply that fails it (wrong kind, wrong target, or invalid for this request) leaves the call waiting, and one bounded diagnostic is recorded. The diagnostic keeps no request, no raw reply and no credential: a create reply can carry a session secret.
- The other seven Mac work calls are `IndependentReplyRpc`: kind and target are their whole check.
- A frame that cannot be decoded, or that travels the wrong way, keeps today's codec policy from piece 1. This piece does not add recovery for it. (Lead's decision; reversible.)

**B. Who decides an ending: admission, or the connection that owns the call (R5, R6, E8, finding 2).** The earlier sentence "enrollment ended before a write is refused by the link" was wrong for a call the link had already accepted.

| The call was | What happened | It ends as |
| --- | --- | --- |
| never accepted | submitted when the link is not connected, or the enrollment has ended | **refused by the link**, with the link's state at that moment and the valid move |
| accepted, provably never written | its connection ended (an ordinary cut, a terminal close, a settings switch, a shutdown), or its deadline passed | **not reached** |
| accepted, written or possibly written | its connection ended, or its deadline passed, with no fitting reply | **answer lost**, with that connection's ending cause |
| written | central's typed refusal arrived on the connection that wrote it, inside the deadline | **refused by central** |

- The ending cause and the state shown come from the **owning connection**, captured when the call ended. By the time a caller reads its result a newer connection may be up; that must not change the answer.
- A central refusal carries a correlation and a reason only. It settles a written call on the socket that read it. If the old socket read it before retiring, the result stays "refused by central" even if the waiting task resumes after the replacement. If the replacement won first, the call ended on that retirement and the late refusal is ignored. A later "is this still the current connection" check never rewrites a settled answer. `AuthorityLapsed` is advisory: the socket's close or the refresh decides the enrollment's state.
- The per-call machine needs the transitions the branch lacks, among them an enrollment ending while a call is being written.

**C. "Never written" needs proof for this frame (finding 3).**
- Before the writer: removal from the queue for the matching connection, a full lane, or a frame that cannot be encoded prove it.
- During a write: only the frame's own untouched result, or a cancelled write with zero bytes accepted and the staged output quarantined. One accepted byte makes it "possibly written", and with no usable reply that is answer lost.
- The branch decides this only on paths that run code. If the driver's future is dropped, `CallCompletion::drop` knows one event, "lost", so a zero-byte call can come out as answer lost. Give the call writer its own completion owner for the frame, able to read the fence after the write is cancelled.
- Every way a connection ends goes through one retirement path for its calls: normal close, loss, shutdown, settings switch, delivery stall, a refused lease. Main's publication of the run gate and of status, and custody's drains, still happen when calls are pending. `finish_socket`'s rule against flushing a discarded frame on close stays.

**D. What pieces 1 and 2 established stays (finding 4).**
- Registration's reply path stays in `link_driver_receive.rs`, including a mismatch while its exchange is pending. A registration reply must never be routed into the call table.
- Both paths that decode a call from central keep their "registered" check. Do not bring back the branch's "admitted" check there.
- Custody's separate admitted and registered checks, its locked hand-over of the connection, and intake of saved messages while unregistered stay as they are.
- The lane's gate uses the driver's exact publication and withdrawal of "registered" for one connection, at both submit and at dequeue-and-write. Intake closes before accepted entries are drained.
- Main added `UntouchedCommand::RunNotRegistered`; the branch's mapping has five arms and lacks it.
- The branch's fixtures wait for "admitted"; they must drive registration before an ordinary call.

**E. A deadline and a slot have one owner at every moment, including while another write holds the writer (finding 5).** The branch keeps offered calls in a channel and watches deadlines only for written calls: eight short-deadline calls submitted during a custody flush all sit in the channel past their deadlines, and a ninth is told "busy".
- Acceptance, the first-byte boundary and the ending are one ordered sequence per call. A newly accepted call's deadline is watched from acceptance, also while the writer is busy with something else.
- An expired queued call is removed or made unwritable; its queue place and its slot are freed **before** its caller is woken.
- Expiry is exclusive at equality. A call ends once, by reply, expiry or retirement. A caller that stops waiting does not hand its call to another connection, and leaves no orphan.
- A renewal that is due goes before a call: a call does not start a write inside the existing renewal window when the renewal is ready. Say in your entries how both lanes' reply deadlines run during a partial or blocked write.
- "Does not delay custody" means: the Mac's writer keeps making progress while calls wait for replies, and the lanes take turns between writes within a bound. Central reads one request at a time per socket and answers it before the next; that stays.

**F. Which calls the lane carries (finding 6).** There are **17** registered calls on main: "register this run" (the driver's own), **nine Mac work calls** (raise, stop, list approvals for session, read approval for session, decide approval as session, pass on approval, create, bind and end session), and **seven person calls** that central never dispatches for a Mac.
- The typed way in for sessions and approvals offers the nine. A caller cannot build a registration or a person call for this lane: make that a matter of types, not of a refusal at submit.
- Adding a variant to `CentralCall` must fail to compile until production code classifies it as the driver's, Mac work, or person-only: an exhaustive match that the lane really uses, in a module that denies `clippy::wildcard_enum_match_arm`.
- The Verification Design's "a person call from a Mac gets central's wrong-target refusal" is a negative control through the test carrier, not through the typed way in. A Mac call for the wrong organization is the real central refusal reachable through the nine.

**G. Proof added (finding 7).** In the Proof section below.

**H. Two rulings on the Verifier's challenge of 25 November, 22:03 EST** (its file: `tmp/2026-11-25-link-piece-3/entries-verifier.md` in the Verifier's worktree).

1. *A typed close from central does not interrupt a write that is in progress.* Main's write branch does not read the socket while it writes, and this piece does not change that. So the proof drives a terminal close only against calls that are queued or already written and waiting for a reply. The "staged with zero bytes" and "partial write" states are crossed with a local cancellation, a transport failure, a deadline and a shutdown.
2. *What "refused by the link" carries, and when it is read.* It carries the message system's published observation, `MessageSystemObservation { status, reason }` (`crates/switchboard-message-system/src/status.rs`, `status_reason.rs`), read **once**, in the same step that refuses the submit; not read again afterwards. From the status, by one exhaustive match, a valid move:

| Status at the refusal | Valid move |
| --- | --- |
| `starting`, `connecting`, `registering`, `restarting`, `registration_failed`, `fault`, `enrollment_unreadable` | **wait**: the Router brings the link up by itself; ask again when it is connected. The reason says what it is waiting on |
| `not_enrolled` | **enroll this Mac** |
| `enrollment_ended`, `enrollment_mismatch` | **enroll this Mac again**; the reason says who ended it |
| `run_retired`, `stopping`, `stopped` | **none for this run**: it takes no more calls |

3. *(22:11 EST, on the Implementer's step 4 question.)* The gate's withdrawal and the published observation are two publications, and the published one can still say `connected` for a moment after the gate has closed. The refusal does **not** publish anything: the interpreter stays the only writer of the published status. The refusal builds its own observation in the refusing step, with the same projection function, from the supervisor's current state and the **gate's own state**: a gate that is closed for an ended enrollment gives `enrollment_ended` with the stored ending, or "ending pending" when it is not stored yet; a gate that is closed for any other reason never reports `connected`: if the projection would say `connected`, the refusal says `connecting` with no reason. A later read of a newer generation never rewrites a refusal already given.

`connected` is never in a refusal: when the link is connected a submit is accepted, and a full lane is "not reached". Make the refusal's status a closed type that cannot hold `connected`. `enrollment_unreadable` is listed as "wait" because the supervisor keeps polling in that state (`ObservationPhase::Polling`); if your reading of the supervisor shows it does not recover by itself, stop and tell the Lead. For a call that was accepted and then ended, the cause comes from the owning connection, captured at its retirement (rule B), not from this table.

The Verifier's other points (delay the typed caller's continuation after the old outcome is chosen and test a stale attempt against a same-number waiter on the new connection; keep the registration's correlation distinct from work correlations, also for refusals that carry no shape; drive the invalid create and end through real receive progress with the original deadline and a redacted diagnostic; hold replies at the driver's reader, not by stalling native central; an answered session call and an answered approval call through the typed way in) are accepted as written and are part of the Proof section.

## The independent code review at `a924015da`, 25 November, 23:26 EST: not ready; one must-fix, two should-fix, one note; all accepted

The review is `../../../evidence/2026-11-25-reading-and-checks/review-link-piece-3-code.md`. It finds the seven plan findings closed or closed in part, no way to write a call twice, and no false "not reached". What is owed before merge:

1. **A work write must not turn a scheduled renewal into a disconnect** (must fix; rule E's "a renewal that is due goes before a call", and R4). A call offered one tick before the scheduled renewal passes the check, stages its frame, and is cut off at the renewal tick; the work branch then closes the socket, and the renewal that was about to happen never does, although the lease was still valid. Both byte classifications at the cut-off are right and stay. Do not let a call start a write that cannot finish before the scheduled renewal: leave room for the bounded write, and defer the call until the renewal has gone. Add the boundary case with the raw-writer fixture: work offered just before renewal; the lease is renewed on the original socket ahead of the deferred call; the call is then written and answered after the old expiry. The existing test (renewal already due before the call is offered) stays.
2. **Do not publish on the registered watch while holding the call queue's lock** (should fix). A caller of the lower-level lane that holds a read of the registered watch and then submits can deadlock with a retirement that holds the queue's lock and waits for that read. No shipped caller does this, and the typed port reads a different watch. Fix the lock order, or make the combination impossible at the interface, and keep admission and retirement decided in one step for the exact connection.
3. **Two endings need a test that would catch their wrong build** (should fix). A caller that stops waiting while the driver lives: for a queued call, with the clock held before its deadline, its slot is reused and its frame is never written; for a call being written, its slot is freed when the write is disposed of. A settings switch while a call is staged with zero bytes, and with one byte: the ending follows the bytes, with the cause "settings changed".
4. **Note, accepted as it is:** the model tests cover the successful transitions in both directions; a reply that does not fit is filtered before the machine and is proven at the receive path, not in the model. Say that in the state-machine comment so the next reader does not look for it in the table.

**Version:** the review finds nothing a user sees changes while nothing calls the lane. The Lead's decision: no version step for this pull request, as for the first harness part.

## The five corrections, and the way in

1. **The lane opens at "registered", not at the welcome.** Its admission follows the registered signal for the exact connection and closes when that connection ends. Before then a call is not sent.
2. **It never carries "register this run".** Only the driver registers. Callers cannot build it for this lane (rule F).
3. **It knows every call.** Seventeen on main: one registration, nine Mac work calls, seven person calls (rule F). The reply expectation covers the nine by an exhaustive match with no catch-all.
4. **A reply that does not fit settles nothing.** A reply with a correlation the lane is waiting on but the wrong kind or target, or one that is not valid for the request that was sent (rule A), is recorded and the call stays open, until a fitting reply arrives or its time limit passes; then it ends as answer lost. The branch's "contradicted" outcome goes; the wrong reply is kept only as a bounded diagnostic a test can read.
5. **The time limit runs while a call waits.** A call still waiting to be written when its deadline passes ends "not reached" at that moment, not when the driver next looks at it. A call that was or may have been written ends "answer lost" at its deadline.
6. **The typed way in**, in `switchboard-message-system`, for sessions and approvals. One call, one result, a closed set:
   - **answered**: the typed reply for that call;
   - **refused by central**: central's reason (`LinkCallRefusal`);
   - **refused by the link**: the link's status at that moment and what would make the call valid (wait for "connected"; enroll again; and so on), as a closed enum with its valid move, in the same style as the harness contract's refusals;
   - **not reached**: provably never written (the lane was full, the deadline passed while it waited, the frame could not be encoded);
   - **answer lost**: written or possibly written, and no fitting reply.
   The lane's own outcomes map onto these five by one exhaustive match, following the table in rule B: the lane's outcome must keep "never accepted" apart from "accepted and withdrawn unwritten", and keep what is known about the write, because the outer match cannot recover either.

## State machines

The per-call machine stays a declared state machine and gains what corrections 4 and 5 need (a deadline event in each phase; a misfit reply that changes nothing). The lane's admission gate (unavailable, open for one connection, enrollment ended) is a second small declared machine, not three hand-set values. Both get model tests in both directions of their transition tables, as the run gate has.

## Proof (the Verifier challenges these before the build and observes them after)

Against native central through the real driver, in the existing joined test crate, with the clock injected:

- **Each of the five endings**, each from a real cause: a fitting reply; a typed refusal from central; a call asked before registration and one asked after the enrollment ended (refused by the link, with the status and the valid move); a call that waits past its deadline unwritten, and one submitted when all slots are taken (not reached, and central received nothing); a call written and then the connection cut, and one written whose reply never comes before the deadline (answer lost).
- **Never twice.** After a cut and a reconnect, central's receive record shows each call's frame at most once, and nothing from the old connection is written on the new one (R6).
- **A reply that does not fit.** Right correlation, wrong kind; right kind, wrong target; a correlation the lane is not waiting on: each settles nothing; a fitting reply afterwards still answers the call; without one the call ends answer lost at its deadline; the misfit is recorded.
- **Driven through the typed way in** of the message system, not the raw driver handle, with the exact state and valid move asserted for each "refused by the link".
- **Both orders around a cut.** An old reply or refusal held through the cut and the new registration settles nothing on the new connection; an old ending that was ready before the cut stays that ending. The old call's frame count is read on both sockets.
- **Not valid for the request.** A create reply and an end reply with the right kind and target that fail `check_reply`: each settles nothing; once followed by a fitting reply (answered), once by the deadline (answer lost).
- **Was it written?** For a call: never staged, staged with zero bytes, a partial write, a completed flush; each crossed with a deadline, an ordinary cut, a terminal close, and the driver being shut down or dropped. Zero bytes ends not reached; any byte ends answer lost. Main's custody fixture for cancelled writes (`write_cancellation_test.rs`) already has the transport controls.
- **A slot comes back on time.** Hold the writer with another write; submit calls while it is held; advance the injected clock past their deadlines; they end not reached and a new call is accepted **before** the writer is released; after release nothing late is written.
- **Renewal first.** A renewal due across the old expiry is written ahead of a waiting call, and the connection keeps working (R4).
- **Registration cannot be sent through the lane**, and central receives no second registration. A person call sent through the test carrier gets central's wrong-target refusal; a Mac call for the wrong organization gets central's refusal through the typed way in.
- **A new call cannot be forgotten.** Shown at the type boundary, not by a runtime test: a catch-all arm added in place to the classifier fails clippy in that module. Keep this evidence apart from the runtime cases.
- **Registered, exactly.** A call submitted on a welcomed, unregistered connection is refused by the link and central receives nothing for it; after the acknowledgement the same call goes.
- **Custody is unaffected.** Eight calls in flight do not delay a message batch or a receipt, and the reverse; the existing suites of the link and custody crates and the Host's integration target pass with assertions unchanged.
- **Wrong builds these must fail:** the lane opening at the welcome; a misfit reply settling the call; the deadline checked only when a call is taken up; a call re-written after a reconnect; the registration carried by the lane; every cut reported as answer lost; a partial write reported as not reached; a reply checked for kind and target only; an expired queued call that keeps its slot until the writer is free.

## Ending checks

- `cargo fmt --check`; `cargo clippy --all-targets -- -D warnings` and `cargo nextest run` on each touched crate; the joined link tests; **the whole `codex-router-host` integration target, the collaboration runtime's tests and the CLI's link test** (they use the link; a Host fixture broke in piece 2 because this line was missing); the architecture check and the cycle ratchet. Counts and exit codes in the hand-back.
- Hosted checks run on Linux only. Name any test your host cannot run (macOS-only, or refused by a sandbox); the Lead runs those.
- **No new build folder**: build only in your worktree's normal `target/`; wrong builds are applied in place and restored; nothing is run from `target/` unsigned.
- No file over 1,000 lines. No source-scan test. No wall-clock waits. No Python. No change to a wire format or to stored data. The repository is public.

## Stop and return to the Lead when

- a correction needs a change to the wire protocol, to central, or to a pinned dependency table;
- the driver on main cannot give the lane the registered signal or the first-byte evidence without changing what pieces 1 and 2 established;
- a call's "not reached" cannot be proven (the frame may have been written) in a case the plan lists as not reached;
- an existing test's assertion would have to change.

## Release

No caller exists yet. The plan review notes that the lane still adds a fourth turn to the shipped driver's writer, so "nothing a user sees changes" is to be rechecked against the real diff. The Lead decides the version at merge.

## Order of work

1. The Rust-only addition to `central-link-protocol` (rule A, rule F): the nine-call type, the classifier, the reply check built from a request. With its own tests. Report to the Lead.
2. The per-call machine and the lane's gate as declared machines, with model tests (rules B, E).
3. The lane on main's driver (rules C, D, E), with the write-evidence cases.
4. The typed way in, in the message system (rule B's table), and the joined proofs against native central.

The Verifier challenges the Proof section and rules A to F before step 2, and sends the challenge to the Lead and the Implementer. The Implementer starts step 1 at once; it does not wait for the challenge.

## The reviewer's recheck at `f37e96d0c`, 26 November: ready

Report: `evidence/2026-11-25-reading-and-checks/review-link-piece-3-code-recheck.md`. All four findings closed; no regression in the nine-file correction. The lock order is judged from structure (Tokio's watch holds its write lock around the closure; the queue mutex is taken second on both paths); no forced two-thread test is owed. Implementer 750/750, Host 254/254, ratchet 1/1, four wrong builds fail; Verifier 187/187.

Hosted checks at this head: one job failed on a Host test this change does not touch (`setting_with_no_waiter_never_reaches_the_offer_record`, "unexpected wire request"; from part one of the harness contract). Rerun; the link Verifier is asked whether it is a product race or a test artifact. The merge waits for a green run.

**Merged**, 26 November, 00:04 EST: PR 448 squash-merged as `6c5147fabd1be66d178c661841285173b9573158` after the rerun went green (11 hosted checks pass). No version step. Nothing released.
