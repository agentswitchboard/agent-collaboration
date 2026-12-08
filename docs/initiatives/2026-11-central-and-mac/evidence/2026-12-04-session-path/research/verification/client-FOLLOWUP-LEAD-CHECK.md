# Lead's check of the client Sol's follow-up (publication fence), 4 Dec 2026 21:33 ET

What I did myself, on this Mac (load about 11 at the time), vendor at 521ceac004e59fbbfca0929596107cd8430f2b26, Bun 1.4.4:

| Claim | Check | Result |
|---|---|---|
| The client batches events on a 10 ms timer and nothing in the TUI sets the interval | Opened client/src/solid/connection.ts:16-19 and :65-74; searched tui/src and client/src for flushInterval | Holds. Two hits only, both in connection.ts (the option and its use). tui/src/context/client.tsx:32-47 passes reconnect, onEvent and log. |
| The reader loop publishes each event before asking for the next | Opened connection.ts:112-125 | Holds: publish, then await iterator.next(). |
| A request awaits fetch, then the body text, then parses | Opened client/src/promise/generated/client.ts:392-399 and :2866 | Holds. |
| A plugin can listen on the same event bus | Opened plugin/src/tui/context.ts:63-68 (Data.on, Data.listen) | Holds. |
| 48/48 crossing orders, 16/16 under load, 7 positive older-page cases, 4/4 fenced lists; the broken variants fail | Re-ran bun --conditions=browser followup-orders.ts to my own output file, exit 0, 6.3 s | Same counts as the Sol's file: orders 48 pass; underLoad 16 pass; older 7 pass and 1 deliberate fail (cohort-only with an injected gap); lists 4 pass and 2 deliberate fails (release on fetch); shortTimer 1 deliberate fail; body 1 pass and 2 deliberate fails; plugin 2 pass. 79 pass, 6 deliberate fails in both files. |

Not checked by me: the native TUI runs (plugin acknowledgement in the real app, Escape with a held frame); the Bun source lines for timer order and the microtask checkpoint; behaviour on any other Bun or client version.

What I accept: an app-only fence around page reads is possible on the pinned client and gives the right result in every ordering tested. What stays open: it is not in the launcher; reconnect, a read that never finishes, and how long events may be held are untested; interrupt can still name the wrong turn unless the shim refuses when what was applied and what was shown may differ.

## Round 3 (does the fence freeze the screen behind a slow page), checked 4 Dec 2026 22:15 ET

I reran the Sol's data driver (bun --conditions=browser run-data.ts, exit 0, 10 s, load about 12 to 19) to my own file, client-round3/lead-rerun-data.json. Pass counts equal the Sol's receipt in every group: measurements 12/12, specials 14/14, crossings 72/72, cursor-revert 1 pass and 1 deliberate fail, resident 1/1, interrupt 3/3.

Worst delay of live text in my run, by how long the far side takes to answer a page:

| Far wait | Fetch inside the fence | Fetch first, then fence | Answer locally with a hole |
|---|---|---|---|
| 50 ms | 51.6 ms (6 events held) | 11.2 ms | 10.3 ms |
| 500 ms | 501.6 ms (28 held) | 18.9 ms | 10.3 ms |
| 3,000 ms | 3,001.9 ms (152 held) | 10.6 ms | 10.6 ms |
| never, 250 ms deadline | 251.6 ms (16 held) | 10.3 ms | 10.3 ms |

Not checked by me: the native TUI runs (painted fragments at 2.6 s, PageUp and Home behaviour, the warm switch), and the client source lines for pagination.

What I accept: a fence that waits on the far side holds live text for the whole wait; fetching into the device's store first cuts the hold to about one batch of the client's own queue; the unchanged client cannot represent a hole. What stays open: everything was a fixture with a made-up far side; no QUIC, no Router, no phone.

## Round 4 (how much history the device must hold), checked 4 Dec 2026 22:39 ET

I reran the scroll sweep for the capped phone link (bun --conditions=browser run-data.ts <out> scroll phone cap, exit 0, 81 s, load about 25) to client-round4/lead-rerun-scroll-phone-cap.json. 42 cells, every one with an exact tail and distinct rows. Typical / worst wait at the edge in ms, mine against the Sol's:

