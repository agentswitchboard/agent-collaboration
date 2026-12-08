# PR 428 staging notice verification

**NOTICE-VERIFIED: fail (same-Mac sender).** Staging Central accepted one send and reported Seen. The managed Haiku 5.5 session got one notice, attempted its inbox tool, and ended the turn without reading the body. The tool call failed with a missing caller identity. The Host and receiver were left running.

## Target and startup

- Commit `26d33b5f3ec1f11e9fd60b661aaef1770de8febf`, detached after `git fetch origin`. The tracked worktree was clean at handback.
- Build command `CC=/opt/homebrew/opt/llvm@22/bin/clang CXX=/opt/homebrew/opt/llvm@22/bin/clang++ cargo build --locked --offline -p codex-router-cli -p agent-collaboration --bin codex-router --bin agent-collaboration`. Signed with `scripts/cargo_debug_signing_runner.sh --sign-only target/debug/codex-router target/debug/agent-collaboration`. Build, signing, and strict signature verification succeeded. The build log includes the linker warning and the signature identifiers.
- Router SHA-256 `4f0593b731d9ee0ed509f5e8ca20ccd549aaacb25288f004a65b2dc4fe14f7d6`. Collaboration CLI SHA-256 `f845ade5ab093a9aab2e6e0ee4655b5c813739a9df9a1638cad4c9f38f8e8ca5`. [Build output](build.log)
- At 15:35:02Z, after the Lead released the root, started `target/debug/codex-router host --router-root "$HOME/.codex-router-debug" --require-debug-isolation --port 18787 --mcp-bind 127.0.0.1:0` with `CODEX_ROUTER_DEBUG_ROUTER_ROOT=$HOME/.codex-router-debug`, `CODEX_ROUTER_DEBUG_APP_SERVER_SOCKET=$HOME/.codex-router-debug/as/app-server.sock`, and `OTEL_SDK_DISABLED=true`.
- At 15:35:09Z, `target/debug/codex-router host status` and `target/debug/codex-router enrollment status` returned exit 0. Host-owned Router and app-server were ready. Enrollment was `enrolled, connected` to `<the staging sign-in address, kept in the private record>` for machine `01a20d47-74ef-73b0-b231-b9163d1e4323`. The private Host socket's read-only Status later returned `message_system_status: connected` at 15:39:08Z. [Readiness](readiness.log), [plain enrollment](sunbook-enrollment-plain.log), [structured Status](sunbook-enrollment-structured.log), [Host output](host.log)

## Receiver and pre-send admission

Opened one managed session with the following command. The earlier loaded inventory had zero hosted-provider rows.

```sh
proof="$PWD/tmp/2026-11-24-one-recipient-staging"
service="$HOME/.codex-router-debug/agent-communication"
receiver=9c21fd3f-c9cd-4e2f-ae8d-0fe2ffedeb06
/usr/bin/script -q "$proof/receiver.pty" /Users/shravansunder/.local/bin/codex \
  --no-alt-screen --remote "unix://$service/router-sessions/claude-local.sock" \
  --model haiku --cd "$PWD"
target/debug/agent-collaboration sessions list --endpoint claude-local \
  --view loaded --any --source all --include-empty-sessions \
  --query "$receiver" --service-directory "$service" --json
target/debug/agent-collaboration session inspect --endpoint claude-local \
  --session "$receiver" --service-directory "$service" --json
target/debug/agent-collaboration events listen --endpoint claude-local \
  --session "$receiver" --attach --service-directory "$service" --timeout-seconds 1500
```

The single setup input was “You are a receiver for a delivery test. Wait. When you are told you have a new message, call the message_inbox tool and report exactly what it returns.” The setup turn ended normally and the session waited. The inventory then reported both interactive and hosted-provider rows for the same `claude-local` session. Inspect showed idle and effective `haiku` (Haiku 5.5). A pre-send, read-only JSON-RPC `tools/call` of `message_inbox` on `$service/control.sock` with this `callerSessionId`, `limit: 1`, and no acknowledgment returned `No current direct messages.` Exit 0, zero messages. [Pre-send outputs](pre-send.log), [PTY capture](receiver.pty)

