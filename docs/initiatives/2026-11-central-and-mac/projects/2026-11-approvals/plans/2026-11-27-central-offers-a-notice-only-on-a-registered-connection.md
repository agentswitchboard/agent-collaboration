# Central offers an approval notice only on a connection whose run is registered (build plan)

The Lead, 27 November 2026. **Status: reviewed twice. Review 1: NOT READY, four findings, all taken (`../evidence/2026-11-27-central-notice-plan-review-1.md`). Recheck: three closed, no new product blocker, one left: the tests after registration could hang instead of fail (`../evidence/2026-11-27-central-notice-plan-review-2.md`); taken below with a recorded decision the tests wait on. Waits for a last look at that one point. Nobody builds from this before a review says ready.** Product base: main `d17154cc7e21b7622f35175641907df774193787`.

## The rules this serves (approvals project, `../design.ts`)

- **R8:** "After each Welcome a Router registers its run on that connection, and central acknowledges it before any approval call is accepted; the Mac counts as connected only then."
- **R9:** "Central keeps it owed until that session's read of the request commits or the request ends, and sends what is still owed again after each reconnect."
- **V4:** "no frame is accepted before the run is registered."
- Link project, Specification R1 and piece 2: a call from central before registration closes the connection. The Mac does that today (`switchboard-central-link/src/link_driver_receive.rs` 310 to 317).

## What is wrong today

Central sends an ending only on a connection whose registered run is the ending's run. It sends a notice on any current connection of the destination's Mac that announced notices, registered or not. Read by me at main:

- `central-link-protocol/src/mac_call_address.rs` 49 to 71, `MacCallAddress::permits`: the ending arm requires `run == Some(&target.router_run)`; the notice arm ignores `run`.
- Every write of a call to a Mac passes that check with the connection's registered run: native `collaboration-central-tokio/src/machine_call_queue.rs` 183 to 197 (choosing the connection) and 337 (starting the write); the Worker `collaboration-central-cloudflare/src/workspace_typed_link.rs` 446 to 464 (`matching_attachment`).
- At the Mac's announcement both hosts start recovering owed notices whether or not a run is registered: native `workspace_link.rs` 351 to 383; the Worker `workspace_typed_link.rs` 126 to 174.
- After a successful first registration both hosts recover owed endings only: `machine_call_queue.rs` `should_recover_after_registration` (314); the Worker's `recover_after_registration` flag (199 to 207); the shared completion `central-link-call-composition/src/approval_delivery.rs` 146 to 211 and 455 to 466.

No Mac announces notices today (production announces the empty set), so nothing is broken in use. The day a Mac announces them, a notice can arrive between its announcement and its registration, and the Mac closes the connection.

The full walk of every path, on both hosts, with the tests that move, is a helper's reading: `../../../evidence/2026-11-27-link-piece-4/central-notices-and-the-registered-run.md`. I opened the places listed above myself; the rest of that reading I have not re-opened and it is named below where the plan leans on it.

## The change, in three parts

**1. One check, applied where the connection is chosen and again where the frame is written.** In `MacCallAddress::permits`, the notice arm also requires that the connection has a registered run (`run.is_some()`). It does not compare the run: a notice is addressed to a session, and the notice's target carries no run.

That check must pass **before the item is claimed for a connection**, with no await between the check and the claim, on both hosts. The two hosts differ today (read by me at main):

| Host | Today | After |
| --- | --- | --- |
| Native (`collaboration-central-tokio/src/workspace_approval_delivery.rs` 96 to 103) | chooses the connection through the registry, which already asks `permits`; then claims | unchanged in order; the new condition arrives through `permits` |
| Worker (`collaboration-central-cloudflare/src/workspace_approval_delivery.rs` 78 to 85) | takes the first open socket with the Mac's tag and claims at once; only later, inside the write, does it ask `matching_attachment` | chooses only a socket whose attachment passes the same check (`matching_attachment`, which is synchronous), then claims. The later checks inside the write stay as they are |

Why this matters, from the review: with the check only at the write, a Worker socket that announced notices and has not registered would claim a fresh notice, be refused at the write, and keep the item marked as finished on that socket. When the same socket then registers, recovery finds the notice still owed but already offered there, and writes nothing. The two hosts would differ, and the notice would wait for another reconnect.

