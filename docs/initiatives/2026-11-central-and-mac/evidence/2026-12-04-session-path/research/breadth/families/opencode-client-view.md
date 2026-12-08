# OpenCode client: what the view reveals, what a feeder must get right (4 December 2026)

Helper: source reader for the Lead. Read-only; nothing was run. Source: vendored OpenCode under
`/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/`; shim under
`/Users/shravansunder/code/projects/agentswitchboard-tui/apps/agentswitchboard-tui/`.
Short names: data.ts = client/src/solid/data.ts; conn.ts = client/src/solid/connection.ts;
gen.ts = client/src/promise/generated/client.ts; session.tsx = tui/src/routes/session/index.tsx;
rows.ts = tui/src/routes/session/rows.ts; tabs.tsx = tui/src/context/session-tabs.tsx;
retention.ts = client/src/solid/retention.ts; pctx.ts = plugin/src/tui/context.ts; papi.tsx = tui/src/plugin/api.tsx;
shim.ts = open-code-shim.ts; stream.ts = open-code-stream.ts; render.ts = render-attachment.ts.
Labels: OBSERVED (read at the line), INFERRED (my reasoning), UNRESOLVED (searched, not found).
Extends `docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/research/client/REPORT.md`; does not repeat it.

## Q1. What our side can learn about what the person is looking at

Most decisive:
1. Switching between sessions the client already holds makes NO request (sync keys stay complete, data.ts:244-247). Returning to the bottom makes no request (session.tsx:900-913). Scrolling inside loaded history makes no request (session.tsx:465-479). So requests alone show "opened a cold session" and "reached the top of loaded history", not focus. OBSERVED.
2. A plugin gets a supported, reactive focus signal: `ui.router.current()` (route store; papi.tsx:244-246; tui/src/context/route.tsx:33) and `ui.tabs.list()` with active/busy/attention/unread per tab (pctx.ts:509-520; papi.tsx:265-274), plus every event via `data.on/listen` (pctx.ts:64-68). A plugin also has a supported upward channel to the shim: `ctx.client` (papi.tsx:177), including `rpc.call` = POST /api/rpc/:rpcID/:method (gen.ts:2320-2333). OBSERVED. So a plugin can report route/tab changes to the shim without changing the client (INFERRED).
3. There is no supported transcript viewport API (pctx.ts:490-560 has none; the scroll anchor lives in tabs.tsx `scrollAnchors`, not exposed). The nearest reachable signal is unsupported: `ctx.renderer` (pctx.ts:548; papi.tsx:176) → `renderer.root.findDescendantById("session-pane")` (session-frame.tsx:273) → its ScrollBoxRenderable (no id) → `scrollTop`, `scrollHeight`, `viewport.height`, `verticalScrollBar.on("change")` (the route itself does this, session.tsx:1535; API in @opentui/core Renderable.d.ts:244, ScrollBox.d.ts). Also the box id `session-jump-to-latest` exists only while away from the bottom (session.tsx:1584-1597). OBSERVED that the handles exist; INFERRED that a plugin can use them; it depends on internal node ids, not a contract.