The observer reported `listenerReady` at 15:36:13.350Z and the first snapshot ended at 15:36:13.354Z, epoch 1 through sequence 37. One connection stayed up through the failure and the 15:44:43.432Z snapshot, with no connection-close or resync event in the capture. The recorder suppressed the `availableCommands` payloads and therefore the retained JSONL has sequence omissions. [Receiver event capture](receiver-events.jsonl)

## Send and status

The Lead reported that Sunclaw could not send because its debug enrollment had ended. The Lead authorized one same-Mac substitute over staging Central. At 15:41:42Z, the debug CLI's `whoami --service-directory "$service" --json` resolved the existing `CODEX_THREAD_ID` to the registered `codex-local` sender. [Sender identity](sender-identity.log)

```sh
target/debug/agent-collaboration message send --service-directory "$service" \
  --to '{"machineId":"01a20d47-74ef-73b0-b231-b9163d1e4323","sessionId":"9c21fd3f-c9cd-4e2f-ae8d-0fe2ffedeb06"}' \
  --body 'Focus 2 notice check, same-Mac sender. Token: slate-osprey-1040.'
target/debug/agent-collaboration message status --service-directory "$service" \
  --request-id 01a20e38-7f2c-7c91-9b45-3474ef4c0a10
target/debug/agent-collaboration message status --service-directory "$service" \
  --request-id 01a20e38-7f2c-7c91-9b45-3474ef4c0a10 --json
```

Send output at 15:41:53Z, exit 0:

```text
In outbox. Leaves at 2026-11-24T15:42:00+00:00.
Request id 01a20e38-7f2c-7c91-9b45-3474ef4c0a10.
```

All six status reads exited 0. Each plain read began `Accepted by central. Message id 01a20e38-a1c7-7722-a770-7cef65ef77da.`

| Read time (UTC) | Remaining plain output | JSON delivery value |
| --- | --- | --- |
| 15:42:02Z | Central has no delivery confirmation from the recipient's Mac. | `{"kind":"sent","deadlinePassed":false}` |
| 15:43:02Z | Delivered to the recipient's Mac. | `{"kind":"delivered","arrivedAt":"2026-11-24T15:42:02.210Z","deadlinePassed":false}` |
| 15:44:02Z | Seen: the recipient session was told. | `{"kind":"seen","completedAt":"2026-11-24T15:43:04.272598Z"}` |

[Send output](same-mac-send.log), [verbatim plain and JSON status reads](same-mac-status.log)

## Receiver outcome

| Receipt time (UTC) | Sequence | Evidence |
| --- | --- | --- |
| 15:43:04.274Z | 39 | `You have 1 new message. Read them with message_inbox.` User message item `01a20e39-9450-70a2-8542-eeb7fbd2d2fb`. |
| 15:43:05.962Z | 43 | Receiver started `mcp__agent-router__message_inbox` on the notice turn. |
| 15:43:06.137Z | 45 | Inbox tool item status `failed`. |
| 15:43:09.462Z–15:43:09.756Z | 65–71 | Receiver invoked `ToolSearch` and completed it. |
| 15:43:13.399Z | 121 | Receiver said the first inbox tool failed validation with `missing field caller` and the other inbox tool requires `callerSessionId`, which the receiver did not have. It reported that it could not read the inbox. |
| 15:43:13.418Z | 129 | Notice turn ended normally at `endTurn` with no successful inbox tool result and no body. |

The captured stream contained one notice item and no second notice through 15:44:43.432Z. The operator sent no further input to the receiver and acknowledged no inbox item. No resend or product change was made. This is a same-Mac result through staging Central. The two-Mac path remains unverified.
