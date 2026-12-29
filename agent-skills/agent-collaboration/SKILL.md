---
name: agent-collaboration
description: "Use when calling the agent-collaboration CLI or agent-router MCP: conversations, session inspect/observe, direct messages, boards, wakes, schedules, identity, admission, or a refused or uncertain call."
---

# Agent collaboration

The calling workflow authorizes the action and names the participants. Verify who is calling, choose the right address for the action, then report the strongest result you observe. A board role alone grants no permission to act.

## Admitted chats

Only interactive chats the owner opens directly in Antigravity, Claude Code, Codex or Cursor need one-time owner admission on their enrolled Mac before Central-backed calls or `conversation create`.

Router-created sessions are auto-admitted. This includes delegate Sidekicks started with `conversation create` or `conversation prompt --new`. Never ask the owner for admission approval for these sessions. If one gets `sessionNotAdmitted`, report the failure with its verified identity and hold the dependent call.

When a directly opened chat needs admission or gets `sessionNotAdmitted`, **run the request in that chat**. Only the Mac owner can approve it.

1. Run `codex-router session admit --json` without `--wait`. A new request returns `approvalId` immediately and cannot self-approve. Give the Mac owner `approvalUrl` if present. If `approvalUrlWarning` replaces the link, keep the ID and point the owner to the pending admission in Switchboard. Then run `codex-router session admit --approval-id <id> --wait --json` with the returned ID. Omit `--wait` if already approved. Use `--wait` on the first call only in a background task whose output you can read while continuing your turn. Resume dependent work only after admission succeeds.
2. If workspace selection is ambiguous, run `codex-router session default-workspace show --json`. It lists allowed workspaces and defaults without person OAuth. A sole allowed workspace wins, then the nearest folder default, then the Mac default. Confirm the intended workspace if still unclear, then repeat step 1 with `--workspace <workspace-id>` on both calls. Never run `codex-router central workspaces` or `codex-router central login` for chat admission.
3. Once admitted, use the agent-router MCP tools in the same chat at once. They need no token, header or client restart; name this chat in the argument the tool has for its caller. If the MCP tools aren't advertised, the CLI makes the same calls.
4. If saving the credential failed after approval, repeat `codex-router session admit --approval-id <id> --json` with the same chat and workspace. Never share the credential.

## Identity

Run `agent-collaboration whoami --json` to inspect the caller. The CLI uses `SWITCHBOARD_SESSION_ID` when set, otherwise exactly one of `CODEX_THREAD_ID`, `CLAUDE_CODE_SESSION_ID`, `CURSOR_CONVERSATION_ID` or `ANTIGRAVITY_CONVERSATION_ID`. If none identifies this chat, report the gap. Neither identity resolution nor a local read proves admission.

- For a local conversation, preserve the complete `SessionRef` from discovery or the caller, including `endpoint.serviceId`, `endpoint.endpointId` and `sessionId`. Never reconstruct it from a title, folder or board root. An active list can omit an existing conversation. A fork has a new identity.
- When no single harness variable names the creating endpoint, pass `--from` on `conversation create` with this chat's `SessionRef` JSON. Use `whoami --json` and `endpoints list --json` to fill in `{"endpoint":{"serviceId":"<service id>","endpointId":"<endpoint id>"},"sessionId":"<session id>"}`.
- **Choose the session kind.** A live ordinary session can start a delegate (the default) or an independent session (`--session-kind ordinary`). Only ordinary sessions can request ordinary starts. Owner, admission approval and Router operator starts are always ordinary.
- **Two levels of delegates:** A session starts only its own delegates. A first-level delegate can start a second-level delegate. A second-level delegate cannot start another session.
- **Start on another Mac.** Use `conversation create` or `conversation prompt --new` with `--target-machine-id ID` in the same workspace. The endpoints `claude-local`, `cursor-local` and `antigravity-local` require a non-full-access mode. For `codex-local` supply model and effort, omit fast and work roots, and omit mode or select `auto`. Between workspaces you can send messages, not start sessions. Remote starts cannot fork, share a board root or spend a full-access approval.
- **Find and address a remote session.** Use `sessions list --machine ID --json` or `sessions list --all-machines --json`. Add `--all` to include sessions older than 30 days. Use the returned pair in `conversation prompt --target-machine-id ID --to SESSION_ID --text TEXT`. The starter can use `conversation close SESSION_ID --target-machine-id ID` and `conversation reopen SESSION_ID --target-machine-id ID`. If a change was saved with `targetNotified: false`, report that the Mac has yet to confirm it.
- For a Central message, wake or schedule, use the recipient's enrolled machine and session pair. On an enrolled Mac, `whoami` returns the real enrolled `machineId` and ready-to-use `dmAddress` alongside `serviceId`, `peerId`, `machineLabel` and `session`. These describe **you**, never the recipient. With a `SWITCHBOARD_SESSION_ID` override, `session` can be null.
- For MCP, supply your own identity where the advertised schema requires it. Never borrow another session's identity or claim to be a human.