Requests the shim sees (OBSERVED unless marked):
- Open a session not held (or held keys invalidated): GET /api/session/:id (+ children list, limit 200, desc) (session.tsx:349-350; data.ts:1827-1849); GET .../permission, GET .../form (session.tsx:351-352) and the same pair per descendant (session.tsx:335-341); GET .../inbox (rows.ts:126; data.ts:1633-1671); GET .../message?limit=20&order=desc (rows.ts:127; data.ts:1880-1888; TUI sets no initialMessageLimit, tui/src/context/data.tsx:18-27); more older pages while the oldest row is a group (rows.ts:32-45, 128-138).
- Evicted session reopened: only inbox and message?limit=20&order=desc (eviction invalidates only those two keys, data.ts:658-662). Session, permission and form keys stay complete unless the connection dropped.
- Open tabs (not current): 300 ms after connect or tab-set change, for each tab in series: message?limit=20&order=desc, inbox, permission, form (tabs.tsx:294-334, TAB_PREFETCH_DELAY 53). Also GET session+children and location/vcs for every tab at once (tabs.tsx:302-314). So the shim sees the tab set at connect, not the order of attention.
- Scroll up past held rows: GET .../message?limit=20&cursor=<opaque> with no `order` (data.ts:1957-1964). Fires only when no held rows are hidden and scrollTop <= viewport height (session.tsx:465-468) via PageUp/half-page/line-up/wheel-up/previous-message (session.tsx:885-927, 1552-1557). No AbortSignal: it is never cancelled, even when the person switches away (prependHistory, history.ts:12-44).
- Jump to top ("First message"): GET .../message?limit=200&cursor=… repeated until no cursor, with an AbortSignal (session.tsx:976-1044; data.ts:1953-1969). It is aborted when the person scrolls, navigates, or the window resizes (clearMessageNavigation, session.tsx:315-322, 329, 1553). INFERRED: the shim's Request.signal shows that abort = "no longer wanted".
- Cursor contract: stock server always returns cursor.next when the page is non-empty (server/src/handlers/message.ts:56-60) and rejects cursor+order (38-39); the shim returns next only when more exist (shim.ts:262). INFERRED: stock client makes one extra empty request at the true top; ours does not.
- Viewed: POST /api/session/:id/view body {idle} (gen.ts:1046-1056), sent only when the terminal is focused (renderer focus or any key, tabs.tsx:93-103), the route is a session, and root info has time.idle > time.viewed (tabs.tsx:123-126, 245-272). Retries 250 ms doubling to 5 s (tabs.tsx:54-55, 260-270). Then the server's session.viewed event makes the client GET the session (data.ts:1252-1255). INFERRED: our shim's session has no time.idle (shim.ts:119-129), so view never fires today.
- Focus of the terminal itself: renderer "focus"/"blur" events (tabs.tsx:96-103) are reachable from a plugin via ctx.renderer (INFERRED).
- Key presses: ctx.renderer.keyInput is a KeyHandler (opentui renderer.d.ts:462); a plugin can listen to PageUp/Home without claiming them (INFERRED; a keymap layer would change behaviour).
Plugin draw surfaces: slots app, home.footer(.status), prompt.footer(.status,.file), session.composer.top, session.panel, sidebar.content, sidebar.footer (pctx.ts:191-202); toast with session-aware "Open" action (papi.tsx:126-150); dialogs; attention.notify (pctx.ts:284-325); routes/pages. A plugin cannot emit client events (earlier report, client.tsx:67-70).
Our shim today: config plugins [] and package preparation throws (render.ts:22-32, 52-56); built-ins still load (tui/src/plugin/builtins.ts). UNRESOLVED: whether local `.opencode/plugins` directories are discovered in our launch (tui/src/plugin/discovery.ts:8-21; not traced to our cwd/config dir).

## Q2. What a feeder must get exactly right

Most decisive:
1. A newest-page read REPLACES the whole list (data.ts:1903, 1912-1914: fetched + only optimistic/pending rows), with no buffering of events that cross it (pending.sync has such a buffer, data.ts:1636-1650; message.sync has none). Events applied after the shim built the page but before the client applied it are wiped if they created rows; text/tool content they edited is overwritten by the page. Events built into the page but applied after it are applied twice. OBSERVED code; effects INFERRED.
2. Targets are found by "last" for text, reasoning, compaction, active assistant, shell; by id for tools and steps; nothing uses ordinal in the data layer (data.ts:544-587). The row layer DOES use ordinal: live rows are keyed `text:<ordinal>` / `reasoning:<ordinal>` (rows.ts:278-297) and resolved as the Nth part of that kind (rows.ts:486-492); a rebuild assigns ordinals by position (rows.ts:405-407). The two must agree or the visible row shows the wrong part. OBSERVED.
3. Non-idempotent reducers: text.delta, reasoning.delta, tool.input.delta, compaction.delta append; text/reasoning/tool.input.started push a new part with no dedupe; tool.called resets the state to running unconditionally; step.started on an existing message clears its finish and completion. Only *.ended full values, inbox upserts, insert-by-event-id rows and permission/form by id are safe to repeat. OBSERVED (data.ts lines below).

