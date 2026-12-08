# OpenCode screen events: what the screen can render

Read-only survey, 2026-12-03. Source: `/Users/shravansunder/code/projects/agentswitchboard-tui`.
Short path prefixes used below:

- `data.ts` = `vendors/opencode/packages/client/src/solid/data.ts` (the screen's reducer)
- `sev.ts` = `vendors/opencode/packages/schema/src/session-event.ts`
- `msg.ts` = `vendors/opencode/packages/schema/src/session-message.ts`
- `schema/` = `vendors/opencode/packages/schema/src/`
- `tui/` = `vendors/opencode/packages/tui/src/`
- `publish.ts` = `vendors/opencode/packages/core/src/session/runner/publish-llm-event.ts`
- `bus.ts` = `vendors/opencode/packages/core/src/bus.ts`
- `stream.ts` = `apps/agentswitchboard-tui/open-code-stream.ts` (our shim's event emitter)
- `shim.ts` = `apps/agentswitchboard-tui/open-code-shim.ts` (our shim's HTTP routes)

"Inferred" marks a conclusion I drew from reading code, not one the code states.

## 0. Ground rules that apply to every row

- Envelope. Every event is `{ id: "evt_…", created: number, type, data, location?: {directory, workspaceID?}, metadata?: Record<string, unknown> }`. Durable events also carry `durable: { aggregateID, seq, version }`. See `schema/event.ts:108-116` (durable) and `schema/event.ts:133-139` (ephemeral).
- Durable vs ephemeral is fixed by the definition: `Event.durable(...)` or `Event.ephemeral(...)`. The bus stores only durable events (`bus.ts:302-303`, `bus.ts:464-478`). Ephemeral events are routed and notified, never stored (`bus.ts:479-482`).
- The client does not validate SSE payloads against the schema. It does `JSON.parse(data) as A` (`vendors/opencode/packages/client/src/promise/generated/client.ts:461-466`). Unknown event types reach the reducer and fall through the switch.
- The client caps one SSE event at 16 MiB (`generated/client.ts:358`, `:447`). Over that, it throws `SseEventTooLarge` and the stream reconnects (inferred from `vendors/opencode/packages/client/src/solid/connection.ts:136-137`, `:150-181`).
- `durable.seq` is only logged. Nothing in the client orders, dedupes or resumes by it (`connection.ts:127-133`). Reconnect opens a fresh `/api/event` with no cursor (`generated/client.ts:2336-2346`).
- The first event on every stream must be `server.connected`, or the client drops the stream (`connection.ts:106-107`).
- `SessionMessage.ID` must start with `msg_` (`msg.ts:21-28`). `SessionMessage.ID.fromEvent(event.id)` replaces a leading `evt_` with `msg_` and runs `schema.make`, which throws on a failed check (Effect `Schema.make` docs, `vendors/opencode/node_modules/.bun/effect@4.1.0/node_modules/effect/src/Schema.ts:225-239`). So any reducer branch that calls `fromEvent` throws if `event.id` does not start with `evt_` (inferred).
- All session events carry `sessionID: SessionID` (`sev.ts:29-31`). It is omitted from the payload column below.
- The reducer has 73 `case` labels (`data.ts:743-1473`). Two more types, `credential.updated` and `credential.switched`, are handled by an `if` (`data.ts:1359`).
- The second switch (`data.ts:1393-1476`) runs only when `event.location` is set (`data.ts:1392`). Events in it are dropped without a `location`.

## 1. Event catalogue

Columns: event; payload fields (schema anchor); what the reducer does (data.ts anchor); durable or ephemeral (anchor); does our shim emit it today (stream.ts anchor).

### Text (3 types; shim emits 2)

| Event | Payload | Reducer | Durability | Shim |
|---|---|---|---|---|
| `session.text.started` | `assistantMessageID: msg_ id`, `ordinal: int>=0` (`sev.ts:408-416`) | Pushes an empty `{type:"text", text:""}` part onto the assistant's `content` (`data.ts:1087-1091`) | durable (`sev.ts:408`) | yes (`stream.ts:98-104`) |
| `session.text.delta` | `assistantMessageID`, `ordinal`, `delta: string` (`sev.ts:420-428`) | Appends `delta` to the last text part of that assistant (`data.ts:1092-1096`, `editText` at `data.ts:562-567`) | ephemeral (`sev.ts:420`) | no |
| `session.text.ended` | `assistantMessageID`, `ordinal`, `text: string`, `native?` (`sev.ts:431-441`) | Replaces the last text part's text with `text` (`data.ts:1097-1101`) | durable (`sev.ts:431`) | yes, sent on every update with full text (`stream.ts:106-112`) |

### Reasoning (3 types; shim emits 0)

| Event | Payload | Reducer | Durability | Shim |
|---|---|---|---|---|
| `session.reasoning.started` | `assistantMessageID`, `ordinal`, `native?` (`sev.ts:446-455`) | Pushes `{type:"reasoning", text:"", native, time:{created}}` (`data.ts:1166-1175`) | durable | no |
| `session.reasoning.delta` | `assistantMessageID`, `ordinal`, `delta` (`sev.ts:459-467`) | Appends to the last reasoning part with no `time.completed` (`data.ts:1176-1180`, `editReasoning` at `data.ts:568-575`) | ephemeral (`sev.ts:459`) | no |
| `session.reasoning.ended` | `assistantMessageID`, `ordinal`, `text`, `native?` (`sev.ts:470-480`) | Sets full text and `time.completed`; merges `native` (`data.ts:1181-1187`) | durable | no |

### Tool (7 types; shim emits 0)

Tool base fields: `assistantMessageID`, `id: string` (the call id) (`sev.ts:485-489`).

| Event | Payload | Reducer | Durability | Shim |
|---|---|---|---|---|
| `session.tool.input.started` | base + `name: string` (`sev.ts:492-499`) | Pushes `{type:"tool", id, name, time:{created}, state:{status:"streaming", input:""}}` (`data.ts:1102-1112`) | durable | no |
| `session.tool.input.delta` | base + `delta: string` (`sev.ts:503-509`) | If state is `streaming`, appends to the raw `input` string (`data.ts:1113-1117`) | ephemeral (`sev.ts:503`) | no |
| `session.tool.input.ended` | base + `text: string` (`sev.ts:512-519`) | If state is `streaming`, sets raw `input` to `text` (`data.ts:1118-1122`) | durable | no |
| `session.tool.called` | base + `input: Record<string, unknown>`, `executed: boolean`, `native?` (`sev.ts:523-531`) | Sets `time.ran`, `executed`, `native`; state becomes `{status:"running", input, metadata:{}}` whatever the prior state (`data.ts:1123-1130`) | durable | no |
| `session.tool.progress` | base + `metadata: Record<string, Json>` (`sev.ts:536-542`) | If `running`, replaces `state.metadata` (`data.ts:1131-1135`) | ephemeral (`sev.ts:536`) | no |
| `session.tool.success` | base + `content: NonEmptyArray<Content>`, `metadata?: Record<string, Json>`, `executed: boolean`, `native?` (`sev.ts:546-559`, version 2) | Only if `running`: state becomes `{status:"completed", input, metadata, content}`; sets `time.completed` (`data.ts:1136-1149`) | durable v2 (`sev.ts:547-551`) | no |
| `session.tool.failed` | base + `error: SessionError`, `content?: NonEmptyArray<Content>`, `metadata?`, `executed`, `native?` (`sev.ts:567-581`, version 2) | Only if `streaming` or `running`: state becomes `{status:"error", error, input, metadata, content}`; a raw-string input becomes `{}` (`data.ts:1150-1165`) | durable v2 (`sev.ts:568-572`) | no |

### Shell (5 types; shim emits 0)

| Event | Payload | Reducer | Durability | Shim |
|---|---|---|---|---|
| `session.shell.started` | `shell: Shell.Info` = `{id:"sh_…", status:"running"\|"exited"\|"timeout"\|"killed", command, cwd, shell, file, pid?, exit?, signal?, metadata, time:{started, completed?}}` (`sev.ts:311-318`, `schema/shell.ts:41-55`) | Inserts a standalone `type:"shell"` transcript message with id `fromEvent(event.id)` (`data.ts:985-997`) | durable | no |
| `session.shell.ended` | `shell: Shell.Info`, `output: {output: string, cursor, size, truncated: boolean}` (`sev.ts:321-329`, `schema/shell.ts:77-84`) | Only if the session's messages are loaded: finds the shell message by `shellID`; sets status, exit, output, `time.completed` (`data.ts:998-1008`) | durable | no |
| `shell.created` | `info: Shell.Info` (`schema/shell.ts:58`) | Needs `event.location`. Adds the shell to the location's running-shell map (`data.ts:1422-1429`) | ephemeral | no |
| `shell.exited` | `id`, `exit?`, `status` (`schema/shell.ts:59`) | Needs `event.location`. Removes the shell from the map (`data.ts:1430-1436`) | ephemeral | no |
| `shell.deleted` | `id` (`schema/shell.ts:60`) | Same as `shell.exited` (`data.ts:1431-1436`) | ephemeral | no |

### Step / execution (10 types; shim emits 2)

| Event | Payload | Reducer | Durability | Shim |
|---|---|---|---|---|
| `session.step.started` | `assistantMessageID`, `agent: string`, `model: {id, providerID, …}`, `snapshot?`, `started: int` (`sev.ts:334-346`) | If the id exists: resets agent, model, retry, error, finish, times (keeps content). Else closes the open assistant (`time.completed = event.created`) and appends a new `type:"assistant"` message with empty content (`data.ts:1009-1044`) | durable | yes (`stream.ts:86-97`) |
| `session.step.streamed` | `assistantMessageID` (`sev.ts:361-368`) | Sets `time.streamed` (`data.ts:1045-1049`) | durable | no |
| `session.step.first-token` | `assistantMessageID` (`sev.ts:350-357`) | Sets `time.firstToken` (`data.ts:1050-1054`) | durable | no |
| `session.step.ended` | `assistantMessageID`, `finish: "stop"\|"length"\|"tool-calls"\|"content-filter"\|"error"\|"unknown"`, `rawFinish?`, `native?`, `cost: number`, `tokens: {input, output, reasoning, cache:{read, write}}`, `snapshot?`, `files?` (`sev.ts:371-385`, `schema/llm.ts:5`, `schema/token-usage.ts:6-14`) | Sets `time.completed`, finish, cost, tokens, snapshot end (`data.ts:1055-1066`) | durable | yes, with zero tokens (`stream.ts:114-125`) |
| `session.step.failed` | `assistantMessageID`, `error: {type, message, status?, response?, retryAfterMs?}`, `finish?: "content-filter"`, `rawFinish?`, `native?`, `cost?`, `tokens?`, `snapshot?`, `files?` (`sev.ts:388-403`, `schema/session-error.ts:7-14`) | Sets `time.completed`, `finish` (default `"error"`), `error`; clears retry; sets cost/tokens if both given. Budget errors refresh usage limits (`data.ts:1067-1086`) | durable | no |
| `session.retry.scheduled` | `assistantMessageID`, `attempt: int>=1`, `at: int`, `error` (`sev.ts:585-594`) | Sets `assistant.retry` (`data.ts:1188-1192`) | durable | no |
| `session.execution.started` | (none) (`sev.ts:245`) | Sets session status `running`; refetches session info if known (`data.ts:1193-1199`) | durable | no |
| `session.execution.succeeded` | (none) (`sev.ts:248`) | Shared branch: status `idle`; clears retry on open assistant; inserts `type:"idle"` marker `outcome:"succeeded"`; refetches messages if any tool is still `streaming`/`running`; refetches session info (`data.ts:1212-1251`) | durable | no |
| `session.execution.failed` | `error: SessionError` (`sev.ts:251-255`) | Same branch; idle marker `outcome:"failed"` with `error` (`data.ts:1212-1251`) | durable | no |
| `session.execution.interrupted` | `reason: "user"\|"shutdown"\|"superseded"\|"inactivity"` (`sev.ts:258-262`) | Same branch; idle marker `outcome:"interrupted"`. With `reason:"shutdown"` it stops before the marker (`data.ts:1222`) | durable | no |

### Compaction (4 types; shim emits 0)

| Event | Payload | Reducer | Durability | Shim |
|---|---|---|---|---|
| `session.compaction.started` | `reason: "auto"\|"manual"`, `inputID?: msg_ id` (`sev.ts:599-606`) | Removes the pending inbox row `inputID`; inserts `type:"compaction", status:"running", summary:""` with id `inputID ?? fromEvent(event.id)` (`data.ts:1200-1211`) | durable | no |
| `session.compaction.delta` | `text: string` (`sev.ts:610-616`) | Only if messages loaded: appends to the running compaction's summary (`data.ts:1282-1288`) | ephemeral (`sev.ts:610`) | no |
| `session.compaction.ended` | `reason`, `model?`, `native?`, `text`, `cost?`, `tokens?` (`sev.ts:619-632`, `msg.ts:266-276`) | Completes the last running compaction, or appends a completed one (`data.ts:1289-1318`) | durable | no |
| `session.compaction.failed` | `reason`, `error`, `inputID?`, `cost?`, `tokens?` (`sev.ts:636-646`) | Replaces the running compaction with `status:"failed"`, or appends one (`data.ts:1319-1342`) | durable | no |

### Permission / form (5 types; shim emits 0)

| Event | Payload | Reducer | Durability | Shim |
|---|---|---|---|---|
| `permission.asked` | `id: "per…"`, `sessionID`, `action: string`, `resources: string[]`, `save?: string[]`, `metadata?`, `source?: {type:"tool", messageID, id}`, `message?` (`schema/permission.ts:26-45`) | Appends to `session.permission[sessionID]` unless the id exists (`data.ts:1343-1349`) | ephemeral (`schema/permission.ts:45`) | no |
| `permission.replied` | `sessionID`, `requestID`, `reply: "once"\|"always"\|"reject"` (`schema/permission.ts:46-53`) | Removes the request (`data.ts:1350-1352`) | ephemeral | no |
| `form.created` | `form: {id, sessionID: string, title, metadata?, fields}` (`schema/form.ts:125-138`, `:173`) | Needs `event.location`. Appends to `session.form[form.sessionID]` (`data.ts:1415-1421`) | ephemeral | no |
| `form.replied` | `id`, `sessionID`, `answer` (`schema/form.ts:174`) | Removes the form (`data.ts:1353-1356`) | ephemeral | no |
| `form.cancelled` | `id`, `sessionID` (`schema/form.ts:175`) | Removes the form (`data.ts:1353-1356`) | ephemeral | no |

### Inbox (4 types; shim emits 2)

Inbox item: `{type:"user", payload:{text, files?, agents?, skills?, metadata?}, delivery:"steer"\|"queue"}` or `synthetic` / `compaction` / `move` (`schema/session-inbox.ts:11`, `:44-55`).

| Event | Payload | Reducer | Durability | Shim |
|---|---|---|---|---|
| `session.inbox.enqueued` | `inboxID: msg_ id`, `item` (`sev.ts:220-227`) | Adds to pending; for `user`/`synthetic` also inserts a transcript row with id `inboxID` (`data.ts:943-960`, `admitLocal` `data.ts:482-495`, `materializeInboxMessage` `data.ts:497-508`) | durable | yes (`stream.ts:145-151`) |
| `session.inbox.delivered` | `inboxID` (`sev.ts:213-217`) | Removes from pending; if it was pending, moves its row to the end and sets `time.created = event.created` (`data.ts:919-934`) | durable | yes (`stream.ts:152-158`) |
| `session.inbox.delivery.changed` | `inboxID`, `delivery` (`sev.ts:237-241`) | Updates the pending row's delivery (`data.ts:935-937`) | durable | no |
| `session.inbox.cancelled` | `inboxID` (`sev.ts:230-234`) | Removes from pending and transcript (`data.ts:938-942`) | durable | no |

### Session lifecycle / metadata (17 types; shim emits 1)

| Event | Payload | Reducer | Durability | Shim |
|---|---|---|---|---|
| `session.created` | `projectID`, `location`, `subpath?`, `parentID?`, `slug`, `title?`, `agent?`, `model?`, `metadata?`, `permissions?`, `version` (`sev.ts:39-57`) | Refetches session info; marks pending and message reads as already complete, so the screen will NOT fetch messages for it (`data.ts:784-795`) | durable | no |
| `session.deleted` | (none) (`sev.ts:182-189`) | Marks deleted, drops all its state (`data.ts:796-798`) | durable v2 | no |
| `session.usage.updated` | `cost: number`, `tokens` (`sev.ts:172-179`) | If session info is loaded, sets `info.cost` and `info.tokens` (`data.ts:799-805`) | ephemeral (`sev.ts:172`) | no |
| `session.agent.selected` | `agent`, `previous?` (`sev.ts:60-68`) | Sets `info.agent`; inserts `agent-switched` row (`data.ts:806-818`) | durable | no |
| `session.model.selected` | `model`, `previous?` (`sev.ts:71-79`) | Sets `info.model`; if messages loaded inserts `model-switched` row, then GETs that one message (`data.ts:819-843`) | durable | no |
| `session.renamed` | `title` (`sev.ts:92-99`) | Refetches info, then sets title (`data.ts:844-856`) | durable | no |
| `session.permissions` | `permissions: {action, resource, effect}[]` (`sev.ts:112-119`) | Sets `info.permissions` (`data.ts:857-860`) | durable | no |
| `session.metadata.updated` | `metadata` (`sev.ts:102-109`) | Replaces `info.metadata` (`data.ts:861-865`) | durable | no |
| `session.archived` | (none) (`sev.ts:133-137`) | Sets `time.archived` (`data.ts:866-869`) | durable | no |
| `session.unarchived` | (none) (`sev.ts:140-144`) | Clears `time.archived` (`data.ts:870-873`) | durable | no |
| `session.moved` | `location`, `projectID`, `subpath?` (`sev.ts:82-89`, `schema/session-inbox.ts:38-42`) | Updates info; inserts `location-switched` row (`data.ts:874-896`) | durable | no |
| `session.instructions.updated` | `delta`, `text?` (`sev.ts:266-281`) | If `text` set, inserts a `type:"system"` row (`data.ts:961-974`) | durable v2 | no |
| `session.synthetic` | `text`, `description?`, `metadata?` (`sev.ts:284-293`) | Inserts a `type:"synthetic"` row with id `fromEvent(event.id)` (`data.ts:975-984`) | durable | yes, for notices (`stream.ts:128-134`) |
| `session.viewed` | `idle: number` (`sev.ts:122-130`) | Refetches session info (`data.ts:1252-1256`) | durable | no |
| `session.revert.staged` | `revert` (`sev.ts:652-655`) | Sets `info.revert` (`data.ts:1257-1260`) | durable | no |
| `session.revert.cleared` | (none) (`sev.ts:657`) | Clears `info.revert` (`data.ts:1261-1264`) | durable | no |
| `session.revert.committed` | `to: msg_ id` (`sev.ts:658-661`) | Drops pending and transcript rows with `id >= to` by string compare (`data.ts:1265-1281`) | durable | no |

### Everything else (15 types; shim emits 1)

| Event | Payload | Reducer | Durability | Shim |
|---|---|---|---|---|
| `server.connected` | `{}` (`schema/server-event.ts:5`) | GETs `/api/session/active`, `/api/location`, VCS, project list (`data.ts:743-780`) | ephemeral | yes (`stream.ts:48-53`) |
| `project.updated` | Project fields (`schema/project.ts:40-49`, `:61`) | Replaces project info (`data.ts:781-783`) | ephemeral | no |
| `worktree.resolved` | `projectID`, `directory`, `previous`, `adopted?` (`schema/worktree.ts:60-69`) | Re-homes sessions to the resolved project (`data.ts:897-918`) | durable, aggregate `projectID` | no |
| `provider.updated` | `{}` (`schema/provider.ts:29`) | Needs location. Refetch provider list (`data.ts:1395-1397`) | ephemeral | no |
| `model.updated` | `{}` (`schema/model.ts:14`) | Refetch model list (`data.ts:1398-1400`) | ephemeral | no |
| `agent.updated` | `{}` (`schema/agent.ts:11`) | Refetch agent list (`data.ts:1401-1403`) | ephemeral | no |
| `command.updated` | `{}` (`schema/command.ts:7`) | Refetch command list (`data.ts:1404-1406`) | ephemeral | no |
| `skill.updated` | `{}` (`schema/skill.ts:36`) | Refetch skill list (`data.ts:1407-1409`) | ephemeral | no |
| `vcs.branch.updated` | `branch?` (`schema/vcs-event.ts:7-12`) | Refetch VCS info (`data.ts:1410-1414`) | ephemeral | no |
| `reference.updated` | `{}` (`schema/reference.ts:8`) | Refetch references (`data.ts:1437-1439`) | ephemeral | no |
| `integration.updated` | `{}` (`schema/integration.ts:61-64`) | Refetch integrations, models, providers, usage limits (`data.ts:1440-1456`) | ephemeral | no |
| `config.updated` | `{}` (`schema/config.ts:140-143`) | Refetch config and websearch (`data.ts:1457-1460`) | ephemeral | no |
| `websearch.updated` | `{}` (`schema/websearch.ts:40-43`) | Refetch websearch providers (`data.ts:1461-1463`) | ephemeral | no |
| `mcp.status.changed` | `server: string` (`schema/mcp-event.ts:22-27`) | Debounced refetch of MCP servers (`data.ts:1467-1472`) | ephemeral | no |
| `mcp.resources.changed` | `server: string` (`schema/mcp-event.ts:13-18`) | Refetch MCP resources (`data.ts:1473-1474`) | ephemeral | no |

Also handled outside the switch: `credential.updated` (`integrationID`, `credentialID`) and `credential.switched` (`integrationID`, `credentialID | null`) (`schema/credential.ts:18-25`, `data.ts:1359-1390`). Both ephemeral. Shim: no.

Session event types in the schema that the reducer ignores: `session.forked` (`sev.ts:192-205`), `session.skill.activated` (`sev.ts:297-306`). Internal or replay-only, never sent to clients: `session.usage.recorded`, `session.message.content.updated` (`sev.ts:148-169`, `sev.ts:628-629`, `sev.ts:720-725`).

Shim events the reducer ignores: `session.status` (`stream.ts:68-73`; schema `schema/session-status-event.ts:35-44`) has no case in `data.ts`. `tui.toast.show` (`stream.ts:169-174`) is handled by the TUI app, not the reducer (`tui/app.tsx:1342`).

Summary: 73 cases. Shim emits 8 of them: `server.connected`, `session.step.started`, `session.text.started`, `session.text.ended`, `session.step.ended`, `session.synthetic`, `session.inbox.enqueued`, `session.inbox.delivered`.

## 2. Tool calls in detail

### What OpenCode itself publishes, in order

1. `session.tool.input.started {id, name}` (`publish.ts:302-324`). Before it, held text/reasoning deltas are flushed so order on screen matches the model (`publish.ts:289-294`, `:317`).
2. `session.tool.input.delta`: OpenCode does NOT publish it. The publisher builds the tool-input fragment with no delta callback (`publish.ts:274-287`), and a test asserts it is never published (`vendors/opencode/packages/core/test/session-runner-tool-events.test.ts:512-527`). The reducer still accepts it (`data.ts:1113-1117`).
3. `session.tool.input.ended {id, text}` with the full raw argument text (`publish.ts:274-287`).
4. `session.tool.called {id, input: object, executed, native?}` (`publish.ts:491-509`). `executed` is true only for provider-hosted tools. If no input-start was seen, OpenCode emits `input.started` first (`publish.ts:493`).
5. Zero or more `session.tool.progress {id, metadata}` while running. Each replaces the whole metadata (`publish.ts:566-576`).
6. Exactly one terminal event, `session.tool.success` or `session.tool.failed` (`publish.ts:579-596`, `:367-382`, `:510-545`).

Identity: `(sessionID, assistantMessageID, id)`. The reducer finds the part with `findLast(type === "tool" && id === toolID)` inside the assistant message (`data.ts:554-561`). The tool name comes only from `input.started` (`data.ts:1102-1112`).

### What each terminal event carries

- `content` is a non-empty array of `{type:"text", text}` or `{type:"file", uri, mime, name?}` (`schema/tool.ts:84-101`). The screen's text output is all text items, plus file names or URIs, joined with newlines (`tui/routes/session/index.tsx:2589-2593`). Image files may preview inline (`index.tsx:2726-2735`).
- `metadata` is a free JSON record. Tool-specific views read named keys. Example: the shell view reads `metadata.shellID`, `metadata.status`, `metadata.interrupted`, `metadata.notice` (`index.tsx:2993-3017`).
- `failed` adds `error: {type, message, …}` (`schema/session-error.ts:7-14`). The error message is shown in red (`index.tsx:2832`, `:2913`). OpenCode's own interrupt uses `{type:"aborted", message:"Tool execution interrupted"}` (`vendors/opencode/packages/core/src/session/runner/step.ts:66`).
- The screen sets no size limit on content. OpenCode trims tool output before publishing: 2,000 lines or 50 KiB (`vendors/opencode/packages/core/src/tool-output.ts:13-14`). The SSE frame cap is 16 MiB (`generated/client.ts:358`). The shell view keeps at most 1 MiB of polled output (`index.tsx:2991`) and shows 10 lines collapsed (`index.tsx:3115`).
- While `running`, the screen shows no output. `toolDisplayContent` returns `[]` for `streaming` and `running` (`tui/util/tool-display.ts:59-62`). Progress metadata is visible to tool views (`tui/util/tool-display.ts:51-57`), but the generic view only shows input and a spinner (`index.tsx:2744-2760`).
- Tool views are picked by name: `bash`→shell, `task`→subagent, `apply_patch`→patch, plus glob, read, grep, webfetch, websearch, write, edit, execute, todowrite, question, skill. Any other name uses `GenericTool` (`tui/util/tool-display.ts:1-6`, `tui/routes/session/message-parts.tsx:39-42`, `index.tsx:2603-2652`).

### Minimum sequence the screen accepts

`input.started` → `called` → `success` or `failed`. `input.delta` and `input.ended` are optional. They only touch the raw string while `streaming`.

### If the screen only receives `session.tool.success`

It is dropped, and nothing renders. `editTool` finds no part with that id and does nothing (`data.ts:554-561`). Even with a part present, `success` requires `status === "running"` (`data.ts:1138`), so it also needs `called`. Execution end will not repair this: the refetch fires only if a tool is still `streaming` or `running` in the store (`data.ts:1230-1245`), and here there is no such part. The call appears only after the next full `GET …/message` (reconnect or remount) returns it (inferred).

Same rule for `called` with no earlier `input.started`: dropped (`data.ts:1123-1130` via `editTool`).

### `session.shell.*` versus tool calls

- `session.shell.*` is a user-run shell command, not a model tool call. It is its own transcript message (`type:"shell"`, `msg.ts:120-133`), not a part of an assistant message (`data.ts:985-1008`).
- Identity is `shell.id` (`sh_…`), looked up with `findLast` (`data.ts:580-583`). The message id comes from `fromEvent(event.id)`.
- Output arrives only at the end, in `session.shell.ended.output.output` (`schema/shell.ts:77-84`). It renders via `ShellMessage` (`index.tsx:2343-2359`). Status `killed` shows "Command cancelled", `timeout` shows "Command timed out", and a non-zero exit shows "Command exited with code N".
- Live output during a run: the shell view polls `GET /api/shell/{id}/output` every second. It does so only while `data.shell.get(id)` exists, which needs a `shell.created` event with `location` or `GET /api/shell` (`index.tsx:3040-3104`).
- The `bash`/`shell` tool reuses the same `ShellDisplay`. It polls only when `metadata.shellID` is set. Otherwise it shows `content` after completion (`index.tsx:2993-3005`).

## 3. Ordering and identity assumptions

Shared rule for assistant-scoped events: every event except `step.started` goes through `editAssistant`. That function returns without doing anything if `assistantMessageID` is not in the session's message index (`data.ts:544-553`). The code comment says: "A missing target means the row was never loaded or was evicted; the event is dropped." Only `session.step.started` creates the assistant row (`data.ts:1009-1044`). An HTTP `GET …/message` that includes the assistant also creates it (`data.ts:1881-1918`).

### Text

- `text.delta` with no earlier `text.started`: the delta goes to the last existing text part of that assistant, even one that came before a tool part. If there is no text part, it is dropped (`data.ts:562-567`). `ordinal` is ignored by the reducer. Only the publisher uses it.
- `text.ended` also overwrites the last text part. A second text block needs its own `text.started`, or it overwrites the first one (`data.ts:1097-1101`).
- `step.started` for a new id closes the previous open assistant by setting `time.completed` (`data.ts:1030-1034`). Two assistant items can't stream in parallel in one session (inferred).
- `step.started` for an existing id resets the step fields but keeps content (`data.ts:1013-1029`). Sending it again does not duplicate text.

### Reasoning

- `reasoning.delta` and `reasoning.ended` target the last reasoning part with no `time.completed` (`data.ts:568-575`). Without `reasoning.started` they are dropped. After `reasoning.ended`, later deltas are dropped.

### Tool

- A tool part must exist (from `input.started`) before `called`, `progress`, `success` or `failed` do anything (`data.ts:554-561`).
- `success` needs `running`. `failed` needs `streaming` or `running`. A second terminal event is ignored (`data.ts:1138`, `:1152`).
- `progress` needs `running` (`data.ts:1133`).
- Two parts with the same `id` in one assistant: only the last is edited (`findLast`, `data.ts:555-559`).

### Cross-cutting

- Rows built from events can be erased by a message fetch. `message.sync` replaces the transcript with the fetched page. It keeps only local rows still in the optimistic outbox or pending inbox (`data.ts:1897-1915`). A live assistant row created by `step.started` that the HTTP response lacks is removed. Then later text and tool events for it are dropped (inferred). The TUI runs this sync each time the connection becomes `connected` and on session mount (`tui/routes/session/rows.ts:123-145`).
- The screen's `running` state is set only by `session.execution.started` (`data.ts:1193-1194`) or the `/api/session/active` snapshot (`data.ts:745-760`). The shim sends `session.status` instead (`stream.ts:68-73`), which the reducer ignores. It also answers `/api/session/active` with `{}` (`shim.ts:187-188`). So the screen never shows our session as running (inferred).
- Idle markers (`type:"idle"`) define turn boundaries. Without any, the screen uses legacy grouping where a turn ends at its terminal step (`tui/routes/session/rows.ts:359-361`). Idle markers come only from `execution.succeeded/failed/interrupted` or from the HTTP message list.
- Event ids must start with `evt_` wherever the reducer calls `fromEvent`: agent/model selected, moved, instructions.updated, synthetic, shell.started, compaction started/ended/failed, execution end (section 0). The shim's notice event id is `entry.id.replace(/^msg_/, "evt_")` (`stream.ts:129`). This is safe only if Gateway item ids start with `msg_` (inferred).
- Message ids must start with `msg_` (`msg.ts:21-23`). `revert.committed` and pending-status logic compare ids as strings, so they assume ids sort by time (`data.ts:1271-1280`; ids are made ascending at `msg.ts:25`).
- Synthetic rows with an empty `description` are hidden (`tui/routes/session/rows.ts:392`).
- `session.shell.ended`, `session.compaction.delta` and `session.model.selected` (row insert) need the session's message list to exist already (`data.ts:999`, `:1283`, `:824`). Otherwise they are dropped.
- Any branch that throws (for example a bad `fromEvent`) throws inside the event listener (`data.ts:2215-2219`). What happens to the stream then is not established.

## 4. What the screen fetches over HTTP

All reads go through `sync.run(key, load)`. Each key loads once until it is invalidated (`data.ts:222-276`).

| Call (anchor) | Route (`generated/client.ts`) | When | Returns | Shim |
|---|---|---|---|---|
| `session.active()` (`data.ts:747`) | `GET /api/session/active` (`:656`) | On every `server.connected` | `{data: {[sessionID]: …}}`; keys mean running | yes, always `{}` (`shim.ts:187-188`) |
| `session.get` (`data.ts:1831`) | `GET /api/session/{id}` (`:667`) | Session mount and tab sync (`tui/routes/session/index.tsx:344-352`); after created, renamed, execution events, viewed | `{data: Session.Info}` (`schema/session.ts:32-63`) | yes (`shim.ts:189-190`) |
| `session.list` (children) (`data.ts:607`) | `GET /api/session?parentID=…` (`:613`) | `session.sync(id, {children:true})` | `{data: Session.Info[], cursor:{next?}}` | yes; returns `[]` for a non-null `parentID` (`shim.ts:182-186`, `:231-241`) |
| `message.list` (`data.ts:1883-1890`, `:1957-1964`) | `GET /api/session/{id}/message?limit&order&cursor&type` (`:1808`) | Session view mount and each reconnect (`tui/routes/session/rows.ts:123-145`); tab prefetch (`tui/context/session-tabs.tsx:318-328`); older pages via `loadMore`; after execution end with an unfinished tool (`data.ts:1243-1245`) | `{data: SessionMessage.Info[], cursor:{next?}}`, newest first with `order=desc`; reversed into the store | yes, built from the projection with only text, user and synthetic rows (`shim.ts:191-192`, `:243-284`) |
| `session.inbox.list` (`data.ts:1639`) | `GET /api/session/{id}/inbox` (`:897`) | With `message.sync` (`rows.ts:127`) | `{data: SessionInbox.Info[]}` | yes, `[]` (`shim.ts:193`) |
| `permission.list` (`data.ts:2005`) | `GET /api/session/{id}/permission` (`:2202`) | Session mount and reconnect (`tui/routes/session/index.tsx:336-352`) | `{data: Permission.Request[]}` | yes, `[]` (`shim.ts:195`) |
| `session.form.list` (`data.ts:2055`) | `GET /api/session/{id}/form` (`:981`) | Same as permission | `{data: Form.Info[]}` | yes, `[]` (`shim.ts:194`) |
| `form.list` (global) (`data.ts:2039`) | `GET /api/form` (`:2137`) | `location.sync` | `{location, data}` | yes, `[]` (`shim.ts:69`) |
| `session.message.get` (`data.ts:293-295`, `:831-832`) | `GET /api/session/{id}/message/{messageID}` (`:968`) | After `session.model.selected`; when restoring dropped tool files | `{data: SessionMessage.Info}` | **no**: falls to the 404 default (`shim.ts:224-225`) |
| `shell.output` (`tui/routes/session/index.tsx:3055-3063`) | `GET /api/shell/{id}/output` (`:2481`) | Every 1 s while a shell is running | `{data:{output, cursor, size, truncated}}` | **no** (404 default) |
| `shell.list` (`data.ts:1531`) | `GET /api/shell` (`:2439`) | `location.sync` | `{location, data: Shell.Info[]}` | yes, `[]` (`shim.ts:68`) |
| `location.get` (`data.ts:771`, `:2132`) | `GET /api/location` (`:510`) | `server.connected`, `location.sync` | location info | yes (`shim.ts:178-179`) |
| `project.list` (`data.ts:2084`) | `GET /api/project` (`:2106`) | `server.connected` | `Project[]` | yes (`shim.ts:199-200`) |
| `vcs.get` (`data.ts:1528`) | `GET /api/vcs` (`:2589`) | `server.connected` | `{location, data}` | yes (`shim.ts:201-202`) |
| `experimental.usage.limits` (`data.ts:1529`) | `GET /api/experimental/usage/limits` (`:1779`) | When read | `{location, data | null}` | yes, `null` (`shim.ts:204-205`) |
| agent, command, config, integration, mcp, mcp resource, model, provider, reference, skill lists (`data.ts:2178-2206`) | `/api/agent`, `/api/command`, `/api/config`, `/api/integration`, `/api/mcp`, `/api/mcp/resource`, `/api/model`, `/api/provider`, `/api/reference`, `/api/skill` | `location.sync` | `{location, data}` (config: plain array) | yes (`shim.ts:62-74`, `:206-223`) |
| `websearch.providers` (`data.ts:2201`) | `GET /api/websearch/provider` (`:2698`) | Only if websearch was read before | `{location, data}` | **no** (404 default) |
| `permission.saved.list` (`data.ts:2097`) | `GET /api/permission/saved` (`:2166`) | When read | list | yes, wrapped as `{data:[]}` (`shim.ts:197`); whether the client unwraps `data` was not checked |

Writes the screen sends (all refused by the shim with 400, `shim.ts:149-151`): `session.create`, `session.prompt`, `session.compact`, `session.switchModel` (`data.ts:1719`, `:1756-1757`, `:1817`), `permission.reply` (`data.ts:2013-2019`; route `POST /api/session/{id}/permission/{requestID}/reply`, `generated/client.ts:2244`), `session.form.reply` and `cancel` (`data.ts:2065-2070`).

### Reconnect (`data.ts:2210-2213`)

- While the connection is not `connected`, `sync.invalidate()` with no key runs. It deletes every completed sync entry and marks in-flight ones stale (`data.ts:262-275`). It fetches nothing itself. The file header says: "Reconnect invalidates cached reads; active UI owners decide what to sync again" (`data.ts:3-4`).
- After reconnect, the new stream's `server.connected` makes the reducer GET `/api/session/active`, `/api/location`, `/api/vcs` and `/api/project` (`data.ts:743-780`).
- TUI effects keyed on `connection.status() === "connected"` then refetch the open session:
  - `session.get` and children, `permission.list`, `form.list` (`tui/routes/session/index.tsx:336-352`)
  - `inbox.list` and `message.list`, then `loadMore` to complete a turn group (`tui/routes/session/rows.ts:123-145`)
  - open tabs (`tui/context/session-tabs.tsx:296-328`)
  - location catalogs (`tui/context/location.tsx:34-51`)
- Net effect: the screen rebuilds a session from `GET …/message` plus `GET …/inbox`. It does not replay events. Events missed while disconnected are recovered only through that HTTP snapshot.

## 5. Interrupted, failed, compaction, usage, permission

- **Interrupted run.**
  - OpenCode fails open tools with `{type:"aborted", message:"Tool execution interrupted"}` and the step with `{type:"aborted", message:"Step interrupted"}` (`step.ts:66-67`, `:280`). Then it sends `session.execution.interrupted {reason:"user"}` (`vendors/opencode/packages/core/src/session/execution.ts:219`).
  - The screen shows a failed tool with a ✗ and its error. The assistant footer gets " · interrupted" and no error line. That text match is exact: `error.message === "Step interrupted"` (`tui/routes/session/index.tsx:2036`, `:2041`, `:2070-2071`).
  - The idle marker with `outcome:"interrupted"` renders nothing by itself. Idle markers render only when they carry `error` (`index.tsx:1965-1967`).
  - `reason:"shutdown"` adds no marker (`data.ts:1222`).
- **Failed run.**
  - `session.step.failed` puts `error` on the assistant. The screen shows "Error: …" above the footer. Free-limit and usage-limit errors get special notices (`index.tsx:2037-2053`).
  - `session.execution.failed {error}` adds an idle marker that shows "Error: …" (`index.tsx:1965-1978`). If it repeats the last step's error, it is not shown twice (`tui/routes/session/rows.ts:378-388`).
  - `session.retry.scheduled` shows "⚠ Retrying in Ns · attempt N · message" (`index.tsx:2550-2570`).
- **Compaction.**
  - Started: a divider "Compaction" with a spinner.
  - Delta: summary text streams in.
  - Ended: summary as markdown, plus "N in · M out" if tokens are present. With `native.messages`, the label is "Provider compaction".
  - Failed: ✗ and the error message in red, or "· cancelled" when `error.type === "aborted"` (`index.tsx:2177-2230`).
- **Token usage.**
  - Per step, `session.step.ended {cost, tokens}` (or `step.failed` with both) sets them on the assistant (`data.ts:1055-1066`, `:1080-1083`).
  - Context use = total tokens of the last assistant with usage, as a percent of the model's `limit.context` from `/api/model`. It shows in the sidebar and prompt footer (`tui/util/session.ts:46-61`, `tui/feature-plugins/sidebar/context.tsx:10-42`, `tui/feature-plugins/prompt/footer.tsx:37-51`).
  - Session cost = `info.cost`, summed over the session family for a root (`data.ts:1582-1590`). It is set by `session.usage.updated` or a session refetch.
  - With `debug.turn_tokens`, per-turn token rows appear (`index.tsx:1756-1803`).
  - The shim sends zero tokens and `cost: 0` (`stream.ts:121-123`, `shim.ts:126-127`), so none of this shows.
- **Permission request.**
  - `permission.asked` adds a prompt for the session (`data.ts:1343-1349`). The view shows `action` and `resources`. If `source = {type:"tool", messageID, id}` points at a loaded tool part, the view also shows that tool's input and metadata (`tui/routes/session/permission.tsx:122-170`).
  - The reply buttons are once / always / reject, with an optional reject message (`permission.tsx:136-140`, `:245-256`). The reply is a POST, which the shim refuses (`shim.ts:149-151`).
  - `permission.replied` clears the prompt (`data.ts:1350-1352`).

## 6. Not established

- Whether a throw inside `handleEvent`, such as a bad `fromEvent` id, kills the event stream or is only logged. I did not trace the `SharedEvents` / `listen` error path.
- Whether the client unwraps `{data: …}` for `GET /api/permission/saved`. The shim wraps it. I did not read the generated method.
- The exact metadata keys each named tool view (edit, write, patch, subagent, todowrite, and others) reads to render rich output. I read only the generic and shell views.
- How `skill` transcript messages (`msg.ts:111-118`) reach the screen live. No `case` handles `session.skill.activated`. They likely arrive only through `GET …/message` (inferred).
- Whether the TUI renders `inbox` items of type `move`. `admitLocal` keeps them pending but does not add a transcript row (`data.ts:497-499`).
- How the screen behaves with two sessions or child sessions in one shim. The shim serves exactly one session.
