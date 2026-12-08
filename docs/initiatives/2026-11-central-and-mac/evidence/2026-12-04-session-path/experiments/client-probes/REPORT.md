# The unchanged OpenCode client against a controlled local feed (4 December 2026)

Written by the Lead at 19:06 ET from the helper's three report messages; the helper could not write a report file. The helper ran everything. The Lead reran P1, P2 and P5 and read the P4 and P7 traces (LEAD-CHECK.md). Made-up content only.

Two levels. L1: the unchanged data layer (`createData`, the generated client and, where named, the real `connection.ts`) in a bun script with a fake fetch; it must be run with `bun --conditions=browser`. L2: the real TUI, built once and launched as our app launches it, in tmux with keys sent. The machine's 1-minute load was 100 to 126 throughout, so timings are under load.

## P1. A page read crossing live events (L1 for five kinds of event; L2 for one wrong order)
- Event applied, then a page that already contains it: correct for every kind.
- Page cut before the event, landing after it: the event is erased and later events build on the stale page. A delta is lost for good ("aacc" where "aabbcc" was sent). After a lost start the next delta merges into the previous part. A lost end leaves the old text. A lost tool start means the tool never appears. A lost new assistant row means all its later events are dropped.
- Page contains the event, then the event arrives: applied twice. A delta doubles ("aabbbbcc"), a start adds an empty part, a tool start makes two parts with one id. Ends and new-assistant events come out right.
- The client's own 10 ms queue: an event written 4 ms before the page answer was applied 7.7 ms after the page. So the crossing happens even if the feed sends nothing during the request.
- On the real screen: "DELTA-BB DELTA-BB", and a tool row stuck at "Preparing command…" after the tool had succeeded.

## P2. Repeats and misorder with no page read (L1)
Repeated delta doubles the text. Repeated start leaves an extra empty part. Repeated end is harmless. A late end of part 0 overwrites part 1 with part 0's text. A late delta for part 0 lands in part 1. "Tool called" after the result sets the tool back to running. "Tool input started" after the result adds a second part. A tool success before "tool called" is dropped and the tool stays running.

## P3. The reply to a prompt is held (L1 and L2)
The second prompt, including its model-selection step, is not sent until the first settles; after a 30 s hold it went out 2 ms after the answer. There is no client timeout: nothing was aborted in 45 s (L2) or 60 s (L1). Meanwhile both rows are drawn and the tab spinner runs. Delivery events during the hold take prompt one out of pending, and prompt two still waits. A 400 reply removes the row, shows a toast with the message, puts the text back in the composer, and prompt two goes 9 ms later. A 400 that arrives after delivery events keeps the row and still rejects (the toast in that sub-case is inferred).

## P4. Interrupt (L2)
Escape twice sends `POST /api/session/:id/interrupt?resume=true` with an empty body and no custom headers. Nothing identifies a turn. An interrupt held across the end of turn 1 and the start of turn 2 was byte-identical to one sent during turn 2.

## P5. Two clocks (L1)
Rows U1, A1, P, A2, U2, A3 and a queued prompt Q; P and Q carry ids from the client's clock, the rest from a far clock.
- Far clock 10 minutes behind: a revert to U2 kept U1, A1 where it should keep U1, A1, P, A2.
- Equal clocks: all correct.
- Far clock 10 minutes ahead: a revert to P kept nothing where it should keep U1, A1; reverts to U2 and U1 kept the queued prompt Q, which should be dropped.
- Cause: the transcript is cut from the first row whose id sorts at or after the target, and pending items are kept when their id sorts before it (`data.ts:1265-1281`). Not run: the same comparison in the staged-revert row filter (`rows.ts:68-70`).

## P6. Error names (L1; the prompt case also at L2)
- Session or newest page, 404: with our shim's name `NotFound` the call fails and the session stays held; with `SessionNotFoundError` the session is marked missing and removed.
- A permission reply: our `BadRequest` or `NotFound` fails and the request stays on screen; `PermissionNotFoundError` resolves and removes it. Forms the same with `FormNotFoundError` and `FormAlreadySettledError`.
- A prompt: `BadRequest`, `SessionBusyError` and `SessionNotFoundError` all roll back the row and show the message.
- Nothing in the client consumes `SessionBusyError` or `InvalidCursorError`.

## P7. Focus on a switch between two held sessions (L2, eight switches)
This contradicts the source walk, which said no request is sent.
- Every switch sent `POST /api/rpc/opencode.goal/get` with the id of the session switched to, 14.5 to 18.8 ms after the key (one at 97.3), and two `GET /api/form`. No session, page, inbox or permission reads.
- The request comes from a built-in feature of the client (`tui/src/feature-plugins/prompt/goal.tsx:12-27`), not from a plugin of ours. Our shim already has a handler for that path and answers "unavailable" (`open-code-shim.ts:146-148`, read by the Lead).
- With a small probe plugin loaded: the plugin saw the new route 8.2 ms after the key (7.1 to 18.7); its call reached the feed at 16.0 ms (14.4 to 97.1); the screen showed the switch at 45.6 ms (37.3 to 140.7).

## What the shim must therefore guarantee (the helper's list, each from an observation above)
1. Never answer a newest page that is older than an event it has already streamed.
2. Never stream an event whose effect is already in a page it answers, including one written up to about 10 ms before the answer.
3. Deliver each fact once and in order per message: no end after the next part of that kind has started; nothing for a tool after its result; "called" before "success".
4. Answer every prompt request promptly and bound the wait itself.
5. Never answer an error for a prompt already reported as enqueued or delivered.
6. Decide which turn an interrupt targets at the moment it arrives.
7. Give the client ids that sort in arrival order across both clocks, the person's own included; otherwise never send a committed revert.
8. Answer with the client's exact error names.
9. Optional: use the goal request, or a plugin, as the early signal of what is in view. Both arrive about 30 ms before the screen changes.

## Not run
P2 and P5 on the real screen; P6 on the real screen apart from the prompt case; a prompt timeout over a real network transport; the pending row's colour; whether a plugin of ours loads under the app's own launch settings.

## Rerun
`cd code && nice -n 10 bun --conditions=browser <script>.ts <out.json>` for P1, P2, P3, P5, P6. The real-TUI runs need the 111 MB build under the working folder (`tmp/2026-12-04-experiments/client-probes/out/tui/bin-probe`), which is not copied here.
