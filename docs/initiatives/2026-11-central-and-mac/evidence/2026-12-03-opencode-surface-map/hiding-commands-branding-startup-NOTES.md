# exp-hide: levers on the vendored OpenCode TUI (pin 521ceac)

Read-only investigation. Paths are relative to `vendors/opencode/packages/` unless they start with `apps/` or `node_modules/`.
`node_modules/` = `vendors/opencode/node_modules/.bun/`. "A123" = `tui/src/app.tsx:123`, "S" = `tui/src/routes/session/index.tsx`,
"P" = `tui/src/component/prompt/index.tsx`. **(inferred)** marks claims I reasoned to but did not execute.

---

## 0. The mechanics every answer depends on

**How the palette and slash list are built.**
- Every command is registered through `Keymap.createLayer` (`tui/src/context/keymap.tsx:207-265`). Named commands become OpenTUI commands whose `name` is the id; `palette` becomes `namespace:"palette"` (keymap.tsx:238); `enabled` becomes an OpenTUI command field.
- The palette lists `Keymap.useCommands()` entries that have `palette` set (`tui/src/component/command-palette.tsx:15-19`). The slash autocomplete lists the same `useCommands()` entries that have `slash` (`tui/src/component/prompt/autocomplete.tsx:96, 491-499`), plus server commands from `/api/command` (autocomplete.tsx:503-511). Argument slashes (`/rename`, `/cd`, `/btw`) are matched at submit from the same list (P174-183, P1136-1148).
- `useCommands()` asks OpenTUI for `visibility:"reachable"` (keymap.tsx:362-368).
- OpenTUI's reachable view keeps **only the first command per name**, walking layers sorted by `priority` desc, then registration order **newest first** (`node_modules/@opentui+keymap@0.8.4+04a46342b243c7ba/node_modules/@opentui/keymap/src/index.js:936-958` collectActiveCommands; `:3764-3767` compareLayers). A command whose `enabled` is false fails `matchesConditions` and is skipped (`src/addons/index.js:657-684` registerEnabledFields -> `activeWhen(() => false)`), so a disabled command disappears from palette and slash and a same-id command in a lower layer becomes reachable instead.
- Key bindings that name a command dispatch by name through the same `reachableByName` map (keymap `src/index.js:1368-1377, 1413`) **(inferred from reading; not executed)**.
- Plugins get the same `createLayer` through `context.keymap.layer` (`tui/src/plugin/api.tsx:197-210`), and `KeymapLayer` accepts `priority` (`plugin/src/tui/context.ts:435-448`). Plugins are **not** given `keymap.intercept` (api.tsx:197-216 lists layer, dispatch, shortcuts, commands, pending, active, mode).

**Therefore there is no filter hook and no `hidden` field**, but there IS an override-by-id: a later or higher-priority layer that registers the same id, `enabled: true`, without `palette` and without `slash`, shadows the core command in the palette, the slash list, argument-slash parsing, and key dispatch. **(inferred; high confidence from OpenTUI source; needs one test)**

**Config (lever a).** The TUI schema is `tui/src/config/index.tsx:69-259`. There is no per-command disable or hidden list. `keybinds` overrides only produce bindings: `createLayer` attaches `config.keybinds.get(id)` as bindings (keymap.tsx:254-261); `"none"` removes the key, never the palette/slash entry (many palette commands already default to `"none"`, e.g. `docs.open` keybind.ts:59, `server.pair` :61, `session.fork` :122). Inline commands (no id, e.g. shell mode `!`) ignore config entirely (keymap.tsx:242-253). `experimental` is a free record, but only two keys are read: `new-designs` (config/index.tsx:396) and `client-mcp` (:402). **The one real config lever is `plugins`:** an entry `"-<plugin id>"` disables a builtin plugin (`tui/src/plugin/context.tsx:313-323` builds the desired set from builtins, `:321-323` handles `-id`, `:442-444` deactivates). Our launch config currently passes `plugins: []` (`apps/agentswitchboard-tui/render-attachment.ts:22-28`).

