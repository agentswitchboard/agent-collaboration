# Page versus events: does the OpenCode client end in the same state? (experiment)

Date: 2026-12-04. Vendored OpenCode pinned at 521ceac. Evidence only; no product code changed, nothing under `vendors/` edited. All message content is synthetic (numbered tokens).

Short names:

- `O` = `/Users/shravansunder/code/projects/agentswitchboard-tui/tmp/2026-12-04-translation-agreement` (this folder)
- `S` = `/private/tmp/claude-501/-Users-shravansunder-code-projects-agentswitchboard-tui/b6c5a046-59b2-465e-b566-f57f0f06cf98/scratchpad/exp-translation-agreement`
- `V` = `/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages`
- `data.ts` = `V/client/src/solid/data.ts`; `updater` = `V/core/src/session/message-updater.ts` (the per-event logic the projector runs, `V/core/src/session/projector.ts:435`)
- P = everything in one page. E = empty page, everything as events. C(k) = page holds the first k steps, events carry the rest.
- "key present as undefined" = one side has the key with the value `undefined`, the other has no such key. `JSON.stringify` cannot tell them apart; the comparison here does and lists them separately from value differences.

## 1. What ran and how

### Route used to read the client state

The direct one. `O/client-state.ts` creates the vendored client data layer (`createData`, `data.ts:280`) headless under bun, with a fake `fetch` and a fake event source, and reads the store back through the layer's own accessors (`session.message.list`, `session.pending.list`, `session.permission.list`, `session.form.list`, `session.status`, `session.get`). That is the real page loader (`data.ts:1880-1915`) and the real event reducer (`handleEvent`, `data.ts:741`), with no terminal.

- Run with `bun --conditions=browser`, so `solid-js` resolves to its client build (`store/dist/store.js`), the same file the screen's build plugin substitutes for the server build (`V/tui/node_modules/@opentui/solid/scripts/solid-plugin.js`). Checked at run time: `isServer === false`.
- A session is opened the way the screen does it (`V/tui/src/routes/session/rows.ts:126-128`): session record, then inbox list and message page in flight together, then permission and form lists.
- If the client asks for a page again on its own, it is served the page that matches the steps delivered so far, and the request is logged.
- The copy of the state keeps keys whose value is `undefined`. Rows that have ids are matched by id, and their order is compared separately.

### Part 0: the real projector ran

`O/projector-run.ts` builds OpenCode's own node graph (`Database`, `Bus` with `persist: true`, `SessionProjector`, `SessionInbox`, `SessionStore`) on in-memory SQLite, the same way `V/core/test/session-projector.test.ts:46-51` does, and publishes each synthetic event through `bus.publish` with a fixed id and a test clock. After every event it records:

