# OpenCode own client/server consistency survey (pin 521ceac)
Paths repo-relative to vendors/opencode. O = observed, I = inference.

Q1 page/stream agreement
- O: page response has no seq: server/src/handlers/message.ts:52-61 returns {data, cursor{previous,next}}; cursor = base64url JSON {id,order,direction} (message.ts:14-29), a message id not a seq.
- O: durable events carry durable{aggregateID,seq,version}: schema/src/event.ts:34-47, 60-100; assigned in core/src/bus.ts:398 inside a DB transaction. Ephemeral events have none.
- O: client never compares seq. grep of client/src, tui/src for .seq/durable. finds only a debug log: client/src/solid/connection.ts:127-132.
- O: no event buffering during message page fetch: data.ts:1880-1913 (message.sync) just reconcile()s the response into the store. Only protections: sync.run dedupe+invalidate (data.ts:222-278), drop of events whose target row is missing (data.ts:546-553 editAssistant), append skips existing id (data.ts:540-544), and keeping local outbox/admitted rows (data.ts:1894-1904). session.created marks message sync complete to skip racy initial read, labelled "Band-aid" (data.ts:853-858).
- O: pending-inbox sync does buffer events during fetch (pendingUpdates map, data.ts:1630-1660) - the only place a fetch/event reconcile exists.
- O: server commit order: per-aggregate lock, projector writes + event row in one txn, then notify listeners (bus.ts:396-440, 480-500). So page (projection) can already include state of events not yet delivered, or lag. No cross-check exists.
- I: deltas are non-idempotent (text += delta, data.ts:1092-1096); a double-applied delta would duplicate text until text.ended overwrites (data.ts:1097-1100).

Q2 reconnect
- O: SSE has no Last-Event-ID, no id: field, no seq param: server/src/handlers/event.ts:13-34 (frame = `data: json`), event-feed.ts:29-31; client parser reads only data: lines (client/src/promise/generated/client.ts:455-460).
- O: contract says volatile: protocol/src/groups/event.ts:69 "a slow consumer overflows and fails the stream, and events during disconnection are missed."
- O: server subscribe is live queue only, capacity 4096, overflow fails stream: event-feed.ts:19, 56-60, 77-86. Stream begins with synthetic server.connected, heartbeat ": heartbeat" every 15s (event.ts:23).
- O: client reconnect loop: connection.ts:150-196 (1s delay, 2s connect timeout :35, idle watchdog 45s :37, first event must be server.connected :105-106).
- O: on non-connected status data.ts:2190-2193 sync.invalidate() all keys; server.connected handler (data.ts:741-785) refetches session.active, location, vcs, project. TUI transcript effect re-runs message.sync + pending.sync when status returns to connected: tui/src/routes/session/rows.ts:113-135. So: state refetched, not replayed.
- O: a replay API exists but unused by client: GET /api/experimental/session/:id/log?after=&follow= (protocol/src/groups/session.ts:659-676; server/src/handlers/session.ts:600-606; core/src/bus.ts:~770-870 reads event table after seq, emits log.synced marker, then follows). Only caller found: tui/src/component/devtools-bar.tsx:165.

Q3 batching
- O client: 10ms timer batch, pending[] then solid batch(): connection.ts:60-69 (flushInterval default 10).
- O client: settleMs=150 trailing debounce for refetch bursts: data.ts:95, 318-330 (used e.g. mcp.status, data.ts:1470).
- O server: text/reasoning deltas coalesced in 100ms windows per fragment: core/src/session/runner/publish-llm-event.ts:106 (deltaBatchInterval), 175-240 (append/timer/publishDelta); flushed before block start/end (289-318). Tool input fragments use same helper without delta fn (261-270) so tool.input.delta not emitted via this path (O: no publisher of Tool.Input.Delta found in core/src or server/src; runner buffers tool input and publishes only Input.Started/Ended, publish-llm-event.ts:316,475-481).
- O: no batching/merging in SSE feed itself (event-feed.ts:46-65 one frame per event).