**Plugin system (lever c).** `tui/src/plugin/builtins.ts:1-35` is one 35-line module that only exports the builtin list (HomeFooter, PromptFooter, PromptBtw, Sidebar{Context,Limit,Mcp,Todo,Footer}, Notifications, Plugins, Stats, Merman, Latex, Storybook only with OPENCODE_STORY, DiffViewer). It is loaded with `await import("./builtins")` (plugin/context.tsx:313). Our Bun build hook pattern (`apps/agentswitchboard-tui/build.ts:11-20`, `onLoad` on a path regex) can replace it with a list that adds one app-owned plugin whose `setup` registers a shadow layer (`mode:"global"`, `priority: 1`+, commands `{id, enabled:true, run(){}}` with no palette/slash). Blast radius: builtins.ts holds nothing but the list; the risk is drift on submodule bumps (a new upstream builtin silently omitted). A transform that reads the original file text and appends `builtins.push(AppPlugin)` keeps the upstream list. Import resolution inside replaced contents follows the original file's location, so import our plugin by absolute path **(inferred)**. External plugins via config/package are blocked: `packages.prepare` throws (render-attachment.ts:52-56) and runtime modules are stubbed (build.ts:14-18).

**Server data (lever b)** and **env (lever e)** are per command below. Env: `OPENCODE_STORY`, `OPENCODE_ROUTE`, `OPENCODE_DRIVE`, `OPENCODE_FAST_BOOT` (A275, A369-383, plugin/builtins.ts:33) change routes/boot, none hides a command; `launch-profile.ts:20-24` deletes every `OPENCODE_*` anyway. Only `process.platform` gates one (`terminal.suspend`, A1208; config/index.tsx:297-298).

---

## 1. Hiding commands

| Command | Registered | Conditions (registered / enabled / shown) |
|---|---|---|
| Fork session `session.fork` `/fork` | S1083-1099, layer S1441-1456 (global, `palette:true`, `bind:false` defaults) | Only while session route is mounted. No enable gate. Key default none (keybind.ts:122). Second entry: message dialog "Fork" (`routes/session/dialog-message.tsx:78`) and startup `--fork` (A716-725, needs `args.fork`; we do not pass it) |
| Undo previous message `session.undo` `/undo` | S1124-1150 | Session route; no gate; key `<leader>u` (keybind.ts:195) |
| Redo `session.redo` `/redo` | S1151-1167 | `enabled: !!session()?.revert?.messageID` (S1155) |
| Ask a side question `session.aside` `/btw <q>` | `tui/src/feature-plugins/prompt/btw.tsx:49-58`, plugin id `opencode.btw` (btw.tsx:25) | Always while plugin active; toasts "Open a session first" off-session (btw.tsx:60-63); key none (keybind.ts:131) |
| Manage workspaces `session.move` `/worktrees` | P623-643, layer P645-649 | `enabled: !disabled()` (prompt interactive); key none (keybind.ts:109). Also opened by clicking the sidebar location (`feature-plugins/sidebar/footer.tsx:79-86`) |
| `/cd <dir>` `session.cd` | P265-300 | `enabled: !disabled()`; no `palette` field so slash-only; argument parsed at submit (P1136) |
| Open diff viewer `diff.open` `/diff` | `feature-plugins/system/diff-viewer.tsx:1311-1322`, plugin `opencode.diffs` (:1364) | Always while plugin active; key none (keybind.ts:64) |
| Usage statistics `stats.open` `/stats` | `feature-plugins/system/stats.tsx:193-210`, plugin `opencode.stats` (:183) | Always while plugin active |
| View usage `usage.show` `/usage` | A957-965 | Unconditional (app layer A1302-1305) |
| MCP servers `mcp.list` `/mcps` | A966-974 | Unconditional |
| Connect an integration `provider.connect` `/connect` | A1018-1031 | Unconditional; `suggested: !connected()` (A1021; `component/use-connected.tsx:5-8`, `util/connected-provider.ts:3-4`) |
| Pair device `server.pair` `/pair` `/web` | A1073-1081 | Unconditional |
| Reload configuration `location.reload` `/reload` | A1103-1118 | Unconditional |
| Open docs `docs.open` | A1168-1176 | Unconditional; palette only (no slash); key none |
| Switch session `session.list` `/sessions` `/resume` `/continue` | A763-772 | Unconditional; suggested when store has sessions (A767); key `<leader>l` via A117/A1311 |
| New session `session.new` `/new` | A773-799 | Unconditional; suggested on session route (A776); key `<leader>n`. Sibling `session.clear` `/clear` (A800-826) does the same navigation home |
| Open session or project `open.menu` `/open` `/projects` `/project` | A827-839 | Unconditional; key `ctrl+o` |
| Compact `session.compact` `/compact` | S1100-1123 | Session route; key `<leader>c` (keybind.ts:130) |
| Rename `session.rename` `/rename <title>` | S1059-1073 | Session route; key `ctrl+r` (keybind.ts:123). Also an action in the session list dialog (`component/dialog-session-list.tsx:290`) |
| Shell mode `!` | P958-983 inline command (no id) | Layer target = composer; enabled when composer present, not disabled, `mode==="normal"`, autocomplete hidden, cursor offset 0 (P962-971). Submit goes to `session.shell` (P1308-1314) |
| Terminal: `terminal.toggle`, `terminal.select`, `terminal.close`, `session.terminal` `/terminal` | `component/session-frame.tsx:183-259` | Only registered when `sessions.available()` (session-frame.tsx:196), which is `server.info().capabilities.persistentPty !== false`, false on error (`context/session-terminals.tsx:66-86`) |
| `terminal.suspend` | A1203-1214 | `palette: undefined`; `enabled` non-win32; key `ctrl+z` (keybind.ts:289) |
| `terminal.title.toggle` | A1215-1230 | `palette: undefined`; key none (keybind.ts:290) -> unreachable by default |

