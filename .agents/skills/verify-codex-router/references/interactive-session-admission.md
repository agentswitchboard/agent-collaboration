# Interactive session admission

D119 Part 1: approval-gated admission of a directly opened chat, and approval-gated full access. The joined Tokio Central proof exists; a declared-target run is pending.

## Drive

Inside a directly opened Antigravity, Claude Code, Codex or Cursor chat on an enrolled Mac, run against the debug Host:

```sh
codex-router session admit --workspace <ws> [--session <id>] [--harness antigravity|claude|codex|cursor] [--json]
```

A new chat only raises the Mac owner's `session_admission` approval. The command prints the approval id and the clickable `https://auth.getagentswitchboard.com/approvals/<id>` link, stores nothing and issues no token (no `credentials.sqlite` row, no token file).

The owner approves it in Switchboard as the enrolled Mac owner who is an active member with `UseMachines`, with a fresh second factor. Then either rerun with `--approval-id <id>`, or start with `--wait`, which reads the approval through `host.sock` until it settles and finishes the admission once approved. Declined or expired admits nothing.

## Deciding evidence after approval

- One `credentials.sqlite` row for the session.
- A `0600` token file in the `0700` `<router_root>/mcp-tokens/`, named `session-<sha256(session_id)>.token`, that survives `codex-router host restart`.
- `agent-collaboration` board, message and wake calls, `conversation create`, and `conversation create --target-machine-id <machine-id>` succeed from that chat, including a directly opened Cursor chat.
- Bearerless calls naming the admitted session are refused with `authenticationRequired`.
- Re-admission reports `already admitted`, even while the Central link is down, with no new approval.

## Recovery and refusals

- A failed credential save is recovered by the same admit with the same `--approval-id` (D95: Central rotates the never-used secret of that session). The spent approval admits no other chat.
- While the link is connected, an un-admitted chat this Mac knows is refused with `sessionNotAdmitted` and the `codex-router session admit` next step.
- A genuinely disconnected link still answers `centralUnavailable`.

## Full access by approval

```sh
codex-router session request-full-access --workspace <ws> (--create <operation-id> | --elevate <central-session-id> --session <id>) [--wait]
```

It prints the approval id and its Switchboard link. The approved id, passed as `fullAccessApprovalId` on that exact `conversation_create` or `conversation_settings_set`, is used once at Central, for that workspace only.

## Rust proof

- `codex-router-host`: `joined_remote_create_stack::interactive_admission_cases`, `joined_remote_create_stack::interactive_admission_guard_cases`, `joined_remote_create_stack::interactive_admission_recovery_case`, `joined_remote_create_stack::full_access_approval_cases`, and `collaboration_runtime::message_startup_cases::interactive_admission_startup`.
- `codex-router-cli`: `session_approval_wait` and `session_full_access_command`.
- The ignored compiled-CLI case `joined_remote_create_stack::interactive_admission_cli_case` needs `AGENT_COLLABORATION_BINARY`.

These are component and joined Tokio proofs; they do not establish the declared-target run, hosted Central or a real owner approval in Switchboard.
