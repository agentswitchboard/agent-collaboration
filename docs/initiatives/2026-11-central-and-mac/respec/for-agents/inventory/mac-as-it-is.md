# The Mac side as it is

Written by the Mac Lead, Monday 23 November 2026, 22:18 EST. Read from `origin/main` at `cb82bc654`, not from design pages. Each claim says how it was checked. "Not traced" means I read the names and not every path tonight.

Read `../what-the-owner-said-2026-11-23.md` first. Open pull requests, branches and builders are in `mac-open-work.md`.

## 1. The one fact

**No message has gone from one Mac to another.** The Router on main starts none of the code below. The only part of it the Router uses is the list of sessions on this Mac (`crates/codex-router-host/src/recipient_session_inventory.rs` and its Codex and terminal siblings).

Checked: `git grep` for the message crates under `crates/codex-router-host` and `crates/codex-router-cli` on main returns only the recipient inventory files.

## 2. Words

The owner's words are **outbox** and **inbox**. The code and older pages say "custody" for the outbox and inbox logic. That name is the Leads' invention and he asked what it was. Use outbox and inbox. The crate `switchboard-message-custody` keeps its name until he rules on a rename.

| Word in code | What it is |
| --- | --- |
| custody | the outbox and inbox logic |
| lease | the sign-in token the link is allowed to use, and its renewal |
| lane | the part of the connection that carries message writes and their replies |
| front | the handle a tool calls to reach the outbox and inbox; it refuses with a reason when the link is not running |
| unit | the one object that builds the parts and stops them in order (branch only) |

## 3. The crates, their jobs and sizes

Nine crates. Lines counted on main: code excludes tests; tests are `*_test.rs`, `tests/` and `test_support`.

| Crate | Its job, in its own first line | Code | Tests | Depends on (ours) |
| --- | --- | ---: | ---: | --- |
| `switchboard-machine-core-store` | SQLite storage for the machine identity, outbox and inbox | 4,134 | 6,638 | workspace-ids, workspace-model |
| `switchboard-machine-enrollment` | Sign-in for a machine and ownership of its credential | 2,595 | 4,404 | router-clock, workspace-ids |
| `switchboard-machine-enrollment-store` | Ordered reads and writes of the enrollment row and the encrypted refresh credential | 1,838 | 2,428 | core-store, machine-enrollment |
| `central-link-client` | Pure rules for the link: what to send next. No I/O | 1,770 | 1,508 | central-link-protocol |
| `switchboard-central-link` | The socket: connect, read, write, retry, renew | 4,124 | 5,859 | central-link-client, central-link-protocol, state-machine-core |
| `switchboard-link-lease` | Gives the link its token from enrollment; reports a retired token | 766 | 1,525 | central-link, central-link-client, machine-enrollment |
| `switchboard-message-custody` | Outbox and inbox logic | 5,814 | 10,355 | core-store, central-link-client, central-link-protocol |
| `switchboard-message-system` | Start and stop state machine for all of the above. **Used by nothing** | 1,115 | 1,742 | state-machine-core |
| `switchboard-central-link-test` | Tests only: the Mac parts against a real test central | 0 | 4,601 | all of the above |
| **Total** | | **22,156** | **39,060** | |

### The division, as four concerns

| Concern | Rules, no I/O | Does the I/O | Changes when |
| --- | --- | --- | --- |
| Stored data | none | `machine-core-store` | a table or stored form changes |
| Who this Mac is | `machine-enrollment` | `machine-enrollment-store` | sign-in or the credential changes |
| The connection | `central-link-client` | `central-link` | the wire or the retry rule changes |
| Messages | none; inside custody | `message-custody` | an outbox or inbox rule changes |

`link-lease` is glue between "who this Mac is" and "the connection". `message-system` starts and stops the rest.

The owner said the number of crates is not the problem; he does not understand this division. **He has not ruled on it.** Known weaknesses are in section 8.

## 4. Stored data

One SQLite database per Router, in the Router's state folder. Three tables. Read from the five migration files in `crates/switchboard-machine-core-store/migrations/`.

