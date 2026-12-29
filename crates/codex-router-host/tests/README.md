# Host tests

The `acp_owner_fixture` integration modules run provider lifecycle, settings, permissions, replay, approval, node taps, and simulated races through the session controller and ACP client together. Host dev dependencies enable the observation hooks, including the picker and approval lifetime cases.

Run the package with nextest:

```sh
cargo nextest run --locked --profile ci -p codex-router-host --features keychain-test-support,runtime-test-support
```

`integration/main.rs` gathers the external roots, including native model and skill bridge cases. Each root keeps its
module namespace. The cases cover Host startup and configuration, singleton
ownership, child process groups, update and restart lifecycles,
collaboration composition, provider routes and native inventory.
The local mail composition test covers startup with a fresh directory and with old board files present.
Runtime replacement cases hold a real status probe across an app-server schema
change and require one Unavailable terminal for each cancelled operator request.
Library unit tests remain colocated with their implementations.

`provider_injected_session_inspect` creates an ACP session in the isolated
fixture and reloads it with bearer authentication enabled. The provider calls
the injected endpoints itself. The test checks native reads, stored rows,
cross-endpoint refusals and the retired path.

The D1 send roots drive a real Host through the real client and API with ACP
fixtures whose receipts record every frame the agent read:
`provider_send_behaviour` (one send behaviour: cannot steer, an explicit queue
or steer, and mail and the CLI for each session state),
`provider_send_races` (forced idle-read, steer and recheck races; its
supervisor-level rig is in `direct_supervisor`, and `own_turns` sends while
Claude works by itself),
`provider_send_approvers` (who approves a steered or queued message, and
unknown earlier outcomes refusing a send), `provider_queued_api_lifecycle` (the
line's bound, refusals, close interrupting a turn, cancel (by the queue and,
in `conversation_cancel_door`, by conversation cancel), provider stop,
retention, in `permission_refusal` a queued and an unqueued permission
refusal and its message, and in
`restart_stages` the clean-shutdown and hard-stop restart stages, the latter
through a relaunched child, and in `steer_started_turn` a steer the agent
answers by starting a turn, told by the client and the MCP tool and followed on
`events_observe`), `provider_acp_busy_prompt` (the Router's ACP socket
steering, queueing and not-sent answers), `provider_cache_warm` (Claude's
idle cache warm on the Host's injected clock), `provider_full_access_refusal`
(full-access modes refused at start and on settings set) and
`provider_work_roots` (work roots reaching Claude and Cursor sessions started
in auto) and `provider_resumed_work_roots` (a session loaded after a Host
restart gets back the work-root layer and requested mode its create
recorded, with its root configured through `extraWorkRoots`, and inspect
names its effective work roots). Each is bounded by the runner
(`.config/nextest.toml`), never by a clock in test code.

`joined_remote_create_stack::interactive_admission_cases` admits directly
opened Antigravity, Claude, Codex and Cursor chats against a real Tokio Central
and two enrolled Macs. It checks the Central and `credentials.sqlite` rows,
the private token files, local and cross-Mac delegates (including the CLI's
`--target-machine-id` client path over the owner socket) and idempotent
re-admission. It then checks that a restarted token registry keeps every
admitted chat bearer-required, that a chat whose file was lost or shared still
starts delegates over HTTP without a header, that re-admission repairs a lost or
refused token file, and that each refusal names the repair for the file, its
directory or the Router root. `admitted_chat_session_tools_cases` drives the
session tools as an admitted chat's own MCP client does, without a header:
create here and on the other Mac, create and prompt, prompt, both settings
tools, close and reopen. `admitted_chat_refusal_cases` holds whom that listener
doesn't believe: a Router session, also after an admit was tried for it, an
undecided chat, one of an earlier enrollment, every chat before the stored
admissions are read, a right ID under a wrong endpoint, and a person. `interactive_admission_guard_cases` checks the guards: a bearerless call
running before admission holds the credential commit until it ends, a retired
admission service writes and binds nothing, an unreadable `credentials.sqlite`
keeps every interactive proof refused until a reload succeeds, and a credential
from an earlier enrollment gets no token and is no recipient sighting while
staying bearer-required. `interactive_admission_cli_case` is ignored by default:
it runs the compiled `agent-collaboration conversation create
--target-machine-id` inside an admitted Cursor chat, with Mac B's exact
`EndpointRef` and the default creator, and reads Central's record of the Mac B
delegate. Run it with
`cargo build -p agent-collaboration` and then
`AGENT_COLLABORATION_BINARY=target/debug/agent-collaboration cargo nextest run -p codex-router-host --features runtime-test-support --run-ignored only interactive_admission_cli_case`.
The operator-socket journey itself, through the lifecycle owner's dispatch into
the shipping runtime, is the library case
`collaboration_runtime::message_startup_cases::interactive_admission_startup`;
it also reads Central's answer to the admitted Cursor chat's direct message and
its `workspace_list` on `/mcp/workspace`. Beside it, `admitted_chat_mcp_startup`
calls every coordination and workspace family of the shipping Host as an
admitted chat, without a header, before and after a restart.
The joined approval push case in `interactive_admission_cases::reconciliation`
observes the Mac's wake receipt on the machine link, its saved session
credential, and its private bearer file without advancing the fixture clock.
The `v10_session_read_serving::managed_codex_admission` journey serves
authenticated Codex creation on an enrolled Host with zero external providers.
Its native WebSocket fixture observes the three stdio bridges. A machine-link
tap holds the first registration while the local row is `Launched`.
The case checks the registered row and Central credential, a managed caller's
create-and-prompt, the absence of new approval cards, and fresh CLI bearer
custody after a Host restart and ACP load.

The same two-Mac root holds the parent-approval cases (`approvals/DEL-15`). A
live parent on Mac A is served by its real link, Hop 1 MCP listener, approval
unit, notice lane and `ExternalProviderSupervisor`. Its delegate child sits on
Central's own fixture machine socket (the child's Mac is not under test, so its
delegate edge is seeded as Central's conformance seeds one). The scripted peer
reports each prompt to a tap the case listens on, and holds the turn until the
case releases it. `parent_approval_cases` (V13) checks the id-only notice, list
and read, and a lost omitted-id decide or pass-on whose reply Central holds
after commit; the minted UUIDv7 recovers the first answer while Central retains
it and is evaluated afresh once it does not (the retained row is aged in
Central's store, at 24h minus 1 ms, 24h and 24h plus 1 ms). It also checks every
Hop 1 refusal with no Central row written, `notVisible`, `operationConflict`,
and that no credential is echoed. `parent_notice_cases` (V15) checks that a busy
parent drains one batched prompt of the first 64 of 105 notices, that
`approval_list` pages all 105, and that after a reconnect only the unread
request is offered again. `parent_notice_link_case` (V14) holds the Host port so
eight notices stall on the shared link: the ninth is refused without closing
it, and Central's `CreateSession` for Mac A still completes meanwhile. Notices
are awaited on Central's count of answered offers.
`parent_notice_setting_wait_case` (M4) holds a parent's explicit mode change at
its record write, with the turn idle and the mode confirmed: notices are kept,
a batch the owner refuses as busy with that change settles as a busy race, and
the write's receipt alone wakes one accepted retry on the same run.
`parent_approval_cli_case` is
ignored by default and runs the compiled `agent-collaboration approval` CLI with
an externally provisioned `SWITCHBOARD_MCP_BEARER_TOKEN`; run it as
`interactive_admission_cli_case` above, filtering on `parent_approval_cli_case`.

`joined_board_stack` (debug builds) runs the board tools over the real stack on
one `ManualClock`. Its pieces are a native Tokio Central (`MachineLinkFixture`), one
enrolled Mac's real `MessageSystem` and SQLite outbox, and the served
collaboration API. It calls them through `CollaborationClient`, the CLI's
library, on `/mcp/workspace`, and over raw MCP. Its journeys:

- session and workspace inventories, coordination isolation and the retired
  `/mcp` path on one listener (`three_endpoint_inventory_case`);
- every board, work-trail and inbox tool answering with Central's result;
- the area, project, deliverable and issue writes applied by Central and read
  back: an update that keeps an omitted description, a project close refused
  while its issue is open, an issue status set twice (the second unchanged), a
  closed project refusing a new deliverable, and an archived area listed only
  with archived areas;
- the role, dependency, backlog and reference writes applied and refused by
  real Central (`relation_writes_case`): project and deliverable role
  grants/releases (with `Unchanged` repeats, `LeadRequired` on releasing lead,
  lead transfer and `NotLead` enforcement), deliverable dependencies (cycle,
  duplicate and cross-project refusals plus removal and `DependencyNotFound`),
  backlog lifecycle (add, update, atomic close with closing reference,
  `BacklogItemClosed`, remove), and item references and external links with
  JSON details plus removal and `NotFound`;
- a post that is the author's own pending post until the flush, then held once
  by Central, which another session cannot see;
- a post written while Central's link is interrupted, listed as the author's
  pending post on workspace `post_list`, thread `post_list` and `thread_show`
  and on none of the neighbour's; after the link is served again and the outbox
  flushes, held once by Central and listed as pending by no read;
- the inbox on both scopes: pages that continue where the last ended, a thread
  acknowledgement and a workspace acknowledgement each hiding only what they
  cover (also on a page the limit cuts short), and a link removed from a
  followed post kept in both scopes;
- a post that ends unsent after 15 minutes;
- a post Central refuses.

The DEL-04 journey in `del04_cli_mcp_parity_case` runs on the served Unix
socket by default. It checks a refused post before joining, a successful
post after joining, both inbox scopes, and work log filters and supersession.
Its compiled CLI variant and the three DEL-05 cases are ignored by default.
`del05_board_writes_cli_mcp_parity_case` covers area, project, deliverable and
issue writes. `del05_role_dependency_cli_mcp_parity_case` checks transfers and
dependency edges. `del05_backlog_reference_cli_mcp_parity_case` checks closure,
item references and external links. Each compares CLI and raw MCP results on
the same socket and checks Central's SQLite rows.

Run all four compiled cases from the repository root. On a development Mac,
sign the CLI before running the tests.

```sh
CCACHE_DISABLE=1 CCACHE_DIR="$PWD/target/ccache" cargo gc build -p agent-collaboration --bin agent-collaboration
scripts/cargo_debug_signing_runner.sh --sign-only target/debug/agent-collaboration
AGENT_COLLABORATION_BINARY="$PWD/target/debug/agent-collaboration" CCACHE_DISABLE=1 CCACHE_DIR="$PWD/target/ccache" cargo gc nextest run --locked --profile ci -p codex-router-host --features runtime-test-support --test integration --run-ignored only --no-tests=fail -E 'test(del04_compiled_cli_and_served_mcp_parity_against_real_central) | test(del05_board_writes_compiled_cli_and_mcp_parity_against_real_central) | test(del05_role_dependency_compiled_cli_and_mcp_parity_against_real_central) | test(del05_backlog_reference_compiled_cli_and_mcp_parity_against_real_central)'
```

`joined_wake_stack` (debug builds) drives the S4a wake lifecycle end-to-end on
one `ManualClock` across real Tokio Central (`MachineLinkFixture`), real
`RegisterFleetSessionRpc` session proofs, an enrolled Mac's real
`MessageSystem` + SQLite inbox (`WakeHandoverRunner`), `WakeCoordinator`,
`WakeOperations`, `/mcp/coordination`, and `CollaborationClient`. Its cases
prove:

- an arranged guarded wake firing on Central's due alarm, arriving on the Mac
  over the real link, handing off through `WakeDeliveryPort`, returning
  `Delivered` and `Seen` receipts to settle Central `WakeDeliveryState::Accepted`
  while a concurrent `wake_wait_first_fire` resolves `Fired` and `wake_show` /
  `wake_list` / `wake_operation_show` read back the settled state;
- `CannotSteer` earning its single 5-minute retry with a fresh mail message and
  retiring to `NotDelivered` on a second `CannotSteer`, while a generation-guard
  mismatch (`UnknownSession`) settles immediately to `NotDelivered`;
- the `UnregisteredSessionProofProvider` stand-in refusing `wake_send` with
  `NoCentralLink` without forging a secret or creating any wake on Central.

It waits on custody's reported events, never on time. A link outage is
`MachineLinkFixture::interrupt_link` and `resume_link`, which stop and restart
serving at the same address over the same stores. Its fixtures come from
the owning crates' `test-support`: `collaboration-central-tokio`,
`switchboard-message-system` and `switchboard-machine-enrollment-store`.

`joined_schedule_stack` (debug builds) runs S4b through the real Tokio Central
alarm driver, WebSocket machine link, enrolled Mac `MessageSystem`, and served
`/mcp/coordination` calls from `CollaborationClient`. Central issues the caller's
session proof. The test scripts only the Mac's execution port, which receives
`StartScheduleRun` and sends typed outcomes back through the same link. The
cases cover thread ownership, route isolation, frozen instructions and U16
pagination, failed turns, timeouts, overlap, three retries, skipped disabled
marks, and the inclusive schedule end. One `ManualClock` drives every mark and
the live bearer renewals.

`v10_session_read_serving::connector_relay` lets a session's program call its workspace's
connectors through a real Host, with stand-ins for sign-in and the Portal on loopback TLS: two
workspaces at once, an hour of waiting with progress, giving up, a lost answer, a dead Portal,
more than 64 waiting calls, an ended session, who may not reach the endpoint, accounts off, and
a search for every token in the log and the stored files.

`v10_session_read_serving` runs `mac-cutover/V10` (DEL-15) through the session
read tools the collaboration runtime composes for its enrollment: a real local
Central with an active ticket signing key, a Mac enrolled with it whose root is
the runtime's router root, the Mac's real machine link and ticket authority
feed, one registered session seeded through the real provider store and session
log before start, and real loopback HTTP on `/mcp/session`, all on one
`ManualClock` through the `runtime-test-support` start that takes the message
system (Lead decision G13). A Central-issued ticket reads the kept history
(inspect, page, baseline follow); refused callers, an unknown session,
three-part forms and a 16,385-byte ticket get the same refusal; after a restart
the history keeps its id, and positions from another run or history start
again. `session_command_serving` (`mac-cutover/DEL-16`) shows the same
`/mcp/session` answering the session command tools from the command owner the
runtime composed: the owner manages the session workspace, so Central signs their ticket
read-and-write, and that ticket renames the workspace-bound seeded session,
finds the request on record as ended, and reads a body range. With a Tailscale CLI stand-in (`verification/fixtures/tailscale-serve-agent.ts`)
the runtime serves remote access as in production, and Central's ticket for the
owner's 160 served workspaces reads on loopback and on the Tailscale route
(case 7). The ignored `a_160_workspace_ticket_reads_over_real_tailscale_serve`
is case 7's real-route freeze gate: the real `tailscale` CLI on the isolated
HTTPS port `V10_REAL_TAILSCALE_HTTPS_PORT` names, over HTTPS with normal
certificate checks, leaving the Serve configuration as found; the Lead or
Verifier runs it on an allocated port. `host_socket_owner_proof` runs the whole
Host (`HostRuntime::run`, its message system injected, a Host-owned Router
child): the owner's proof issued over the real `host.sock` reads a local-only
session alone, a completed child-only `RestartRouter` replaces the Router child
while the Host stays, the old proof is then refused like a tampered one and a
fresh one reads; a Host whose enrollment names no owner issues none (case 8).
`stack::startup_link` holds the first Central connection until after the Host starts,
then disconnects and reconnects the same enrollment. It checks the registered
workspace projection on the Host's stores and the ticket reader over HTTP.
It checks that the Host binds `broker.sock`. The separate broker integration
suite checks daemon feed frames with fixture peer roles.
`live_session` runs a live agent at `claude-local` (the behavior agent's
lifecycle profile, in-memory key custody): an operator start registered with
Central is prompted and closed, reads saved but not loaded, is loaded only by the
owner's ticket with their local owner proof, and is then live with its history as
of the saved head (case 3), creating no session; that history holds the agent's reply,
saved by the session's owner as it was told (`session-stream/DEL-12`) and not saved again by the
reload's replay. `live_session_items` follows the same live agent's session from before a
turn that tells a reply and a tool call: every item the turn saved reaches the follower once
opened and once finished at most, under the id and place the page holds, and search finds the
reply under that id. Types-crate builds and schema round trips (V10 cases 5 and 6) are owned
elsewhere.

The read-only command case uses a grant signed by the active Central fixture key.
It reads the page and body range, refuses rename and staging, and compares identical
rename requests under read and drive permissions. A status query retires an
unrecorded id, so the permission comparison uses its own fresh id.

`v34_host_draft_kill` keeps Central and the enrolled root in the parent. A child
runs the Host collaboration runtime with the streaming ACP fixture and no live
credentials. The parent kills it with SIGKILL after two and three interval saves,
checks the database before startup repair, then reopens the same enrollment.
A fresh follow observes the unsaved tail without moving the draft clock.
SQLite records the interrupted item and turn. The recovered page shows the
same item and the exact saved prefix. This exercises process death on a
manual clock. It supplies no power-loss or real-provider timing measurement.

`whole_way` (T-0252) is ignored by default. An enrolled Host starts the installed Claude and the
installed Codex, whose own settings hold the plain set of the Router's tools, and a stand-in for
the model calls those tools. Nobody is signed in. A run that reaches the production Router's
ports ends at once. `codex_prompts` (T-0317) prompts one Codex session again after Codex has unloaded its
thread, and starts sessions whose bridge is slow or ends at once. Codex's stderr is kept beside
the raw output. Build and sign `codex-router` first, then name it and a folder for that output:

```sh
CODEX_ROUTER_BINARY="$PWD/target/debug/codex-router" WHOLE_WAY_OUTPUT="$PWD/tmp" cargo nextest run --locked -p codex-router-host --test integration --run-ignored only -E 'test(/::whole_way::/)'
```

`whole_way::tools_by_descent` (T-0324) needs the installed Antigravity too. It checks who is offered
which set of the tools: an Antigravity session of a Router the session set alone, new, loaded again
and in a helper that Antigravity starts; a person's Codex chat in the shared server, and chats of all
three programs in a terminal, the plain set. Where the name of the program above counts, the test runs
itself again through a link with the name `codex-router`. `collaboration_api_serving` in the unit tests
checks each kind of chain with such links instead of the installed programs.

`live_claude_haiku` is an ignored live gate. The 🔬 Verifier supplies
`V10_LIVE_CLAUDE_PROXY_BINARY` (signed debug proxy),
`V10_LIVE_AGENT_COLLABORATION_BINARY` (signed debug `agent-collaboration`),
`V10_LIVE_CLAUDE_PROXY_PORT`
(free loopback port), `V10_LIVE_CLAUDE_ACP_ADAPTER` (JavaScript entry point)
and `V10_LIVE_CLAUDE_EXECUTABLE` (Claude CLI). Paths must be absolute.
`V10_LIVE_CLAUDE_MODEL` defaults to `haiku` and `V10_LIVE_CLAUDE_DEBUG_ROOT`
defaults to the existing debug root. With that root locked, the test sends
the first prompt through the Host supervisor. After reading the MCP follow
baseline, it sends the second through the compiled CLI while the follow stays
open. It compares the streamed reply with the MCP page, checks both
assistant replies against the published contracts and prints a receipt without
credentials. The normal V10 suite does not run this live exchange.

`v32_session_commands` runs `session-stream/V32` (DEL-15) through the composed Host: the
production command owner from `provider_test_support::compose_session_commands`, over the real
Host adapter, a real `ExternalProviderSupervisor` whose hub writes the one session log, and a
scripted ACP agent that records every frame it reads, all on one `ManualClock` (`rig`). The
agents are the send-race agent, which steers by `_session/steering` or, with `no-steering`, not
at all, and the Antigravity agent, which steers by a concurrent `session/prompt`; none echoes a
prompt's user message back. `agent_output` drives a `scripted-acp-agent.ts` script that holds its
turn's output until the case signals it on a Unix socket (and, in its echo case, first echoes the
prompt back as a `user_message_chunk`): a placed prompt reads `Placed` until the agent's own
output on its turn and `SeenAtAgent` after it, recorded once (R62), and the echo leaves one user
message in the hub, bound to the Router's item, and one in the whole log (B1). `prompts` also
refuses a prompt naming a model or mode `ContentUnsupported` before the agent reads any prompt
for it. `earlier_run_queue` saves two prompts in the log as an earlier run
left them waiting (receipt and kept authority, nothing in memory) and, on each agent, has the
owner run the first through the adapter while the second waits, then the turn-end watch run the
second once the agent ends the first turn. Each user message is saved once, at the place the hub
gave it, and the hub's typed view holds it once under the Router's item id. The port-driven
cases call `SessionCommandPort` with verified principals (`commands`): `prompts` (an `auto` and
an explicit start on an idle session), `steering` (a steer on each agent, and its refusal by the
agent that cannot steer), `queue` (send now, delete and pull back by name and version, then the
turn end running what waits), `actions` (an interrupt of the named turn only, a rename whose
publish stays pending without Central, fork and rewind refused) and `sender_identity` (a
workspace driver's message names the driver, the owner's names the owner).

`joined_approval_stack::v26_approval_custody` runs V26's custody, restart and
merger half through the shipped `compose_approval_core`, the Router's
session-log writer and a real local Central link. A wait reaches Central only
after its private record is forced: a test-support observer on the real
`ApprovalLinkBridge` reads the log through a separate connection at the moment
each Raise is handed to the link, and finds the record already saved open;
while another connection holds the log's lock the ask is refused locally and
nothing crosses the bridge. An ask the agent withdraws while its open is held
in the writer is closed once, with the same turn and item, when the open lands.
Central's machine link has a real outage and comes back inside one Router run
(`ConnectionLost`, then a redial driven by the manual clock, bounded by steps):
a wait raised before it is answered over the new connection, and an ask made
during it is forced, offered once the link is back, and answered. The log file and its
write-ahead file hold no offer or answer text. A restarted Router's repair
closes an open wait as interrupted and raises nothing again. The approval-view
merger is fed the real Central lists and log rows from both disagreement
directions; the build that reads the log as the pending list fails. External
`R56` serving is DEL-14's.

The library case
`session_owner_scripted_harness_test::recovery::recording` is V25's Host half:
the real owner door and executor over a hub with a session-log writer. While a
held lock keeps recording behind, the running turn's local stop reaches
`begin_cancel` and `send_cancel`, and a new Prompt is refused before any offer
reaches the harness. Once the lock is gone, the writer's own probe recovers
recording and the very next Prompt is admitted, with no other session saved.

`collaboration_runtime::session_log_lifecycle` (library) checks the shutdown
order: an approval log effect still in flight when shutdown begins is saved;
a close custody kept after a failed save, with no later custody step, is
retried by the clean stop; and a close whose save fails during the stop's own
drain is kept, then retried after the drain and saved, with only the stop's
hold keeping custody alive. When the lock outlasts that one retry, the stop
fails and names the close left unsaved, and the wait is still open. Each close
goes through the Host's own close path (`ApprovalLogEffects::save_wait_close`),
and each outcome is read back through a separate connection.

`collaboration_runtime::message_startup_cases::shipping_keep_warm_startup` (library) starts the
shipping Host with a Cursor fixture agent. If the agent is not bound once its
session is created, it fails at once with the availability the Host published
for the endpoint (the startup or retirement reason), not later with `NotFound`.

`collaboration_runtime::message_startup_cases` (library) starts the shipping
Host composition. It checks that an unenrolled message front and a Router with
no message link refuse custody and a served `message_send` with different
answers.

The same Host startup proves persisted-session Wake delivery through an
enrolled Tokio Central and a scripted ACP peer. The case matches the exact
provider prompt and recorded Mac `Seen` receipt to Central's accepted delivery.
Its companion refusal case exercises legacy, provisional and ended rows at the
local proof boundary.

The aggregate declares shared helper implementations once. Other directories
retain case expansions and fixture data. Externally consumed service helpers
keep their existing source owner; Host cases import the shared nested modules.
No empty e2e target is declared: this crate has no separately selected CI e2e
category.

A former binary `<root>` and test `<case>` becomes binary `integration` and
test `<root>::<case>`. Library test identities do not change. Nextest preserves
one process per case and the existing scheduling and deadline rules.

Relaunched test names derive from `module_path!()`. Normally completed children
with captured output must report one passed test. Intentional exits, kills,
exec replacements and managed children with discarded output retain actual
readiness, effect, exit-code or reaping checks that reject zero matches.

The provider scenarios that hold the Host at a named point (design note
§11.8) use the crate's `test-support` feature, which exposes only
`ExternalProviderSupervisor::pause_terminal_write_of`,
`ExternalProviderSupervisor::pause_explicit_mode_record_of`,
`ExternalProviderSupervisor::notice_next_explicit_mode_wait`,
`ExternalProviderSupervisor::owner_session_snapshot_for_test` (a read of the
owner's published snapshot), `ExternalProviderSupervisor::wait_until_no_send_holds`
(resolves, on the binding's eligibility revision, once no earlier send would refuse
an approval notice's prompt) and `QUEUE_RETRY_DELAY`:
`provider_queue_settlement` (a queued message commits only after the running
prompt's settlement is written, on a ManualClock), `provider_persistence_overlay`
(a settlement that fails to save answers its outcome and durable stage, through
collaboration-runtime's StoreFault) and `provider_router_close` (Router-side
release cases through the public runtime). The two explicit-mode points hold
one session's mode change between the agent applying it and its record write,
and tell a test when a later change waits for that session's turn
(`external_provider_supervisor::start_mode_tests`, Lead V6b). Cases that prove a private invariant
stay unit tests next to their code.

The files under `fixtures/predecessor-mail/` came from opening a fresh
interaction store with Router revision `a2bae5ef8`. The fixture preserves the
database and its WAL from that open. The Host test copies these files as bytes
and compares them after startup and shutdown.

`joined_keep_warm_stack` (debug builds) exercises the prompt-cache keep-warm
tools (`keep_warm_set`, `keep_warm_clear`, `keep_warm_list`,
`keep_warm_effective`) through `CollaborationClient`, served
`/mcp/coordination`, caller admission, `KeepWarmCoordinator`, the machine
WebSocket link, and Tokio Central SQLite, verifying caller proof enforcement,
scope membership checks, precedence, keyset pagination, clear reversion,
harness-scoped change hooks, and cross-organization refusals.

`antigravity_stateful_pbt` exercises Antigravity account selection, reservation,
durable session affinity and passive dispatch leases with isolated provider
profiles. The pool histories compare passive lease outcomes with the verified
auth revision and count CLI status calls across each passive attempt.

`antigravity_cache_warm` uses the same isolated account rig to start a real Host
against Antigravity fixture subprocesses over ACP stdio. Its three journeys check
warm prompts on both profiles, scheduling and model-ledger cleanup across exits
and replacements, and revival of a boot-retired profile through a new sign-in
and load of its pinned session. The tests advance the Host's manual clock and
check each profile's prompt and child PID receipts.

`multi_account_cache_warm_fuzz` drives the supervisor with mock provider doors
and a manual clock. It generates multi-account histories and holds replacement
at explicit barriers to check hook installation, caller drop, early child exit
and wake progress after reauthentication.
Its `slow_start` cases hold an account's program start for up to 60 seconds of that
clock on a session's first load, resume, prompt or create, and the account check
of a create or a queued delivery for up to its own 12 seconds. Each request must still be
admitted and reach the agent once.

The `d136_admission` case requires a signed `CODEX_ROUTER_BINARY`. It observes the pending line before fixture owner approval, token issuance and same-chat recovery against a real enrolled test Mac and Tokio Central. `router_launch_faces` exercises the inherited channel for ACP and app-server clients.

The integration target covers opt-in harness account startup, durable session pins, warm admission, restore fences and scoped exhaustion delivery.

`harness_accounts::claude_accounts` and `harness_accounts::antigravity_accounts` check same-provider failover on the real worker pool. `harness_accounts::managed_account_sessions` checks both harnesses there with a stand-in program: durable pins, crash recovery, warm dispatch and owner isolation. `harness_accounts::antigravity_session_life` runs managed Antigravity sessions through the Host, and the first account of both harnesses after a start. `antigravity_stateful_pbt::older_sessions` opens a session of the older account pool with accounts on. `v10_session_read_serving`'s `harness_accounts_sign_in_again` signs in again through Central while the account's worker runs. `harness_accounts::antigravity_launch_environment` checks that a personal launch pins its isolated home and removes configured Google credentials. `harness_accounts::antigravity_provider_binding` starts a recording `agy` fixture through the Host, checks executable resolution, environment and ACP arguments, and verifies a start without an account, failed initialization and retirement of the confirmed epoch.

Switchboard `harness_accounts::legacy_failure_modes` checks mid-turn exhaustion, same-provider failover, isolated Codex child probes and exact decimal, hidden, unlimited and depleted credits through both wire mappings. The child uses a synthetic home and a local socket. The CLI device login integration test checks credential scrubbing separately.

Switchboard `harness_accounts::five_harness_conformance` runs the five real adapters against the held port and supplied lease responses. It checks ownership, default homes, exact child environments, redaction, launch and confirmation deadlines, crash fencing and pinned restore. Its separate controller layer uses SQLite pins and a synthetic probe registry. Codex quota inputs come from schema fixtures. These tests make no live provider or live vault claim. Grok needs a short canonical temporary root for its socket.

`harness_accounts::managed_profiles` covers Cursor and Grok profile selection, pinned restore and exhaustion delivery. The registry test in `harness_accounts::antigravity_accounts` exercises all five harnesses and checks that status and quota probes reject default homes.

`harness_accounts::claude_accounts` drives Claude profiles through the real account store and controller: a runtime rate-limit rejection parsed from the `_claude/rateLimit` payload exhausts a profile, a pinned session stays on its exhausted profile while a new session fails over to the sibling Claude profile (never to a healthy Codex profile), all-exhausted reports its reset from the manual clock, and the Host registry dispatches Codex, Claude and Antigravity.

`harness_accounts::claude_startup` starts real Host provider startup with a recording stand-in agent (run `pnpm --dir verification install --frozen-lockfile` first): with accounts on, the program first runs in an empty home of its own to tell what it can do; a worker runs only under the enrolled owner's managed profile once a session needs it, in a cleared environment with its isolated `CLAUDE_CONFIG_DIR` and no proxy pair; without a usable profile Claude opens and runs no worker, and without an owner it stays unavailable; with accounts off the legacy environment is untouched.

`harness_accounts::claude_session_life` follows ordinary managed sessions through that same stand-in: a create past an exhausted profile reports its failover and counts as active load until its ordinary close; a session whose only worker is killed is refused prompts until an ordinary load restores it on a fresh worker of the same profile, with the endpoint available throughout; a disabled or retired profile serves its pinned session neither live nor after a Host restart; and a closed delegate's parent hears nothing of a later exhaustion. `harness_accounts::claude_usage_notice` checks who one exhaustion reaches across profiles.

`harness_accounts::managed_starts` holds a worker's start for an hour, fails it up to five times, stops the Host during it and uses another account beside it, on Claude and on Antigravity. `harness_accounts::concurrent_creates` holds one account's create and ends it uncertain while the other account works, and `harness_accounts::interrupted_creates` ends a create's program after its session has a place, and creates while the account's folder is in use. All three run on both harnesses. `harness_accounts::claude_live_exhaustion` follows live rate-limit reports to the account, the next create and a delegate's parent.

`harness_accounts::claude_provider_binding` refuses a Codex profile on a `claude-local` session, checks that the controller refuses cross-provider pins and ignores a mismatched pin written another way, and shows a failed Claude door start backing its profile out of selection through the Host registry until the crash backoff ends.

`harness_accounts::claude_launch_environment` applies a launch specification (cleared allowlisted environment, isolated `CLAUDE_CONFIG_DIR`, no loopback proxy pair, `--bare` refused) and re-runs this binary (`ambient_launch_child`, selected from `module_path!`) with ambient Anthropic canaries to show they reach a child under the old policy and never under the applied one.
