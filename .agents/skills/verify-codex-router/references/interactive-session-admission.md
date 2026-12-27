# Interactive session admission

Use the D136 V18 journey for directly opened chats. D119 still requires the enrolled Mac owner's approval. Record the checkout, signed build, isolated Router root, enrolled target and permitted actors. Keep secrets out of evidence.

## Check selection first

Run `codex-router session default-workspace show --json` in the chat's working directory. Compare the complete list to Central's active allowances, including IDs beyond 256 when present. Check the Mac and folder defaults. On an authorized fixture, exercise `set <workspace-id>` and `clear` under the same command prefix, with and without `--folder <path>`. Check the preferences after reopening the Host and restore prior settings when finished.

One allowed workspace wins automatically. With several, the nearest canonical ancestor wins, then the Mac default. Ambiguous or stale choices must stop before a card is raised. Check the count and fixed show hint without a list or private path. Check `codex-router host status` and `codex-router enrollment status` to distinguish an unavailable link from a missing enrollment.

## Drive

### Automated real-client debug-Host journey (`interactive-chats`)

To prove that directly opened Claude Code, Antigravity, and Codex chats can call the Router's MCP tools over plain loopback HTTP without a bearer token or `?schemaPatterns=re2`, drive the isolated debug Host with `--admit-directory <run>/admit` through `verification/observations/interactive-chats/run.ts`:

```sh
node verification/observations/interactive-chats/run.ts "$PLAN_JSON"
```

1. **Pre-admission check:** Start each client in an empty work folder under `/tmp` with a clean environment (`HOME`, `USER`, `PATH`, `TERM`, `TMPDIR` only) and the debug Host's three plain HTTP MCP URLs (`/mcp/session`, `/mcp/coordination`, `/mcp/workspace`, without `?schemaPatterns=re2` and with no bearer token). Never connect to protected production ports (`19741`–`19743`) or edit owner settings files. Before admission, have the chat call `message_address` (answers without Central proof) and `wake_list` with its own session ID, and verify from the client's structured tool output (not model prose) that `wake_list` is refused with `sessionNotAdmitted` and admission instructions.
2. **Live admission without restart (Claude Code and Antigravity):** Write `<run>/admit/<name>.json` (`{"harness":"claude|codex|antigravity","sessionId":"…"}`) while the Host runs. The debug Host calls `interactive_session_admission().admit(…)`, approves with the fixture owner, and writes `<name>.result.json` (with `"approve": false` leaving the approval open for negative checks). Claude Code (`claude -p --input-format stream-json --output-format stream-json --session-id <uuid> --strict-mcp-config --mcp-config <file>`) and Antigravity (`agy --no-server --input-format stream-json --output-format stream-json`, with `.agents/plugins/<name>/{plugin.json,mcp_config.json}` using `serverUrl` and no `--dangerously-skip-permissions`) keep one process across all turns; Codex uses `codex exec` then `codex exec resume <thread>` overriding all three `mcp_servers.agent-router-*.url` keys via `-c` (record that Codex runs one process per turn).
3. **Full tool matrix and restart:** After admission, exercise `message_address`, `message_send`, `message_inbox`, `area_create`, `thread_create`, `thread_post`, `wake_send`, `wake_cancel`, `approval_list`, `conversation_create_and_prompt`, `conversation_prompt`, `conversation_settings_set`, `conversation_close`, and `conversation_reopen` (with all three endpoints enabled, and at least three post-admission turns on Antigravity). Then restart the debug Host with `--resume-run-directory <run>` and exercise one authenticated tool on each endpoint (`/mcp/coordination`, `/mcp/workspace`, `/mcp/session`) from the same chat.
4. **Refusal checks:** Confirm refusals (`effect: "none"`) for an open unapproved admission (`"approve": false`), a managed delegate naming its parent with its own Hop 1 header, a bearerless call naming a managed delegate's ID, a person `humanId` as `actor`, and an admitted chat's ID paired with a different `endpointId`.

### Manual owner-present chat admission

Inside a directly opened Antigravity, Claude Code, Codex or Cursor chat on an enrolled Mac, run against the debug Host:

```sh
codex-router session admit --wait --json
```

Before the owner decides, read one flushed pending line with the original chat, workspace, `workspaceSource`, approval ID and `<enrolled-sign-in-origin>/approvals/<id>` as `approvalUrl`. Match the origin to the `Sign-in` line in `codex-router enrollment status`. Expect no credential row or token. A new chat can choose `--workspace <id>` explicitly. The source is one of `explicit`, `singleAllowed`, `folderDefault`, `macDefault`, `approval` or `existingAdmission`.

Have the enrolled owner verify the chat and workspace in Switchboard and approve with a fresh second factor and active machine-use permission. Observe a second line confirming admission. Once admitted, MCP tools on the local loopback listener accept the admitted chat naming itself without a bearer token or `?schemaPatterns=re2`. If interrupted after receiving the ID, resume in that chat with `codex-router session admit --approval-id <id> --wait --json`. Verify the original workspace even if defaults changed. A mismatched workspace, chat, harness or enrollment must fail. Decline and expiry must issue nothing.

