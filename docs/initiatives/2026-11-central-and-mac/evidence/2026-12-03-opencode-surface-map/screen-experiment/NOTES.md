# OpenCode screen events: what the real screen draws (experiment)

Date: 2026-12-03. Vendored OpenCode pinned at 521ceac. Evidence only; no product code changed.
All content in events and messages is synthetic.

"Observed" = seen on a captured screen or in the request trace. "Inferred" = from code only.

Short names used below:

- `R` = `/private/tmp/claude-501/-Users-shravansunder-code-projects-agentswitchboard-tui/b6c5a046-59b2-465e-b566-f57f0f06cf98/scratchpad/exp-screen`
- `X` = `/Users/shravansunder/code/projects/agentswitchboard-tui/tmp/2026-12-03-screen-events`
- `V` = `/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages`
- survey = `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/evidence/2026-12-03-opencode-screen-events/NOTES.md`

## How it was run

### Pieces

- `X/experiment.ts`: entry point. Same launch shape as `apps/agentswitchboard-tui/render-attachment.ts`:
  - `isolateLaunchProfile()`, then `installLaunchTransport()` (fetch and WebSocket guards), then the TUI `run()` under `Effect.runPromise` with `Global.layerWith` and `NodeFileSystem`.
  - Same `launchConfig`, except that a scenario may merge extra keys. Only `session.verbosity` was ever merged.
  - The experiment shim answers the same startup routes as `open-code-shim.ts`.
  - It serves `GET /api/session/{id}/message` and `/message/{messageID}` from the scenario's message list. It honors `limit`, `order`, `cursor` and `type`.
  - It emits the scripted events on `GET /api/event` after `server.connected`, 250 ms apart. The script starts only after the first message-page request, plus 1.5 s.
  - Writes are answered:
    - `POST /session/{id}/model` and `/agent` → 204.
    - `POST /prompt` → 200 `{data: inbox item}`.
    - `POST /interrupt` → `{interrupted:true}`.
    - Permission and form replies → 204.
  - `GET /api/shell/{id}/output` comes from the scenario.
  - Step kinds: `event`, `capture`, `keys`, `text`, `pause` (waits for a trigger file `<run>/triggers/<name>`), `wait`, `setMessages`, `setActive`, `closeStream`, `waitForRequest`, `note`.
  - Every request (method, path, query, JSON body, status), every sent event (fully resolved), every TUI log line at info level and above, and every capture is written to `<run>/trace.jsonl`.
- `X/scenarios.ts`: writes the scenario JSON to `R/scenarios/*.json`.
  - Times are written as `"$T-5000"` and resolved when they are loaded or sent, so runs repeat.
  - Other placeholders: `$DIR`, `$SESSION`, `$LOCATION`, `$PROMPT_ID`, `$PROMPT_DELIVERY`, `$PROMPT_TEXT`.
- `X/build.ts`: a copy of `apps/agentswitchboard-tui/build.ts`. The only change is that the entry is `experiment.ts`. **The experiment was compiled with it, not run directly with bun.**
- `X/run.sh`: launches one scenario in an isolated tmux server.
  - Command shape: `tmux -f /dev/null -S ./tmux.sock`, run from `R`. The socket path is relative because the absolute path exceeds the Unix socket length limit.
  - Window 140x45, `env -i` with HOME and TMPDIR set to the run folder.
  - The app captures its own pane (`capture-pane -p`, plus `-e` into `.ansi`) at each `capture` step.
  - The runner waits for `<run>/DONE`, saves `zz-final-pane.txt` and kills the session.

### Exact commands (from the repo root)

```sh
R=/private/tmp/claude-501/-Users-shravansunder-code-projects-agentswitchboard-tui/b6c5a046-59b2-465e-b566-f57f0f06cf98/scratchpad/exp-screen
bun tmp/2026-12-03-screen-events/build.ts $R/bin/screen-exp        # compile (about 3 s)
bun tmp/2026-12-03-screen-events/scenarios.ts $R/scenarios         # write scenario JSON
tmp/2026-12-03-screen-events/run.sh $R S1                          # one scenario -> $R/runs/S1-HHMMSS/
cd $R && tmux -S ./tmux.sock kill-server                           # cleanup (already done)
```

Each run folder holds `trace.jsonl`, `<label>.txt` and `<label>.ansi` captures, `zz-final-pane.txt` and `stderr.log`.
`stderr.log` always ends with `NativeError: ot_session_post_stdout ... EIO`. That is the renderer losing its pane when the session is killed, not a finding.

