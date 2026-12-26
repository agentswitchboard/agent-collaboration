# collaboration-central-cloudflare test contracts

This package has one native Rust integration target, `integration/main.rs`,
requiring `test-support`, and no e2e target. Unit tests stay colocated with their
implementation (`src/*_test.rs`).

- `public-template.test.mjs`: the public deployment template keeps its placeholders
  and binds `WORKSPACE_STORE` to its SQLite Durable Object class. Run from
  the root with `node --test crates/collaboration-central-cloudflare/tests/public-template.test.mjs`.
- The non-default `test-support` feature compiles the storage boundary's workerd
  case routes (`/test-support/...`), the moved SQLx driver's scenarios
  (`/test-support/driver/`) and their `StorageCaseObject` and `DriverScenarioObject`
  classes into a
  separate test bundle (`build-test-support/`). The cases themselves live in
  `verification/targets/workerd-central-storage.test.ts`; the production bundle check
  refuses a bundle that carries any of these routes.
- `verification/targets/workerd-approval-store.test.ts` exercises the approvals
  service and its checked statements in the same test-only SQLite Durable
  Object. It restarts Workerd against persisted storage, injects apply
  failures, and records the driver's rows-read count for the Engine index.

The O1 bundle is built with `--features test-support`. The default Worker
dispatches `/v1/organizations/{organization}/link` through the `CENTRAL`
binding. The test bundle adds fixture routes. The separate `link` build
serves the private sign-in routes.

The `machine_link` integration module opens real workerd sockets with signed
machine tokens. It exercises admission, batch replies, renewal, alarm rearm,
delivery and acknowledgement replay, and an owner's revocation of an idle link
over `/ws/web`. The person read cases use the public `/ws/web` route for workspace
lookup and audit pages. They check the distinct permissions and the
organization and machine boundaries. The witness cases
distinguish object eviction and restored attachments
from warm-socket behavior. The production bundle guard excludes the witness
controls.

`machine_link::harness_accounts_rpc` runs the same account history as Tokio
through the production dispatcher. It evicts Central between runs, during
onboarding and after skill sync. The test scans replies, bridge diagnostics
and all logical BLOB and TEXT cells in Central and the workspace store.
Separate control objects must reveal each of the three planted values in
both cell types. Physical storage, PITR and backups remain unobserved.
Use the `harness_accounts` nextest filter with `--success-output final`
to see cell and control counts.

## Modern workspace request integration tests

`integration/main.rs` is the business oracle. Its Rust cases drive typed semantic
requests, fixture controls and actual owning-store reads through HTTP to the compiled
Worker's `CentralObject` and `WorkspaceStoreObject`. The TypeScript bridge at
`support/workerd-bridge.mts` starts the existing pinned loader, reports its
loopback origin, forwards fixture clock/observation commands and closes it;
Rust owns business assertions and signing.

Ordinary bridge mode installs no launcher clock binding, preserving production
request-entry concurrency for the existing Worker cases. Launcher controls require
`--launcher-time-ms <milliseconds>` before readiness. Only that mode installs the
clock binding; each object instance samples it on first touch, then receives live
time pushes. The first-touch outside await is a named test-only difference; it is
absent from ordinary mode and production. A cold object samples the current cell.
Invalid time input is refused before any effect. A mid-push transport failure can
leave time partly applied, fails the run, and has no retry or rollback machinery.

From the repository root:

```sh
pnpm --dir verification install --frozen-lockfile
worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-test-support -- --features test-support
cargo nextest run -p collaboration-central-cloudflare --features test-support --test integration
```

Each case owns one workerd child and private SQLite persistence. Nextest reserves
the existing process-runtime group so these children retain per-case isolation
without competing for all of the host's memory. The bridge's imported loader keeps
the pinned Miniflare/workerd versions. Its default mode refuses external fetches.

Cases cover admission/org/workspace boundaries, caller and actor identities, all
workspace rule families, scoped views/search/paging, persistent logs/redaction,
request replay/expiry, corruption/migration rollback, controlled time, held-turn
races and lost replies after actual apply. Person context is fixture-stamped;
the verified-person sign-in cases use their separate private-link suite below.
Machine-token verification and Router Host admission retain their later-slice
boundaries. The existing generic storage and driver cases stay in the verification
package.

