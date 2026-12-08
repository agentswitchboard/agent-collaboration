# Where the OpenCode terminal client waits on its server (lane: client)

Saved by the Lead from the helper's message of 4 December (the helper could not write files). Source: vendored OpenCode at 521ceac, read-only; nothing was run. Paths are relative to `vendors/opencode/packages/`. `@opentui` is 0.8.4, bundled dist only: core.js = `tui/node_modules/@opentui/core/chunk-bun-83k2gdpc.js`, core-index.js = `index.bun.js`. Short names: data.ts = `client/src/solid/data.ts`, connection.ts = `client/src/solid/connection.ts`, gen.ts = `client/src/promise/generated/client.ts`, prompt.tsx = `tui/src/component/prompt/index.tsx`, session.tsx = `tui/src/routes/session/index.tsx`, rows.ts = `tui/src/routes/session/rows.ts`. Labels: OBSERVED = code read at the cited line, INFERRED = reasoning from it, UNRESOLVED = not established. The Lead opened: data.ts:242-248, 482-490, 656-664, 2208-2214; prompt.tsx:522-531; rows.ts:123-129; app.tsx:253, 1447. All matched.

## 1. Typing and sending
- Typing is local (OBSERVED): each key goes to the textarea; onContentChange writes the prompt store (prompt.tsx:1775-1781). Exception: the @ file autocomplete calls GET file.find on every query change, no debounce (autocomplete.tsx:165, 340-380).
- Enter reaches the textarea's onSubmit, which waits through two setTimeout(0) before submit (prompt.tsx:1789-1794; keybind.ts:199). OBSERVED.
- Drawn locally before any reply (OBSERVED): composer cleared synchronously (prompt.tsx:1183-1188); user row admitted under a client-minted id (data.ts:1784, 1799-1811; admitLocal 482-508) and the transcript rebuilds (rows.ts:164-188); a pending row has a neutral left border (session.tsx:2382, 2393).
- Awaits before data.session.prompt (prompt.tsx:1335-1356, OBSERVED): prepareAgent (GET session if not in store; POST agent if the composer's agent differs); POST revert.commit if a revert is staged; POST synthetic if editor context is pending. So in those cases the local row waits a round trip (INFERRED).
- Shell (!) and slash commands get no local row; it appears on session.shell.started or the inbox.enqueued echo (prompt.tsx:1308-1332). OBSERVED.
- Sent: two POSTs in series on every prompt: POST /api/session/:id/model, then POST /api/session/:id/prompt with the client id (prompt.tsx:1286-1293, 1373; data.ts:1813-1818). Both run inside sendAdmission (data.ts:463-475), which waits for the new-session gate, any in-flight create, and the previous POST to the same session. Prompts to one session go out strictly in series. OBSERVED.
- Nothing on screen waits for the POST reply. inbox.enqueued upserts the row and clears the outbox (data.ts:943-960); inbox.delivered removes it from pending and moves it to the end (data.ts:919-934). OBSERVED.
- POST fails: row rolled back only if no echo arrived; toast; composer text restored if still empty (data.ts:1820-1825; prompt.tsx:1189-1200). OBSERVED.
- POST slow or never returns: no client timeout (noTimeoutFetch passes timeout:false, util/src/no-timeout-fetch.ts; app.tsx:223), no signal (OBSERVED). Later prompts to that session are drawn but not sent, each waiting behind the hung one (data.ts:465-473, INFERRED). An event-stream reconnect does not abort in-flight POSTs (OBSERVED).
- Echo lost while the stream is down: on reconnect the pending read clears the outbox (data.ts:1652-1653) and the message read detects input delivered meanwhile (1904-1911). OBSERVED.
- The data layer does not check connection status before sending. OBSERVED.
- New session from home: record admitted locally (data.ts:1684-1733), screen navigates at once (prompt.tsx:1393), prompt POST gated on session.create then environment. OBSERVED.

## 2. Interrupting
- Escape (keybind.ts:128); the command exists only while status is "running" (prompt.tsx:507); only server data sets that (data.ts:1193; 743-768). OBSERVED.
- First press, local: footer "esc again to interrupt", 5 s reset (prompt.tsx:517-522, 138-145). OBSERVED.
- Second press: void POST /session/:id/interrupt?resume=true (prompt.tsx:524-530). No catch, no toast: a failure is invisible (INFERRED).
- "Stopped" on screen waits for session.execution.interrupted (data.ts:1212-1233); with tools unfinished the client then re-reads the page (1234-1246). OBSERVED.
- The revert flow awaits interrupt, then experimental.session.wait, then revert.stage, in series (session.tsx:1142-1144). OBSERVED.

## 3. Opening and switching
- The view remounts on every switch (`<Show keyed>` on the session id, app.tsx:1447). Scroll anchor saved on cleanup (session.tsx:388-395), restored after the syncs (381-386). OBSERVED.
- Requests on open (OBSERVED): (a) GET message?limit=20&order=desc (rows.ts:128; data.ts:1880-1917); (b) GET inbox list (rows.ts:127; data.ts:1633-1672); (c) GET session plus children, limit 200 (session.tsx:346-350; data.ts:1827-1849); (d) GET permission and GET form (session.tsx:351-352); (e) the same two per descendant (335-342); (f) more message pages while the oldest row is a group (rows.ts:32-45, 134-140); (g) POST view if unread (session-tabs.tsx:245-272), whose echo causes another GET session (data.ts:1252-1255); (h) if the location differs, GET location plus about 13 catalogue GETs (session.tsx:199; context/location.tsx:23-52; data.ts:2129-2158).
- First frame waits for nothing: frame, composer and row rebuild run at mount from the store (rows.ts:123-127). For a session never loaded the transcript is blank until (a) resolves; no loading text was found (the only "Loading session history…" belongs to Home, session.tsx:1581-1583). Scroll restore waits for a, c, d and any f. Nothing is requested while the connection is not "connected" (rows.ts:125). OBSERVED.
- Going back to a session already seen: sync.run returns at once for a completed key not invalidated (data.ts:244-247), so no requests a-e and the whole transcript, older pages included, is rebuilt from memory. It refetches after ANY disconnect, which invalidates every key (data.ts:2210-2213), or after eviction; that refetch replaces the list with the newest 20 plus local rows, dropping older loaded pages (data.ts:1903, 1913). OBSERVED.
- Dropped on a switch: retention keeps open tabs plus the 3 most recently viewed other roots (session-tabs.tsx:140-146; retention.ts:16-45). Eviction deletes messages, cursor and pending (except rows awaiting acknowledgement), keeps the session record, permissions and forms (data.ts:658-679). Per-view state is always dropped; remount starts with the newest 40 rows mounted (session.tsx:149, 420-431). OBSERVED.
- A new session skips the initial reads (data.ts:789-794, 1711-1715). OBSERVED.

## 4. Scrolling and search
- Local layer: rows in memory but not mounted are revealed in chunks of 60 (session.tsx:150, 465-479), no request. Network layer: only when nothing is hidden and the view is within one screen of the top, loadMore: GET message?cursor&limit=20 (session.tsx:468, 441-463; history.ts:12-44; data.ts:1957-1979), published in one batch with the top visible row pinned. OBSERVED.
- Triggers: PageUp, half-page up, line up (session.tsx:916-973), wheel up (1554), previous-message navigation (885-886), Home (loads all history in pages of 200 with a status line; 976-1044; data.ts:1960). OBSERVED.
- While a page is in flight: the key press that started it does not scroll until the page is laid out (session.tsx:919-921; history.ts:25-35); further presses stop at the top of loaded content; no indicator (messageLoading is set at data.ts:1952 and read nowhere in tui/src). OBSERVED.
- Search: the Timeline dialog is a local fuzzy filter over user messages already loaded (dialog-timeline.tsx:16-41; dialog-select.tsx:223). The session picker filters locally plus GET session.list?search with a 150 ms debounce (dialog-session-list.tsx:41-122). No full-text transcript search found. OBSERVED.

## 5. From an event arriving to paint (OBSERVED unless marked)
1. reader.read() (gen.ts:441); each chunk decoded, split, JSON.parsed, yielded one event at a time (445-466).
2. SharedEvents.run pushes to subscribers; 4,096-event cap (shared-events.ts:49-54, 105-118).
3. Connection loop calls publish (connection.ts:117-133).
4. A 10 ms setTimeout batch (connection.ts:65-74); the TUI does not change it (context/client.tsx:32-47).
5. One Solid batch, then emit: data.ts handleEvent first, then per-type listeners in rows.ts (emitter.js:91-94; data.ts:2215-2219; rows.ts:265-323).
6. Effects at the end of the batch: rebuild, JSX prop setters (synchronous).
7. Markdown setter parses synchronously (core-index.js:12087-12095); requestRender marks dirty (core.js:10751). Code-block highlighting is asynchronous in a tree-sitter worker; streaming content is first drawn unstyled (core.js:14927-14960).
8. CliRenderer.requestRender: the frame waits max(1000/maxFps − time since last frame, 0), at most about 16.7 ms at 60 fps (core.js:22190-22215, 22173-22176, 21586-21619; app.tsx:251-262).
9. queueFrame via setImmediate (core.js:24341-24352, 16572-16582).
10. loop(): callbacks, a yieldFrame setImmediate, paint and present (core.js:24765-24860).
11. Present: if terminal output is busy the frame is skipped and re-rendered when output is idle (back-pressure; core.js:25000-25042, 22142-22160).
12. stdout written from a native thread by default (core.js:16586-16591).
- Re-reads triggered by events: execution start and end → GET session; model.selected → GET message; a turn ending with an unfinished tool → page re-read; session.viewed → GET session; mcp.status → 150 ms settle.
- INFERRED: the earlier measurement of 20-24 ms median fits the 10 ms batch plus a frame of at most 16.7 ms.

## 6. Width of the seam
1. HTTP: ClientOptions = {baseUrl, headers, fetch?} (gen.ts:333-337). The TUI builds the client from TuiInput.server.endpoint (url, basic auth) with noTimeoutFetch (app.tsx:187-225). OBSERVED. noTimeoutFetch looks up the global fetch per call, so replacing globalThis.fetch in-process intercepts every request (INFERRED).
2. The event stream is fixed to SSE: GET /api/event, content-type text/event-stream required, only data: lines read, no id:, no Last-Event-ID (gen.ts:423-470). OBSERVED. createClientConnection accepts any client (connection.ts:40) and ClientProvider takes an api prop, but run() always builds the client from the endpoint URL and TuiInput has no client or fetch field (app.tsx:225, 405-410). Swapping it means serving SSE at a URL, replacing globalThis.fetch, or changing code (INFERRED).
3. Reconnect hook: TuiInput.server.service.reconnect returns a new endpoint (app.tsx:230-242; connection.ts:165-175); only managed services set it. OBSERVED.
4. Media: transcript reads send X-OpenCode-Capabilities and get media:<hash> refs fetched separately (promise/media.ts). OBSERVED.
5. Persistent terminals use a WebSocket to the same URL (solid/pty.ts:51-52). OBSERVED.
6. In-process write paths: data.session.remember(info), setStatus, and create and prompt (optimistic) (data.ts:1558-1568). Plugins get the client and this data object (plugin/api.tsx:177-178) but cannot emit events (client.tsx:67-70). OBSERVED.
7. The store always starts empty; no seed or snapshot input (data.ts:332-350). OBSERVED.

## 7. Stock OpenCode's own remote use
- `opencode --server <url>` (cli/src/commands/commands.ts:21-26); HTTP Basic, user "opencode", password from OPENCODE_PASSWORD or OPENCODE_SERVER_PASSWORD (cli/src/env.ts:10-13; server-connection.ts:34-39; service-probe.ts:93-98); startup GET /api/info with a 5 s timeout, version difference only warns (server-connection.ts:40-49); transport is plain HTTP(S) fetch plus SSE. OBSERVED.
- Remote differences: attached files sent as bytes (local-attachment.ts:63-70; default.ts:103-105); updater marked remote; no endpoint re-resolution on reconnect. OBSERVED.
- `opencode pair` is for the browser and app (pair.ts:20-76; remote-tunnel.ts); no TUI code consuming a pairing code found. OBSERVED.
- Latency and reconnection: connect timeout 2 s covers fetch, headers and the first event, which must be server.connected (connection.ts:32, 81, 98-109); on a link where setup takes over 2 s every attempt fails and retries every 1 s (INFERRED). "Connection lost…" overlay 1 s after a drop, 5 s at first connect (app.tsx:1380-1398). The only remote-aware guard is the pending-inbox read buffering events that "can overtake this HTTP response on a remote connection" (data.ts:1636-1650). No RTT measurement, request timeout, retry of failed writes or optimistic interrupt (grep latency|rtt|ping: 0 matches).

## Table
| Action | Instant locally | Waits on the server | Lines |
|---|---|---|---|
| Type | composer | @ autocomplete calls file.find per query change | prompt.tsx:1775-1781; autocomplete.tsx:340-380 |
| Send (prompt) | composer cleared, pending row drawn | agent change, staged revert or editor context first; then POST model, POST prompt in series behind the previous POST; colour on inbox.delivered; no timeout | prompt.tsx:1183-1188, 1335-1375; data.ts:463-475, 1782-1826, 919-960 |
| Send (shell, slash) | composer cleared | row only on the event | prompt.tsx:1308-1332 |
| Interrupt | first Escape arms | POST on second; "stopped" only on execution.interrupted; failure silent | prompt.tsx:503-531; data.ts:1212-1233 |
| Open (never seen) | frame, composer | transcript blank until GET message?limit=20 | rows.ts:123-145; session.tsx:344-386 |
| Switch back (held, no disconnect since) | everything | nothing | data.ts:244-247 |
| Switch back (evicted or after any disconnect) | cached rows if held | newest-20 re-read; older pages dropped | data.ts:658-679, 2210-2213, 1903-1913 |
| Scroll back | reveal 60 held rows | page of 20 near the top; that key press waits; no indicator | session.tsx:465-479, 916-929; data.ts:1924-1988 |
| Search | Timeline over loaded user messages; picker filter | session-list search, 150 ms debounce | dialog-timeline.tsx:16-41; dialog-session-list.tsx:41-122 |
| Live text | none | 10 ms batch, synchronous store and Markdown, frame within 16.7 ms, native stdout | connection.ts:65-74; data.ts:1087-1100; core.js:22173-22215 |
| Tool update | none | same; needs tool.input.started first; unfinished tool at turn end triggers a page re-read | data.ts:1102-1165, 1234-1246; rows.ts:300-306 |

## Not established
- Whether Bun's fetch with timeout:false ever rejects on a silently dead TCP link.
- Whether keys reach the composer while the "Connection lost" overlay shows.
- Whether local.model.available blocks a send while a newly switched location's catalogue loads (prompt.tsx:1166-1173).
- The native side of @opentui (frame commit, stdout thread buffering).
- Frame cadence with the prompt spinner (40 ms) running.
- Why the earlier run saw a finished text block missing while a tool ran (only the emitter order was pointed at).
- The line-mode client.