### Default verbosity hides tool views

The pinned TUI defaults to `session.verbosity = "low"` (`V/tui/src/routes/session/index.tsx:252`, `grouping/session.ts:85-92`). At low verbosity every run of tools and thoughts collapses into one summary row such as `+ 1 command, 1 edit, 1 thought, 1 read, 6 tools`. The row expands only on a mouse click.

Cycling verbosity from the palette writes config. That calls our `launchConfig.update`, which throws (inferred, `index.tsx:1214-1227`).

Scenarios named `...high` add `config: {session: {verbosity: "high"}}`. They show the per-tool views. Runs without the suffix are the real app's default. `S1medium` and `S2medium` were generated but not run.

## S1: live turn with tools, events only

- **Sent:** `R/scenarios/S1.json`, and `S1high.json` with the same steps at high verbosity.
  - Sequence: `execution.started`, then `step.started`, then text started / delta x3 / ended.
  - Then reasoning started / delta / ended.
  - Then nine tools, each `tool.input.started` → `tool.called` → `tool.success`, in this order: `shell`, `apply_patch`, `read`, `grep`, `glob`, `webfetch`, `todowrite`, `subagent`, `custom_probe`.
  - Then a second text block (`ordinal: 1`), `step.ended` with tokens `{input 2500, output 500, reasoning 100, cache.read 1000}` and cost 0.0421, and `execution.succeeded`.
- **Extra probes:** `R/scenarios/S1extra.json` (high). Covers `bash` and `task` aliases, shell with `metadata.shellID`, edit with and without `metadata.files`, write, patch with `metadata.applied`, and an `apply_patch` files entry missing `additions`/`deletions`.
- **Captures:**
  - Default: `R/runs/S1-065800/` (`02-mid-shell-running`, `03-mid-patch-running`, `05-end`).
  - High: `R/runs/S1high-065825/` (same labels, plus `06-end-pageup-*`).
  - Extra: `R/runs/S1extra-070940/` (`end`, `end-pageup-*`).

**Default verbosity (observed):**

- Mid-run, while the shell tool runs: `⠧ 1 thought`. While the patch runs: `⠇ 1 command, 1 thought`. The running tool is not counted, and the row spins.
- End: `+ 1 command, 1 edit, 1 thought, 1 read, 6 tools`, then `All checks done.`, then `Fixture · Fixture model · 2m 17s`.
- The duration runs from the user message's `time.created`, not from `step.started`.

**High verbosity (observed):**

- Mid shell: `⠴ cd src && echo hello` (spinner, no `$`). Footer `esc interrupt` with an animated bar.
- Mid patch: `⠇ Patching` (no path, because `patchText` names two files).
- End: shell `$ cd src && echo hello` / `hello` / `Exit code: 2`.
- Patch: `← Patched src/example.ts` with a unified diff. At 140 columns with the sidebar, the transcript is under 120 wide, so the diff is unified, not split. Then `# Created src/example-two.ts` / `1 + export const two = 2`.
- `→ Explored: 1 read, 2 searches, 1 fetch` with these rows:
  - `→ Read src/example.ts:1-40`
  - `↳ Loaded src/AGENTS.md`
  - `✱ Grep "greet" in src (3 matches)`
  - `✱ Glob "src/**/*.ts" (2 matches)`
  - `% WebFetch https://example.com/docs`
- `# Todos` with `[✓] Write the example module` / `[•] Run the example checks` / `[ ] Summarise the result`. The same list appears in the sidebar `▼ Todo`.
- `✓ Explore Subagent — Explore the example module`.
- `✓ custom_probe [target=src/example.ts, depth=2]`.

**Requests:** startup reads only. No writes apart from the `opencode.goal/get` RPC, which the shim refuses with 404 (`R/runs/S1-065800/trace.jsonl`).

**Finding (observed):** the minimum `input.started → called → success` sequence draws every rich view. The keys each view needs are in the table at the end. Content text is drawn only for shell, and for a generic tool after a click. Read, grep, glob, webfetch and subagent never show `content`.

## S2: same finished turn served only by the message page