`organization_signin::launcher_controls` drives the actual bridge child over stdin
and stderr: unknown-org observation stays read-only, signed provisioning and renewal
read the shared clock for live and future organizations, and a new bridge process
starts with empty persistence. Raw fixture statements are compared without dumping
their bytes into assertion failures. The existing integration command runs it.
Its machine observation cases drive real approval, supersession, lapse and idle
expiry, then compare both machines and all creation-ordered approval rows over
the same IPC. The machine-login observation case rejects damaged generation and
grant timestamps with unchanged owner snapshots and repaired positive controls.

`workspace_requests::mail` and `::notices` exercise central queue, window, drain and
wake/automation state through real platform alarm callbacks. Test-only controls arm
storage's alarm and observe the callback's persisted receipt; cold cases require a
fresh owner and read the SQL organization stamp before any addressed warmup. Callback
entry/exit alarm readbacks distinguish platform dispatch from transaction rollback.
Fixture stamps do not establish provisioning or signature verification. Delivery,
link reconnect and acknowledgements remain later slices.

The existing direct-mail case also runs `mail::timing_contract`, covering the
five-minute grid, seven-day horizon/expiry, immediate two-session queues without delivery alarms,
shared epoch 15/25/55-minute slots across ten threads and two workspaces, pending policy
changes/reopen, source-specific cancellation and corruption. Its test control
dispatches the real platform callback only when the retained alarm is due on the
injected clock, and records callback count. Empty/later alarms cannot fabricate a
callback. This proves deadline selection and callback effects; it does not advance
the platform wall clock or establish C/D link handover. These assertions reuse
the existing case's workerd process.

`owner_changes` and `backlog_boundaries` drive backlog close/note/reference and
change-row atomicity, replay, late-statement rollback, workspace/stored-value
boundaries, and self-join roles through actual Worker requests and store readback.

The merged owner-change/drain case checks that backlog close and its reference
produce two consecutive changes, both are drained, and replay preserves the cursor.

## Verified organization sign-in

`workspace_requests::organization_signin` sends actual HTTP requests through a
gateway service binding to a separately compiled private-link Worker, then to the
public Worker's owning central object. Real Worker fetch and WebCrypto verify the
Rust fixture's published keys. The storage Worker reads them through the named
`SIGN_IN_KEYS` service binding. The fixture counts private GETs and global
outbound requests separately. Rust owns signing, rotation and business assertions.

```sh
worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-test-support -- --locked --features test-support
worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-link-test-support -- --locked --features link,test-support
cargo nextest run --locked -p collaboration-central-cloudflare --features test-support -E 'test(organization_signin::)'
```

Cases cover stamp and record atomicity, expiry and predecessor checks, current
revision floors, causal races, cold reopen, query-derived alarm activation and
safe refusal observations. Unknown private paths, including the removed signed
`/organization-admin/v1/*` routes, return `404`.
Setup cases create over the public person link: lookup, retained replay, canonical
name collisions, actor and permission checks on replay, ledger expiry, lost-answer
recovery, final-statement rollback and corrupt retained answers, plus facts-only
digest reads outside both time bounds while person decisions stay refused.

`workspace_requests::organization_signin::person_approval_routes` drives list,
read and decide on the Workerd person websocket and checks visibility, deadlines,
authority and retained replies in the owning store. It also observes the removed
approval and organization admin paths at the private Sign-in entry. `machine_link::approval_calls`
checks that a socket decision reaches the registered machine holder and settles
once.

`machine_link::approval_writer_crash_cuts` (V12) kills the workerd process that owns the
store with OS `SIGKILL` for the three governance-side writers: R45 Workspace Bot raise,
R46 collaboration accept, and R47 recorded owner decision. Each case first arranges the
state through the real link and runtime over a persistence directory, then closes that
workerd. A fresh workerd is started on the directory with the sign-in plan's
`approvalCrashCut`, which binds the `TEST_APPROVAL_CRASH_CUT` barrier and has the bridge
report the workerd PID and how that process exits. The test arms the writer's owning
Durable Object through `/test/approval-crash-cut`: Central for R45 and R46, and for R47
the decision's Workspace, because R47's atomic boundary is the Workspace batch. That
object's next non-empty statement batch then holds on the barrier, either inside the open
storage transaction with every statement applied, or after the transaction has
committed. The test kills that PID.

