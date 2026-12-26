# Central Tokio tests

Run this package's tests with nextest:

```sh
cargo nextest run --profile ci -p collaboration-central-tokio --features test-support
```

Integration cases run under nextest with one process per test.
`integration/main.rs` (binary `integration`, requires the `test-support` feature)
proves this host's side of the storage boundary on real SQLite files (Verification
O1), with a test-only `widgets` schema from `collaboration-central-core`'s
`test-support` feature and one injected clock that moves only when a case moves it:

- `central_object_batches`: one object's file — a later guard failure rolls the
  whole batch back; Unique, ForeignKey, NotNull and boolean CHECK errors map to
  their `ConstraintKind` and roll back; `SetFromQuery` keeps the alarm from the
  batch's own rows, a rolled-back batch leaves it, and NULL clears it.
- `workspace_store_calls`: central's calls to a workspace store, made as
  `TokioWorkspaceStores` makes them — ids minted from the held clock keep mint
  order in one batch; a migration failing on its second statement leaves no
  partial schema and `_sqlx_migrations` unchanged.
- `request_pause_seam`: the pause points and write turns — a second request waits
  for the turn and reads the first one's write; a crash at a held point keeps
  exactly what the store had applied.
- `harness_accounts` exercises the Switchboard harness router below socket
  admission. Real Central and workspace SQLite files hold enrollment keys,
  usage snapshots, public ceremony state, and declarative skills. A controlled
  Mac transport counts deliveries and loses selected answers. The suite checks
  refusals, stale enrollment, concurrent claims, expiry, restart, page cursors,
  corrupt rows, ciphertext scans, and query plans with SQLite VM step counts.
  Run `cargo gc nextest run -p collaboration-central-tokio --features test-support --test integration --success-output final harness_accounts`
  to include the raw query plans and generated case counts.
- `workspace_link::harness_accounts_rpc` runs the shared account scenarios on
  authenticated machine and person sockets. It reopens the host from disk
  between runs, during onboarding and after skill sync. It scans replies and
  both SQLite stores (including WAL and SHM), with controls in copies of the
  file bytes. The native test peer signs challenges and seals a synthetic
  secret. The same filter above selects both layers.

Run: `cargo nextest run -p collaboration-central-tokio --features test-support`.