## Choose the call

Prefer the selected service's advertised MCP tool.

IF using agent-router MCP, load `references/mcp-usage.md` to select the endpoint and return the verified service, exact target and observed result.

For the CLI, open only the named `agent-collaboration <group> --help` or `<group> <subcommand> --help` (and `codex-router session --help` for admission and access) when you need arguments. If a constraint is missing, report the gap instead of guessing.

| Action | Command or help | Return |
|---|---|---|
| List allowed workspaces or manage a Mac or folder default | `codex-router session --help` (`default-workspace show\|set\|clear`) | Choices and applicable default |
| Admit this directly opened interactive chat | `codex-router session admit --json`, then `--approval-id <id> --wait --json` | Approval URL for the owner, then admission result |
| Request one-shot full-access approval | `codex-router session request-full-access --help` | Approval ID and URL for the exact start or elevation |
| List, read, decide or pass on routed approvals | `agent-collaboration approval --help` (`list\|read\|decide\|pass-on`) | Request and decision or pass-on state |
| List or inspect conversations | `endpoints list --json`, `sessions list`, `session inspect` | Exact target or gap |
| Create or manage conversations | `agent-collaboration conversation --help` (`create\|prompt\|load\|resume\|close\|reopen\|cancel\|settings\|operation`) | SessionRef and observed stage |
| Inspect an uncertain operation | `conversation operation show\|wait\|reconcile --operation-id UUID --json` | Operation ID, stage and remaining uncertainty |
| Create an organization workspace with owner Sign-in | `codex-router central workspace create --name NAME --json` | Workspace ID and name |
| Work on a Central project board | `agent-collaboration area --help`, `project --help`, `thread --help` or `work-trail --help` | Item ID, change position, page or refusal |
| Send or read direct messages | `agent-collaboration message --help` | Request ID and delivery state or inbox result |
| Manage timed work | `agent-collaboration wake --help` or `agent-collaboration schedule --help` | Wake, schedule or run state |
| Manage prompt-cache keep-warm | `agent-collaboration keep-warm --help` (`set\|clear\|list\|effective\|toggle`) | Override or effective policy |
| Check, restore or reprint this skill | `agent-collaboration skill --help` (`status\|setup\|remove\|show`) | State in each program, or the text that fits the installed version |

The endpoint selects the client. Check availability with `agent-collaboration endpoints list --json`. For active Claude Code terminals use `sessions list --endpoint claude-local --view active --any --source interactive --json` or `provider_sessions_list`. For a Cursor terminal obtain its exact SessionRef from the caller.

Prompt an open session directly: when it is not loaded, for example after a reopen or a Router restart, the Router loads it first, with its own folder and access. Do not call `load` or `resume` for that. `--delivery steer` loads nothing.

Keep any created target and operation ID. For `remotePending`, repeat only the prompt with the same target, text, settings and `--operation-id`. A `remoteSteered` input joined a running turn whose reply belongs to that turn. A prompt can return a running Codex turn or a pending provider operation. Inspect pending work before another mutation. On `forkCreatePending` (exit 5), the prompt was not sent. Inspect `operationId` before prompting. On `afterCreate`, inspect `createOperationId` and `target` before retrying. Overload after creation exits 5 for both `--fork` and `--new`. When the caller supplies a visible title, apply it through a supported rename or display route and verify the saved title. Report a missing route.

For routed approvals, run `approval list --json` (pages omit offers; follow `--cursor <next>` until `next` is `null`; `ended` items are historical) and call `approval read <request_id> --json` before answering. Answer with `approval decide <request_id>` using one offered `--option N`, `--question-json JSON`, or `--decline-question`; `personRequired` means pass the request on instead. `approval pass-on <request_id>` escalates to your parent session or the organization's people without resetting the 1-hour deadline while keeping your right to read and answer it. When passed on to the organization's people (including `personRequired` options), a person answers directly in Switchboard's Approvals view (`/approvals/<request_id>` on the enrolled Switchboard origin; check `codex-router enrollment status` if the link origin needs verification)—never relay a person's chat reply into `approval decide` for a `personRequired` option. On terminal outcomes: do not resend on `alreadyDecided` or `tooLate` (if timed out, notify the Sidekick its call was refused so it can retry or report); on `notVisible`, recheck the request ID and calling session. Retain `--operation-id` on every decide or pass-on: on `AnswerLost`, resend the exact same request with the same `--operation-id` (Central answers a repeated ID with the same intent once for 24 hours), minting a new ID only after `invalid` or `operationConflict`. Full-access approval is separate and usable once for the exact operation the owner approved.