- **Sent:** `R/scenarios/S2.json` and `S2high.json`. The page holds the user message, one completed assistant with the same content array, and `{type:"idle", outcome:"succeeded"}`. No content events.
- **Captures:** `R/runs/S2-065703/05-end.txt` (low), `R/runs/S2high-065850/05-end.txt` and `06-end-pageup-*` (high).
- **Result (observed):** `diff` against S1high on columns 1-98 leaves only the title, the footer duration and `Thought · 503ms` versus `Thought · 1.0s`. All three are timestamp artifacts of my fixture. The low-verbosity end state matches S1 the same way.
- **Requests:** one `GET .../message?limit=20&order=desc`.
- **Finding (observed):** the page and the live events produce the same screen. Turn grouping and collapse depend on the idle marker or `execution.succeeded`. The page needs no assistant `time.completed` beyond the turn's.

## S3: negative controls

| Case | Sent | Capture | Screen | Finding |
|---|---|---|---|---|
| (a) `tool.success` with no `input.started`/`called` | `S3abc.json` | `R/runs/S3abcHigh-065947/a-orphan-success.txt` | Only `Marker for case a.`; no tool row | Dropped (observed) |
| (b) text and tool events for an assistant id that never had `step.started` | same | `.../b-unknown-assistant.txt` | Nothing new | Dropped (observed) |
| (c) second text block: `text.ended` (ordinal 1) after a tool, no `text.started` | same | `.../c-second-text-without-start.txt` | First block `Marker for case a.` replaced by `Second block sent without text.started.`, drawn above the glob row | Overwrites the first block (observed) |
| (d) page with completed tools whose `content` is `[]` | `S3d.json` | `R/runs/S3dHigh-070005/d-page-empty-content.txt`, `R/runs/S3d-070000/...` | High: `✱ Glob "src/**/*.ts" (2 matches)` and `✓ custom_probe [target=src/example.ts]`. Low: `+ 2 tools`. No error. | The screen does not validate the page; empty content draws as completed (observed) |
| (e) `session.synthetic` with id `bad_0001`, then normal updates | `S3e.json` | `R/runs/S3e-070011/e-after.txt` | The bad row never appears. Later text, a good synthetic (`◈ Synthetic with a good id`) and a new assistant all draw. One SSE connection the whole time. | The stream survives the throw (observed) |

What happens to a throw, in detail:

- **Where it goes.** OpenTUI's renderer installs `process.on("uncaughtException")` and `("unhandledRejection")`. These send the error to its hidden console (`V/tui/node_modules/@opentui/core/chunk-bun-83k2gdpc.js:21727-21732`, `:21940-21941`). Nothing reached `stderr.log`, and no reconnect happened (observed: `trace.jsonl` has a single `sse-open`).
- **What is lost.** The client flushes events in 10 ms batches with `batch(() => events.forEach(onEvent))` (`V/client/src/solid/connection.ts:65-74`). The emitter has no try/catch. So events that share the throwing event's batch are lost.
  - Observed in `S3e4`: a `text.started` sent in the same batch was lost. The next batch's `text.ended` then overwrote block 0 (`R/runs/S3e4-070402/e4-1-after-later-batch.txt`).
  - Observed in `S3e2`: a good synthetic sent in the same batch never appeared (`R/runs/S3e2-070312/`).
- **The apparent freeze in S3e2, S3e5 and S3e6 was a side effect, not a stuck renderer.**
  - After the lost `text.started`, a later block sent as `ordinal: 2` drew nothing (`R/runs/S3e5-070448/later.txt`, `S3e6-070458/later.txt`).
  - It appeared as soon as a new row forced a rebuild (`later-synthetic.txt`).
  - Cause (code): live text and reasoning rows are keyed by the event's `ordinal` (`text:<ordinal>`) and drawn as the Nth text part of the assistant (`V/tui/src/routes/session/rows.ts:278-299`, `:486-493`). `ordinal: 2` with only two text parts resolves to nothing until a rebuild renumbers by position (`rows.ts:405-407`).
- **The control.** `S3e3` sent the bad event alone in its batch, then used matching ordinals. Updates kept drawing (`R/runs/S3e3-070258/e3-1-after-update-one.txt`, `e3-2-after-tool-called.txt`).

S3e3 also caught the erase path:

- Its glob tool was left running when `execution.succeeded` arrived. The reducer refetched the page (trace: `GET .../message` at t=11156, 36 ms after `execution.succeeded`).
- The page lacked the assistant, and the whole assistant row vanished (`e3-4-after-execution-succeeded.txt`).
- In S3abc, with no running tool, there was no refetch (observed in the trace).