- `runtime_crypto_ports` (pq/DEL-01): the aws-lc-rs ML-DSA-65, AES-256-GCM seed
  wrap and HMAC-SHA512 adapters run `collaboration-central-conformance`'s
  `crypto-port-vectors` suites. Every expected answer is pinned and independent of
  aws-lc-rs (Node WebCrypto, the spike's workerd signatures, RFC 4231); each case id
  must appear exactly once and pass. SPKI and seed-form PKCS#8 come from a separate
  synthetic aws-lc-rs key pair, never from the adapter's handle.
- `kek_ledger_v6`, `ticket_key_lifecycle_v7`, `sealed_storage_v5`,
  `sealed_storage_v5_cache_f2`, and `ticket_custody_stateful_pbt` (pq/DEL-01):
  real `<root>/kek_ledger.sqlite`, real `<org>.sqlite` org stores with automatic
  `org_kek_commit_floor` open-sync, real `aws-lc-rs` ML-DSA-65 and AES-256-GCM
  seed wrap, `TicketKeyOwnerCache` invalidation-epoch anti-resurrection, atomic
  lifecycle transitions + `central_revocation_log` appends, 3-phase guarded
  issuance under serialized transaction contention, raw SQLite/WAL/SHM storage
  scans with positive controls, and a Tier 3 stateful generated Hegel campaign
  (`ticket_custody_stateful_pbt`) checked against an independent reference oracle
  with campaign-recorded reachability assertions.

- `alarm_publication_order`: holds an older real commit before alarm publication,
  then forces a newer batch to queue or expose the forbidden commit order. It covers
  set/set, clear/set and set/clear, with alarm readback compared to stored rows.

- `workspace_requests`: the modern org-scoped request owner on approved central and
  workspace SQLite schemas. Cases cover live credential allowance, org isolation,
  pure-rule dispatch, views/search/inbox/read marks, actor identities, atomic role
  replacement, dependency walks, status closure, reference/link/backlog/log rows,
  cached success/refusal/no-op and 24-hour expiry, corruption rejection, clock-behind
  reopen, and causal write-turn races. Fixtures own their temporary host roots;
  fault writes use the actual owning file through the existing test-support store.

- `owner_changes` and `backlog_boundaries` cover atomic backlog close/note/reference
  and change rows, replay, late-statement rollback, workspace and stored-value
  boundaries, and self-join roles with real post admission.

- `workspace_requests::mail`: central queue replay/expiry, typed senders and bodies,
  wake/automation lifecycle, finite and late schedules, actual injected-clock driver,
  interrupted alarm publication and earlier-deadline ordering, transaction rollback,
  timestamp bounds and sign-in stamp identity on startup. Fixtures seed the stamp;
  provisioning and signature verification remain slice 4.
- `workspace_requests::notices`: addressed and role activity joins session windows,
  stored shared epoch 15/25/55-minute cadences, cancellations, explicit non-session skips/inbox retention,
  workspace-turn races, independent uniqueness, before/after commit recovery,
  cross-workspace deadline isolation and position-based progress after clock rollback.

The existing direct-mail case also runs `mail::timing_contract`: five-minute and
seven-day admission boundaries, aligned relative schedules, immediate two-session
queues without delivery alarms, shared epoch slots across ten threads and two workspaces, pending
cadence changes and reopen, source-specific cancellation, stored-value rejection,
expiry, and idle/safety-alarm checks. It observes deliverability through the typed
non-destructive queue read and the actual injected-clock alarm driver. Link
handover and acknowledgements remain outside this package's timing proof.

The merged owner-change/drain case checks that backlog close and its reference
produce two consecutive changes, both are drained, and replay preserves the cursor.

- `organization_signin` (requires `test-support`, Unix): modern private sign-in
  routes through `OrganizationSignInLink`, real reqwest/ring verification and
  loopback JWKS publication, with the owning SQLite files and one `ManualClock`.
  Cases cover stamp initialization/repeats/renewals and competing writers,
  invalid and cold-damaged statements, retired-key refresh, floor delivery,
  post-sample org-turn linearization, and the first real stamp activating a
  pending wake through the native alarm owner. The removed signed
  `/organization-admin/v1/*` routes answer exactly as unknown routes.
  Shared signers live in `collaboration-central-conformance`'s non-default
  `signin-test-support` feature. Setup cases exercise workspace creation over the
  person link, non-null lookup, retained operation replay, ledger expiry, lost-answer
  recovery, shared canonical name uniqueness, atomic directory/ledger/audit writes,
  and stored stamp facts outside both time bounds without admitting a person.

- `organization_signin::person_approval_routes` drives list, read and decide on
  the person websocket and checks visibility, deadlines, authority and retained
  replies in the owning store. `workspace_link::approval_calls` checks that a socket
  decision reaches the registered machine holder and settles once.

- `organization_signin::person_link_edges` runs the shared person-link edge
  oracles: upgrades refused for a wrong subject, a policy-digest mismatch, a
  stopped, deleted or unstamped organization, and at each bearer deadline
  (admitted one millisecond before); a list refused without `organization:view`
  or over a corrupt directory row; and a held create that keeps the organization
  turn while a floor revision waits. It also runs the shared route oracles: every
  malformed, cross-origin, wrongly carried, forged, foreign-audience,
  foreign-organization or expired request on `/ws/web`, `/ws/cli` and `/link`
  gets its empty 400, 405/426, 403 or 401 with no owning row changed; one bearer
  opens one socket (a replay is an empty 401, a 503 records nothing, and the
  record is pruned at the bearer's expiry on the injected clock); and both
  person routes answer the five organization calls and the three approval calls
  (approvals/D1, D5) through the client-type policy.

- `organization_signin::router_ticket_reads` joins the Router's real clients to this
  Central (`sessions/DEL-23`, F1): `switchboard-central-link`'s link driver with
  `switchboard-ticket-authority`'s receiver, and `switchboard-session-read-service` over
  a real session log. The feed becomes ready and a Central-issued ticket reads; losing the
  link cuts a held page and an idle follow at once; a fresh link resyncs and only a ticket
  admitted in the new session reads; removing the Member cuts both again through the push.
- `organization_signin::daemon_ticket_reads` is the same journey for the daemon (F1):
  `central-person-link-client`'s `PersonTicketAuthoritySubscription`, signed in as the
  Member through the real sign-in relay, opens its own person link for the target machine
  and drives the same receiver and read service; dropping the subscription is the link loss,
  and a new subscription is the fresh authenticated resync. Both journeys share the
  read service's `test_support::OneSessionReader`. Each file also revokes the signing key
  during an active follow (F3): the revocation's own wake cuts a held page and an idle
  follow, with no later change needed. `daemon_ticket_reads` also runs the real Router and
  daemon receivers side by side through a delayed key stage (PQ contract §5): with every
  post-commit wake held, a second key is staged and activated and signs the Member's ticket;
  after both receivers have had every turn a live push gets, both refuse that ticket as
  `UnknownKeyId` while the first key's ticket still reads; releasing the held wakes alone
  delivers the publication, and both then admit and read under the same ticket. Its child
  module `daemon_ticket_reads::staged_snapshot` is V22's snapshot-cut case on both real
  receivers: after the same held-wake `UnknownKeyId` phase, both reconnect, each new session
  is held after its snapshot, and a third key is staged and activated inside both cuts with
  its wakes held. Each catch-up carries it before `Ready`, so a ticket under it admits and
  reads on the first try; releasing the delayed notifications leaves both on the same
  session, and a pass-through recorder in front of each real gate shows the third key's
  stage and activation were pushed exactly once per session.

- `organization_signin::owner_keys` checks Web-only owner rotation, live feed wakes,
  lost answers, concurrent writes, both genesis orders and floor changes during a call.
  `owner_keys_pbt` checks 32 generated histories against an independent lifecycle model.
- `organization_signin::ticket_genesis` exercises initial staging, replay and demand
  recovery, the activation boundary, live delivery and ticket verification. It also
  forces overlapping issuance, failed provenance writes and terminal key states.
  A mature snapshot stays staged. An open store issues with its ledger closed.
- `organization_signin::ticket_genesis_pbt` checks 48 Hegel histories against an
  independent model using SQLite, the native ledger, an injected clock and real
  envelope and signature operations. Every step checks the key, provenance,
  event sequence and reservation count. A separate race holds both writers
  after reservation and requires a single committed stage and a clean loser.
- `organization_signin::ticket_authority_edges` runs the shared workspace-capability
  ticket scenario (`sessions/DEL-23`) over the real person and machine links: a person
  is issued a ticket; two Routers and two daemons sync the authority feed and admit it
  through `fleet-signin`'s receiver; each fence (membership epoch, allowance generation,
  person revision, key revocation) cuts exactly its scope; one machine and one person
  never see the other's authority; a daemon that reconnects finds a change made while it
  was away in its snapshot; and a key revocation whose commit woke no feed is delivered
  in commit order on the next wake. The host's custody stages and activates the key.
  The same file runs the shared causal cases (F3): a Manager → Operator role change
  committed while a session is held after its snapshot, with every post-commit wake held,
  is in the catch-up before `Ready`, so the first read already refuses the old epoch, and
  the released wake sends nothing twice; and a live stage → grace → retirement rotation
  followed by an emergency revocation reaches open Router and daemon feeds. The runtime's
  `AfterTicketFeedSnapshot` pause point and its feed-wake hold place each race. A Member
  readable in 161 workspaces on one machine, all set up through the real calls, is refused
  `WorkspaceScopeTooWide { readable_count: 161, max_per_ticket: 160 }` when asking for every
  workspace (never a truncated ticket); an explicit pair issues a ticket the Router admits;
  and at exactly 160 the unselected request issues all 160.

- `organization_signin::mcp_portal_entry`: the private MCP portal route on the
  owner-only sign-in listener gives the same typed replies as workerd: a poll for an
  unknown operation, a mixed-credential body refused 400, and the held Stage 1 calls
  refused `unauthenticated` (DEL-MP-1a M2).

- `organization_signin::machine_login`: the real private device/token decision
  routes, exact immutable three-field approval replies across reopen, both BA1
  grant orders, generation-stable active repeats, code and receipt boundaries,
  idle renewal/expiry, client/org/installation isolation and late-record rollback.
  Workspace rows are explicitly seeded only as directory preconditions; no
  approval, token, actor or change-record result is fabricated. Grant expectations
  name the fixed 600-second production policy. Owner revocation/ABA uses only the
  approved closed core test-support dispatcher, with real-store owner-origin
  multi-record rollback. No public revoke API or connection-close proof is implied.
  The invariant case enumerates six bounded three-login operation sequences,
  checking one-enrolled and the independent generation model after every step.
  Separate raw-row constraint probes carry the historical second-enrolled and
  duplicate-request/client engine checks, with fresh PKs, rollback snapshots and
  valid control inserts. These planted constraint rows are not login journeys.
  Stored-corruption cases require an empty 503 with unchanged owning rows, then
  restore the fixture rows and require a successful Grant.
  Observation cases read actual machine/approval projections, refuse corrupt
  generation or grant-time fields without writes, then repair only setup and
  require the original complete observation.

Ported from the paused reliability branch (alarm robustness):

- `workspace_requests::mail::alarm_isolation::corrupt_queued_message_does_not_block_due_wake`:
  an unreadable queued message stays untouched while the due wake fires and the
  alarm moves to the later wake; no timer attempt record is written.
- `workspace_requests::mail::alarm_admission`: corrupt terminal wake history does not
  block fresh mail, alarm recomputation or cold startup; an unreadable active due
  keeps unrelated mail and re-arms at the next five-minute mark; a shaped legacy wake
  outside current grid/horizon policy still fires once.
- `workspace_requests::mail::request_recovery`: warm Show, generic CreateWorkspace and
  exact replay each re-arm a physically missing alarm on the same runtime; a failed
  completion re-arm preserves the committed answer and its replay.
- `workspace_requests::mail::alarm_startup`: one organization with a corrupt identity
  does not block a healthy organization's host reopen, in either creation order.
- `workspace_requests::notices::drain_replay_isolation`: a committed post and its replay
  succeed when its drain is corrupt; the retry belongs to that workspace.
- `engine_drain_origins` checks retirement, damaged projections, the per-kind cap and
  stale attempt cleanup. `queued_cancel` holds a second write across a page boundary.
  Both compare the live owner rows with the indexed due entries.
- `control_clear_race` checks that a newer failure on the same workspace survives.
  The person board socket journey probes the workspace turn before the drain commits.
- `workspace_requests::notices::workspace_outage`: an unavailable workspace store does not
  block another workspace's window or a due wake, and recovers without duplicates.
- `organization_signin::alarm_recovery`: the private HTTP digest route re-arms a missing
  alarm on the warm owner, and a failed re-arm keeps the digest answer.
- `workspace_requests::mail::engine_event_support`: shared native helpers for the V6, V9
  and V12 checks (named times from 10:00:00, the held-clock event driver, wake, window
  and probe fixtures).
- `workspace_requests::mail::engine_publication_failures`: V6 on the native host; a
  post-commit publication failure keeps the rows and the previous alarm, the upper range
  has no mark and arms nothing, a restart mid fan-out redoes nothing, and a dropped alarm
  is re-published by the next request.
- `workspace_requests::mail::engine_large_batch`: V9 on the native host; 1,000 due probe
  instances in four capped batches 30 s apart, earliest first and once each, with at most
  eight units in flight; prints batch timings as measurement only.
- `workspace_requests::mail::engine_timing_races`: V12 races on the native host; a
  publication built before a newer claim uses the newer floor and backlog, a claim waits
  out a decision's publication, simultaneous events run one due batch, notice units get no
  look-ahead, and a changed organization stamp refuses every event.
- `workspace_requests::engine_v2_support`: shared native V2 helpers (failure record
  reads, mark arithmetic, wake and automation requests, and a `tracing` capture of the
  native `EngineItemFailed` log lines).
- `workspace_requests::mail::engine_isolation_v2`: V2 on the native host; a corrupt wake
  (target, due time, state) or automation (timing rule) beside healthy ones fails alone
  at count 1 with the next mark, is observed, retires on the next pass and is never
  visited during the following hour.
- `workspace_requests::notices::engine_notice_units`: V2 on the native host; a failing
  drain arms its next try on a mark, never its past drain time; the workspace's control
  row gates due batches and request drains across a restart; a failing request drain
  records against the unit and keeps its committed answer.
- `workspace_requests::notices::engine_drain_origins`: V2 error origin on the native host;
  workspace-store outage, central outage, rejected, uncertain, unique-constraint and
  guard-failed drain batches each take their own outcome, and the two-workspace mixes keep
  CentralDown first and a committed workspace committed.
- `organization_signin::engine_admin_support`: an organization with a workspace, today's
  timers and the four engine methods exercised through test support.
- `organization_signin::engine_admin`: V13 on the native host; EngineHealth lists every
  kind, the retired list pages in attempt order, retry and discard with their refusals,
  and retained replies.
- `organization_signin::engine_unit_revival`: V2 notice units and `engine_source` on the
  native host; each unit recovers by itself, restarts its 60-day period, retires at 60
  days, stays stopped and returns only by EngineRetry; a retired source is never read.

## Machine link and self-hosted central

The `workspace_link` integration module opens actual loopback WebSockets
using the modern workspace host. It exercises signed admission, renewal,
batch, immediate request and reply correlation, delivery replay, and an owner's
person-link revocation of an idle link. The fixture owns the host, private Unix
listener, public socket and signing keys for each case. The person read cases
check workspace lookup and audit pages, the distinct permissions and the
organization and machine boundaries. People dial the public `/ws/web` and
`/ws/cli` routes; `workspace_link::private_person_link` proves the private
sign-in socket answers 404 for every WebSocket route (`/person-link` included),
that a public person link creates a workspace, and that shutdown closes it.

`workspace_link::approval_writer_crash_cuts` is the V12 physical crash-cut
proof for the governance-side writers: R45 Workspace Bot raise, R46
collaboration accept and R47 recorded owner decision. A re-executed child
(selector from `module_path!`) opens the parent's released root through
`test_support::RootOwner`, holds the writer's owning store before `COMMIT`
or after it with the reply withheld, and is killed with `SIGKILL`. The first
read is a `sqlite3 .dump` under `PRAGMA query_only = ON` of every owner (Central
and each Workspace), accepted only without an `ERROR:` or `/**** ERROR:` line
and with `COMMIT;` as its last non-empty line. It is the first logical SQLite snapshot before any product reopen or
retry, not proof that the crash's file and WAL bytes stay untouched (`sqlite3`
may checkpoint the WAL). It is compared with an uncut control imaged at the same cut on a byte
copy; R47 compares Central and the Workspace as separate owners, because its
atomic boundary is the Workspace batch. A retry reaches the control's final
image and a replay writes nothing but its connection's admission row.

