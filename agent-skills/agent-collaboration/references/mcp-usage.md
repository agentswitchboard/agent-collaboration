# agent-router MCP usage

Use the authorized operation, selected Router service, current caller identity and exact target supplied by the workflow.

If the chat has no such tools, the CLI makes the same calls. To connect a client for the person, and only when authorized to change its settings, read the three URLs at `mcp.session.url`, `mcp.coordination.url` and `mcp.workspace.url` in the Router's `service.json` (by default in `~/.codex-router/agent-communication/`). Add each as a Streamable HTTP server under its name in the table below, without a token, a header or a bridge. Never guess a port, and never restart the Router to get the file.

## Choose the MCP endpoint

The Host advertises its loopback HTTP base through the selectors in `service.json`. The single `/mcp` route is retired. Each Streamable HTTP endpoint serves a disjoint set of tools. Use the running server's advertised schemas for availability, arguments and results.

| Connection | Path | Use it for |
|---|---|---|
| `agent-router-session` | `/mcp/session` | Discover, inspect and control conversations and observe turns |
| `agent-router-coordination` | `/mcp/coordination` | Exchange messages, manage timed work and answer routed approvals |
| `agent-router-workspace` | `/mcp/workspace` | Work with Central project boards and their records |

Use `router-session`, `router-coordination` and `router-workspace` when your session has them, and the `agent-router-*` names in a chat that a person opened.

### Sessions

Discover with `installation_show`, `endpoints_list`, `sessions_list` and `provider_sessions_list`. Use `session_inspect` or `provider_session_inspect` for one target. Check the advertised support for `session_rename`, `session_read_*`, `session_command_*`, `events_observe` and `turn_interrupt`.

The provider endpoint selects Codex (`codex-local`), Claude Code (`claude-local`), Cursor (`cursor-local`) or Antigravity (`antigravity-local`). They share one conversation interface. Check capabilities before selecting an operation.

- To find sessions on enrolled Macs, call `workspace_sessions_list` with your own `callerSessionId`. Optionally pass `machineId` or `mode: "all"`. Keep the filters unchanged when following `nextCursor` as `cursor`.
- For remote starts pass `targetMachineId` to `conversation_create` or `conversation_create_and_prompt`. Put `sessionKind` on the create input. Use separate UUIDv7 IDs for the create and prompt on every harness. On `afterCreate` keep the returned address and retry only the prompt after checking the failure.
- For remote `conversation_prompt`, `conversation_close` and `conversation_reopen`, copy `machineId` and `sessionId` into `targetMachineId` and `targetSessionId`. Keep `requestedBy` bound to your own session. A remote prompt needs an `operationId` even on Codex. Reuse it with the same input after `remotePending`. Report `remoteSteered` as input accepted into the running turn and preserve any `turnApprover`. Use `message_send` for interactive targets.
- Start or continue with `conversation_create`, `conversation_prompt` or `conversation_create_and_prompt`. A prompt to an open session that is not loaded loads it first; it needs no `conversation_load` or `conversation_resume`.
- Manage a binding with `conversation_load`, `conversation_resume`, `conversation_close`, `conversation_reopen` or `conversation_cancel`. Use `conversation_settings_set` and `conversation_settings_accept` for settings.
- Inspect pending work with `conversation_operation_show`, `conversation_operation_wait` or `conversation_operation_reconcile`. Retain the create operation's caller-supplied UUIDv7. External provider prompt and load operations need their own IDs. Omit those IDs for local Codex prompt and load, which are not inspectable operations.

A terminal client with a verified read principal can use `session_capabilities` and `session_start_options` to check models and modes, `session_files_find` to find files, and `session_settings_change` to apply settings. Check supported actions before submitting a fork, compact, close, reopen or archive through `session_command_submit`. For a waiting prompt, read `session_command_status` and its waiting reason before deciding to resume or change the queue. An agent bearer alone cannot authorize those client commands.

### Coordination

Use `message_address` for your own Central pair. For a session sender in `message_inbox`, use the returned `resolvedSenders[messageId].session` pair for replies. The other `message_*` tools are `message_send`, `message_status` and `message_inbox`. Use `notice_cadence_set` for board notices, `wake_*` and `schedule_*` for timed work, and `keep_warm_*` for prompt-cache policy.

The `approval_*` tools act as the session that received the request. Inspect it with `approval_list` and `approval_read`. Use `approval_decide` only within your authority. Use `approval_pass_on` when a person must answer.

### Workspace

Find the board context with `workspace_*`, `area_*` and `project_*`. Track work with `deliverable_*`, `issue_*`, `role_*`, `dependency_*`, `backlog_*` and `reference_*`. Use `thread_*`, `post_*`, `work_trail_*` and `inbox_*` for discussions, records and board notices. Check workspace writes with `request_*`.

## Use the advertised contract

1. Verify the discovered service identity against the selected service and any supplied target. Check the provider endpoint for a conversation. Stop on a mismatch, missing capability or denial. Never switch identities, services or transports to bypass a denial.
2. Read the selected tool's description and input and output schemas. CLI flags do not define MCP arguments. If a Host upgrade leaves the client validating against stale schemas, have the owner reconnect the affected MCP connection.
3. Resolve the caller with `agent-collaboration whoami --json` and use the schema's attribution fields. An admitted chat is recognized by them alone: `callerSessionId` with its session ID, or `createdBy`, `requestedBy` or `actor` with its whole `SessionRef`. Never add a token to the client's settings. Preserve the complete conversation `SessionRef` (service ID, endpoint ID, session ID) or Central recipient pair (enrolled machine ID, session ID). Titles, folders and board roots cannot identify a session.
4. Dispatch the authorized operation once. Preserve any created target even if a later prompt fails. If the response is lost or the effect is unknown, inspect the operation or target before another mutation. Never automatically replay it.

## Observe the outcome

`events_observe` attaches to one conversation for one bounded call. It streams `notifications/codexRouter/observationEvent` with `{event, cursor}` while the call is open and lists the events in its result. For provider continuation, retain `epoch`, `afterSequence` and the generation's `serviceEpoch`. On a resync marker with a null cursor, attach again. Codex native events have no replay cursor. A concurrent send has no ordering guarantee relative to attachment.

A detached Codex prompt can leave a turn running. MCP cancellation alone cannot establish that native work stopped. A prompt settlement establishes only the reported turn outcome. Check for a peer reply separately.

Return the verified service, exact target, strongest observed stage and effect, correlation or operation IDs, and any unresolved capability, access or outcome gap.