An uncut control is run on a byte copy of the directory. It is imaged with
`sqlite3 .dump` under `PRAGMA query_only = ON` while held at the same cut, answered `204`
so that it continues, and imaged again at its final state. Every dump must have no
`ERROR:` or `/**** ERROR:` line and `COMMIT;` as its last non-empty line. The first read after the kill is taken before
any workerd reopens the directory. It is the first logical SQLite snapshot, not proof
that the crash's file and WAL bytes stay untouched. It must equal the control's at-cut image for every owner, and
before commit the writer's owner must equal its pre-image byte for byte. A retry must
then reach the control's final image, and a replay must write nothing. Each R47 Person
connection adds exactly one `login_used_client_link_jtis` row.

`workspace_requests::organization_signin::entry_boundaries` (M3) sends requests to an
organization's object through the test-only `/test-support/front-door/unmarked/` probe,
which drops `x-central-entry`: the object refuses each link route with an empty 403 and
a sign-in route with 404. The private entry answers an oversized upload to an unknown
path 404 and to a non-POST sign-in path 405, before it reads the body; a sign-in POST
still gets 413.

`workspace_requests::organization_signin::mcp_portal_entry` (DEL-MP-1a M2) proves the
private MCP portal route answers only the private link entry's
`x-central-entry: private-mcp-portal`: an unmarked request gets an empty 403, a
caller-supplied marker on the public Worker reaches no object, a portal call through
the private entry gets its typed reply, a mixed-credential body is refused 400, and the
held Stage 1 calls (`listTools`, `evaluateAndStart`) are refused `unauthenticated`.

`workspace_requests::organization_signin::person_link_edges` runs the same shared
person-link edge oracles as the native host (floor, stamp and deadline refusals at
upgrade, list refusals, a held create keeping the organization turn) and bounds the
Durable Object rows a `/ws/web` workspace page reads. It also runs the shared route
oracles: `workerd_front_door_refuses_before_any_durable_object_call` sends every
refused shape of `/ws/web`, `/ws/cli` and `/link` (query, non-upgrade, wrong `Origin`,
wrong carriage, forged, wrong audience, wrong organization, expired) for an
organization the fixture never addresses, and reads the front door's own count of
object calls (`/test-support/front-door/object-calls/{organization}`, answered without
any object call) as zero after each; then fresh web and CLI bearers are admitted.
`workerd_person_bearer_opens_one_socket_and_its_record_is_pruned` proves a replay is an
empty 401 with no effect, a 503 without standing records nothing, and an expired
record is pruned on the injected clock.
`workerd_web_and_cli_routes_answer_organization_and_approval_calls` proves both routes
answer the five organization calls and the three approval calls, frame after frame.

`workspace_requests::organization_signin::owner_keys` exercises Web-only owner
rotation across object eviction, concurrent stage and activation, and a failed
audit insert that rolls back revocation while still waking the feed.

`workspace_requests::organization_signin::ticket_genesis` exercises first-key snapshots,
ledger recovery, missing provenance and live activation on warm and evicted objects.
The shared receiver verifies the resulting ticket.

`workspace_requests::organization_signin::ticket_authority_edges` runs the same shared
workspace-capability ticket scenario as the native host (`sessions/DEL-23`): issuance,
feed sync for two Routers and two daemons, each fence cutting only its scope, machine and
person isolation, a reconnect snapshot, and a key revocation that woke no feed delivered in
commit order on the next wake. The test bundle's `/test-support/ticket-custody` routes stage
the key one stage interval back on both the object's and the ledger's clocks, then activate
and later revoke it, inside the organization's Durable Object. The same file runs the shared
causal cases (F3): a role change committed while a session is held at the
`afterTicketFeedSnapshot` central point, with the post-commit wakes held through
`/test/hold-ticket-feed-wakes`, is in the catch-up before `Ready` and is not sent twice once
`/test/release-ticket-feed-wakes` lets the wake through; a live stage → grace → retirement
rotation and an emergency revocation, each woken through `/test/wake-ticket-feeds`, reach
open feeds; and, on the C2 witness bridge with the KEK document bound as the Worker's
`TICKET_KEY_WRAP_KEKS` secret, the same Router and daemon sockets carry live pushes after
repeated eviction. A held wake tests replay before the next RPC answer. Legacy markers
and cursors ahead of the log must close with 1011 before a workspace write. A separate
case exercises the Worker attachment limit with full mail, Mac call and ticket ledgers.