| Arrangement | Slow read | Held PageUp | Wheel fling |
|---|---|---|---|
| Fetch on demand | 496 / 560 vs 496 / 560 | 477 / 559 vs 477 / 559 | 477 / 543 vs 477 / 540 |
| One page ahead | 11 / 11 vs 11 / 11 | 378 / 526 vs 379 / 484 | 350 / 409 vs 349 / 411 |
| Three ahead | 11 / 12 vs 11 / 12 | 74 / 198 vs 60 / 184 | 68 / 179 vs 69 / 183 |
| Ten ahead | 11 / 11 vs 11 / 12 | 11 / 726 vs 11 / 726 | 11 / 189 vs 11 / 188 |
| All resident | 11 / 15 vs 11 / 11 | 11 / 13 vs 11 / 11 | 11 / 16 vs 11 / 11 |

Live text at the worst 1 in 100 stayed between 164 and 183 ms in every cell of my run. Not rerun by me: the long traversals (99 pages), the jump-to-first cases (21 to 22 s), the native TUI runs including the End race, and the client source reading (page size 20, 200 for all pages).

What I accept: fetching a few pages ahead removes the wait at reading pace and not for a held key; live text is unaffected in this model. Limits the Sol states and I agree with: the link is a rate-and-delay model, not QUIC; no loss; one session.

## Round 5 (the pane that parks in history after End), checked 4 Dec 2026 23:00 ET

Source, opened by me (vendor 521ceac): tui/src/routes/session/history.ts:9-55. A pending prepend stores the upward movement (scrollBy). cancel() at :46-49 clears only the continuation and the after-callback; it leaves the pending record and its stored movement, and on success line :32 applies that movement. So an End that "cancels" still gets scrolled away when the page lands.

Rerun by me in the real client (zsh run-native.sh, load about 40), one trial each:
- one-phone-base: the page arrived 154 ms after End; view parked in history, 0 live fragments, "Jump to latest" on screen, 40 rows.
- one-phone-owned (our plugin owns the End command and tells the shim, which fails the pending read): view at the bottom, live text present, 20 rows, no "Jump to latest".

Both agree with the Sol's results (24 of 24 parked at that gap; 12 of 12 not parked with the owned command). Not rerun by me: the sweeps of the gap, the mouse-button hook, the late-correction arm, the resize and revert cases, the regression reruns of rounds 3 and 4.

## Round 6 (does it survive a client update), checked 4 Dec 2026 23:18 ET

I ran the Sol's one command myself, twice (bun .../round6/run.ts pin data, then upstream data; load about 47):
- Pinned client (521ceac): 22 pass, 0 fail, 0 review, 0 blocked.
- Newest upstream snapshot the Sol downloaded (3809c867, 1,186 commits later): 17 pass, 4 fail (G01, G26, G27, G28), 1 review (G21), 0 blocked.
Both equal the Sol's counts. Logs: client-round6/lead-rerun-gate-*.log.

Not checked by me: the count of 40 dependencies and their classification (3 public, 4 documented, 33 internal), the diff analysis (6 spans changed, 30 in changed files), the commit counts per file, the native tier, and the End fault on the newer client.
What I accept: the guarantees can be run as one pass-or-fail command in about 14 seconds, and the newest client breaks four of them. So "client unchanged" has to mean a pinned client, upgraded on our schedule behind this gate.

## Round 7: content shaped like real sessions (checked 2026-12-05 00:07 EST)

The Sol's report: [client-ROUND7-FINDINGS.md](client-ROUND7-FINDINGS.md).

I ran the gate myself, twice (`bun .../round6/run.ts pin data`, then the same with the newest upstream source folder; about 14 s each, load about 10):

| | Pinned client (521ceac) | Newest upstream (2909c664) |
| --- | --- | --- |
| Pass | 29 | 23 |
| Fail | 0 | 5 (G01, G26, G27, G28, G35) |
| Review | 0 | 1 (G21) |
| Blocked | 0 | 0 |

Both equal the Sol's counts. Logs: client-round7/lead-rerun-gate-pin.log and lead-rerun-gate-newest.log. (My first try at the newest client pointed at the wrong folder and every row was BLOCKED; that run is not the result.)

From my own pinned run's content receipt (client-round7/lead-rerun-content.json):

- 2,097,152-byte tool result as a page: exact, opened in 3.5 ms.
- The same as progress while running: 35 pieces, largest 61,160 B; the naive progress field held 57,152 of 2,097,152 bytes; nothing visible while running; the finished event (2,130,691 B) exact.
- 165 bytes cut at 164 places: exact through the client's own decoder; 42 replacement characters when each piece was decoded alone; rolling ANSI stripping left a stray "2m".
- Cold open, newest 20 of 5,000 rows against all 5,000: 3,642 B against 902,802 B; open 0.28 ms against 45 ms; worst timer delay 2 ms against 47 ms; peak memory 38 MB against 65 MB. The Sol's run had 1.87 against 86 ms for the pause; same direction, different size.
- A stand-in row with the item's future id: stayed a stand-in (`poisonedPlaceholder: true`). Showing nothing, and growing the real row from 60,000 checked characters, both ended as the real answer.
- One 16,777,399-byte event in 274 pieces of at most 61,440 B: `ClientError: SseEventTooLarge`; peak memory 443 MB in my run.