### Lever per command

| Command | Cheapest working lever | Exactly how | Blast radius |
|---|---|---|---|
| Fork session | (c) shadow | App plugin in replaced builtins registers `{id:"session.fork", enabled:true, run(){}}` at priority >=1 | Only that id. **Does not remove** the message-dialog "Fork" (dialog-message.tsx:78, not a keymap command); that one stays (shim rejects the POST -> error toast) |
| Undo previous message | (c) shadow `session.undo` | as above | That id only |
| Redo | (b) already | Shim's SessionInfo has no `revert` (`apps/agentswitchboard-tui/open-code-shim.ts:119-129`) -> disabled -> not reachable | None |
| /btw | (a) config | `plugins: ["-opencode.btw"]` | Whole btw plugin: also its prompt-footer `/btw` spinner slot (btw.tsx:29-41). Nothing else |
| Manage workspaces | (c) shadow `session.move` | as above | Id only; sidebar location click still calls `move.open()` directly (footer.tsx:83-86) unless `opencode.sidebar.footer` is also disabled |
| /cd | (c) shadow `session.cd` | Shadow has no slash, so `/cd x` falls through to a normal prompt (or a server command if `/api/command` lists `cd`) | Id only |
| Open diff viewer | (a) config, or (c) | `plugins: ["-opencode.diffs"]` / shadow `diff.open` | Config: removes the diff panel slot, diff route and all `diff.*` commands (diff-viewer.tsx:590-740, 1364-1368). Shadow: entry point only |
| Usage statistics | (a) config | `plugins: ["-opencode.stats"]` | Stats route only |
| View usage | (c) shadow `usage.show` | — | Id only |
| MCP servers | (c) shadow `mcp.list` | Sidebar MCP / home-footer MCP are already data-driven: empty `/api/mcp` shows nothing | Id only |
| Connect an integration | (c) shadow `provider.connect` | (b) only demotes it from "Suggested" (see Q2 onboarding) | Id only; the sidebar "Connect provider" click dispatches the id (footer.tsx:66) so it hits the no-op |
| Pair device | (c) shadow `server.pair` | — | Id only |
| Reload configuration | (c) shadow `location.reload` | — | Id only |
| Open docs | (c) shadow `docs.open` | — | Id only |
| Switch session | (c) shadow `session.list` | — | Id only; keybind `<leader>l` also inert |
| New session | (c) shadow `session.new` (+ `session.clear`) | — | Id only |
| Open session or project | (c) shadow `open.menu` | — | Id only; `ctrl+o` inert |
| Compact | (c) shadow `session.compact` | — | Id only |
| Rename | (c) shadow `session.rename` | — | Id only; session-list dialog rename action remains |
| Shell mode `!` | **no clean lever found** | Inline binding ignores config; a plugin `!` binding at higher priority would swallow the character (no plugin API to insert text) **(inferred)**; (b) shim rejecting `session.shell` only yields "Failed to run shell command" (P1310-1313); (d) the owner module is the 1400+-line composer | — |
| Terminal commands | (b) already | Shim `/api/info` returns `capabilities.persistentPty:false` (open-code-shim.ts:166-173) | None. Composer terminals tab is gated by a `terminals` prop (`routes/session/composer/index.tsx:130`) **(inferred same source)** |
| `terminal.suspend` | (a) config | `keybinds: {"terminal.suspend": "none"}` (same thing config/index.tsx:297-298 does on win32) | That key only |
| `terminal.title.toggle` | none needed | Not in palette, no default key | — |