The front door verifies bearers on the time the fixture holds each object at: the
last `clock` control it forwarded for the organization, else the launcher clock read
without registering the organization (`https://signin-clock.test/now`), else the
platform clock. Production uses the platform clock; this is a named test-only
difference. `machine_link::person_admission` also proves the front door's 503 with
no object call when sign-in trust is absent or unusable (C2), and that `/person-link`
and every private-entry WebSocket path answer 404.

`workspace_requests::organization_signin::machine_login` drives the actual private
Worker decision binding with exact approval snapshots, BA1 grant ordering and
generation checks, code/receipt deadlines, live renewal and idle expiry, client/
org/installation isolation, and genuine late-record transaction failures.
Only workspace presence is seeded as a labelled precondition; approval/token
effects and audit rows come from the routes. Literal Grant expectations use the
fixed 600-second production policy. Revocation/ABA uses the granted `machine-login-revoke`
control at the existing Worker test-support dispatcher, with real owner-origin
withdrawal records and final-record rollback. It is not fixture SQL revocation,
a production revoke route, or proof of session/connection-close delivery.
The invariant case enumerates six bounded three-login operation sequences and
checks active-row cardinality and its independent generation model after every
step. Engine-only constraint probes separately reject a second enrolled row and
duplicate request/client values under fresh PKs, then accept valid full-row
controls. Planted constraint rows are labelled storage proof, not route effects.
Stored-corruption cases require an empty 503 with unchanged owning rows, then
restore the fixture rows and require a successful Grant.

`workspace_requests::workerd_host::tests` also checks the fixture's control HTTP
connection policy against real workerd. A byte-transparent relay observes upstream
idle EOF and forces its ordering against one next clock POST. Each call runs once;
the oracle uses connection events, without sleeps or relaxed deadlines.

`workerd_host::lifecycle_tests` checks real parent SIGKILL and panic, launcher
panic, the inherited nextest group and real bridge EOF disposal.
The bridge observes EOF as disposal; Rust's sole child owner waits and reaps.
The harness never kills
only the bridge; nextest bounds the whole test process group if disposal stalls.
No nested bridge process group escapes nextest's termination.

Standalone bridges remove Miniflare’s unawaited signal hooks at their one constructor and await disposal before signal exit. In-process TypeScript loaders keep their existing multi-runtime policy. `verification/targets/workerd-bridge-lifecycle.test.ts` permanently holds real SIGTERM disposal at an IPC gate, checks retained listener behavior and child exit, and checks cleanup before a missing-hook refusal. See [the pinned upstream workaround](../../../docs/upstream-workarounds/2026-11-14-miniflare-sigterm-unawaited-dispose.md) for scope and removal evidence.

`support/lifecycle-nextest.toml` belongs only to explicit lifecycle negative
controls. It does not alter normal CI deadlines. The `WORKERD_LIFECYCLE_CHILD`
timeout and leak modes require an operator to retain the emitted exact child PIDs,
check their OS exit and settle the deliberately leaked PID immediately. They are
ignored in ordinary suites. Run the owned negative-control driver from the root:

```sh
pnpm --dir verification exec node tooling/workerd-lifecycle-negative-controls.ts
```

It runs the explicit ignored timeout/leak selectors, fails on missing readiness
or zero matches, and observes workerd exit after timeout. The bridge may remain
an init-owned zombie after group termination. The driver requests SIGTERM for
its deliberate plain Node leak witness and records its PID; an exact OS exit
readback is required before reporting that witness settled.
Worker CI records nextest output in the job log and fails on a
genuine `LEAK` result, including a test that nextest otherwise calls successful.
An always-run `pgrep -x workerd` gate also rejects workerd-only orphans whose
output pipes belong to Miniflare and cannot produce nextest's `LEAK` result.

## Ported alarm-robustness cases

These cases come from the paused reliability branch and mirror the native ones:

- `workspace_requests::mail::alarm_isolation::corrupt_queued_direct_message_does_not_block_timers`:
  an unreadable queued direct message stays untouched while due and later wakes fire
  on the actual platform alarm; no timer attempt record is written.