## S4: failure and interruption

- **Sent:** `R/scenarios/S4.json` and `S4high.json`.
- **Captures:** `R/runs/S4-070022/`, `R/runs/S4high-070145/`.

Turn 1 (`1-tool-failed-and-interrupted`):

- `tool.failed` on `custom_probe` with `{type:"tool.error", message:"Probe failed: …"}`.
- A shell `tool.failed` with `{type:"aborted", message:"Tool execution interrupted"}`.
- `step.failed` with `{type:"aborted", message:"Step interrupted"}`, then `execution.interrupted {reason:"user"}`.
- High: `✗ custom_probe [target=src/example.ts]` (error text not shown inline; inferred to expand on click), shell `$ sleep 30` / `Tool execution interrupted`, footer `Fixture · Fixture model · 2m 5s · interrupted`. No error line, no toast. (observed)
- Low: `+ 1 command, 1 tool` with no ✗ marker, then the same footer. (observed)

Turn 2 (`2-step-failed-same-execution-error`):

- `step.failed` with a provider error, then `execution.failed` with the same error.
- Screen: `Error: Provider returned 500: upstream unavailable` / `Fixture · Fixture model · 1.0s`. The execution error is not drawn twice.
- A toast appears at the top right: `Session failed` / `Provider returned 500: upstream unavailable`. (observed)

Turn 3 (`3-step-failed-different-execution-error`):

- `step.failed` `Rate limited by provider`, then `execution.failed` `Execution stopped after repeated failures`.
- Screen: `Error: Rate limited by provider` / footer / `Error: Execution stopped after repeated failures`.
- Toast `Session failed` / `Execution stopped after repeated failures`. (observed)

**Finding:** `"Step interrupted"` turns into `· interrupted` in the footer with no error text. Any other step error prints `Error: <message>`. `execution.failed` adds its own line only when the message differs, and always raises a `Session failed` toast (the toast was not in the survey).

## S5: running state