Per event (data.ts unless noted; "not loaded" = parent message absent from the store):
- step.started (1009-1044): by assistantMessageID. Exists → resets agent, model, retry, error, finish, rawFinish, native, time.created/firstToken/streamed/completed. Absent → marks the current unfinished assistant completed, appends a new assistant. Not loaded: creates the session's list (`??= []`, 532) holding only this row. Repeat after step.ended → re-opens the message (no finish, no completion). Rows: removes footer (rows.ts:306-308).
- step.streamed / first-token / ended / failed (1045-1086), retry.scheduled (1188-1191): editAssistant by id; not loaded → dropped (546-547). ended has no state check (repeat harmless, out-of-order before content harmless).
- text.started (1087-1091): pushes {type:"text", text:""}; repeat → extra empty part. No row until a non-blank delta/ended (rows.ts:278-285).
- text.delta (1092-1096): appends to the LAST text part of the message (562-566); ordinal ignored. No text part → dropped. Repeat → duplicated text. Out of order across parts → goes into whichever part is last.
- text.ended (1097-1101): replaces the last text part's text. Idempotent. If a later part already started, it overwrites that part (INFERRED from 564).
- reasoning.started/delta/ended (1166-1187): started pushes; delta/ended target the last reasoning part with no time.completed (570-573). After ended, a late delta for it goes to an earlier unfinished part or is dropped.
- tool.input.started (1102-1112): pushes a tool part with event id, no dedupe. Repeat → two parts with one id: reducers edit the LAST (556-558) but the row shows the FIRST (rows.ts:487) → the visible tool freezes at "streaming". INFERRED from those lines.
- tool.input.delta/ended (1113-1122): by tool id, only while status streaming.
- tool.called (1123-1130): by tool id; sets running unconditionally (a late repeat after success regresses it).
- tool.progress (1131-1135): only while running; replaces metadata.
- tool.success / failed (1136-1165): only from running (failed also from streaming); success before called → dropped; the tool stays streaming until a turn end with an unfinished tool forces a newest-page re-read (1234-1246).
- compaction.started (1200-1211): inserts row id inputID or fromEvent(event.id); removes pending inputID. delta (1282-1288): only if the session list exists; appends to the last running compaction. ended/failed (1289-1342): update the last running compaction or append.
- inbox.enqueued (943-960): upsert by inboxID into pending and transcript (482-508); clears outbox. Idempotent.
- inbox.delivered (919-934): if the id is pending → remove from pending, move row to end, time.created = event time. If not pending → nothing. Out of order (delivered before enqueued) → the row is admitted later and stays pending until a re-read (INFERRED from 920-926 and 482-495).
- inbox.delivery.changed (935-937), inbox.cancelled (938-942, retract by id).
- synthetic / shell.started / agent.selected / instructions.updated (961-997, 806-818): insert with id = event id with evt_→msg_ (schema/src/session-message.ts:26); insert skips a known id (537), so repeats are harmless; rows use the same mapping (rows.ts:253-275). Event ids must start `evt_` and match page message ids. model.selected (819-843) inserts only if the list exists and then GETs that message.
- shell.ended (998-1008): last shell with that shellID.
- revert.staged/cleared (1257-1264): only if session info is held. revert.committed (1265-1281): drops pending with id >= to and splices the transcript from the first row whose id >= to. Ids are compared as strings: message and inbox ids must sort in time order. Rows also hide ids >= staged boundary (rows.ts:68-70).
- permission.asked (1343-1349): append unless same id; replied (1350-1352) remove by requestID. Not dropped for unloaded sessions.
- form.created (1415-1421): handled only when the event carries `location` (1392-1393); dedupe by id. form.replied/cancelled (1353-1356) remove by id.
- Session status: only session.execution.started → running (1193-1199) and execution.succeeded/failed/interrupted → idle plus an idle row (1212-1251), and GET /api/session/active on server.connected (743-768). There is no handler for `session.status` (grep of client/src, tui/src: only types). Our shim emits `session.status` for turns (stream.ts:67-74): it changes nothing on screen. OBSERVED.
- Unread/viewed come from session info time.idle / time.viewed / outcome via GET session (tabs.tsx:123-126, 162-172).
Page reads:
- Newest page (message.sync, 1880-1917): list := page (reversed to oldest-first) + local rows that are in the outbox or pending and not in the page; reconcile by id (Solid default key) replaces field values; index rebuilt; cursor replaced. Older pages already loaded are dropped. Pending rows present in the page are marked delivered (1904-1911).
- Older page (loadMore, 1924-1988): prepend fetched rows whose id is not held; held rows win; one publish per call, all pages for a jump. No check that the page joins the held range: if a newest-page re-read lands while an older-page read is in flight, the old-cursor page is prepended to the fresh newest 20 with a silent gap (INFERRED from 1950, 1971-1978 vs 1912-1914).
- Session created by this client: initial page and inbox reads are skipped; events are the only source (789-794, 1711-1715).
- Our shim today: on a new assistant entry sends step.started + text.started (ordinal 0) once, then full text.ended for each change, plus step.ended (stream.ts:83-126); user/notice as inbox.enqueued+delivered or synthetic (127-159). INFERRED risk: if the TUI's first page already contains an entry whose step.started/text.started are still in the 10 ms batch, step.started re-opens it and text.started adds a second text part, so text.ended fills the new part; after the next rebuild the text shows twice.