## Deciding evidence after approval

- One `credentials.sqlite` row for the session.
- A `0600` token file in the `0700` `<router_root>/mcp-tokens/`, named `session-<sha256(session_id)>.token`, that survives an authorized restart of the isolated debug Host.
- `agent-collaboration` board, message and wake calls, `conversation create`, and `conversation create --target-machine-id <machine-id>` succeed from that chat, including a directly opened Cursor chat.
- **The chat's own MCP client works at once.** In the same running client, without a restart, a header or `?schemaPatterns=re2` in the address, a tool of each of the three endpoints succeeds when the chat names itself: `message_address`, `message_send` and `message_inbox`, a board post, `wake_send` and `wake_cancel`, `approval_list`, then `conversation_create_and_prompt` for a delegate, `conversation_prompt`, `conversation_settings_set`, `conversation_close` and `conversation_reopen`. Read the result from the client's own output. Run it for Claude Code, Codex and Antigravity, the last for at least three turns with all three servers on. It holds after an authorized restart of the isolated debug Host, and also when the chat's token file is missing.
- **Nobody else is believed without a header.** `authenticationRequired` and no effect for a call naming a session the Router started (also after `session admit` was tried for it), a chat of an earlier enrollment, or the admitted chat under a wrong endpoint. A chat whose approval is open is refused with `sessionNotAdmitted` or `authenticationRequired`; only its own address and inbox, which are local reads, may answer. A Router session that sends its own header and names the admitted chat gets `callerMismatch`. A person as `actor` is refused.
- **Another device is not believed.** On the listener Tailscale Serve forwards to, a call naming the admitted chat is refused, with the proxy's host name and with a loopback one. The manifest's listener answers 403 to the proxy's host name.
- From another chat with its own ordinary identity and no provisioned bearer, verify the CLI never selects the first chat's token by default. Programs of the same macOS user can read the token files and can name an admitted chat; that is outside the isolation claim.
- Re-admission reports `already admitted`, even while the Central link is down, with no new approval.

## Recovery and refusals

- If the raise reply was lost before receiving an ID, check for an uncertain result carrying the original workspace and source. Confirm the request is still pending, then retry in the same chat on that Router with `codex-router session admit --workspace <original-id> --wait --json`. Expect the same pending card even after changing defaults. Reconcile settled or unidentified cards in Switchboard first. Never retry a bare selection after an uncertain write.

- A failed credential save is recovered by the same admit with the same `--approval-id` (D95: Central rotates the never-used secret of that session). The spent approval admits no other chat.
- While the link is connected, an un-admitted chat this Mac knows is refused with `sessionNotAdmitted` and the `codex-router session admit` next step.
- A genuinely disconnected link still answers `centralUnavailable`.

## Full access by approval

```sh
codex-router session request-full-access --workspace <ws> (--create <operation-id> | --elevate <central-session-id> --session <id>) [--wait]
```

It prints the approval id and its Switchboard link. The approved id, passed as `fullAccessApprovalId` on that exact `conversation_create` or `conversation_settings_set`, is used once at Central, for that workspace only.

## Rust proof

Run the CLI loss case and the joined admission journey separately. Use the signed debug executable built by the first command. The joined test uses a fixture owner and reopens admission on the same enrolled root.

```sh
cargo gc nextest run --locked -p codex-router-cli --features keychain-test-support --test e2e --no-tests fail -E 'test(d136)'
scripts/cargo_debug_signing_runner.sh --sign-only target/debug/codex-router
CODEX_ROUTER_BINARY="$PWD/target/debug/codex-router" cargo gc nextest run --locked -p codex-router-host --test integration --run-ignored only --no-tests fail -E 'test(d136_pending)'
```

- `codex-router-host`, header-free MCP: `joined_remote_create_stack::admitted_chat_session_tools_cases`, `joined_remote_create_stack::admitted_chat_refusal_cases`, `collaboration_runtime::message_startup_cases::admitted_chat_mcp_startup` (requires `--features runtime-test-support`) and `collaboration_runtime::collaboration_api_serving`.
- `codex-router-host`: `joined_remote_create_stack::interactive_admission_cases`, `joined_remote_create_stack::interactive_admission_guard_cases`, `joined_remote_create_stack::interactive_admission_recovery_case`, `joined_remote_create_stack::full_access_approval_cases`, and `collaboration_runtime::message_startup_cases::interactive_admission_startup` (requires `--features runtime-test-support`).
- `codex-router-cli`: `session_approval_wait` and `session_full_access_command`.
- The ignored compiled-CLI case `joined_remote_create_stack::interactive_admission_cli_case` needs `AGENT_COLLABORATION_BINARY`.

These are component and joined Tokio proofs; they do not establish the declared-target run, hosted Central or a real owner approval in Switchboard.