| Table | One row is | Columns |
| --- | --- | --- |
| `outbox_items` | one request this Mac is sending | `request_id` (UUIDv7, also the receipt id), `caller_json`, `payload_json`, `item_state`, `flush_at_ms`, `expires_at_ms`, `outcome_json`, `created_at`, `updated_at` |
| `inbox_messages` | one message this Mac is keeping for a session | `message_id` (central's UUIDv7), `message_json` (cleared after hand-over), `delivery_state_json`, `expires_at`, `created_at`, `updated_at` |
| `machine_identity` | this Router install; exactly one row | `machine_id` (UUIDv7), `enrollment_generation`, `enrollment_json`, `enrollment_sealed` (encrypted credential), `created_at`, `updated_at` |

Times are whole milliseconds. There are no CHECK constraints and no triggers. States are validated in Rust.

## 5. Every lifecycle, and whether it is an explicit state machine

The owner's rule (19 November, repeated 23 November): every lifecycle uses the state machine library, `state-machine-core`, with a transition table, the shared checker and generated histories.

Checked: which crates name `state-machine-core` in `Cargo.toml`, and where `state_machine_core::` is imported in code.

| Lifecycle | Where | States | On the library? |
| --- | --- | --- | --- |
| The connection | `central-link/src/link_policy.rs` | `LinkPhase` | **Yes** |
| The message lane on a connection | `central-link/src/admitted_lane_policy.rs` | `LaneState` | **Yes** |
| Start and stop of the whole message system | `message-system/src/machine.rs` | Observing, Opening, Running, Quiescing, Faulted, ClosedWithOutstanding, Closed | **Yes**, but nothing runs it |
| **An outbox row** | states in `core-store/src/outbox_item_state.rs`; transitions spread over about 22 files in custody | InOutbox, Sent, SentAnswerLost, Resent, Answered, Refused, NotSent, Unconfirmed | **No** |
| The once-a-minute flush | custody `outbox_flush.rs`, `flush_clock.rs` (`FlushEvent`, `FlushEffect`) | hand-written | **No** (its own event and effect types, not the library) |
| **An inbox row** | `core-store/src/inbox_store.rs` | on main: Pending, Completed, NotRequired | **No** on main. Pull request 411 replaces it with a machine on the library |
| Link client rules | `central-link-client` (`ConnectionState`, `ClientEvent`, `ClientAction`) | hand-written events and actions | **No** (not traced) |
| Enrollment of this Mac | `machine-enrollment` (`EnrollmentMetadata`: Empty, Active, Ended) | three | **No** |
| Sign-in on a device (poll until approved) | `machine-enrollment` (`DevicePollSchedule`, `PollAnswer`) | not traced | **No** |
| Token renewal and retirement | `machine-enrollment` (`RefreshCompletion`, `RetirementStatus`), `link-lease` (`StartedWork`, `FinishedWork`) | not traced | **No** |
| The enrollment store's worker | `machine-enrollment-store` (`WorkerProgress`, `WorkerCompletion`) | not traced | **No** |

Three of eleven are on the library. The two that matter most to a message, the outbox row and the inbox row, are not on main.

### The outbox row, as the states are written

```
InOutbox ──claimed for sending──► Sent ──central answered──► Answered | Refused
   │                               │
   │                               └─answer lost──► SentAnswerLost ──claimed again──► Resent ──► Answered | Refused
   │                                                      │                              │
   └─15 minutes, never left──► NotSent                    └──────15 minutes, left but unconfirmed──► Unconfirmed
```

This drawing is from the enum and its comments. The transitions have **not** been traced file by file; a builder was asked on 23 November for that table with a file and line per transition (`mac-open-work.md`, outbox reading task).

## 6. The wire

One websocket from a Mac to central, through sign-in's address. The frame types are central's crate, `central-link-protocol`; the Central Lead's inventory owns them.

What the Mac does on it today:

| On the socket | Mac side |
| --- | --- |
| Open, Welcome, heartbeat, renew the token on the socket | built |
| Message writes: a batch of requests, central answers each | built |
| Offers: central offers a kept message, the Mac keeps it and acknowledges | built |
| Receipts ("kept", "seen") back to the sender | built |
| The Mac announces which calls from central it can answer (pull request 406) | built; solves a problem that does not exist while both sides ship from one repository |
| **The Mac calls central** (create a session, answer an approval) | **not on main.** A branch exists (`feat/mac-call-lane`) |

A frame is at most 1,048,562 bytes of text. It is checked when a request is submitted, when a batch is packed, and when the socket writes.

## 7. What works, and how that is known

| Claim | How it is known | Not known |
| --- | --- | --- |
| The Mac parts keep a message, send it, and return receipts against central | Automated tests in `switchboard-central-link-test`: the real link driver, the outbox and inbox logic and a real SQLite store against an in-process central on one manual clock; and the same over simulated TCP with frames delayed, dropped and reordered | Never run inside a Router. Never run against the deployed staging central |
| Token renewal on the socket, expiry, revocation, replacement | The enrolled lease journey in the same test crate, with a fixture sign-in | Never against real sign-in |
| Main is green | The hosted checks passed on `cb82bc654` | One Router test (`provider_native_skills::native_selected_refusal_...`) failed once on pull request 410 and is being rerun; two builders report Router fixture failures on their machines that they reproduced on unchanged main |
| A Mac can enroll | Not on main. Pull request 410 adds the command; its production path to real sign-in has never been run | everything |
| A session is told about a kept message | Not on main. Pull request 411 | everything on main |
| An agent can send | Not on main. Branch `feat/message-send-and-status` | everything |

Separate from all of this: the Router's existing messaging between sessions on one Mac (the tools agents use today: `message_send`, `message_inbox`, pushes) works and is in daily use. How the new outbox and inbox relate to it, and when one replaces the other, was not checked tonight.

## 8. What is wrong, and what to rip out or reshape

Ordered by how sure I am. Nothing here is decided; the owner rules.

| # | What | Why it is wrong | What I would do |
| --- | --- | --- | --- |
| 1 | The outbox is about 22 procedure files with no state machine | His rule. Each review finding added a file where a transition belonged | One machine per outbox row on the library, with its table. The files become one driver |
| 2 | Two things start and stop the parts: `message-system` (on main, unused, 1,115 lines) and `message-unit` (branch, used) | Only one should exist | Two views, not settled. The unit's builder: delete the unit's hand-written start and stop and drive the real parts from the state machine, because that one follows his rule and two owners would drift. Mine on 23 November: the unit is the smallest thing that starts a link. His rule points to the state machine; the unit's real-resource adapters and tests are kept either way |
| 3 | The name "custody" | Hides that it is the outbox and inbox | Rename; consider two crates, outbox and inbox |
| 4 | The stop, join and exit protocols added on 23 November (pull requests 407, 408, and 409 unmerged) | They exist only so a supervisor can stop each part. No supervisor runs | Keep what the simple unit uses; remove the rest when item 2 is settled |
| 5 | The link lease's "only one holder" part | The Router already holds one instance lock per state folder (`codex-router-host/src/host_singleton_authority.rs`) | Keep "give the link its token"; drop the exclusion. Not traced fully |
| 6 | The Mac announces what calls it can take (406) | One repository, one version, nothing deployed | Delete when the link has one request mechanism |
| 7 | Two kinds of call on the link | The Mac can send message requests but not ordinary calls, so "ask central for a token" needed its own lane | One request mechanism. Central Lead's row 2 |
| 8 | Custody knows wire frame types (it depends on `central-link-client` and `central-link-protocol`) | Message rules and the wire change together | Decide with item 1 |
| 9 | The enrollment row lives in `core-store`, its logic in two other crates | One table, three owners | Decide with the division |
| 10 | Reserve-then-commit admission and the retained run group in custody (408) | Built from review findings about code nothing called | Re-judge against the simple unit |
| 11 | Eight refusal reasons on the front | More cases than a tool caller can act on | Collapse after the first message runs |
| 12 | A policy test that says which crate may enable test fixtures (`workspace-architecture-check`, the "BD1" rule) | A scan standing in for a boundary; his words on 23 November: boundaries are crates | Bring with the division |
| 13 | Enrollment, sign-in polling, token renewal and the store worker are lifecycles without machines | His rule | One at a time, after the outbox |

What I think is the right size and would keep: the three tables; durable outbox and inbox; "a notice is never written twice, even across a restart"; the frame size limit; one organization per Mac; the real-central and simulated-network tests.

## 9. What was wrong in how the Mac Lead worked

1. Built parts, not a path.
2. Let reviews design the system: accepted about 40 findings nearly wholesale, including cases that cannot happen.
3. Did not re-read the owner's rules before ruling: state machines, "no machinery before basic function", "the least each side must know".
4. Used names he never said.
5. Divided work by builder and crate instead of by what works afterwards.
6. Ruled an interim "trust the reported sender" against his written rule, then withdrew it.