Q4 live text
- O: text.started (durable), text.delta (EPHEMERAL, "Stream fragments are live-only"), text.ended (durable, full text): schema/src/session-event.ts:407-445. Same pattern reasoning (:447-480), tool.input (:493-520). Ephemeral set: usage.updated, text.delta, reasoning.delta, tool.input.delta, tool.progress, compaction.delta (grep Event.ephemeral).
- O: client: started pushes {text:""}, delta appends, ended REPLACES text with full text: data.ts:1087-1100. editText uses findLast text part (data.ts:562-567). Missing target message -> silently dropped (data.ts:546-548).
- O: projection only handles started/ended, not deltas: core/src/session/projector.ts:1108-1116; message-updater.ts:300-311. So a page fetched mid-stream shows text part with "" until ended.
- O: ordinal exists on delta (schema :421-428) but client ignores it (grep ordinal in data.ts: none).
- Missing delta: no detection; corrected at text.ended (replace). If whole stream dropped: refetch on reconnect.

Q5 bounds
- O: message list limit 1..200, default 50 (protocol/src/groups/message.ts:25; handlers/message.ts:12). Client uses 20 normal (data.ts:93), loadMore all uses 200 (data.ts:1960). Log read page 512 (bus.ts:213). Children page 200 (data.ts:~599).
- O: client SSE max buffer 16 MiB per event: client/src/promise/generated/client.ts:358,447. Subscriber queue 4096 (shared-events.ts:33; event-feed.ts:19).
- O: omitToolFileData: drops inline data: payload of tool-result files, keeps `data:<mime>;base64,`; for "hundreds of MB of base64" from screenshots (data.ts:86-90, 152-157, 1136-1148); TUI toggles by config image_preview (tui/src/context/data.tsx:26, tui/src/config/index.tsx:171); restoreFiles refetches (data.ts:1860-1870, 289-305).
- O: tool output: ToolOutput.MAX_LINES 2000 / MAX_BYTES 50KiB, full output saved to file, 7-day retention: core/src/tool-output.ts:13-16 (used by shell.ts:824-825). read tool 50KiB/2000 lines, media ingest 20MiB: core/src/tool/read-filesystem.ts:13-15. Attachment 20MiB: core/src/session/prompt.ts:224. Tool input excerpt 2048 (publish-llm-event.ts:41). Outbound image request shrink 25->15MiB: session/model-request.ts:50-51.
- O: media refs: client opts into `media:` refs via X-OpenCode-Capabilities: experimental-media-uri (server/src/media-uri.ts; client/src/promise/media.ts:27; tui data.tsx:20).
- Not found: a global cap on event size or tool.success content size on server side.

Q6 storage
- O: SQLite via drizzle. core/src/event/sql.ts: event_sequence(aggregate_id, seq, owner_id), event(id, aggregate_id, seq, created, type, data) unique(aggregate_id,seq). core/src/session/sql.ts:86-128 session_message(id, session_id, type, seq, data json), session_part(message_id, ordinal, type, data). File opencode.db (cli/src/database-path.ts:6-11), opened by core/src/database/database.ts:68-86.
- O: event stream is from MEMORY (pubsub live + listeners, bus.ts:480-500), not from the table. Table serves only /session/:id/log replay. Message pages come from the projection tables.

Q7 older history
- O: initial page: order desc, limit 20 (data.ts:1880-1887); cursor.next stored (data.ts:1914). Older: loadMore(cursor, limit 20 or 200 w/ all) (data.ts:1944-1995), prepends, dedupes by id. Trigger: TUI scrolled near top, createHistoryPrepend (tui/src/routes/session/index.tsx:445-470, revealOlderRows ~466) and completeGroupBoundary after sync (rows.ts:122-131).
- O: server cursor.next is set whenever page non-empty (handlers/message.ts:57-60), so "more" stays true until an empty page. (I)