Source I opened: `vendors/opencode/packages/client/src/promise/generated/client.ts:358` (`maxSseEventBytes = 16 * 1024 * 1024`) and `:447` (throws `SseEventTooLarge` when the buffer passes it).

Not rerun by me: every real-app (native) number, including the 198 to 250 ms cold pause for 5,000 rows, the five minutes of reasoning, the shell stream and the image fetch.

## Round 8: showing stale, slow and unknown in the unchanged client (checked 2026-12-05 00:34 EST)

The Sol's report: [client-ROUND8-FINDINGS.md](client-ROUND8-FINDINGS.md).

What I ran myself (load about 11):

- The data gate on the pinned client: 32 pass, 0 fail, exit 0, including the three new rows G36 to G38 (client-round8/lead-rerun/gate-pin.log). I did not rerun the newest upstream client this round, nor the four new real-app gate rows as a gate.
- Three real-app cells with the Sol's command (`run-native.sh <cell> <suffix>`), each exit 0, screens and trace saved under client-round8/lead-rerun/:
  - **retry**: "STALE VIEW | Read-only | F5 Retry" on screen 34 ms after the shim's signal; "STALE VIEW | Checking | Read-only" 26 ms after F5; label gone 32 ms after the clear signal; the draft still in the box; 0 prompts sent; 1 retry.
  - **draft-gap** (Enter pressed before the plugin has heard the view is stale, and the person types again before the refusal arrives): 1 prompt reached the shim, 0 went on to the machine, and the box ended holding the second draft only. The first draft was not put back.
  - **unknown-not-done**, in a 52-column pane: "INTERRUPT OUTCOME UNKNOWN | F5 Check" 25 ms after the signal; "INTERRUPT CONFIRMED NOT DONE" 32 ms after the outcome; 1 interrupt sent in total; the draft kept; the label absent in the last screen.

Same outcomes as the Sol's table; my delays are within a few milliseconds of its.

Source I opened: `vendors/opencode/packages/plugin/src/tui/context.ts:181-220` (the slot tree a plugin can claim a place in) and `:540`.

Not rerun by me: the held-frame control (an old frame readable for 218 ms after the shim had gone read-only), the early-clear control, the stock reconnect overlay, the prompt error codes, the synchronous key-handler check, and everything on the newest upstream client (the Sol: 26 pass, 5 fail, 1 review; all new rows pass).

## Round 9: no lost drafts, and labels across a restart, at startup and two at once (checked 2026-12-05 01:04 EST)

The Sol's report: [client-ROUND9-FINDINGS.md](client-ROUND9-FINDINGS.md).

What I ran myself (load about 12):

- The data gate on the pinned client: 34 pass, 0 fail, exit 0, including the two new data rows G43 and G44 (client-round9/lead-rerun/gate-pin.log). Not the newest upstream client this round (the Sol: 28 pass, 5 fail, 1 review), and not the six new real-app gate rows as a gate.
- Three real-app cells with the Sol's command (`run-native.sh pin <cell> <suffix> [width]`), each exit 0, screens saved under client-round9/lead-rerun/:
  - **restore-offer**: the refused first draft is offered in a separate "Rejected draft" view; the second draft the person had typed is still in the box before and after; the client's own message read "HELD OFFLINE".
  - **restart**, 52 columns: with "SLOW LINK | Connected" on screen, the process the shim's authority lives in is killed. The very next screen still says "SLOW LINK | Connected"; then "SHIM UNAVAILABLE | Read-only"; then "CHECKING VIEW | Read-only" while the new process is asked; a newer notice that arrived during the ask is kept; a late notice from the dead process is ignored; finally no label. The draft is still in the box and 0 prompts were sent.
  - **overlap**, 52 columns: "SLOW LINK | Connected" and "INTERRUPT OUTCOME UNKNOWN | F5 Check" on screen together; the link label changes to "STALE VIEW | Read-only" without touching the action label; the link clears and the action label stays; the action settles to "INTERRUPT CONFIRMED DONE" while the link label stays; each clears by itself.

Same outcomes as the Sol's.

Not rerun or opened by me: the table of every way to submit (nine kinds, with source lines), the deferred-submit counterexample (a submit already queued when authority is lost still empties the box), recovery through the client's own prompt history, startup into a held view, the 5 ms and 87 ms timings after the process exit.
