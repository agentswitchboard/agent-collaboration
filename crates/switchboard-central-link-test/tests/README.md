# Native Central link integration

The Turmoil lease case in `integration/simulated_link/mac_calls.rs` observes acknowledgement, clear and expiry frames from the Router approval bridge on its registered run.

The integration target uses Central’s public fixture and the Mac driver’s loopback constructor to prove Welcome, on-socket renewal, expiry, revocation, and replacement against the real Tokio server.

The custody journey joins the real admitted driver to in-process Tokio Central and a real Mac SQLite store on one manual clock.

The first-message journey uses two message systems, one native Tokio Central, and one manual clock. Each Mac's enrollment is written directly into its store with a fixture bearer. Tests enter at the real message-system port with fixture-admitted sessions, below the service and MCP/CLI. They check acceptance, keep, a scripted managed notice, Seen, and acknowledgement. The other cases check restart during a notice, reads after the delivery window, and acknowledgement before notice. The recipient directory and notice writer are fixtures. PR 411's Host fixtures and the owner's watched run cover the ACP Claude step separately.

The simulated link cases run the same Mac driver, custody and SQLite stores against
Central's real Axum router over Turmoil TCP. They inspect the simulator's queued
TCP segments to delay or drop a selected WebSocket frame and model connections
that reset or outlive their requests. The existing fixture supplies the signed
enrollment and JWKS service.
The receipt resend case drops the answer to a committed delivery and Seen batch,
then checks replay, reply correlation and length, one handover, and final
confirmation on the replacement connection.
It replays an earlier request's answer through the replacement connection and
checks that its old correlation is refused. The stale-connection completion guard
is exercised separately at the [custody inbox boundary](../../switchboard-message-custody/tests/integration/inbox_custody.rs#L453).
The reopen case drops the custody worker and driver while the receipt is owed
and checks the same receipt after opening the persisted store and a fresh link.

Registration cases also decode frames from the native Central socket's byte
stream. They hold the acknowledgement independently of later heartbeat and
renewal traffic and check custody across minute boundaries, registration
failures, reconnects, and a full inbox intake.

The C5 transcript case observes one empty capability announcement before an
ordinary request and reply on both the original and replacement sockets. The
`simulated_link::mac_calls` cases join the real driver and real native Central
over Turmoil TCP to prove announced `DeliverEnding` delivery and answers,
`AnswerLost` with no late reply on replacement after a cut, owed-ending recovery
under a fresh correlation with a single effect and durable settlement
(`received_by_holder`), and `NeverReached` for unannounced kinds.

The `simulated_link::renewal_simulation_cases` cases renew a Mac's enrollment
through the real sign-in client (its HTTP transport, 30-second sign-in wait and
answer decoder), refresh owner, lease source and SQLite enrollment store, then
dial the real Central over Turmoil TCP. Central approves the store's own machine
id, and a scripted Sign-in on a loopback socket keeps one refresh-token family
with a configurable replay window. A small adapter at the store boundary records
an HTTPS origin for the loopback one, because the store accepts only HTTPS. The
cases check that an answer held past the sign-in wait converges on the replayed
rotation, that a replay window shorter than the 60-second retry ends the
enrollment, that a revoked family ends it and its key is never leased or dialed
again, that transient unavailability and cut requests recover without a restart
or a lost secret, and a 16-seed sweep of fault schedules. Sign-in's actual replay
window is validated on the `switchboard-public` side. The rig records every link
status the driver publishes through a witness the status channel wakes inside
each send, so a fault overwritten within one driver turn is still seen.

The `simulated_link::transient_status_cases` cases run the same rig against
Sign-in answering 429, 500, 501, 502, 503 or 504 with an empty, HTML or 70 KiB
page (R46): 429 and every 5xx are transient. The dial loop waits the named
`Retry-After` (at least one second) or 30 seconds and never faults. A rotation
whose answer was lost converges on the same successor when the backed-off retry
lands exactly on the inclusive edge of a 300-second replay window and retires the
enrollment one second past it.
`400 invalid_client` retires the enrollment; a `403` whose body claims
`temporarily_unavailable`, a malformed `200` and an oversized `200` fault the
link without another request.

The `simulated_link::welcomed_renewal_cases` cases run the same histories on an
already welcomed socket. A renewal meeting 503 or 429, with a short, long or
absent `Retry-After`, keeps serving until the existing deadline and asks again
only once both the deadline and any named retry have passed. A renewal whose
rotation answer was lost holds the socket to its deadline; the redial's retry
then lands exactly on the replay window's edge and keeps the same successor, or
one second past it and retires the enrollment.

The `custody_cases::recovery_cases::eviction_simulation_cases` cases evict the
socket repeatedly while a status call's answer or a delivery offer is in flight,
and check one settlement per call, the evicted connection's fence, a stale answer
released while a replacement call reusing its correlation still waits for its
own held answer, backoff and re-Welcome on the injected clock, one canonical
message per request, and exactly one receipt and one confirmation per message.
A 16-seed sweep combines partitions, repair, held frames and evictions mid-call,
mid-write and mid-offer.

The enrolled lease journey drives the real refresh owner, lease adapter, Mac enrollment SQLite store and Central's signed revocation route. Its sign-in grant and loopback address are supplied at the fixture boundary. The adjacent enrollment cases run lease mapping and settings publication against the same real store with an injected Keychain.

The rotation restart cases hold credential writes across a driver panic, the five-second lease stop and the restart delay. They check that the replacement driver joins one refresh, persists its result and connects, and that final close stops a pending rotation.

The message-system journey starts unenrolled, writes enrollment through a second store on the same SQLite database, connects to real Central and sends through the outbox and inbox. It uses one manual clock to drive polling, autonomous driver recovery and enrollment ending. It holds the driver's join to prove the drain order. Two close cases check that retiring the initial read or retry leaves the database unopened.

The `board_notice_sigkill` case pauses the production `compare_and_set_board_notice_handoffs` claim transaction after `update_delivery` and immediately before `commit()`, kills the owning custody process with OS `SIGKILL`, verifies exact byte-for-byte `Waiting` pre-image equality via strictly read-only SQLite reopen before recovery, and confirms restarted custody hands the notice once to durable `completed` state.

`inbox_receipts::receipt_work` counts SQLite instructions at fixed open work and checks startup recovery.
`inbox_receipts::receipt_history` compares frames and stored outcomes with a full-read model on two copies of the file, including the first frame after an attachment upgrade.