(d) small-module options considered: `tui/src/component/command-palette.tsx` (74 lines, nothing else in it) can filter palette ids, but the slash list lives in `tui/src/component/prompt/autocomplete.tsx` (also file/agent/skill completion) and keys in `context/keymap.tsx` (the hub). So (d) is palette-only unless we accept a large blast radius. The shadow plugin covers palette, slash and keys together.

---

## 2. OpenCode branding a person sees

`run()` input (A187-211): `app {name, version, channel, highlights?}`, `server {endpoint, local?, service?}`, `args`, `config`, `updater?`, `packages`, `environment?`, `terminalHandoff?`, `log?`. `app.name` is accepted but never rendered (no `app.name` reads; plugin API passes only version/channel, `plugin/api.tsx:175`). We pass `app.name: "AgentSwitchboard TUI"` (render-attachment.ts:48) to no visible effect. No service hooks for branding.

| What | Produced at | Condition | Lever |
|---|---|---|---|
| "Getting started" card: "OpenCode includes free models…", "Connect provider" | `feature-plugins/sidebar/footer.tsx:9-75` (plugin `opencode.sidebar.footer`, :117) | Shows when terminal height >= 22, `/api/integration` list loaded, not dismissed (plugin storage `getting-started`), and **no integration has `connections.length > 0`** (footer.tsx:18-23; `util/connected-provider.ts:3-4`). Shim returns `[]` for `/api/integration` (open-code-shim.ts:63-73) -> card shows | (b) truthful: return one integration for the gateway, e.g. `{id:"agentswitchboard", name:"AgentSwitchboard Gateway", methods:[], connections:[{type:"env", name:"<gateway>"}]}` (`ConnectionEnvInfo`, client/src/promise/generated/types.ts:792; `IntegrationInfo` :2874-2880). Also removes "Connect an integration" from Suggested (A1021). Or (a) `plugins:["-opencode.sidebar.footer"]` (also removes the directory:branch line, footer.tsx:87-111). Or pre-seed `<state>/composition/tui/plugin.opencode.sidebar.footer.getting-started.json` = `{"dismissed":true}` in the managed profile (`context/storage.tsx:52-66`, key prefix `plugin.<id>.` from plugin/api.tsx storage) **(path of `<state>` inferred from Global.layerWith)** |
| Exit message wordmark + "Continue  opencode -s <id>" | `tui/src/util/presentation.ts:29-41`, printed by `run()` itself at A484-489 to stdout after the renderer closes | Printed whenever a session route was open (S201-205 feeds `epilogue.session`) | No config/prop. (d) replace `util/presentation.ts` (42 lines: `wordmark` + `epilogue`; only importer of `epilogue` is A14) — small radius. The wordmark comes from `tui/src/logo.ts` |
| Logo / home screen | `routes/home.tsx:97` `<Logo/>` from `component/logo.tsx` using `tui/src/logo.ts:1-9` | Home route only (we start on home, then navigate to the session on mount, A665-684) | No slot around the logo (only `home.footer` slot, home.tsx:107). (d) replace `logo.ts` (9 lines: `logo` and `go` art) — also changes epilogue wordmark, stats header, mini splash, Go upsell art |
| Help dialog | `tui/src/ui/dialog-help.tsx:20-37` | — | No OpenCode branding (only "Help" + palette hint) |
| Open docs target | A1172 `openUrl("https://opencode.ai/docs")` | Palette entry | Hard-coded; hide via shadow (Q1) |
| "Update OpenCode" command, update notices, release highlights | A1062-1072 (only if `updater.open`), `context/update-notification.tsx:105-156` (client notices only with `updater`; server notices on `installation.update-available`/`installation.updated` events, :131-150); highlights A727-749 and A1032-1042 need `app.highlights` | We pass no `updater` and no `highlights`; shim never emits installation events | Already off. Keep `updater` unset; `config.highlights:false` (config/index.tsx:254) is belt-and-braces |
| Terminal/window title "OpenCode", "OC \| <title>" | A635-660 via `setTerminalTitle` | `config.terminal.title ?? true` (A611, A640) | (a) `terminal: { title: false }` in launch config — stops all title writes (title stays whatever the host terminal shows) |
| "OpenCode includes free models" | footer.tsx:57 | Same as Getting started | Same |
| Toasts naming OpenCode | `component/usage.tsx:269, 285` (OpenCode Go / Console limits), `component/dialog-go-upsell.tsx:275` | Only for `opencode`/`opencode-go` providers/integrations | Unreachable with our catalog |
| Others seen in grep | Desktop notification default title "OpenCode" (`tui/src/attention.ts:35`, off: our config `attention.notifications:false`); OSC 7501 program status app id `"opencode"` (`context/program-status.ts:10`, terminal-dependent); crash screen "OpenCode {version}" + issue URL to anomalyco/opencode (`component/error-component.tsx:213, 225`); stats page "opencode / stats", "opencode.ai" (`feature-plugins/system/stats.tsx:65, 134`; gone with `-opencode.stats`); `/usage` dialog "Sign in to OpenCode Console" (`component/usage.tsx:125`); default theme named "opencode" (`context/theme.tsx:116`) | — | Error screen and program-status: (d) only |

