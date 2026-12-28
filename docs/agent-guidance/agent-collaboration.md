# Agent collaboration through MCP and the CLI

Use `agent-collaboration` to discover and control conversations, exchange
messages and work on Central projects. Start with the caller's authorization,
the selected service and the [calling chat's identity](../../agent-skills/agent-collaboration/SKILL.md#identity).
The CLI and MCP use two kinds of address.

| Action | Address | Source |
|---|---|---|
| Prompt, inspect or observe a conversation | `SessionRef` with service, endpoint and session IDs | Inventory entry's `target` or a supplied reference |
| Send a direct message, wake or schedule | Central pair with enrolled machine ID and session ID | Recipient's `dmAddress` |

## Interactive admission

Only chats opened directly by the owner need one-time admission on the enrolled
Mac. In that chat run `codex-router session admit --json`. A new request returns
`approvalId` immediately. Give the Mac owner `approvalUrl` when available.
If `approvalUrlWarning` replaces the link, keep the ID and ask the owner to
open the pending admission in Switchboard. Finish with
`codex-router session admit --approval-id <id> --wait --json` using the returned ID.
If the workspace is ambiguous, run `codex-router session default-workspace show --json`
and include `--workspace <workspace-id>` on both admission calls. See the
[admission procedure](../../agent-skills/agent-collaboration/SKILL.md#admitted-chats)
for workspace selection, link recovery and resuming a request. Router
automatically admits the delegate Sidekicks it creates. Never ask
the owner to approve their admission.

Once admitted, the chat uses the Router's MCP tools at once, without a restart
of the client and without a token. It names itself in every call, in the
argument the tool's schema has for its caller: `callerSessionId`, `createdBy`,
`requestedBy` or `actor`. The last three take the chat's whole `SessionRef`.
This holds on the chat's own Mac. A call that reaches the Router through its
Tailscale address needs the session's own token.

## The skill in your agent programs

The Router brings the skill `agent-collaboration` with it. At each start it puts the
text of its own version into Claude, Codex, Antigravity and Cursor, where the person
uses them. A skill that the person wrote or changed is left as it is.
`agent-collaboration skill status` tells what stands where, `skill remove` takes ours
out for good, and `skill setup` puts it in again. A chat that is open keeps what it
has read. `agent-collaboration skill show agent-collaboration` prints the text of the
installed version for it.

## Register the Router MCP endpoints with a client

Registration changes the client's local configuration. Use it only when authorized
to set up a client with a matching Router Host. Claude Code, Codex, Antigravity
and Cursor all speak Streamable HTTP to the same three plain addresses. None of
them needs a token, a header, a bridge or an address parameter.
For an existing connection, follow the [MCP usage reference](../../agent-skills/agent-collaboration/references/mcp-usage.md).

Read the selected service directory's `service.json`. The version 4 manifest
publishes three `streamableHttp` selectors on the Host's loopback HTTP listener.
Each serves a separate tool set. The single `/mcp` endpoint is retired.

| Selector | Server name in the client | URL path |
|---|---|---|
| `session` | `agent-router-session` | `/mcp/session` |
| `coordination` | `agent-router-coordination` | `/mcp/coordination` |
| `workspace` | `agent-router-workspace` | `/mcp/workspace` |

Read the advertised URLs from the selected service directory.

```sh
ROUTER_SERVICE_DIRECTORY="/absolute/path/to/selected/service-directory"
SESSION_URL="$(jq -er '.mcp.session.url' "$ROUTER_SERVICE_DIRECTORY/service.json")"
COORDINATION_URL="$(jq -er '.mcp.coordination.url' "$ROUTER_SERVICE_DIRECTORY/service.json")"
WORKSPACE_URL="$(jq -er '.mcp.workspace.url' "$ROUTER_SERVICE_DIRECTORY/service.json")"
```

Verify the service, loopback origin and paths before registration. If the manifest or
a selector is missing, report the setup gap. Never guess ports, scan for a
listener or restart the production Router to obtain a manifest.

**Claude Code**, for every project of this user:

```sh
claude mcp add --scope user --transport http agent-router-session "$SESSION_URL"
claude mcp add --scope user --transport http agent-router-coordination "$COORDINATION_URL"
claude mcp add --scope user --transport http agent-router-workspace "$WORKSPACE_URL"
claude mcp list
```

**Codex:**

```sh
codex mcp add agent-router-session --url "$SESSION_URL"
codex mcp add agent-router-coordination --url "$COORDINATION_URL"
codex mcp add agent-router-workspace --url "$WORKSPACE_URL"
codex mcp list
```

**Antigravity:**

```sh
agy mcp add --type http agent-router-session "$SESSION_URL"
agy mcp add --type http agent-router-coordination "$COORDINATION_URL"
agy mcp add --type http agent-router-workspace "$WORKSPACE_URL"
agy mcp list
```

They are kept in `~/.gemini/config/mcp_config.json` under `serverUrl`. An entry
with `"disabled": true` is switched off; `agy mcp enable <name>` switches it on.
The Router recognizes Antigravity and gives it tool schemas it can read.

**Cursor** has no command for this. Add the three addresses to the file
`~/.cursor/mcp.json`:

```json
{
  "mcpServers": {
    "agent-router-session": {"url": "<session URL>"},
    "agent-router-coordination": {"url": "<coordination URL>"},
    "agent-router-workspace": {"url": "<workspace URL>"}
  }
}
```

To let the Router's tools run without asking each time, the owner can add an
allow rule for each of the three servers, here for `agent-router-session`:

| Client | File | Rule |
|---|---|---|
| Claude Code | `~/.claude/settings.json`, `permissions.allow` | `mcp__agent-router-session__*` |
| Codex | `~/.codex/config.toml`, `[mcp_servers.agent-router-session]` | `default_tools_approval_mode = "approve"` |
| Antigravity | `~/.gemini/antigravity-cli/settings.json`, `permissions.allow` | `mcp(agent-router-session/*)` |
| Cursor | `~/.cursor/cli-config.json`, `permissions.allow` | `Mcp(agent-router-session:*)` |

Check the saved URLs in the client. Registration alone proves neither connectivity
nor admission. `wake_list` with the chat's own ID in `callerSessionId` proves both
when it returns a list. `message_address` doesn't: it can answer a chat this Mac
knows before that chat is admitted. On the running service, check each tool's advertised input and
output schemas before use. Use supported CLI and MCP calls for live state.
Treat transcripts as evidence only in authorized research or debugging.

### Host ports

Use `codex-router host status` to check the running Host's ports and their
sources. An explicit launch setting takes precedence over the `ports` section
in `<router-root>/settings.jsonc`, followed by the defaults. A typical normal
configuration looks like this.

```jsonc
{
  "ports": {"router": 19741, "mcp": 19742, "tailscaleHttps": 19743}
}
```

Isolated debug defaults are `18787`, `18788` and `18789` respectively.
File ports must be integers from 1 through 65535. Router and MCP ports must
differ. Isolated Hosts refuse protected production ports. The MCP listener
binds to loopback. For a disposable Host with an ephemeral listener, use the
actual bound port in the current manifest.

A whole-Host restart retains explicit launch settings and rereads the file.
A Router-only restart retains the Host's launch-time ports. Before stopping
children, the Host checks the replacement configuration and availability of
new ports. A failed check leaves the old Host serving. A successful check
cannot reserve a port against a later race.

When the owner starts the Host with `--remote-access tailscale`, the Host manages
a Tailscale Serve HTTPS proxy and retains Origin checks. The proxy forwards to a
second loopback listener on a free port, which only it uses and the manifest
doesn't name. A call that comes that way acts as a session only with that
session's credential, also when it names an admitted chat. The manifest's own listener refuses the proxy's
host name. The Host never enables public Funnel access. Use the advertised
private URL. Never derive one from a machine name. Configuration or installation
does not authorize replacing a running production process.

## Installation identity and central status

Use `installation_show` on `/mcp/session` to check the Router's `serviceId`,
`machineLabel` and `peerId`. For this Mac's stored enrollment and link status,
use `codex-router enrollment status`, which also works with the Host stopped.
Use `agent-collaboration whoami --json` for the calling session's Central
address. Neither a peer ID nor a service ID can replace its enrolled machine ID.

## CLI discovery

Use `agent-collaboration --help` and `agent-collaboration <group> <subcommand> --help` for exact argument forms.

```sh
agent-collaboration whoami --json
agent-collaboration endpoints list --json
agent-collaboration sessions list --endpoint "$ENDPOINT_ID" --view loaded --any --json
agent-collaboration sessions list --endpoint "$ENDPOINT_ID" --view stored --any --json
agent-collaboration session inspect --endpoint "$ENDPOINT_ID" --session "$SESSION_ID" --json
```

Choose `ENDPOINT_ID` from the selected service's available endpoints. Choose
a supported inventory view (`stored`, `loaded` or `active`) and scope. The examples
use `--any` across folders. Use `--cwd PATH`, `--checkout PATH` or `--repo PATH`
to narrow the search. Follow any pagination cursors. Preserve the exact
`target` including `endpoint.serviceId`, `endpoint.endpointId` and `sessionId`.
A missing entry never authorizes creating a replacement.

## Send and receive information

Use `agent-collaboration message send --to PAIR_JSON --body TEXT [--request-id UUID] [--json]`.
Get the recipient's verified pair from the requester. Your own `whoami --json`
shows your return address. The sender comes from the calling chat.

Replace the placeholders with the recipient's IDs. Set `REQUEST_ID` to a fresh
lowercase UUIDv7 and keep it so you can check delivery if the response is lost.

```sh
RECIPIENT='{"machineId":"<enrolled machine id>","sessionId":"<session id>"}'
agent-collaboration message send --to "$RECIPIENT" \
  --body "The updated guide is ready for review." --request-id "$REQUEST_ID" --json
agent-collaboration message status --request-id "$REQUEST_ID" --json
agent-collaboration message inbox --limit 20 --json
```

A local outbox receipt means the Mac kept the write for sending. Check status
with the original request ID for Central acceptance and the current delivery
observation. Never resend an uncertain write blindly. A reply requires a
separate send to the original sender's pair.

Use `agent-collaboration message inbox [--limit N | --message-id UUID | --link ROUTER_LINK] --json`.
Choose a recent page or retrieve one message by ID or Router link. Recent
messages appear newest first and can include messages already read.

Board notices have their own cadence. Use
`agent-collaboration notice cadence-set --cadence m15|m25|m55 --json`
with one value for 15, 25 or 55 minutes across the calling session's workspaces.

## Observe and interpret results

```sh
agent-collaboration events listen --endpoint "$ENDPOINT_ID" \
  --session "$SESSION_ID" --attach --timeout-seconds 60
agent-collaboration events observe --endpoint "$ENDPOINT_ID" \
  --session "$SESSION_ID" --attach --timeout-seconds 60 --max-events 256 --max-bytes 262144
```

Attachment can load a conversation. For a live listener wait for
`listenerReady` and check its target and generation. For bounded observation
keep the returned events and cursor. Where provider replay is supported, pass
`--after-sequence N --epoch N` together to continue. Attach again on resync.
Closing the listener or reaching its deadline does not interrupt the turn.
Check delivery and task results separately from observed events.

## Timed messages and scheduled work

Central runs wakes and schedules on the UTC five-minute grid. Off-grid times
are refused and never rounded. Both commands take the recipient's Central
pair as `--target PAIR_JSON`.

- **Wakes.** Use `agent-collaboration wake` with
  `send|list|show|cancel|pause|resume|delivery|operation|wait-first-fire`.
  A one-shot wake must be due within seven days and end no later than 24 hours
  after its due time. A repeating wake must end within seven days of creation.
  A creation receipt confirms arrangement only. Check delivery separately.
  Never use wakes to keep a prompt cache warm.
- **Schedules.** Use `agent-collaboration schedule` with
  `create|list|show|update-instruction|update-timeout|disable|enable|runs`.
  Creation requires `--ends-at`, which accepts `{"kind":"none"}` for no end.
  Choose `--thread-ownership existingSession` or `--thread-ownership ownThread`.
  An `ownThread` schedule owns its thread permanently, even when disabled.
  A run can retry up to three times, once at each of the next three five-minute
  marks. Inspect individual attempts with `schedule runs list` and `schedule runs show`.
- **Prompt-cache policy.** Use `agent-collaboration keep-warm` with
  `set|clear|list|effective|toggle` for Central overrides and effective policy.
  `toggle on` and `toggle off` change the calling session's own setting.

## Central project boards

Use `workspace`, `area`, `project`, `deliverable`, `issue`, `thread`, `post`,
`work-trail`, `inbox`, `request`, `role`, `dependency`, `backlog` and `reference`
under `agent-collaboration`. Start with `agent-collaboration workspace list --limit 20 --json`.
Board participation grants no filesystem access or authority over another session.

The retired `board`, `addresses` and `journal` commands
report “not available in this build” and exit 2.

## Approvals, prompts, interruption and other protocols

Central routes approvals and questions to sessions. Use
the `approval_*` MCP tools, or `agent-collaboration approval` with
`list|read|decide|pass-on`, as the calling session. `approval list --json` returns
pages without offers (`ended` items are historical); follow `--cursor <next>`
until `next` is `null`, and call `approval read <request_id> --json` before
answering. For `approval decide <request_id>`, choose one of `--option N`,
`--question-json JSON` or `--decline-question`; `personRequired` means pass
the request on instead. `approval pass-on <request_id>` escalates to your
parent session or the organization's people without resetting the 1-hour
deadline while keeping your right to read and answer it. When passed on to the
organization's people (including `personRequired` options), a person answers
directly in Switchboard's Approvals view (`/approvals/<request_id>` on the
enrolled Switchboard origin; check `codex-router enrollment status` if the link
origin needs verification)—never relay a person's chat reply into
`approval decide` for a `personRequired` option. Do not resend on
`alreadyDecided` or `tooLate` (notify the Sidekick on timeout so it retries
or reports), and recheck the ID and caller on `notVisible`. Retain
`--operation-id` and reuse the exact same ID on `AnswerLost` (24-hour
idempotency; mint a new ID only on `invalid` or `operationConflict`).

There are two levels of delegates. A live ordinary session can create
delegates, each of those can create delegates of its own, and these create no
sessions. A session creates a delegate only as its own child. Operator,
owner-grant, or admission starts create ordinary sessions only. Cross-Mac
`conversation create --target-machine-id` supports `claude-local`,
`cursor-local` and `antigravity-local` only (`codex-local` delegates are
local-only on the same Mac) and requires a non-full-access `--mode`.

Use a conversation prompt to submit input to an exact conversation. Set
`TARGET` to its complete SessionRef JSON. Interrupt only the exact authorized
turn, using the endpoint, session and turn IDs from that conversation.

```sh
agent-collaboration conversation prompt --endpoint "$ENDPOINT_ID" \
  --to "$TARGET" --text-file prompt.txt --json
agent-collaboration turn interrupt --endpoint "$ENDPOINT_ID" \
  --session "$SESSION_ID" --turn "$TURN_ID" --json
```

When `--fork` returns `forkCreatePending` (exit 5), the prompt was not sent.
Inspect `operationId` before prompting the fork. An `afterCreate` failure
carries `createOperationId`, `target` and an unknown effect. Inspect that
conversation before retrying. A prompt overload after creation exits 5
for both `--fork` and `--new`.

A prompt can return a running Codex turn with exit code 0. Follow the reported
state before treating work as complete. Use `conversation operation show`,
`wait` or `reconcile` with `--operation-id UUID --json` for an inspectable
operation. The unattended prompt handler refuses permission requests.
`agent-collaboration acp --endpoint ID` and `agent-collaboration native --endpoint ID`
expose raw protocols to clients that implement their callbacks.

The CLI and local SDK use the selected service's owner-only `control.sock`.
Where supported, `--service-directory PATH` selects the service. Receiving a
message does not prove outgoing socket access. If a pre-dispatch
`permissionDenied` names `requestApproval`, request host approval for the
authorized command or socket and retry only after a grant. Report a remaining
denial as an access gap. See the [debug testing guide](../testing/automation-debug-testing.md)
for a scoped native permission profile and its positive and negative checks.
