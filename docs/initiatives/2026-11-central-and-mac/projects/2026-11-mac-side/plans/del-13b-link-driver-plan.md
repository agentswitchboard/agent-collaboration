# DEL-13 part B: the link driver, up to "welcomed"

Written 22 November 2026 by the Mac Lead. It carries out build step 3 of
`../del-13-mac-connection.html` (fourth revision): dial, welcome, heartbeat, token renewal, the closes,
and the link's state. Typed calls and run registration are step 4 and are NOT in this part, because
central's own handling of typed calls (central-path DEL-16) is not on main. The design decides; where
this plan and the page disagree, stop and tell the Mac Lead.

Why the page reads as it does: the independent review and its confirmation, in the Mac Lead worktree,
`tmp/2026-11-22-del-13-design-review/review.md` (sections 1, 2, 4, 5, 6) and `confirmation.md` (points
1, 4, 6), and the two Leads' answers in `tmp/2026-11-22-mac-link-driver-input/`
(`central-lead-closes-and-renewal.md`, `central-lead-link-half-read.md`,
`answers-after-design-review.md`). Source facts: `input.md` in that folder. Central's machine login is
on main at `773ad8fb2`: the typed closes (`central-link-protocol/src/link_close.rs`), renewal
(`link_renewal.rs`), the welcome with central's time and the link's deadline.

## What this part delivers, and what it cannot yet

A driver that, given a lease source and a dial address, dials central, is welcomed as this machine,
keeps the link alive, renews its token on the open link, handles every ending the design names, and
reports its state. It ends at "welcomed, not yet registered": with no registration call, the link is
never "connected", and no user is given a handle. That is correct for this part, not a gap to paper
over: nothing may mark the link ready, and no test may pretend it is.

Inputs it does not own, each behind an interface it declares, with a fake in tests:

- **The lease source**: "a lease that is good now", "a lease newer than version N", "central ended this
  enrollment" (organization, machine, enrollment). The real one is the enrollment crate (part A, in
  build on another branch); this part does not depend on that crate yet.
- **The dial address**: an origin and a path with the organization filled in. The real one will come from
  sign-in's discovery answer; here it is an input.
- **The machine id** and the organization: inputs.

## Structure and its invariants

| Crate | Change |
| --- | --- |
| `central-link-client` (exists) | Extended, with its existing tests kept passing unchanged in name and body. It gains: the checked welcome's central time and link deadline handed to the caller; the welcome limit armed by an explicit "dial started" input instead of at `Connect`; an explicit outcome for an attempt (`Retry`, `EnrollmentEnded { cause }`, `Fault { kind }`) replacing the single "refused" park for those cases; backoff that is NOT reset by a welcome but by an explicit "ready" input (so step 4 can reset it on an acknowledged registration; in this part nothing sends it, and a test shows repeated post-welcome failures keep growing the wait); the close code read as a type. Its existing message frames (Deliver, Receipts, renewal reply) keep working |
| `switchboard-central-link` (new) | The driver: one task owning the socket; an explicit state machine for the link (`NotEnrolled`, `Connecting`, `Welcomed`, `Fault`, `EnrollmentEnded`; `Connected` is declared and unreachable until step 4); the read loop, the write loop, shutdown; token renewal with its own correlation; the two clocks |

Allowed edges for the new crate: `central-link-client`, `central-link-protocol`, `workspace-ids`,
`router-clock`, `state-machine-core`, the repository's HTTP client for the WebSocket upgrade, Tokio.
If the HTTP client cannot carry the upgrade in a shipped build with the features the workspace enables,
STOP and tell the Mac Lead with the evidence; do not pick another WebSocket crate on your own.

Invariants, each with a named test that fails at an assertion on its wrong build, all on the injected
clock in elapsed time:

1. **The welcome limit starts at the dial**, not while a lease is still being fetched.
2. **At the dial:** unauthorised leads to exactly one "newer lease" request and one more dial; a second
   unauthorised with that newer lease is `Fault`, with a long wait, never `EnrollmentEnded`; busy is a
   wait and another dial; a malformed address is `Fault` until corrected; an upgrade followed at once by
   a close as Revoked or Inactive with no welcome is `EnrollmentEnded` with that cause.