---

## 3. The startup second (fs/list 87 ms -> /api/event 1122 ms)

Trace: `profile` t=0, gateway inspect/observe 80-83, snapshot 84, `GET /api/fs/list` 87, `sse-connected` + `GET /api/event` 1122, `tui-sse-connected` 1130, then everything by 1221; migration 2149.

What runs between the location lookup and the event stream, in order:

| # | Step | Anchor | Delay / timeout constant |
|---|---|---|---|
| 0 | (before 87 ms) `input.config.get()` + `Config.resolve` | A216-218 | none (our config is an immediate promise) |
| 1 | `api.file.list({location:{directory: cwd}})` = the 87 ms request; on failure falls back to `api.location.get()` | A226-229 | none |
| 2 | `localPluginDirectories(cwd, global.config)`: `stat` of `.git`/`.hg` in every ancestor + `.opencode` dirs | A231; `plugin/discovery.ts:8-22`; `util/config-directories.ts:15-30` | none; fs only |
| 3 | `input.terminalHandoff` | A232 | skipped (we pass none) |
| 4 | `createCliRenderer(options)` -> `setupTerminal()` -> awaits the native terminal setup transition (alt screen, mouse, kitty keyboard, startup reply batch) | A279-289; `node_modules/@opentui+core@0.8.4+eff4d38d6a4a2cd9/node_modules/@opentui/core/chunk-bun-83k2gdpc.js:21492-21503, 23358-23421` | `--delay-start` argv adds 5000 ms (:21493-21495, not our case); startup reply backstop `REPLY_BACKSTOP_MS = 5000` (:21417) is armed after setup and does not block (:23395, 23432-23442); split-footer seed 120 ms not our mode (:23405) |
| 5 | clipboard adapter creation | A292-298 | none |
| 6 | **`renderer.waitForThemeMode(1000)`** — waits for the terminal's theme/OSC color reply; resolves on reply or after the timeout, then defaults to `"dark"` | **A316**; core `:22481-22485`, `:20899-20918` | **1000 ms** if the terminal never answers |
| 7 | `render()` mounts synchronously into the existing renderer | A319; `node_modules/@opentui+solid@0.8.4+955bd0e0a59cdfb4/node_modules/@opentui/solid/index.js:1565-1573` | none |
| 8 | Providers mount in order: Log, Exit, Epilogue, App, ErrorBoundary, Paths, Storage, Lifecycle, TerminalEnvironment, Startup, Clipboard, Args, Config, Keymap, Toast, Route, then **ClientProvider** -> `createClientConnection` -> `void start()` -> `api.event.subscribe` = `GET /api/event` | A321-410; `tui/src/context/client.tsx:32-47`; `client/src/solid/connection.ts:76-98, 185-200, 241` | connect timeout 2000 ms (`connection.ts:32, 81`) only bounds the stream request |