- the event exactly as the bus hands it to subscribers (the server's `/api/event` frame is `JSON.stringify` of that payload, `V/server/src/event-feed.ts:29-31`);
- the page (`SessionStore.messages`, encoded with the endpoint's own schema `PublicSessionMessage`, `V/protocol/src/groups/message.ts:54,106`), the inbox list, and the session record's agent, model, cost and tokens.

So every Part 0 page is **observed** from the projector, none is inferred. It took about 15 minutes.

Two event sequences (`O/scenario.ts`):

- `base`, 40 steps: user prompt (enqueued, delivered), step 1 with a reasoning block, text block 1 (3 deltas), a tool call (input started, 2 input deltas, input ended, called, progress, success), text block 2, streamed, step ended with tokens and cost; step 2 with a tool call that fails and one text block; a synthetic notice; shell started and ended; execution succeeded.
- `rich`, 48 steps: the same turn with the optional fields the events can carry (`native` on reasoning, text, tool; `snapshot` and `files` on the step; envelope metadata on four events; failed-tool content and metadata; background shell), plus agent selected, model selected, a second prompt that is queued, changed to steer and cancelled, a skill activation, and a synthetic item that goes through the inbox.

### Part 1: our two forms

`O/part1-fixture.ts`. Event form: the real `OpenCodeStream.publish`, **imported** from `apps/agentswitchboard-tui/open-code-stream.ts`; its frames are captured by adding a writer to the stream's own listener set. `SessionProjection` is **imported** from the app. `toOpenCodeMessage` is not exported, so it is **copied verbatim** into the script from `open-code-shim.ts:266-284` (with the two constants it reads). `transcriptPage` is `history().map(toOpenCodeMessage)` plus paging; the paging part was not exercised (5 messages). 11 steps: user entry, turn busy, assistant entry growing over four updates (the fourth completed), a progress change in between, notice entry, turn idle, second user entry, second assistant entry first seen already completed. `Date.now` is pinned while generating, because `publish` stamps turn events with it.

### Comparison

`O/compare.ts`. For every k it opens from cut k and delivers the remaining steps one at a time, keeping the state after every step: `S[k][j]`. P = `S[n][n]`, E = `S[0][n]`, C(k) = `S[k][n]`. It also repeats every delivery as one burst with no pause between events, compares `S[k][j]` with `S[j][j]` for every k < j (Part 2), and on the all-events route leaves out one step at a time and swaps each pair of neighbouring steps.

### Exact commands (from `O`)

```sh
S=/private/tmp/claude-501/-Users-shravansunder-code-projects-agentswitchboard-tui/b6c5a046-59b2-465e-b566-f57f0f06cf98/scratchpad/exp-translation-agreement
# O/node_modules holds two symlinks into the vendored install (effect, solid-js) so the scripts share its instances.
OPENCODE_DB=:memory: bun projector-run.ts base $S/part0-base.json
OPENCODE_DB=:memory: bun projector-run.ts rich $S/part0-rich.json
bun part1-fixture.ts $S/part1.json
bun --conditions=browser compare.ts $S/part0-base.json $S/part0-base-result.json "Part 0 base" > $S/part0-base.txt
bun --conditions=browser compare.ts $S/part0-rich.json $S/part0-rich-result.json "Part 0 rich" > $S/part0-rich.txt
bun --conditions=browser compare.ts $S/part1.json      $S/part1-result.json      "Part 1 our shim" > $S/part1.txt
# drawn screen: scenario files for the 2026-12-03 harness, then one run each (from the repo root)
bun screen-scenarios.ts $S $S/screen/scenarios
tmp/2026-12-03-screen-events/run.sh $S/screen <scenario>     # isolated tmux server, 140x45
cd $S/screen && tmux -S ./tmux.sock kill-server               # done; "no server running" confirmed
```

Copies of every fixture, result file and kept pane are in `O/results/` (the scratch folder can be wiped).

### What did not run, or ran with a limit

- **Permission request and question form (Part 2): not run.** Out of time.
- Not run at all: `session.step.failed`, `session.retry.scheduled`, compaction events, `session.instructions.updated`, `session.moved`, revert events, prompts with files, the projector with `experimental.part_rows` on, pages longer than one fetch (cursor and `loadMore`).
- The page is read from `SessionStore.messages` and encoded with the endpoint's schema. The HTTP handler itself was not run.
- The headless driver does not deliver `server.connected`, so the client never asks `/api/session/active`. Running/idle state therefore only comes from execution events in these runs (see the `.status` rows).
- The drawn-screen checks used the binary compiled on 3 Dec (`…/scratchpad/exp-screen/bin/screen-exp`); it was not rebuilt. That harness always answers the inbox list with `[]` and serves single-message reads from its static page.
- Leave-one-out and swap runs exist only for the all-events route. When the client re-read the page in such a run it was served the correct final page.
- Timebox: about 95 minutes used.

## 2. Negative control

Same delivery twice, deep comparison, nothing normalised. All observed.

| Fixture | P vs P | E vs E | E vs E, every intermediate state |
|---|---|---|---|
| Part 0 base | 0 | 0 | 0 |
| Part 0 rich | 0 | 0 | 0 |
| Part 1 ours | 0 | 0 | 0 |

Burst delivery (all events with no pause) gave the same final state as paced delivery for every k in all three fixtures.

## 3. Part 0: stock OpenCode against itself

Final state of each delivery against P. All rows observed. `k` is the number of steps already in the page (0 = E).

### base (40 steps, plain content)

| Delivery | Value differences | Key present as undefined |
|---|---|---|
| E, C(1)…C(3) | 0 | 8 |
| C(4), C(5) | 0 | 6 |
| C(6)…C(27) | 0 | 5 |
| C(28)…C(31) | 0 | 3 |
| C(32)…C(37) | 0 | 1 |
| C(38), C(39), P | 0 | 0 |

**No value differs in any of the 41 deliveries**: ids, order, types, text, tool state, input, output, times, tokens, cost, finish, pending input and the session record's agent, model, cost and tokens are equal.

The key-only differences (page has no key; events route has the key set to `undefined`):

| Field | Deliveries | Produced by |
|---|---|---|
| assistant `metadata`, `snapshot` (both assistant rows) | every k before that step's `step.started` | `data.ts:1033-1042` writes `metadata: event.metadata` and `snapshot: … : undefined`; the page's encoder leaves absent optionals out |
| reasoning part `native` | k = 0-5 | `data.ts:1166-1175` |
| failed tool `state.metadata`, `state.content` | k = 0-31 | `data.ts:1150-1165` |
| shell row `metadata` | k = 0-37 | `data.ts:985-997` |

Harmless to what is drawn: P and E final panes were identical (section 6, check 1).

### rich (48 steps, optional fields and extra kinds)

| Delivery | Value differences | Key present as undefined |
|---|---|---|
| E … C(15) | 4 | 2 |
| C(16) … C(28) | 3 | 2 |
| C(29) … C(32) | 2 | 2 |
| C(33) | 1 | 2 |
| C(34) … C(47) | 1 | 0 |
| P | 0 | 0 |

Every value difference, with both values:

| # | Field | Page | Events route | Deliveries | Why |
|---|---|---|---|---|---|
| 1 | text part `native` | `{"textID":"native-text"}` | absent | k = 0-15 (every delivery that gets `text.ended` as an event) | `data.ts:1097-1100` copies only `text`; `updater:306-311` also copies `native` |
| 2 | assistant `snapshot.files` | `["filler-a.txt"]` | absent | k = 0-28 (gets `step.ended` as an event) | `data.ts:1055-1066` keeps `snapshot.end` only; `updater:41-48` also keeps `files` |
| 3 | the whole skill row | `{"type":"skill","skill":"skill_agree","name":"filler-skill","text":"skill text k0000001z",…}` | no row | k = 0-32 | `data.ts` has no case for `session.skill.activated`; `updater:179-191` appends a row |
| 4 | idle row `metadata` | `{"trace":"m-idle"}` | absent | k = 0-47 (every delivery but P) | `data.ts:1222-1233` builds the idle row without metadata; `updater:70-84` includes the envelope metadata |

Key-only: second assistant row's `metadata` and `snapshot`, k = 0-33 (same cause as base).

Two agreements that were reached by a re-read, not by the event alone (observed in the request log):

- **Model-switched row.** After `session.model.selected` the client fetched `GET /api/session/{id}/message/{messageID}` and replaced its own row with the projected one (`data.ts:831-842`). Seen for E and C(1), the two deliveries that receive that event.
- **Session record** (agent, model, cost, tokens). The client fetched `GET /api/session/{id}` after `execution.started` and after `execution.succeeded` (`data.ts:1193-1199`, `1247-1250`) in every delivery that received those events. `session.usage.updated` also carries cost and tokens (`data.ts:799-805`).

No message page was re-read in any P, E or C(k) run of either sequence.

## 4. Part 1: our two hand-written forms

Final state against P. All rows observed. 11 steps; the events `publish` emitted per step were: `inbox.enqueued + inbox.delivered` | `session.status` | `step.started + text.started + text.ended` | `text.ended` | none (progress) | `text.ended` | `text.ended + step.ended` | `session.synthetic` | `session.status` | `inbox.enqueued + inbox.delivered` | `step.started + text.started + text.ended + step.ended`.

| Delivery | Value differences | Key present as undefined |
|---|---|---|
| E, C(1), C(2) | 4 | 5 |
| C(3) … C(6) | 4 | 3 |
| C(7) | 2 | 3 |
| C(8), C(9), C(10) | 2 | 2 |
| P | 0 | 0 |

Every value difference:

| Field | Page | Events route | Deliveries | Why |
|---|---|---|---|---|
| first assistant `cost` | absent | `0` | k = 0-6 | `open-code-stream.ts:122-133` sends `step.ended` with `cost: 0` and zero tokens, which `data.ts:1055-1066` stores; `toOpenCodeMessage` (`open-code-shim.ts:273-281`) writes neither field |
| first assistant `tokens` | absent | `{"input":0,"output":0,"reasoning":0,"cache":{"read":0,"write":0}}` | k = 0-6 | same |
| second assistant `cost` | absent | `0` | k = 0-10 | same |
| second assistant `tokens` | absent | zeros, as above | k = 0-10 | same |

Key-only: assistant `metadata` and `snapshot` (k before that entry's first event: 0-2 and 0-10), notice row `metadata` (k = 0-7, `data.ts:975-984`).

Everything else is equal in all 12 deliveries: ids (the notice id survives the `msg_` to `evt_` to `msg_` round trip), row order, types, text at the end, `time.created`, `time.completed`, `finish`, notice `description`, and an empty pending list.

Intermediate states: 66 (k, j) pairs compared, 39 differ by value, and all 39 are the same four cost and token fields. The growing text agrees at every point, because each update is sent as a whole-text `text.ended`.

Not visible on the screen: the P and E final panes were identical (section 6, check 4). How I know beyond that pane: I do not; I did not read where the screen reads `cost` or `tokens`.

Also observed: `data.ts` has no case for `session.status` (0 matches in the file), the event `publish` sends for turn busy and idle. Those two steps changed nothing in the client state in any delivery; `.status` stayed `idle` throughout.

## 5. Part 2: can events reach every state a page can?

Method: `S[k][j]` (page at k, then events up to j) against `S[j][j]` (page at j), for every k < j. base: 820 pairs, 239 differ by value. rich: 1,176 pairs, 993 differ by value. Order findings come from the base sequence on the all-events route: 40 leave-one-out runs and 39 neighbour swaps (30 of the 39 swaps changed nothing). All rows observed unless marked.

10 of the 12 kinds asked for were run; permission and form were not.

| Kind | Reaches the page's state by events? | Only a page sets | Events set it differently | Needs this order |
|---|---|---|---|---|
| User prompt | Yes, at every (k, j). Before delivery the row comes from the inbox list, not the message page (`data.ts:497-509`, `1665-1666`) | nothing seen (text-only prompt) | nothing | `inbox.enqueued` before `inbox.delivered`: without it the row never appears (`data.ts:919-933` only moves a row that is pending). Without `delivered` the row keeps the enqueue time and stays pending. `delivered` before the reply's `step.started`, or the prompt lands below the reply |
| Reply, one text block | At the end, yes. Not between `text.started` and `text.ended` | `native` on the text part | While the block is open the page says `""` (deltas are not projected) and the events route has the text so far. A page loaded mid-block followed by the remaining deltas gives only those deltas (`"s0000002z s0000003z"` against `"s0000001z s0000002z s0000003z"`), until `text.ended` replaces it | `step.started` first (otherwise every part event is dropped, `data.ts:546-553`). `text.started` before its deltas and its `ended`. A delta that arrives after `ended` is appended again and stays (`"…s0000003zs0000003z"`). `text.ended` is required whenever the deltas do not add up to the final text (left out: `"s0000006z"` instead of `"s0000006z s0000007z"`) |
| Reply, two text blocks | Same as one block | same | same | Text events address "the last text part of the message", not a block number (`data.ts:562-567`). Without the second `text.started`, the second block's text overwrote the first block and no second block appeared. With `text.started` and its first delta swapped, the delta was appended to the first block (`"…s0000003zs0000004z "`) and stayed |
| Reasoning block | At the end, yes | nothing seen | open block: page `""`, events route has the deltas so far; `native` key present as undefined | `reasoning.started` before `ended` (left out: no reasoning part at all). Without `ended`, `time.completed` is missing |
| Tool: input started | Yes | nothing | nothing | after `step.started` (swapped: the tool part is missing for good) |
| Tool: input deltas, input ended | At `input.ended`, yes | nothing | before `input.ended` the page says `""`, events route has the partial input | none found |
| Tool: called (running) | Yes | nothing | nothing | none found for reaching "running" |
| Tool: progress | **A page never holds it.** Page of a running tool has `metadata: {}`; events route has `{"progress":"g0000001z"}` until the tool ends | nothing | running `metadata` exists only on the events route | only applied while the tool is running (`data.ts:1131-1135`) |
| Tool: success | Yes | nothing | nothing | `called` before `success`: `success` is ignored unless the tool is running (`data.ts:1138`). With `called` left out the tool stayed "streaming"; at `execution.succeeded` the client saw an unfinished tool, re-read the page (`data.ts:1234-1246`) and ended correct. With `success` left out, the same re-read repaired it |
| Tool: failed | Yes | nothing | `state.metadata`, `state.content` present as undefined | accepted from "streaming" or "running" (`data.ts:1152`). With `called` left out, the failed tool ended with `input: {}` and no `time.ran`, and was **not** repaired (it is finished, so no re-read). With `failed` left out, the end-of-turn re-read repaired it |
| Step start, step end, tokens, cost | Yes | `snapshot.files` | assistant `metadata`, `snapshot` present as undefined | `step.started` before everything for that message. `first-token` after `step.started` (swapped: lost). Without `step.ended`: no `finish`, `cost`, `tokens`; and the next `step.started` stamps `time.completed` with its own time (`data.ts:1028-1032`): `1800000028000` against `1800000027000` |
| Synthetic notice | Yes (direct event and through the inbox) | nothing | `metadata` present as undefined when the event has none | row position is arrival order (swapped with shell start: rows swap) |
| Shell start, end | Yes | nothing | `metadata` present as undefined | `shell.started` before `shell.ended` (swapped or left out: status stays `running`, no output, no completed time) |
| Idle marker | Yes, apart from metadata | envelope `metadata` | nothing | none found |
| Skill activation | **No.** No event case; only a page shows the row | the whole row | - | - |
| Agent / model switched | Yes. Model-switched by a single-message re-read, see section 3 | nothing | nothing | not examined |
| Permission asked / replied | not run | | | |
| Question form created / replied | not run | | | |

Other intermediate differences the pair comparison found:

- `.status`: `running` only when `execution.started` arrived as an event (k = 0-1 in base, 0-3 in rich); a session opened from a later cut reads `idle` until the turn ends. This is the driver limit named in section 1 (no `/api/session/active`), not a reducer finding.
- rich only: the four fields of section 3 differ from the step that sets them to the end.

## 6. Checks on the real drawn screen

Real vendored screen in tmux, 140x45, last night's harness and binary. Panes are in `O/results/panes/<run>/`.

1. **Agreement, base.** `base-P` final pane and `base-E` final pane are identical except the last line, which prints the run folder. The final panes of `base-C-midtext` (C(12)) and `base-C-toolrunning` (C(20)) equal P's as well. The pane shows the prompt, `+ 1 thought`, text 1, `+ 1 read`, text 2, `+ 1 read`, text 3, `Fixture · Fixture model · 33.0s`, `◈ synthetic notice`, `$ printf filler` / `filler`, and `242 tokens`.
2. **Difference visible: skill row.** `rich-P` shows a line `→ Skill filler-skill`; `rich-E` does not. Matches difference 3.
   - The same pair also differs on the model row (`Switched model to fixture/fixture-b` on P, `Switched variant to default` on E). That one is the harness: it serves single-message reads from its static, empty page, so the re-read that fixed the row headless could not happen. It shows what the row looks like without the re-read.
   - Nothing else differs between the two panes, so differences 1, 2 and 4 (`native`, `snapshot.files`, idle metadata) were not visible here.
3. **Difference visible where the message state is equal: text while a tool runs.** Captured about 0.9 s after `tool.progress`:
   - `base-E`: prompt, `+ 1 thought`, `⠧ Running read…`. Text block 1 is **not** on the pane, although its `text.ended` had been sent about 1.4 s earlier and the store holds the full text.
   - `base-C-toolrunning` (page cut at that point, with and without the session marked active): prompt, `+ 1 thought`, `s0000001z s0000002z s0000003z`, `Running read…`.
   - At that point the two client states differ in exactly five fields (checked): the tool's progress metadata, three keys present as undefined, and `.status` (`running` on E, `idle` on the page cut; the run with the session marked active removes that one and the pane was the same). The cause is not established. Pointer only: `V/tui/src/routes/session/rows.ts:266-318` subscribes to the events themselves, so the drawn rows are not built from the store alone.
4. **Agreement, ours.** `ours-P` and `ours-E` final panes are identical except the run-folder line. The `cost` / `tokens` difference of Part 1 is not visible on this pane.
5. **Could not show on the screen: a page loaded in the middle of a text block.** In `multi-E` and `multi-C-midtext` (text block 1 sent as three paragraphs) neither delivery drew the open text block, 0.9 s after the third delta or 0.9 s after `text.ended`; both panes showed only the prompt and `+ 1 thought`. So the state difference "page says `""`, events say the text so far" was not seen on a pane.

## 7. What I could not establish, and where I looked

- **Why the events route does not draw text block 1 while the tool runs** (check 3) and when it appears (it is on the final pane). I only found that `rows.ts` listens to events directly; I did not read its logic.
- **Whether any state difference changes a later screen** (expanding a tool row, a details view, a different verbosity). Only the default view's panes at the capture points were compared.
- **Permission and form**: not run. `data.ts:1343-1352` and `1415-1421` are the cases; `session.permission.sync` and `session.form.sync` (`data.ts:2002-2008`, `2055-2057`) are the page side.
- **Running/idle after opening mid-turn**: comes from `/api/session/active` on `server.connected` (`data.ts:743-760`), which the headless driver does not exercise.
- **Whether the end-of-turn page re-read always repairs a stuck tool in practice**: seen in 4 leave-one-out or swap runs, always served the correct final page immediately. Not tried with a slow or stale page.
- **Races**: every run delivers the page completely before the first event. A page response that arrives after later events (the case the comments at `data.ts:1641-1642` and `1892-1893` guard) was not tried.
- **Agent-switched `previous`**: equal here because the session record was loaded before the event. An earlier run without the session record gave `previous: undefined` on the events route against `"fixture"` in the page (`data.ts:807` reads the loaded record; `updater:98` reads the session row).
- **Prompts with files, agents or skills**, and pages longer than one fetch: not run.