3. **A welcome is accepted only** for the current attempt and for this machine.
4. **Two clocks.** Lease usability (from the lease) and the link's deadline (from the welcome, and from
   each renewal central accepts). The deadline moves only on central's matching renewal answer. A refused
   renewal keeps the last confirmed deadline and does not end the enrollment. When the deadline passes
   without a renewed one, the link closes and dials again. Moving the wall clock forward or back grants
   no time and causes no burst of lease requests.
5. **Renewal is on the open link**, before the deadline, with a fresh lease; an answer for an earlier
   attempt extends nothing.
6. **Final endings.** A close as Revoked or Inactive ends the enrollment: the lease source is told with
   the organization, machine and enrollment, and nothing dials again until a new binding appears. A
   close as Expired is a new lease and a new dial. A "refused for good" from the lease source ends it
   the same way.
7. **Heartbeat.** Two real probes each left unanswered for its window cause a reconnect; a probe that
   was never sent is not counted.
8. **Backoff** grows across failed attempts up to its cap and is reset only by the explicit ready input.
9. **No secret leaves.** The bearer appears only in the upgrade request's authorization header to the
   dial origin; never in a log, an error, a status, or a URL. A test searches everything the driver
   emitted for the exact token the fake lease source issued.
10. **Shutdown** closes the socket, ends the task, and leaves no timer running.

## Slices

1. **The link client's extension**, with its old tests untouched and new tests for each changed
   transition (welcome limit start, attempt outcomes, backoff reset only on ready, typed close).
2. **The link state machine**, pure, with generated orders (Hegel) against an independent model for
   invariants 2 to 8.
3. **The driver** against a scripted peer (a local WebSocket server in the test that plays each dial
   answer, welcome, heartbeat silence, renewal answers and each close), for the orders a real server
   cannot be made to produce.
4. **The driver against the real central** running inside the test, in ONE new test crate of its own:
   connect and be welcomed as the machine; renew across the old deadline; be closed as Expired, as
   Revoked, as Inactive. Central's crates may appear only in that test crate's build. Read how central's
   own integration tests start the server (`crates/collaboration-central-tokio/tests/integration/workspace_link/`)
   and what they fake; if the pieces you need are private to central's tests, STOP and tell the Mac
   Lead what would have to be made public and where, rather than copying them.
5. **The build rule**: both crates' allowed edges, declared and resolved, by kind and by feature, from
   Cargo metadata, with a negative case per guard; central's server crates refused in the shipped graph
   and allowed only in the one test crate.

## Rules for the builder

All Rust through the signing runner; narrowest scope; check free disk before each wide build and stop
under 20 GB. Closed tagged unions; errors as Rust enums; no panics outside tests; files under 1,000
lines; names say what the thing is; a doc comment on every public type saying what it is and who makes
its values, and none on a type that has a published schema. No wall-clock waits; no source-scan tests;
every new test shown failing on its wrong build. Nothing from before the change-over is read. Commit
`--no-gpg-sign`, never `--no-verify`, no amend, no stash, no force. No push, no pull request until the
Mac Lead has read the branch. No version bump: nothing a user sees.

## Hand-back

`tmp/2026-11-22-del-13b-build/handback.md` in the build worktree: head; per slice the commands, counts
and exit codes; each invariant with its test and its wrong-build output; the exact list of what changed
in `central-link-client` and why each existing test still passes untouched; the dependency lists by
kind; what could not be done as written; what was not run.

## Ruling of 22 November: the socket library

The builder found that dialling through the HTTP client needs `reqwest-websocket` 0.5.1, which brings
`async-tungstenite` and an older `tungstenite` beside the 0.29 the proxy ships. Ruled by the Mac Lead: the
driver uses `tokio-tungstenite` 0.29 directly (the workspace dependency, features `connect` and
`rustls-tls-webpki-roots`); `reqwest-websocket` is not promoted to a shipped dependency. The bearer goes
in the upgrade request's Authorization header; the shipped constructor requires `wss`; only a 101 answer
is accepted, and 401, 503 and 400 are read as the design's dial outcomes. A test-support-only
constructor accepts a literal loopback `ws` address and nothing else, and is unreachable from the shipped
build. This replaces "the repository's HTTP client for the WebSocket upgrade" wherever the plan says it.
