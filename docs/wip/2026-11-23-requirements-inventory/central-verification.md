# What the central Lead has verified himself, row by row

For the one page the Mac Lead writes. Last updated 05:59 EST, 23 November. Main read: 11bcfe097. "Verified" means I opened the cited lines on main myself. Everything not listed here is a helper's claim that I have not opened.

| Row | Claim | My check | Mark |
|---|---|---|---|
| S1 (central half) | Central's typed Create trusts the Mac's "operator" label | crates/fleet-actor-identity/src/session_service.rs admit_creator: `SessionCreator::RouterOperator {} => Creator::Admitted(Operator)`, no approval | VERIFIED |
| S2 (central half) | The board and mail caller check binds a claimed session to a machine without checking its secret | crates/collaboration-central-core/src/workspace_caller.rs: only `caller.machine_id() != connection.machine_id()` | VERIFIED |
| S3 | An actor row is created for any supplied identity | crates/fleet-workspace-access/src/workspace_actor_identity.rs resolve_identity: lookup, else mint and insert; no registration check | VERIFIED |
| S4 | A direct message is accepted for a session that does not exist | crates/fleet-mail/src/queries/read_enrolled_direct_recipient.sql checks only login_machines.state = 'enrolled'; test `direct_send_admits_an_enrolled_machine_without_a_session_actor` asserts Queued. NOTE: the owner approved this as a TEMPORARY exception for the first proof (messages D6, his words); it must close when sessions exist | VERIFIED, with the owner's dated exception |
| S5 (central half) | A legacy lookup still reads a serialized identity | crates/collaboration-central-core/src/central_request_targets.rs known_session: canonical JSON identity, and a raw unchecked SQL string | VERIFIED (and it is also an unchecked query, T8) |
| A2 | RegisterRun, Raise and Stop answer UnknownCall; Decide and PassOn are not registered link calls; no person route | crates/central-link-call-composition/src/session_dispatch.rs match; step 2 is in build | VERIFIED |
| E2 / T4 (delivery half) | A wake or schedule mail row is never offered to a Mac | crates/fleet-mail/src/queries/read_direct_offer.sql and read_windowed_page.sql: `message_kind IN ('direct','notice','deliveryOutcome')` | VERIFIED |
| E7 / T9 | Central's timing uses chrono, not jiff | no crate manifest in the workspace declares jiff; central crates declare chrono | VERIFIED |
| T7 | Inline uniqueness clauses in central migrations | 0008_machine_allowance_audit.sql:15; 0009_engine_due_entries.sql:12; 0011_actor_identity.sql:29, 30, 35. Two of these (0009, 0011) are units I merged this weekend | VERIFIED, and mine |
| T (checks) | CHECK only for booleans | the only CHECK clauses are `notifications IN (0, 1)` and `redacted IN (0, 1)` | VERIFIED: conforms |
| Messages | Main's receipts differ from his rules | WRONG as first reported: main follows his decisions of 20 and 21 November | CORRECTED |
| E1 | A schedule gets a forced expiry and cannot choose none | crates/fleet-schedules/src/request_plan.rs: `expires_at = fleet_timer_policy::lifetime_end(now)`, refusal `WithinSevenDays` when the first occurrence is later; no request field for none or a time. Duplicate targets: the INSERT keys by a new automation id; I did not open the table definition | VERIFIED for the expiry; duplicate target is from the INSERT only |
| E3 / T5 | Wake states are Active, Done, Disabled | crates/fleet-wakes/src/wake_timer.rs enum State | VERIFIED |
| E4 / T8 | Wake and schedule writes are raw SQL strings, not compile-time checked | crates/fleet-wakes/src/request_plan.rs and fleet-schedules/src/request_plan.rs build `Statement { sql: "INSERT ..." }`. The claim that cancel and disable bypass the transition function I have not opened | VERIFIED for unchecked SQL only |
| E6 | A wake time now or in the past is refused | crates/fleet-wakes/src/timing.rs: `if due_at <= now { ... FutureTime }` | VERIFIED |
| A4 | A losing answer does not get "already decided, by whom" | crates/approval-request-protocol/src/destination_requests.rs DecideReplyWire: SavedDecision, Standing { ending }, NotVisible, Invalid, TooLate, OperationConflict | VERIFIED |

Not yet opened by me (helper's claim): A1, A3, A5, A6 (all four are Mac code: the Mac Lead's); E5, E8; the cancel-and-disable half of E4; T1 to T3, T6, T10.