- `workspace_requests::mail::alarm_admission`: corrupt terminal wake history does not
  block fresh mail, alarm repair or the cold alarm; an unreadable active due keeps
  unrelated mail and re-arms at the next five-minute mark; a shaped legacy wake
  outside current grid/horizon policy still fires once.
- `workspace_requests::mail::request_recovery`: warm Show, generic CreateWorkspace and
  exact replay each re-arm an alarm removed with the `raw-drop-alarm` control; a
  failed completion re-arm preserves the committed answer and its replay.
- `workspace_requests::notices::drain_replay_isolation`: a committed post and its replay
  succeed when its drain is corrupt; the retry belongs to that workspace.
- `engine_drain_origins` checks retirement, damaged projections, the per-kind cap and
  stale attempt cleanup. `queued_cancel` holds a second write across a page boundary.
  Both compare the live owner rows with the indexed due entries.
- `control_clear_race` checks that a newer failure on the same workspace survives.
  The person board socket journey probes the workspace turn before the drain commits.
- `workspace_requests::notices::workspace_outage`: an unavailable workspace store does not
  block another workspace's window or a due wake, and recovers without duplicates.
- `workspace_requests::organization_signin::alarm_recovery`: the private digest binding
  re-arms a missing alarm on the warm owner, and a failed re-arm keeps the answer.
- `workspace_requests::mail::engine_event_support`: shared workerd helpers for the V6, V8,
  V9 and V12 checks (named times from 10:00:00, real alarm callbacks, wake, window, drain
  and probe fixtures).
- `workspace_requests::mail::engine_publication_failures`: V6 on workerd; an unpublishable
  decision rolls the request batch back, the cold handler fails with no later mark, a
  crash mid fan-out redoes nothing, and a dropped or never-published alarm is re-published
  by the next request.
- `workspace_requests::mail::engine_cadence_hour`: V8 and V12.4 on workerd with the held
  clock; an hour without traffic gives exactly the due callbacks, and a request every
  minute needs no callback.
- `workspace_requests::mail::engine_large_batch`: V9 on workerd; 1,000 due probe
  instances in four capped real callbacks 30 s apart, earliest first and once each, at
  most eight in flight; prints batch timings as measurement only.
- `workspace_requests::mail::engine_timing_races`: V12 races on workerd; a held request
  publishes the newer floor and backlog, simultaneous requests run one due batch, an
  eviction repeats nothing, notice units get no look-ahead, and a changed stamp refuses
  every event.
- `workspace_requests::engine_v2_support`: shared workerd V2 helpers (failure record
  reads, mark arithmetic, the held clock, wake and automation requests).
- `workspace_requests::mail::engine_isolation_v2`: V2 on workerd; a corrupt wake or
  automation beside healthy ones fails alone at count 1 with the next mark, retires on the
  next pass and is never visited during the following hour. The plain fixture captures no
  Worker logs, so its observations are asserted in `organization_signin::engine_admin`.
- `workspace_requests::notices::engine_notice_units`: V2 on workerd; a failing drain arms
  its next try on a mark; the workspace's control row gates due batches and request
  drains across an owner reset; a failing request drain keeps its committed answer.
- `workspace_requests::notices::engine_drain_origins`: V2 error origin on workerd; each
  drain-batch outcome forced separately, and the two-workspace mixes.
- `workspace_requests::organization_signin::engine_admin_support`: an organization with a
  workspace, today's timers, the four engine methods through test support, and the
  captured `central engine:` log lines.
- `workspace_requests::organization_signin::engine_admin`: V13 on workerd; health, the
  paged retired list, retry and discard with refusals, retained replies, and the V2
  item observations.
- `workspace_requests::organization_signin::engine_unit_revival`: V2 notice units and
  `engine_source` on workerd; recovery, the restarted 60-day period, retirement, stopped
  while retired, and EngineRetry revival.

The `organization_signin::roster` cases exercise private reads, provisioning order
and public route isolation. On open, a stamped organization missing from the
roster triggers `OrgNotInRoster` before KEK floor synchronization.

`kek_ledger_v6::migration` seeds the original ledger, checks the additive roster
migration and verifies that rollback requires both migration receipts.
The owner key cases check all four Web mutations during a cold ledger outage.
