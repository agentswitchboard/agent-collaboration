# Interactive session admission

Use the D136 V18 journey for directly opened chats. D119 still requires the enrolled Mac owner's approval. Record the checkout, signed build, isolated Router root, enrolled target and permitted actors. Keep secrets out of evidence.

## Check selection first

Run `codex-router session default-workspace show --json` in the chat's working directory. Compare the complete list to Central's active allowances, including IDs beyond 256 when present. Check the Mac and folder defaults. On an authorized fixture, exercise `set <workspace-id>` and `clear` under the same command prefix, with and without `--folder <path>`. Check the preferences after reopening the Host and restore prior settings when finished.

One allowed workspace wins automatically. With several, the nearest canonical ancestor wins, then the Mac default. Ambiguous or stale choices must stop before a card is raised. Check the count and fixed show hint without a list or private path. Check `codex-router host status` and `codex-router enrollment status` to distinguish an unavailable link from a missing enrollment.

## Drive

Inside a directly opened Antigravity, Claude Code, Codex or Cursor chat on an enrolled Mac, run against the debug Host:

```sh
codex-router session admit --wait --json
```

Before the owner decides, read one flushed pending line with the original chat, workspace, `workspaceSource`, approval ID and `<enrolled-sign-in-origin>/approvals/<id>` as `approvalUrl`. Match the origin to the `Sign-in` line in `codex-router enrollment status`. Expect no credential row or token. A new chat can choose `--workspace <id>` explicitly. The source is one of `explicit`, `singleAllowed`, `folderDefault`, `macDefault`, `approval` or `existingAdmission`.

Have the enrolled owner verify the chat and workspace in Switchboard and approve with a fresh second factor and active machine-use permission. Observe a second line confirming admission. If interrupted after receiving the ID, resume in that chat with `codex-router session admit --approval-id <id> --wait --json`. Verify the original workspace even if defaults changed. A mismatched workspace, chat, harness or enrollment must fail. Decline and expiry must issue nothing.

## Deciding evidence after approval

- One `credentials.sqlite` row for the session.
- A `0600` token file in the `0700` `<router_root>/mcp-tokens/`, named `session-<sha256(session_id)>.token`, that survives an authorized restart of the isolated debug Host.
- `agent-collaboration` board, message and wake calls, `conversation create`, and `conversation create --target-machine-id <machine-id>` succeed from that chat, including a directly opened Cursor chat.
- From another chat with its own ordinary identity and no provisioned bearer, verify the first token is never selected by default. On both shared HTTP endpoints, a bearerless call naming the admitted chat must fail with `authenticationRequired` and no effect. Same-UID file access remains outside that isolation claim.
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

- `codex-router-host`: `joined_remote_create_stack::interactive_admission_cases`, `joined_remote_create_stack::interactive_admission_guard_cases`, `joined_remote_create_stack::interactive_admission_recovery_case`, `joined_remote_create_stack::full_access_approval_cases`, and `collaboration_runtime::message_startup_cases::interactive_admission_startup` (requires `--features runtime-test-support`).
- `codex-router-cli`: `session_approval_wait` and `session_full_access_command`.
- The ignored compiled-CLI case `joined_remote_create_stack::interactive_admission_cli_case` needs `AGENT_COLLABORATION_BINARY`.

These are component and joined Tokio proofs; they do not establish the declared-target run, hosted Central or a real owner approval in Switchboard.
