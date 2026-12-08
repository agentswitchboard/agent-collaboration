# What a lost connection to a harness does: what I read

Read by the Mac Lead on Wed 25 Nov 2026 19:30 EST, after the owner's words on D46:
"I don't want transient connection to the router dropping off harness work and harness sessions".

## The wrong assumption

The harness pages treated "the Router lost its connection to a harness" and "the harness's work is lost" as one event.
That holds only for a harness that is the Router's own child process.

## Upstream Codex app-server (checkout at ca21fe65d1, 18 Nov 2026)

Paths under `codex-rs/app-server/src/`.

- `request_processors/thread_processor.rs:4000` `connection_closed`: removes the closed connection's subscriptions. It tears a
  thread down only when the core thread is already gone and nobody is subscribed. It does not interrupt a turn.
- `request_processors/thread_lifecycle.rs:878` `unload_thread_without_subscribers`: logs "has no subscribers and is idle;
  shutting down", cancels the thread's waiting requests, then shuts it down. So a thread with a running turn is kept.
- `request_processors/thread_processor.rs:4787` `resume_running_thread` and `thread_lifecycle.rs:958`
  (`SendThreadResumeResponse`, whose comment in `thread_state.rs:68` says it sends the history "and atomically
  subscribing for new" events): a resume of a loaded thread attaches the new connection; the response carries the active
  turn (`merge_turn_history_with_active_turn`).
- `outgoing_message.rs:565` `replay_requests_to_connection_for_thread`: every request still waiting for the thread is sent
  again to the resuming connection, unchanged, so with its original id. A request that needs a human is replayed only to
  a connection that enabled human approval.
- Tests `tests/suite/v2/thread_resume.rs:5993` (command execution approval) and `:6130` (file change approval).

Not checked: that the Codex version the Router is built against behaves the same; whether a turn found running can be
matched to the work the Router handed over when the reply to turn/start was lost.

## ACP adapters (Router main ca31f9ca5)

- `crates/acp-provider-adapters/src/claude_launch.rs:151-156`: a child `Command` with `kill_on_drop(true)`.
- `crates/acp-client-runtime/src/agent_session_client/provider_transport.rs:81`: the child's process group is killed.

So pipe and process end together; there is nothing to reattach to.

## What the Router does today (main ca31f9ca5)

- `crates/provider-session-machines/src/session_owner/owner_reducer/registry_effects.rs:170-208`: `connection_lost` on a
  live session calls `run_lost`: the running turn is abandoned, waiting inputs are tagged `QueueConnectionLost`
  ("not sent: provider connection closed", `owner_ports.rs:158`), the generation is retired and the session is
  published Unloaded.
- `crates/switchboard-approval-holder/src/waiting_request.rs:508` and
  `crates/switchboard-approval-ports/src/approval_messages.rs:286`: a waiting request is abandoned with
  `ProviderConnectionLost`, and that cause is sent to central as a provider stop.
- Codex is reached through the in-process `codex-acp-adapter`. `src/prompt_connection_task.rs`: when the caller's side
  goes away the prompt task sets `frontend_detached`, keeps reading the native turn, sends no further updates and no
  terminal. Test `tests/integration/prompt_detach.rs:139`
  (`frontend_eof_detaches_active_turn_and_reconnect_is_busy_until_native_idle`): a load on a new connection is answered
  "Native session has an active turn", kind "busy", and a prompt is refused. Test
  `tests/integration/prompt_detach/pending_approval.rs:234`: every managed approval request from Codex is refused.
- Nothing in session control reads the central link's state (grep for MessageSystem, LinkStatus, watch_admitted,
  watch_registered in `provider-session-machines`, the Host's session executor and door, and `acp-client-runtime`:
  empty), so the 21 Nov decision "while central cannot be reached the Router serves no session request" (sessions Q3)
  is not built on main.

## What was corrected from this

Harness project: Specification E3, E6, R4, R9, R11 and their proof rows; Requirements U9; Verification rows for R9 and
U9; Program design, new section "What a lost connection does, harness by harness"; D46 recorded as the owner's decision;
D56 (Lead) for how it is carried. Front-door rule R9 no longer says session tools work without central.

## Whose process each harness is (25 November 2026 19:52 EST, after the owner asked)

Owner: "Router should just reconnect unless we own the app server and sdk or acp. Are they child process or a process we connect to and how?" Read on main ca31f9ca5.

- **Codex app-server: the Router's child.** `codex-native-integration/src/app_server_launch.rs` builds `codex [-c overrides] app-server [--remote-control] --listen unix://<socket>`. `codex-router-host/src/process_group_child.rs:152-153` spawns it with `process_group(0)` and no kill-on-drop. `lifecycle_owner.rs:319` first calls `require_unowned_app_server_endpoint` (`app_server_endpoint_guard.rs:9`): if anything answers on the socket, startup fails with "already owned by another process". `lifecycle_owner/startup_convergence.rs:185` spawns and waits for readiness. `lifecycle_owner/lifecycle_convergence.rs:241` `shutdown_retained_children` shuts the child down on the Host's stop. The in-process adapter connects to the socket as a websocket client.
- **ACP adapters: the Router's child, on stdio.** `acp-client-runtime/src/agent_session_client/provider_transport.rs`: `spawn_process()`, stdin/stdout as the frame streams, `ProviderLifetime::Process(child)`; `end` kills the process group and reaps the child. `acp-provider-adapters/src/claude_launch.rs:151-156`: `Command::new(node)` with `kill_on_drop(true)`.
- **The owner's own Claude Code sessions: not ours, no held connection.** `claude-code-peer-messaging/src/claude_code_peer_socket.rs`: per message, connect to the session's unix socket (2 s limit), write an auth line and one user line, done.
- Inferred, not run: after a Host crash the app-server child survives and the next Host start is refused.