Candidate: step 6. 1122 - 87 = 1035 ms ≈ 1000 ms timeout + ~35 ms for steps 2, 4, 5 and mounting. **(inferred: fits exactly, not measured)**. No fixed sleep, migration check (that is the 2149 ms request, later), plugin discovery (that is `/api/plugin` after the stream) or config load sits in the gap.

**Single measurement:** pass `terminalHandoff` from render-attachment (A202-209 accepts `{renderer, mode, complete}`): create the renderer ourselves with the same options as A251-263, trace timestamps around `createCliRenderer` and around `renderer.waitForThemeMode(1000)`, and hand back `mode`. If the wait accounts for ~1000 ms, the terminal is not answering the theme query. The same seam is also the fix: A316 skips the wait when `handoff.mode` is non-null (`handoff?.mode ?? await …`), so we can pass a mode we choose or detect with a shorter wait. A cheaper but less direct check: run the same launch in a terminal known to answer OSC 11 (Ghostty/iTerm2) and see if the gap drops to tens of ms.

---

## 4. Model and agent switch before a prompt

Submit path (P1160-1175, P1276-1297, P1333-1375):

- **Agent:** `prepareAgent` calls `session.switchAgent` iff `session?.agent !== agent.id` (P1282-1284), where `session = data.session.get(target)` (P1213, synced at P1278-1281 if missing) and `agent = local.agent.current()` (P1160).
- **Model:** `commitModel` is passed as `prepare` to `data.session.prompt` (P1373) and `data.session.prompt` calls `await prepare?.()` **unconditionally** before `api().session.prompt` (`client/src/solid/data.ts:1813-1818`). There is **no comparison**: every prompt sends `session.switchModel({providerID, id, variant})`. The code comment says "the server makes an unchanged selection a no-op" (P1370-1372). Blank Enter and server slash commands also call both (`commitSelection`, P1294-1305, P1316-1320).
- Gates before any request: no agent -> silent return (P1161); no model selection -> warning (P1163-1166); selection not in `/api/model` list -> "Model unavailable" toast (P1168-1175; `context/local.tsx:47-49, 363-365`).

Where the local selection comes from (`tui/src/context/local.tsx`):
- `agent.current()` on a session route: per-session draft (set by picker) ?? `args.agent` (only if no draft) ?? `session.agent` ?? `agentStore.current`, then must be found in `agents()` = `/api/agent` for the location filtered to `mode !== "subagent" && !hidden`, else **`agents()[0]`** (local.tsx:58-63, 89-99).
- `model.selection()` on a session route = `sessionSelection(sessionID)` (local.tsx:221-226, 266-283): per-session-per-agent draft ?? (if `session.agent` is empty or equals the current agent) **the session's own `model`** (`durableSelection`, :256-264); variant kept only if the catalog model lists it. Only if that is empty: `newSessionModel` = remembered per location+agent ?? `agent.model` ?? `fallbackModel` = `args.model` ?? config `model` from `/api/config` ?? recent list from the preference file `<state>/model.json` (:157, 198-202) ?? **first model in `/api/model`** (:204-209).