The final checks at the write (the exact socket, the run, the enrollment's authority, the notice still owed and not past its deadline) are kept on both hosts.

The Worker keeps choosing the socket the way it does today: the current open socket for the Mac. If that socket's attachment fails the check, the offer is refused there. It does not go looking for another, older socket that would pass; that would change which socket is chosen, and the write's "is this the current socket" check would refuse it anyway after the claim.

**2. Recovery follows the same condition, so an owed notice is not left waiting.** With part 1 alone, in the order a real Mac uses (announce, then register), an owed notice would not be offered after a reconnect, because nothing recovers notices at registration. (In the other order, registration first and a late announcement, the announcement's recovery would still run.)

| Moment | Today | After |
| --- | --- | --- |
| The Mac announces, no run registered yet | notices recovered | nothing recovered |
| The Mac announces after its run is registered | endings and notices recovered | unchanged |
| The first registration on a connection succeeds | endings recovered, if announced | endings and notices recovered, each if announced |
| Capacity returns on a connection | endings for a registered run; notices always | both only for a registered run |

How the notice recovery at registration is started (corrected after the review):

- **Each host schedules it, after the registration reply is sent, as its own job**, through the same host call the announcement uses today (`recover_approval_notices` on the runtime). It is not added inside the shared completion that recovers endings. Two reasons from the review: the test pause that marks "notice recovery finished" is emitted by that host call and not by the shared helper, so a call placed inside the shared completion would leave the existing tests waiting forever; and one future doing endings and then notices would hold one kind behind the other kind's five-second waits.
- The existing pause that marks "ending recovery was scheduled at registration" keeps meaning endings. A registration that recovers only notices must not raise it.
- Only the first successful registration on a connection starts it: not a refused registration, not a reply that could not be sent, not a repeated registration of the same run on the same connection. A second announcement still closes the connection as today.
- It uses the existing notice query (already scoped to organisation, Mac and enrollment). No new store query.
- "First registration on this connection" is decided **before** the connection's registered run is set, as the ending recovery's condition is today. On the Worker the job needs the Mac's validated authority, obtained the way the announcement path obtains it.
- **One observation for tests, under the test-support feature, on both hosts:** at each successful registration reply the host records its decision about notice recovery, "started" or "not started", and it records it in both cases. Tests wait on that record. Without it, a build that forgets to start the job produces no frame, no attempt and no finished-recovery pause, and a test waiting on any of those hangs instead of failing.

**3. Nothing changes on the wire or on the Mac.** No frame, field or refusal reason. The Mac's two tests of its own phase rule (a notice while registering closes; after registration an unhandled one is refused) keep their expectations.

## What stays

- A notice's address and meaning; who is a destination; when a notice stops being owed (R9).
- A session reading a request it is a destination of: that is a call the Mac makes, on its own carrier, and is not gated by this. The review notes that this carrier admits list, read, decide and pass-on today without the holder's run being registered on the socket; so this piece makes central's **outgoing** notices obey R8 and V4, and does not claim V4 for every incoming approval call.
- Endings, entirely. One side effect to watch and report: notice recovery uses the same query and transaction as before, but running it at registration instead of at the announcement can move **when** a due request is timed out or the applying floor is written. The rules for who gets an ending and how it settles do not change.

## Tests

From the helper's reading, section E (not re-opened by me test by test): these shared scenarios, run on both hosts, today deliver or recover a notice on a connection that never registered, and need the receiving connection to register first. A competing Mac in a scenario needs a run id of its own; reusing the holder's placeholder run would be refused.

| Scenario | What moves |
| --- | --- |
| both owed kinds follow the connection's capabilities | both expected notices move behind registration; the settled-debt leg needs a registered recovery to prove absence |
| live and recovered items have one attempt | the replacement connection registers before its expected notice |
| parent notice: reconnect, not here, ends | each notice-receiving connection registers; the no-notice reconnects register so the recovery they wait on really runs |
| read survives a lost reply; pass notice survives origin loss | the replacement registers, without losing the held-origin interleaving |
| queued notice stops at its deadline | register before the notice is expected at the write pause |
| stale recovery page (read; ending) | register before the first offer |
| pass notice reaches a separate destination; the ten decide-against races | the competing parent registers its own run before the first notice |
| corrupt destination (five cases) | the final recovery barrier moves behind a registration; the no-change snapshot on both sides is kept. Check that registering does not itself move the measured approval floor or hide the corrupt row |
| the notice recovery floor in the production-dispatch rollback case | see below |

The lost-pass case has **two** replacement connections, including the final one that expects no notice; both move. Its first replacement can register while the origin is held before it applies, because that hold comes before the parent's transaction turn; the before-origin-reply interleaving is kept.

**The rollback case needs care** (the review's finding 4). It opens a new, unregistered connection after setting the clock to the prepared deadline, and its expected writes include the timeout and an advance of the applying floor. A registration, even a repeated one for the same run, observes the applying time and can itself persist that floor. So, on the tested connection: register the existing run **without** the notice kind announced, at the sample before the measured time; then set the measured time, arm the pause and the write fault, and announce. Registration then neither starts the job nor moves the floor the case measures, and the announcement (on a registered connection) starts the recovery as before. The assertion must still cut every one of the original writes, the control with no work and no writes stays, and the snapshot baseline is kept across retries.

Where a scenario proves that **no** notice arrives, it must still make recovery run (registered, with the completion barrier it already uses); otherwise it would pass only because of the new gate.

New, in the shared conformance suite, on both hosts:

1. **A fresh notice before registration.** A connection announces notices and holds its registration back. One single notice is committed for a session on that Mac, from a registered holder on another Mac (the suite's cross-machine fixture), with the after-offer counter's baseline taken before the commit. The test waits until that exact offer has run to its end (the counter, with the suite's wait-without-frame pattern), and no frame has appeared; an ordinary exchange is not a sufficient barrier, because it can overtake a detached delivery job. Then the Mac registers.
2. **An owed notice before reconnect.** The notice is already owed when the connection opens. The connection announces first and stays unregistered: nothing arrives, and the debt is shown still owed. Then it registers.

**After the registration, in both tests, in this order, with no wait that can hang:**

| Step | Waits on | If it is wrong |
| --- | --- | --- |
| a | the registration reply | |
| b | the host's recorded decision for that registration (it is recorded either way) | "not started": fails here. This is the build that forgot the job |
| c | the existing recovery-finished pause for that job | the job that was started always reaches it or the socket ended |
| d | nothing: the notice must already be readable on the socket, read without waiting | absent: fails here. This is the Worker build that claimed before checking, where the job runs and finds the item already offered |
| e | exactly one notice, with the exact address and request, after the reply and never before it | |

Test 2 then registers the same run again on the same connection: the recorded decision is "not started", and no second notice. The decision record is what proves "only the first registration starts it"; the absence of a second frame alone would not, because central's per-connection list would suppress the frame even if a second job ran.

There is no third test for "capacity returns on an unregistered connection": with part 1 an unregistered connection cannot claim a notice, a new connection starts with an empty list, endings need the exact run, and a registered connection never becomes unregistered. The state cannot be reached, and a no-frame check on an empty list would pass whether or not the condition was there. The existing witness for capacity returning on a registered connection with a full list stays. The condition is still written into the capacity-return path, for one rule in one place; it is covered by reading, and the hand-back says so.

## Wrong builds (each on a scratch copy, restored, `git diff` clean)

| Wrong build | Must turn red |
| --- | --- |
| the notice arm of `permits` ignores the run, and the Worker chooses without the check | new test 1, before the registration reply: a notice frame |
| the Worker still claims before checking (the rest in place) | new test 1 on the Worker, at step d: the job ran and the notice is not there |
| no notice recovery at registration | new tests 1 and 2, at step b: the decision is "not started" |
| a second registration of the same run starts a second job | new test 2, at its last step: the decision is "started" |
| the announcement still starts notice recovery on an unregistered connection (the rest in place) | Usually nothing on the wire, since the choice refuses. It is not harmless: such a job can still commit a timeout on due work and advance the applying floor, or run an offer that is refused. The recovery-finished pause is reached by this job and, later, by the registration's own job, and nothing in the shared fixture counts them apart. **This wrong build may have no reliable test.** Try it; report what happened; if nothing turns red, say so. It is the one exception to "every wrong build names its red test". The code is covered by reading |

If a wrong build leaves everything green, say so and change nothing.

## Rules

- One pull request, branch `fix/central-notice-waits-for-registration` from main, in the builder's own worktree. **Never a new cargo build folder and never a clone with its own target; before running any tool that builds, read where it puts its target.** `CC=/usr/bin/clang CXX=/usr/bin/clang++`; the signing runner as `AGENTS.md` says. The Worker suite as the repository runs it.
- The same behaviour on both hosts, proven by the shared conformance scenarios. No host-only fix.
- No new table, column, store query or wire change. No Python, files under 1,000 lines, no source-scan or wall-clock tests.
- Commit with `--no-gpg-sign`, never `--no-verify`, no amend, no force. Push the branch; open no pull request.
- Version: central's behaviour toward a Mac that announces notices changes, and no released Mac announces them. No version step unless the repository's release rule reads otherwise for central-only changes; say what you find.

## Stop and tell me when

- any path sends a notice without passing `MacCallAddress::permits` with the connection's registered run;
- recovering notices at registration needs a new store query or a new stored field;
- a scenario cannot register its notice-receiving connection without losing the interleaving it exists to prove;
- the competing Mac's own run cannot be registered in the fixture without a change to the product.

## Proof to send

1. The native suite and the Worker suite for the conformance crate and both hosts (commands, counts, exit codes); both architecture runs; format; clippy with warnings denied on the crates touched.
2. Every scenario whose setup changed, by name, with the one-line reason; every assertion changed, quoted before and after.
3. The two new tests by name on both hosts, and the five wrong builds with what each turned red (the last one may be reported as not caught).
4. Anything in this plan the code contradicts.