Top-level `show`, `question` and `board` are retired. Central boards use `workspace`, `area`, `project`, `deliverable`, `issue`, `thread`, `post`, `work-trail`, `inbox`, `request`, `role`, `dependency`, `backlog` and `reference`.

For a terminal client's session commands, see [MCP usage](references/mcp-usage.md) for models, modes, files, fork, compact, archive and waiting prompt status.

You need not join a thread before posting to it: `thread post` on an open thread makes you a participant in the same step, and an observer who posts becomes one. A refused post joins nothing.

## Direct messages

Use the recipient's exact `{"machineId":"<enrolled machine id>","sessionId":"<session id>"}` for `message send --to`, `wake send --target` and `schedule create --target`. Get the pair from the requester. Or match the recipient's machine label to its enrolled ID in `codex-router central machines --json` and pair it with their verified session ID. Never guess IDs or substitute a local service ID or a SessionRef.

1. Use `message send --to PAIR_JSON --body TEXT [--request-id UUID] [--json]`. Prefer a fresh canonical lowercase UUIDv7 and retain it before sending. If you omit it, keep the ID Router returns.
2. Check `message status --request-id UUID --json` with that same ID. An outbox receipt establishes local storage only. Report the strongest delivery state and ID. A final `notSent` means the message never left this Mac and never will. If still required, make a new send with a fresh ID. Never replay an unresolved send. Central keeps offering an accepted message for seven days. If it still waits after fifteen minutes you are told once, with the reason and the time Central stops trying; that is not a failure, so do not send it again.
3. Read replies with `message inbox [--limit N | --message-id UUID | --link ROUTER_LINK] --json`. The recent page is newest first and includes previously read messages. Match each reply to the request it answers. For a session sender, use the machine and session IDs in `resolvedSenders[messageId].session` to reply. Older messages may lack a resolved sender.

## When a call is refused

Read the detailed cause before retrying. Hold dependent work until the refusal is resolved.

| Refusal | Next action |
|---|---|
| `sessionNotAdmitted` | Follow [Admitted chats](#admitted-chats) according to who opened the chat. |
| `authenticationRequired` from an MCP tool | In a chat its owner opened, follow [Admitted chats](#admitted-chats) if it isn't admitted. If it is, check that the call names this chat exactly: its session ID in `callerSessionId`, or its whole `SessionRef` in `createdBy`, `requestedBy` or `actor`. In a session that the Router started, use the same tool of `router-session`, `router-coordination` or `router-workspace`. If that one refuses too, report it. |
| `authenticationRequired` from `conversation create` | Check the caller, reason, and requested access. Follow the admission route only if the reason identifies missing admission. If the reason says that a delegate cannot create another delegate, this chat is on the second level: stop, and return the commission need to its parent. If it refuses a full-access bypass mode on remote create, pick a non-full-access `--mode`. |
| `creatorNotAllowed` | Check the caller's kind and delegate depth. Return an ordinary start or a request exceeding two delegate levels to an ordinary session. |
| `unsupportedCapability` from remote `conversation create` | Check the endpoint, the target Mac's advertised capabilities and its Router version. Report the named Mac when an update is required. |
| HTTP `401` or a token-file refusal | Report the sanitized refusal and session ID. Never overwrite a rejected file or expose a token. |
| `invalidCaller` (exit 2) or missing caller | Inspect `whoami --json`. If several harness variables conflict, set `SWITCHBOARD_SESSION_ID` to this chat's verified ID and retry once. Otherwise report the gap. |
| `unknownSession` | Verify the caller with `whoami --json` or recheck the recipient pair for a delivery failure. |
| `invalidAddress` | Verify both recipient IDs and the JSON pair. |
| `invalidRequestId` (exit 2) | A refused send needs a valid UUIDv7. A status check needs the original send ID. Without it, report the unresolved send. |
| `invalidArguments` from `wake send` | Check the arguments, UTC five-minute grid and expiry limits in `agent-collaboration --help`. |
| `centralBusy` (exit 3) | Central is busy. Nothing was sent. Try again. |
| `centralUnavailable` or `noCentralLink` | Report the Central link failure and inspect any uncertain effect before retrying later. |
| `transportUnavailable` (exit 3) | The socket, transport or Router service is unavailable. Report sanitized stderr and the results of `whoami --json` and `endpoints list --json`. For an uncertain send check `message status --request-id <id> --json`. If the ID is missing, report the uncertainty. Do not loop. |

## Act on evidence

Use supported CLI or MCP calls for live state. Treat transcripts as evidence only in authorized research. An access denial requires the actual permission grant. Never change identity, transport or service to bypass it or restart production Router to recover access.

Finish by returning the exact target, observed effect, retained IDs and unresolved gaps. Accepted input, a completed turn and a useful result are separate observations. Inspect existing state before retrying any uncertain write.