## Q3. Sending and answering

Most decisive:
1. The id is minted inside the data layer (`SessionMessage.ID.create()`, data.ts:1784); the TUI never passes one (prompt.tsx:1361-1376) and never retries. Pressing Enter on the same text again is a new id. Same-id retry protection (data.ts:1777-1791) serves other callers only. OBSERVED.
2. The reply body is not used. Only the exact status matters (prompt 200, gen.ts:764-766; generic check gen.ts:410-412). The row leaves the outbox only on inbox.enqueued (944), a pending read listing it (1653), or a message read containing it (1906-1911); it stops looking pending only on inbox.delivered (919-934) or those reads. OBSERVED.
3. A lost reply never times out (noTimeoutFetch, earlier report) and holds every later prompt to that session behind it (sendAdmission, data.ts:463-475). OBSERVED.
Prompt path: Enter → submit guard (prompt.tsx:1094-1108) → composer cleared (1183-1188) → prepareAgent (may POST agent) → revert commit / editor synthetic if staged → data.session.prompt: admitLocal pending row (data.ts:1799-1811) → after previous POST: prepare = POST .../model {model} expecting 204 (prompt.tsx:1286-1293; gen.ts:709-718) → POST .../prompt {id,text,files,agents,skills,metadata,delivery,resume} expecting 200 {data: SessionInboxUser} (gen.ts:750-770). Error → rollback only if no echo yet, toast, composer restored (data.ts:1820-1825). Error bodies must carry the declared `_tag` (gen.ts:401-407; types.ts:3090-3291); the shim's `NotFound`/`BadRequest` tags match none of the client's predicates (shim.ts:286-292).
Interrupt: target is the session only, POST .../interrupt?resume=true, no turn id (gen.ts:938-948; prompt.tsx:524-529); command exists only while status is running (prompt.tsx:507), which needs execution events. A turn that changed in between is interrupted anyway (INFERRED). No feedback on failure (void, no catch).
Permission: POST .../permission/:requestID/reply {decision,message} expecting 204 (gen.ts:2240-2250). Not optimistic: the request stays shown until the reply or permission.replied. PermissionNotFoundError (already answered elsewhere) is treated as success and removes it silently (data.ts:2013-2020); other errors toast (permission.tsx:136-140).
Form: POST .../form/:formID/reply {answer} expecting 204, 409 declared (gen.ts:1012-1021); global forms add x-opencode-directory (data.ts:213-220). FormNotFound or FormAlreadySettled with error.id == formID → removed, then the form list is invalidated and re-read (data.ts:406-416); others show an error in the form (form.tsx:271-275).