`workspace_link::approval_calls::approval_governance_oracle` is the V12
independent Hegel state-and-effects oracle for R45–R47. Generated histories
mix machine raises on the machine link, Workspace Bot raises with and
without an internal session, collaboration propose/accept/revoke, and the
owner's RecordOwnerDecision over the Person link with no fault, a Workspace
tag-write abort or a lost first reply, plus replays of the last admitted
write. `approval_governance_model` keeps the expected `approval_requests`
provenance, collaboration pair states and decision effect; independent SQL
projections must equal it after every step, and every replay, aborted or
repeated record leaves the owners' read-only images unchanged. Because the
five-column provenance projection cannot see a same-value rewrite,
`approval_governance_write_witness` installs fixture triggers that count every
insert, update and delete on Central's `approval_requests`; each collaboration
step must add no write.

`codex-router central serve --config FILE` starts the same link and a private
`signin.sock`. In the JSONC file, `listen` is the TCP address and port the
carrier should reach. Configure a private interface or loopback address for
that bind. `root` is an absolute private directory owned by the running
account. The machine JWT audience is configured separately under
`signIn.machineAudience`. The CLI integration target's `central_serve` case
checks the route boundary and shutdown of the compiled command.

To run `central serve` beside the Node sign-in host on one Mac (example
configs, LaunchAgents and Tailscale Serve), follow switchboard's
`packages/sign-in-host-node/README.md`, section "Run the Tokio pair on one
Mac". Switchboard's `sign-in-node-host-tokio-pair.integration.test.ts` runs
this binary against the real Node host when `SIGN_IN_PAIR_CENTRAL_BIN` names a
signed `codex-router`.

The `organization_signin::roster` cases exercise private reads, provisioning order
and public route isolation. On open, a stamped organization missing from the
roster triggers `OrgNotInRoster` before KEK floor synchronization.

`kek_ledger_v6::migration` seeds the original ledger, checks the additive roster
migration and verifies that rollback requires both migration receipts.