So for an untouched picker:
- `GET /api/session/{id}` must carry `agent` equal to an id in `GET /api/agent` whose `mode` is not `subagent` and `hidden` is false, and `model {providerID, id, variant?}` that exists in `GET /api/model` (variant must be in that model's `variants` or omitted). Then **`switchAgent` is not sent**.
- `switchModel` is **always** sent; the shim must accept it and treat an identical selection as a no-op (no `session.model.selected` event needed; `trackSessionCommit` reconciles without one, local.tsx:366-385).
- `/api/config` and the CLI args are irrelevant for an existing session with a valid `model`; we pass no `args.agent`/`args.model` (render-attachment.ts:50).
- Current shim satisfies the agent rule (`fixtureAgent` mode primary, hidden false; session.agent `"fixture"`, model `fixture/fixture` in catalog — open-code-shim.ts:30-52, 119-129), but returns 400 for every non-GET (open-code-shim.ts:150-152), so `switchModel` fails first and the prompt is rejected with "Failed to send prompt" **(inferred from code path)**.

---

## 5. When the event reducer throws

Path: shim SSE -> `SharedEvents` (`client/src/shared-events.ts:41-66, 100-118`; transport only, pushes parsed events to subscribers) -> `connection.ts` loop `publish(event)` (`client/src/solid/connection.ts:117-134`) -> 10 ms batch timer `batch(() => events.forEach(options.onEvent))` (:65-74) -> `onEvent` = `events.emit(type, event)` (`tui/src/context/client.tsx:43-45`) -> `@solid-primitives/event-bus` `createGlobalEmitter.emit`: global `listen` listeners first, then typed `on` listeners, plain `for…of` with no try/catch (`node_modules/@solid-primitives+event-bus@1.1.2+5acd844aa9e09af0/node_modules/@solid-primitives/event-bus/dist/emitter.js` and `eventBus.js` `EventBusCore.emit`) -> data reducer `handleEvent` (`client/src/solid/data.ts:2215-2219`, wired with `client.event` in `tui/src/context/data.tsx:18-22`). `SessionMessage.ID.fromEvent` = `schema.make(id.replace(/^evt_/, "msg_"))` with check `isStartingWith("msg_")` (`schema/src/session-message.ts:21-27`), so a non-`evt_` id throws (e.g. data.ts:811, 825, 886, 967…).

What happens on a throw:
1. Rest of that event's listeners are skipped (later global listeners and **all** typed `event.on` listeners, e.g. local.tsx:344-345 reconcile, session-terminals.tsx:68).
2. **Rest of the batch is lost**: `pending` was already swapped to `[]` before the loop (connection.ts:70-72); `forEach` aborts.
3. Solid `batch` -> `runUpdates` catches, sets `Updates = null` and `Effects = null` (drops queued computations from events earlier in the same batch), then `handleError` rethrows because the timer has no Owner (`node_modules/solid-js@1.9.17/node_modules/solid-js/dist/solid.js:819-834, 1005-1008`). Store writes already made stay. Computations those writes marked `STALE` were dropped from the queue and, because `writeSignal` only enqueues observers whose state is 0 (`solid.js:663-673`), later writes do not re-queue them: affected render effects can stay frozen until something else re-runs them **(inferred from Solid source; not reproduced)**.
4. The exception escapes the `setTimeout` callback as an uncaught exception. OpenTUI's renderer registered `process.on("uncaughtException")` (`@opentui/core chunk-bun-83k2gdpc.js:21940-21941`) whose handler does `console.error(error)` and opens the console only if `openConsoleOnError` (:21727-21731); the TUI sets `openConsoleOnError: false` (A258). Process keeps running.
5. **No reconnect**: the stream loop is independent of the flush timer; status stays `connected`; the next batch processes normally.
6. **Visibility**: nothing on screen; the TUI `log` sink is not called (so our `tui-error` trace sees nothing, render-attachment.ts:57-60); the error is only in OpenTUI's captured console, viewable via the palette "Toggle console" (`app.console`, A1194-1202). Our main.ts has no handler (apps/agentswitchboard-tui/main.ts:79-84 only wraps `main()`).

Implication for the shim: every event `id` must start with `evt_` (and be a valid event id); one bad id silently loses the rest of a 10 ms batch and can leave parts of the UI stale.

---

## 6. Attach to one session vs a session list

**First route.** `RouteProvider` starts at `{type:"home"}` unless `args.continue` (A395-403) or `OPENCODE_ROUTE`/`OPENCODE_STORY` (A367-384; `context/route.tsx:31-35, 48-68`). On `App` mount, `args.sessionID && !args.fork` -> `route.navigate({type:"session", sessionID})` (A665-684). We pass `args: { sessionID }` only (render-attachment.ts:50), so: home for the first tick, then the session. With tabs enabled, entering a session route admits it as a tab (`context/session-tabs.tsx:212-220`); tabs then `data.session.sync(id, {children:true})` -> `GET /api/session/{id}` + `GET /api/session?parentID=<id>&order=desc&limit=200` (session-tabs.tsx:302; data.ts:1827-1833, 606-612). That child listing is the `/api/session` request in the startup trace.

**What each surface asks for**

| Surface | Request | Query params | Anchor |
|---|---|---|---|
| Switch session (`DialogSessionList`) | `GET /api/session` | `limit=50&order=desc&parentID=null&archived=false`, plus `search=<q>` when typing (150 ms debounce); plus scope: default **all projects** (no location params) because pref `allProjects` initial = `tabs.scope !== "cwd"`; when toggled off: `directory=<dir>` if project is global, else `project=<projectID>&subpath=<rel>` | `component/dialog-session-list.tsx:43-85` |
| Same dialog, before/without results | in-memory store `data.session.list()` filtered by archived and (unless all-projects) `projectID` + `location.directory` | | dialog-session-list.tsx:88-112 |
| Open session or project (`DialogOpen`) | `GET /api/session?limit=50&order=desc&parentID=null&archived=false` (no location, no search) + `GET /api/session/{id}` if filter matches `/^ses_[0-9A-Za-z]{26}$/` + `GET /api/project` (data.project.sync) + `GET /api/worktree?projectID` in worktree view | | `component/dialog-open.tsx:64-79, 82, 121-151` |
| Tabs | never list; only `GET /api/session/{id}` and child list per open tab | | session-tabs.tsx:302 |
| Palette "Suggested: Switch session" | in-memory store count | | A767 |

`null` is serialized as the string `"null"` (`client/src/promise/generated/client.ts:2849-2852`); `SessionListInput` params are `limit, order, search, parentID, archived, directory, project, subpath, cursor` (generated/types.ts:3418-3428). `cursor` is used only by the child pager (data.ts:611), never by these screens (they cap at 50).

**To show more than one session**, `GET /api/session` with `parentID=null&archived=false` and **no location params** must return every root session (each a full `SessionInfo` with its own `location`, `projectID`, `time.updated`, `title`), and must honour `search`. The shim's `sessionMatches` checks `directory`, **`projectID`**, `parentID`, `archived` (open-code-shim.ts:231-241) but the TUI sends **`project` + `subpath`**, never `projectID`, and the shim ignores `search` — so the project-scoped and search views would currently get unfiltered results.

**Single-location assumptions**: the screens themselves do not assume one location — `DialogOpen` labels each row by `data.project.get(session.projectID)` and `session.location.directory` (dialog-open.tsx:209-224) and sorts by `time.updated`; the session list filters per location when not all-projects. But opening a session sets the current location to `session.location` (S196-199), and every location-scoped resource is stored under `locationKey(response.location)` (data.ts:1506-1522; only `model` and `provider` also alias to the requested key, data.ts:2192-2193). The shim answers every location request with the fixed `fixtureLocation` (`atLocation`, open-code-shim.ts:117-118). For a session in another directory, `agent`, `config`, `integration`, `command`, `skill`, `vcs` would never populate under that session's key, so `local.agent.current()` is undefined and submit silently returns (P1161) **(inferred)**. The shim must echo the requested location (or the session's) in `location` for multi-location lists to work.

---

## Not established
- The 1000 ms theme wait is the gap: fits the numbers, not measured (see Q3 measurement).
- The shadow-by-id lever: derived from OpenTUI keymap source (reachable = first per name, priority/newest wins, disabled skipped, bindings dispatch by name); not run.
- Bun `onLoad` replacement contents resolving relative/absolute imports for builtins.ts; exact `<state>` directory for the storage pre-seed.
- Frozen-effect consequence after a mid-batch throw (Solid source reading only).
- Whether `deactivateNoisily` on a never-activated builtin emits any toast.