- **S5a:** `R/scenarios/S5a.json`, captures in `R/runs/S5a-070159/`.
  - `session.status {status:{type:"busy"}}` (the app's current event): no change from the idle baseline (`1-after-session-status-busy.txt`). (observed)
  - `execution.started`: title spinner `⠦ Experiment S5a`, a footer bar `⬝⬝⬝⬝⬝⬝⬝⬝ esc interrupt` that animates (`■■⬝⬝…`), and the footer's path and `shift+tab agents` text replaced (`2-…`, `3-…`). (observed)
  - It also triggered `GET /api/session/{id}` (trace). (observed)
  - `execution.succeeded`: back to idle. (observed)
- **S5b:** `/api/session/active` returns `{data:{ses_exp0001:{type:"running"}}}` at connect, with no events. Captures in `R/runs/S5b-070210/`: the same spinner and `esc interrupt` bar. (observed)
- **Finding:** busy state comes only from `execution.started` or the active snapshot. `session.status` does nothing.

## S6: approval and question

- **Sent:** `R/scenarios/S6.json`. Captures in `R/runs/S6-070600/`.

Permission:

- `permission.asked` with `{id:"per_exp0001", action:"shell", resources:["echo hello > src/example.txt"], save:["echo *"], source:{type:"tool", messageID:"msg_0002_asst", id:"call_shell_perm"}}`.
- Prompt (`1-permission-prompt.txt`):
  - Title marker `! Experiment S6`.
  - Tool row `⠼ echo hello > src/example.txt`, in the warning color: RGB 245,167,66, the same as the `△` icon in the `.ansi` capture.
  - Box: `△ Permission required` / `$ echo hello > src/example.txt` / `Allow once   Always allow   Reject   ctrl+f fullscreen  ⇆ select  enter confirm`.
  - "Always allow" appears because `save` is present.
- Enter on the default choice sends exactly `POST /api/session/ses_exp0001/permission/per_exp0001/reply` with body `{"decision":"once"}`. The response was 204. (observed)
- **The prompt left on the 204, before `permission.replied` was sent** (`2-after-enter.txt`). The reducer's `reply` removes it locally (`V/client/src/solid/data.ts` `permission.reply`). `permission.replied` afterwards changed nothing visible. (observed)

Form:

- `form.created` with event `location: {directory}` and form `{id:"frm_exp0001", title:"Choose a target", fields:[{key:"target", type:"string", title:"Which folder should I check?", required:true, options:[src, test]}]}`.
- Prompt (`4-form-prompt.txt`): title marker `? Experiment S6`, `Choose a target` / `Which folder should I check?` / `1. src  Source folder` / `2. test  Test folder` / `↑↓ select  enter submit  esc dismiss`.
- One Enter sends `POST /api/session/ses_exp0001/form/frm_exp0001/reply` with body `{"answer":{"target":"src"}}`. The form left on the 204 (`5-after-first-enter.txt`). (observed)

An unplanned observation:

- My second Enter landed on the empty composer and sent `POST /api/session/ses_exp0001/model` with `{"model":{"providerID":"fixture","id":"fixture"}}`.
- Blank Enter commits the composer's model selection (`V/tui/src/component/prompt/index.tsx:1298-1306`). (observed)

Harness note: `waitForRequest` logged `seen:false` here because the request arrived during the 300 ms after the key, before the wait began. The requests themselves are in the trace.

## S7: reconnect mid-turn

- **Sent:** `R/scenarios/S7a.json` and `S7b.json`.
  - Sequence: `execution.started`, `step.started`, text `Part one…`, read tool `input.started` + `called`.
  - Then the page changes (S7a adds the assistant with text and the running read tool; S7b leaves only the user message), `/api/session/active` is set to running, and the shim ends the SSE body.
  - After reconnect: read `success`, text ordinal 1 `Part two after reconnect.`, `step.ended`, `execution.succeeded`.
- **Requests after the shim closed the stream (S7a, `R/runs/S7a-070628/trace.jsonl`, ms after close):**
  1. `+0` client logs `event stream disconnected`.
  2. `+1006` `GET /api/event`.
  3. `+1012` `GET /api/location`, `GET /api/session/{id}`, `GET /api/session?parentID=…`.
  4. `+1013` `GET …/permission`, `…/form`.
  5. `+1014` `GET …/inbox`, `GET …/message?limit=20&order=desc`.
  6. `+1016..1025` plugin, config, vcs, agent, command, integration, mcp, mcp/resource, model, provider, reference, skill, shell, form.
  7. `+1029` `GET /api/session/active`, location, project, info, plugin, `POST opencode.goal/get`.

  S7b had the same order (+1002 … +1013).
- **S7a** (`R/runs/S7a-070628/`): after reconnect, `Part one of the answer.` / `⠦ Running read…`. After continuing: `+ 1 read` / `Part two after reconnect.` / footer. Identical to an uninterrupted run. (observed)
- **S7b** (`R/runs/S7b-070641/`): after reconnect, the assistant row is gone. After continuing, still nothing: the success, text, `step.ended` and `execution.succeeded` were all dropped, and no idle marker drew. (observed)
- **Finding:** after a reconnect the page is the source of truth. A live assistant missing from it is erased, and the rest of its events are dropped. The reconnect happens about 1.0 s after the stream ends, with no cursor and no replay. (observed)

## S8: tool progress

- **Sent:** `R/scenarios/S8.json` and `S8high.json`. Captures in `R/runs/S8high-070712/` and `R/runs/S8-070654/`.
- `tool.progress {metadata:{output:"partial line…"}}`: no visible change (`2-progress-output-key.txt`). (observed)
- `tool.progress {metadata:{shellID:"sh_exp0001", status:"running"}}`: no change from the progress event itself. A `Press ctrl+b to move running work to the background` hint appeared. That hint is time-based: any running shell tool past a delay (`index.tsx:1907-1923`). (observed; cause from code)
- `shell.created` with event `location` and `info.id = sh_exp0001`: the screen polled `GET /api/shell/sh_exp0001/output?cursor=0&limit=1048576` and then about every 1 s with `cursor=50`, and drew the output under the command (`4-after-shell-created.txt`). (observed)
  - My fixture returned the same text whatever the cursor, so the lines repeat. The view appends each response. The route must return only the bytes after `cursor`, plus the new `cursor` and `size` (`index.tsx:3048-3086`).
- `shell.exited`, then `tool.success` with `metadata.shellID`: a final drain poll. The tool's `content` (`done from final content`) was **not** drawn; the polled output stayed (`5-success-with-shellID.txt`). S1extra confirms that a completed shell with `shellID` and no shell route draws only `$ echo with-shellid` with no output. (observed)
- At low verbosity: only `⠙ Running command…` and the hint, then `+ 1 command` (`R/runs/S8-070654/`).
- **Finding:** progress metadata never changes the shell view. Live output needs `shell.created` (with `location`) plus the output route. `metadata.shellID` on the result hides `content`.

## S9: usage

- **Sent:** `R/scenarios/S9.json`, with model `limit.context = 10000`. Captures in `R/runs/S9-070732/`.
- After `step.ended` with tokens `{2500, 500, 100, cache.read 1000}` and cost 0.0421:
  - Sidebar: `Context` / `4,100 tokens` / `41% used`.
  - Prompt footer: `4.1K (41%)`.
  - The per-step cost is shown nowhere. (observed)
  - So context is `input + output + reasoning + cache.read (+ write)` of the last assistant, over `limit.context`.
- After `session.usage.updated {cost:1.23, tokens:{5000, 900, …}}`:
  - Sidebar adds `$1.23 spent`; footer shows `4.1K (41%) · $1.23`.
  - The usage event's tokens did not change Context. (observed)
- After `execution.succeeded`: the screen refetched `GET /api/session/{id}` (trace t=8393). Our session info has `cost: 0`, so `$1.23 spent` and `· $1.23` disappeared. (observed)
- **Finding:** cost comes only from session info, which every execution start or end refetches. A `usage.updated` cost survives only if `GET /api/session/{id}` returns the same cost.

## S10: sending

- **Sent:** `R/scenarios/S10.json`. Captures in `R/runs/S10-070743/`.
- Typed `echo hello from the prompt` and pressed Enter. Requests, in this order, at the same millisecond (observed):
  - `POST /api/session/ses_exp0001/model` with `{"model":{"providerID":"fixture","id":"fixture"}}` → 204.
  - `POST /api/session/ses_exp0001/prompt` with `{"id":"msg_23bcdbb550012YC2EjCVgrNA4e","text":"echo hello from the prompt","files":[],"agents":[],"delivery":"steer"}` → 200.
- The screen made the message id (`msg_` + ascending). `delivery` is `"steer"` for Enter. `"queue"` comes only from the `<leader>return` binding (`prompt/index.tsx:456`, `config/keybind.ts:200`; inferred).
- The model switch is sent before **every** prompt, even though session model, picker model and the only catalog model are all `fixture/fixture`. The code passes `prepare: commitModel` without comparing (`prompt/index.tsx:1286-1292`, `:1373`; comment: "the server makes an unchanged selection a no-op"). No `POST /agent` was sent, because `session.agent` equals the selected agent (`:1277-1285`). (observed)
- The row was drawn at once, optimistically (`2-after-enter-before-echo.txt`). Then `session.inbox.enqueued` and `inbox.delivered` with that same `inboxID` arrived. Still one row, `echo hello from the prompt`, not duplicated (`3-after-enqueued-delivered.txt`). (observed)
- During the turn, the first Escape changes the footer to `esc again to interrupt`. The second sends `POST /api/session/ses_exp0001/interrupt?resume=true` with no body. (observed)
- `step.failed` `"Step interrupted"` and `execution.interrupted` give footer `Fixture · Fixture model · 8.5s · interrupted`.

## Tool view → keys it needs (observed in S1high / S1extra unless marked)

| Tool name (alias) | View | Input keys it draws | Metadata keys it draws | Notes |
|---|---|---|---|---|
| `shell` (`bash`) | ShellDisplay block | `command` (required; without it: `Writing command…`); `workdir` (adds `cd <workdir> && `) | `shellID` switches output to `GET /api/shell/{id}/output` polling and **hides `content`**; `interrupted` + `notice` split an error message (inferred) | Output = `content` text items joined. Exit code shows only if it is in the content text (I sent `Exit code: 2`). `metadata.exit` is not drawn. |
| `apply_patch` / `patch` | ApplyPatch blocks | `patchText` (used only as a fallback header: `Patching <file>` when it names one file) | `files[]`, each needing `type` or `status` (`added`/`deleted`/`modified`), `file` or `relativePath`, `patch` (unified diff string), `additions`, `deletions` (numbers); `filePath`, `movePath` optional. Missing any → entry dropped. Fallback: `applied[] {type, resource}` → `← Patched <resource>` with no diff. | An entry without `additions`/`deletions` fell back to `Patching src/b.ts` even though completed (observed, S1extra). Core's own tool is named `patch` (`V/core/src/tool/plugin/patch.ts:24`). |
| `edit` | Edit block | `path` | `files[0]`, same shape as patch | Without metadata: header `← Edit <path>` only (observed). |
| `write` | Write block (completed) | `path`, `content` | `diagnostics` (not tested) | Running: `Write <path>` inline. |
| `read` | inline `→ Read` | `path`; `offset`, `limit` → `:1-40` | `loaded[]` → `↳ Loaded <path>` (completed only) | `content` never drawn. Grouped under `→ Explored`. |
| `grep` | inline `✱ Grep` | `pattern`; `path` | `matches` (number) → `(3 matches)` | `content` never drawn. |
| `glob` | inline `✱ Glob` | `pattern`; `path` | `count` (number) → `(2 matches)` | `content` never drawn. |
| `webfetch` | inline `% WebFetch` | `url` | none | `content` never drawn. |
| `todowrite` | `# Todos` block (completed with ≥1 todo) | `todos[] {content, status}`, status in `pending`/`in_progress`/`completed`/`cancelled` | none | Also feeds the sidebar Todo list. Otherwise: `Cleared todos` or `Todo update failed`. |
| `subagent` (`task`) | inline `✓ <Agent> Subagent — <description>` | `description`; `agent` or `subagent_type` (title-cased; default `General`); `model` optional; `sessionID` = continuation | `sessionID` or `sessionId` (click navigates; also drives the spinner through that session's status) | `content` never drawn. |
| any other name | GenericTool inline | primitive input values → `name [k=v, …]` | none | `content` shown only after a click expands it. |

## Where the screen differed from the survey or a plain reading of the reducer

1. **`ordinal` matters to the screen.** The survey says the reducer ignores `ordinal` (§3), which is true. But the TUI row layer keys live text and reasoning rows by `text:<ordinal>` / `reasoning:<ordinal>` and resolves them as the Nth part of that type (`rows.ts:278-299`, `:486-493`). A wrong ordinal draws nothing, or the wrong block, until the next rebuild. (observed in S3e5/S3e6)
2. **A reducer throw does not kill anything.** The survey left this open (§6). It goes to OpenTUI's `uncaughtException` handler and the hidden console. The stream continues. Only events in the same 10 ms flush batch are lost. (observed)
3. **The default "low" verbosity hides every tool view** behind one summary row with counts. Running tools are not counted. Errored tools get no ✗ in the summary. The survey describes per-tool views as if they were drawn directly. (observed)
4. **The permission prompt leaves on the POST 204.** `permission.replied` is not needed. The reply body field is `decision`, not `reply`. The same applies to forms. (observed)
5. **`execution.failed` raises a `Session failed` toast** with its message. Not in the survey. (observed)
6. **The cost from `session.usage.updated` is wiped** by the session refetch that follows `execution.started` and `execution.*` end. (observed)
7. **A model switch is sent before every prompt, and on a blank Enter**, whether or not the model changed. (observed)
8. **A completed shell tool with `metadata.shellID` hides its `content`**, and the output route must return only the bytes after the cursor, or lines repeat. (observed)
9. **Turn duration in the assistant footer** is measured from the user message, not from `step.started` (`2m 17s` in S1). (observed)
10. **The message page is not validated.** `content: []` on a completed tool draws normally. (observed)
11. **Confirmed as the survey says (observed):** orphan `tool.success` dropped; unknown-assistant events dropped; `text.ended` without `text.started` overwrites the last text block; `session.status` ignored; refetch at execution end only when a tool is still running, and that refetch erases a live assistant missing from the page; reconnect re-reads the page with no replay; `"Step interrupted"` → `· interrupted`.

## Not run, or not established

- `S1medium` and `S2medium` were generated but not run.
- The failed tool's error text at high verbosity: the `✗` row is drawn, but expanding it needs a mouse click. tmux `send-keys` can't easily click, so the expanded error text was not captured. The same limit applies to expanding activity summaries and generic tool output at default verbosity.
- The reducer exception's message was never seen. It went to OpenTUI's hidden console. That the throw comes from `SessionMessage.ID.fromEvent("bad_…")` is inferred from code; the observed effect is the missing row and the lost same-batch events.
- Queue delivery (`<leader>return`) and steering while a turn runs were not exercised.
- Image file content, the `question`/`skill`/`execute`/`websearch` views, compaction, retry and `session.shell.*` user-shell messages were not exercised.
- The "Getting started" popup in the sidebar comes from our provider catalog. I did not try to suppress it. It overlaps the sidebar's lower half at 140x45.