## Q4. Several sessions and tabs

Most decisive:
1. Held = all open tabs + up to 3 most recently viewed other roots + current, each with its whole family (tabs.tsx:140-146; retention.ts:16-45). Everything else is evicted: messages, cursor, loading flag, pending (except unacknowledged own sends); info, permissions, forms kept (data.ts:658-679). OBSERVED.
2. Background events for an unheld session still create a message list (step.started, synthetic etc. use `??= []`, data.ts:532) and the retention effect evicts it again because its message count changed (retention.ts:39-44). Streaming text for it is dropped (parent not loaded). OBSERVED; INFERRED that this costs work per event.
3. Indicators for sessions not in view come from: busy = execution status running or a non-synthetic pending item in the family (tabs.tsx:180-184); attention = any family permission or form (174-178); unread = root time.idle > time.viewed, "error" if outcome failed (123-126, 166-172); a prompt pulse on inbox.enqueued of a user item for a non-current tab (342-348); program status (terminal title area) working/blocked (189-210). OBSERVED.
Reopening a dropped session: inbox + newest-20 page only (keys invalidated in 660-661); older pages gone; the saved scroll anchor (in-memory, tabs.tsx:92) is used only if its row is in the newest page plus boundary-group pages, else the view jumps to the bottom (session.tsx:579-586). INFERRED from those lines. After any disconnect every key is invalidated (data.ts:2210-2213) and every mounted consumer re-reads.
Tab list is persisted to disk and live-synced across TUI instances on the machine (tabs.tsx:73-79, 110-116; pctx.ts:31-41). Viewed is server-global (tabs.tsx:238-239).

## Q5. Timing inside the client (constants)
- Event batch: 10 ms setTimeout, one Solid batch (conn.ts:65-74); TUI sets no flushInterval.
- Subscriber queue cap 4,096 events, then the stream errors and reconnects (client/src/shared-events.ts:33, 113-115).
- Connect 2 s, reconnect 1 s, idle stall 45 s, foreground threshold 20 s (conn.ts:32-38). First event must be server.connected (106-107).
- Status "connected" is set before server.connected is applied (conn.ts:114-115 vs batch): mount reads can start up to 10 ms before the server.connected handler.
- Serial revalidation: an invalidated in-flight read finishes and commits, then the replacement read starts (data.ts:222-275, 244-249).
- Per-session send chain (data.ts:463-475); per-session older-page chain (1935-1949); newest-page read and older-page read are not serialized with each other.
- settle 150 ms for mcp.status (data.ts:95, 318-330).
- Tab prefetch 300 ms then serial per tab (tabs.tsx:53, 316-329).
- View POST retry 250 ms doubling to 5 s (tabs.tsx:54-55).
- Away-from-bottom recompute setTimeout 0 (session.tsx:536-547); jump to latest 50 ms (909-913); scroll restore waits for session, permission, form and rows reads plus a layout pass (381-386, 591-625).
- Submit: two setTimeout(0) before submit (earlier report, prompt.tsx:1789-1794). Interrupt arm resets after 5 s (prompt.tsx:520-522).
- Render: frame wait up to 1000/maxFps ≈ 16.7 ms; skipped while terminal output is busy (earlier report, opentui core.js).

## Unresolved
- Whether a plugin walking ctx.renderer's tree to the transcript scroll box works at runtime (not run; ids from source only).
- Whether local `.opencode/plugins` load in our launch.
- Whether Bun delivers an aborted Request.signal to our in-process fetch handler (launch-transport.ts not traced).
- The exact interleaving of an in-process HTTP response's microtasks and the 10 ms event batch (reasoned, not measured).
- The server's own handling of the view POST and idle/viewed times (server not read).
