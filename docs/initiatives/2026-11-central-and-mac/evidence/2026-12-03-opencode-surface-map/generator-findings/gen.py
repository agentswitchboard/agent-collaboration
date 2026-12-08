import html, os
OUT = os.path.expanduser('~/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-daemon-gateway-tui/2026-12-03-findings.html')
def mm(id, label, src):
    assert '</script' not in src
    return f'<ex-mermaid id="{id}" label="{html.escape(label, quote=True)}"><script type="text/plain">\n{src.strip()}\n</script></ex-mermaid>\n'
def md(id, label, header, rows):
    out = ['| ' + ' | '.join(header) + ' |', '|' + '---|' * len(header)] + ['| ' + ' | '.join(r) + ' |' for r in rows]
    return f'<ex-markdown id="{id}" label="{html.escape(label, quote=True)}"><script type="text/markdown">\n' + '\n'.join(out) + '\n</script></ex-markdown>\n'
def facts(id, know, means):
    return md(id, 'How I know, and what it means', ['How I know', 'What it means'], [(know, means)])

F = []  # (anchor, title, diagram, know, means)
F.append(('f-two-ways', '1 · The screen rebuilds a session from pages, not from events', mm('d-two-ways', 'Two ways in; only one rebuilds a session', '''
flowchart TB
  pages["Message pages<br/>asked for when a session opens<br/>and again after every reconnect"]
  events["Events<br/>keep the open session live<br/>never replayed"]
  store["The screen's picture of a session"]
  pages -->|"replaces the transcript"| store
  events -->|"edits rows that already exist"| store
  class pages slot2
  class events slot1
  class store slot6
'''), '**Seen.** A scripted shim ended the stream mid-turn: the screen reconnected about 1 second later and re-read the page. When the page held the reply in progress, the turn carried on unchanged; when it did not, the reply vanished and every later event for it was dropped. The same turn served by events and served only as a page drew identically. Code: `client/src/solid/data.ts:1876-1915`, `:2206-2213`. <a href="../../evidence/2026-12-03-opencode-surface-map/screen-experiment/NOTES.md">Experiment notes</a>.',
 'The page the shim serves must hold every tool and thinking part. "Continue after event N" belongs between the shim and the Router; the screen never uses it.'))
F.append(('f-twenty', '2 · The screen wants 20 messages; the read contract sends everything first', mm('d-twenty', 'What the screen asks for, against what happens before it may show anything', '''
sequenceDiagram
  participant T as Screen
  participant S as Shim
  participant R as Router
  Note over T,R: What the screen needs to open
  T->>S: newest 20 messages
  S-->>T: 20 messages
  Note over T,R: What the read contract does first
  S->>R: watch, fresh
  R-->>S: every kept record of the session
  R-->>S: end-of-history marker
  Note over S: only now may the shim show a page
'''), '**Read.** Page size 20 (`data.ts:93`, `:1886`, `:1960`). The read contract of 22 November sends kept records, then the marker; the gateway design commits nothing before the marker.',
 'Opening a long session costs its whole size. **Not measured.** It is a tradeoff to bring you with a number: whole history first, or newest page first.'))
F.append(('f-tool-order', '3 · A tool row needs three events, in order', mm('d-tool-order', 'The only path a tool row can take on the screen', '''
stateDiagram-v2
  state "no row" as none
  state "streaming" as streaming
  state "running" as running
  state "completed" as completed
  state "error" as error
  [*] --> none
  none --> streaming: tool input started (carries the name)
  streaming --> running: tool called (carries the input)
  running --> completed: tool success (needs one line of content)
  streaming --> error: tool failed
  running --> error: tool failed
  completed --> [*]
  error --> [*]
'''), '**Seen.** On the real screen a result sent alone drew nothing, and events for a message never started drew nothing. The full sequence drew shell output, a patch with its lines, a to-do list, a sub-agent row and an unknown tool. Code: `data.ts:1102-1112`, `:1138`, `:544-553`. <a href="../../evidence/2026-12-03-opencode-surface-map/screen-experiment/NOTES.md">Experiment notes</a>, with the keys each tool view needs.',
 'One finished tool read from history is three events, and its message must be created first. If a turn ends while a tool row is still running, the screen re-reads the page, and a reply missing from that page is erased.'))
F.append(('f-running', '4 · The screen never shows our session as running', mm('d-running', 'What the shim sends today, and the only two things the screen listens to', '''
flowchart TB
  turn["Router: a turn started"]
  status["Shim today sends 'session.status'"]
  ignored["The screen has no handler for it<br/>the session stays idle"]
  need["Needed: 'session.execution.started'<br/>or the session listed in /session/active"]
  running["The screen shows the session as running"]
  turn --> status --> ignored
  turn -.-> need --> running
  class status,ignored slot5
  class need,running slot3
'''), '**Read.** Running is set at `data.ts:1193-1194` and from the active-sessions read at `:745-760`. The shim sends the status event (`open-code-stream.ts:68-73`) and answers the active list with nothing (`open-code-shim.ts:187-188`).',
 'Two small changes in the shim. Until then there is no busy state on screen for our sessions.'))
F.append(('f-prompt', '5 · A prompt never leaves today, and the screen makes its id', mm('d-prompt', 'What happened when I typed a prompt in the run', '''
sequenceDiagram
  participant T as Screen
  participant S as Shim
  T->>T: make id msg_…, show the row at once
  T->>S: POST …/model (sent before every prompt)
  S-->>T: 400, refused
  Note over T: "Failed to send prompt"
  Note over T,S: POST …/prompt is never sent
'''), '**Seen** in the run\'s trace, and **read**: the composer sends the model switch with no comparison (`tui/src/component/prompt/index.tsx:1286-1296`); the id is made before sending and expected back (`data.ts:1777-1826`).',
 'The shim must accept the model switch even when nothing changed. The Router\'s prompt door must take an id made by the caller; today only internal paths can. The <a href="opencode-surface-map.html#journey-prompt">prompt journey</a> draws the target.'))
F.append(('f-bad-event', '6 · One bad event silently loses the events beside it', mm('d-bad-event', 'What a single throwing event does to its batch', '''
flowchart TB
  batch["One 10 ms batch: events A, B, C"]
  a["A is applied"]
  b["B throws<br/>for example its id does not start with evt_"]
  c["C is never applied"]
  silent["No reconnect, nothing on screen<br/>the stream carries on with the next batch"]
  batch --> a --> b --> c
  b --> silent
  class b,c,silent slot5
'''), '**Seen.** A bad event id never drew; the stream and the app carried on; nothing was shown or logged where we can read it. Events that arrived in the same 10 ms as the bad one were lost, and one lost "text started" made the next text overwrite an earlier block. Code: `client/src/solid/connection.ts:65-74`. <a href="../../evidence/2026-12-03-opencode-surface-map/screen-experiment/NOTES.md">Experiment notes</a>.',
 'The shim must check every event against OpenCode\'s own types before sending it, and a failed check must be visible in our own trace, because the screen will never say.'))
F.append(('f-startup', '7 · The one-second pause at startup is very likely a wait for the terminal', mm('d-startup', 'The gap in the run\'s trace, and what sits in it', '''
sequenceDiagram
  participant A as Our app
  participant T as Screen
  participant X as Terminal
  A->>T: run()
  T->>A: GET /fs/list at 87 ms
  T->>X: are you light or dark?
  Note over T,X: waits up to 1,000 ms for an answer
  T->>A: GET /event at 1,122 ms
  Note over A,T: the app may pass the answer in, and then there is no wait
'''), '**Seen** (the gap, in the trace) and **read** (the cause): `waitForThemeMode(1000)` at `tui/src/app.tsx:316`; the app can supply the mode (`app.tsx:202`, `:232`). **Not timed.**',
 'A fix inside our app, with no change to OpenCode. Timing the wait once settles it.'))
F.append(('f-hiding', '8 · Unwanted commands can be removed without changing OpenCode', mm('d-hiding', 'Four levers, cheapest first', '''
flowchart TB
  a["Our profile's plugin list<br/>removes /btw, /stats, /diff"]
  b["What the shim answers<br/>hides Redo, the terminal commands<br/>and the 'Getting started' card"]
  c["Our own plugin, added by swapping one 35-line module at build<br/>takes over a command id and does nothing<br/>read from source, not run"]
  d["No lever found<br/>shell mode '!', Fork inside the message dialog,<br/>the 'Open docs' address"]
  a --> b --> c --> d
  class a,b slot3
  class c slot2
  class d slot5
'''), '**Read.** Plugin list at `tui/src/plugin/context.tsx:316-324`; the card\'s condition at `feature-plugins/sidebar/footer.tsx:18-23`; the built-in list is one module (`plugin/builtins.ts`). No setting hides a command; a key set to "none" only loses its key.',
 'The 13 commands marked "hide" on the map have a way out, pending one run of the third lever. Three things stay visible.'))
F.append(('f-router-item', '9 · The Router has the typed item, and nothing fills it', mm('d-router-item', 'Where a tool call\'s detail is lost on Router main', '''
flowchart TB
  agents["Claude · Cursor · Antigravity<br/>send name, input, output and diffs"]
  acp["The Router's ACP client<br/>keeps id, kind, status, title"]
  old["Old item in every event<br/>one text field"]
  newitem["Typed item on main<br/>action, state, output, diffs, plan, usage"]
  agents --> acp --> old
  acp -. "not built" .-> newitem
  class agents slot1
  class acp,old slot2
  class newitem slot4
'''), '**Read on main `7259892`.** The types are in `crates/switchboard-session-payloads`; no other crate\'s `Cargo.toml` names it (I checked). Events carry the old item (`session-event-model/src/session_event.rs:149-178`).',
 '"Full tool rows" in Stage 1 waits on the ACP client filling the item. It is the first thing on the path, and it is in the session stream project.'))
F.append(('f-approvals', '10 · Approvals are refused on this Router build and belong to Central', mm('d-approvals', 'Today, and the calls that exist for the target', '''
flowchart TB
  ask["An agent asks permission"]
  today["Router on this build<br/>answers 'unavailable'; questions 'cancelled'"]
  central["Central's approval calls<br/>list for a session · read one · decide"]
  answers["Decide answers:<br/>saved · already decided · too late · person required"]
  ask --> today
  ask -.-> central --> answers
  class today slot5
  class central,answers slot3
'''), '**Read on main.** The refusal is `codex-router-host/src/host_request_policy.rs:48-65` (I opened it). The Central calls are in `approval-request-protocol/src/parent_session_calls.rs` (helper\'s reading).',
 'Matches your rule that live approvals wait on M2. Not established: which part calls Central on behalf of a TUI session.'))
F.append(('f-doors', '11 · For M4 the Router already has most commands; three doors are missing', mm('d-doors', 'What exists on the Router\'s session command port, and what the screen still needs', '''
flowchart TB
  subgraph have["The Router has"]
    direction TB
    p["Prompt: now, steer or queue"]
    q["Queue: add, list, cancel"]
    c["Compact · cancel a session's turn"]
    s["Model, mode, effort and their lists"]
  end
  subgraph miss["Missing"]
    direction TB
    id["A prompt door that takes the screen's id"]
    turn["An interrupt door that names the turn"]
    cat["A typed list of commands and skills"]
  end
  have ~~~ miss
  class p,q,c,s slot3
  class id,turn,cat slot5
'''), '**Read on main.** The port\'s methods (`collaboration-contracts/src/session_command_port.rs:205-238`, opened); delivery kinds (`collaboration-protocol/src/message_content.rs:75`, opened). The gaps are from a helper\'s table of every front door.',
 'M4 is three additions, not a new command system. Changing a queued prompt to steer does not exist and I propose not offering it.'))
F.append(('f-specta', '12 · Specta is already how the Router exports types; the session crates are not on it yet', mm('d-specta', 'Where the export exists and where it does not', '''
flowchart TB
  eleven["11 crates export TypeScript through Specta<br/>approvals, the Central link, shared ids"]
  session["Session crates: item, watch, events, commands<br/>no export feature yet"]
  tui["The TUI's client today<br/>generated from JSON Schema of older shapes"]
  eleven -. "same pattern to add" .-> session
  session --> tui
  class eleven slot3
  class session,tui slot2
'''), '**Read on main, then run.** Pins at `Cargo.toml:243-245` (opened). An experiment added the export to the item and watch crates in a scratch copy: both export, the crates\' own tests pass with and without it, and 34 items written by the Rust code plus 45 existing examples type-check against the result; two deliberately wrong items are rejected. It took six small overrides, all for 64-bit numbers and free-form JSON. <a href="../../evidence/2026-12-03-opencode-surface-map/specta-experiment/NOTES.md">Notes and the patch</a>.',
 'Your decision works for these types at small cost. Two limits: the TypeScript types are looser than the Rust readers (they accept numbers and ids the Rust side refuses), and Specta gives no run-time checks; its two validator exporters call themselves experimental and reject the item. The JSON Schema the same types already produce does carry most value rules. How incoming data is checked is still open.'))

F.append(('f-verbosity', '14 · By default the screen folds every tool into one summary line', mm('d-verbosity', 'The same finished turn at the default setting and at "high"', """
flowchart TB
  turn["One turn: a command, a patch, a read,<br/>two searches, a to-do list, a sub-agent"]
  low["Default, 'low'<br/>+ 1 command, 1 edit, 1 thought, 1 read, 6 tools<br/>running tools not counted · failed tools not marked"]
  high["'high'<br/>every tool row: output, patch lines, to-dos"]
  turn --> low
  turn --> high
  class low slot2
  class high slot3
"""), '**Seen** in both settings. The default is in `tui/src/routes/session/index.tsx:252`. Changing it from the palette writes config through our app, which throws today (read, not run).',
 'What "full tool rows" looks like is a setting in our profile. I propose "high" as our default and making the palette toggle work; it is a small choice and yours to overrule.'))
F.append(('f-ordinal', '15 · The screen draws live text by its block number', mm('d-ordinal', 'A text block with the wrong number draws nothing until something else redraws', """
flowchart TB
  ev["Live text event<br/>carries a block number"]
  ok["Number matches the Nth text block<br/>the text appears"]
  bad["Number too high, or a 'started' was lost<br/>nothing appears, or it overwrites another block"]
  later["The next new row forces a redraw<br/>and the text shows up late"]
  ev --> ok
  ev --> bad --> later
  class ok slot3
  class bad,later slot5
"""), '**Seen**, and it corrects my map: the store ignores the number, but the row layer uses it (`tui/src/routes/session/rows.ts:278-299`, opened).',
 'The shim must number the text and thinking blocks of each message itself, in order, the same way in events and in pages.'))
F.append(('f-writes', '16 · What the screen actually sends when you act', mm('d-writes', 'An approval answered on the real screen', """
sequenceDiagram
  participant T as Screen
  participant S as Shim
  S->>T: permission asked (action, command, the tool it is about)
  Note over T: "Permission required" · Allow once · Always allow · Reject
  T->>S: POST …/permission/id/reply {decision: once}
  S-->>T: 204
  Note over T: the prompt leaves on the 204
"""), '**Seen**: the exact requests are in the experiment\'s traces. A question sends `{answer: {field: value}}` the same way. A prompt sends the model first, then `{id, text, files, agents, delivery: steer}` with an id the screen made. Escape twice sends `interrupt?resume=true`.',
 'These are the shim\'s inputs for M4, now known exactly. "Always allow" appears only when the request carries rules to save. The prompt closes on our reply alone, so the reply must be the Router\'s real outcome and never an early yes.'))
F.append(('f-cost', '17 · The session\'s cost is wiped at every turn boundary', mm('d-cost', 'Two sources for one number; the screen keeps the last one it read', """
sequenceDiagram
  participant S as Shim
  participant T as Screen
  S->>T: usage updated: cost 1.23
  Note over T: sidebar shows $1.23 spent
  S->>T: turn ended
  T->>S: GET the session
  S-->>T: session info with cost 0
  Note over T: $1.23 disappears
"""), '**Seen.** Context used (41% in the run) comes from the last reply\'s tokens over the model\'s limit; cost comes only from the session info, which the screen re-reads at each turn start and end.',
 'The shim\'s session info must carry the Router\'s totals, or the number flickers. One more copy with a refresh rule.'))
ant = md('t-antigravity', 'What is particular to Antigravity', ['Fact', 'Where'], [
 ('Third ACP agent, executable `agy`; same projection as Claude and Cursor', '`collaboration-protocol/src/provider_conversation_contract.rs:12-22` (opened)'),
 ('Steers with a second prompt during the turn; rejects the Router\'s steering call', '`acp-provider-adapters/src/antigravity_behavior.rs` (opened)'),
 ('Modes: default, accept-edits, auto, plan', 'same file'),
 ('Cannot tell skills from commands, so a selected skill is refused', 'same file'),
 ('Missing from the harness list used for remote starts', '`fleet-identity-protocol/src/remote_start.rs:25-35` (helper)'),
])


arch = mm('sys-architecture', 'The parts, top to bottom, and what is built. Green works, amber works in part, red is missing. Circled numbers are the findings below', """
flowchart TB
  subgraph you["Machine where you sit"]
    direction TB
    screen["OpenCode screen · in the TUI process<br/>its own store and views<br/>① ③ ④ ⑥ ⑭ ⑮"]
    shim["Shim · in the TUI process<br/>the only part that knows OpenCode<br/>② ⑤ ⑦ ⑧ ⑯ ⑰"]
    gc["Gateway client · in the TUI process<br/>types generated from Rust ⑫"]
    gw["Gateway · its own process, one per machine<br/>private socket in, QUIC out"]
    screen -->|"HTTP and events, in process"| shim
    shim --> gc
    gc -->|"Unix socket"| gw
  end
  subgraph ses["Machine where the session runs"]
    direction TB
    daemon["Daemon · its own process"]
    door["Router · session door<br/>commands in, watch out ⑪"]
    owner["Router · session owner<br/>one per session, decides every command"]
    hub["Router · event hub<br/>numbers every event"]
    log[("Router · event log, view, search")]
    acp["Router · ACP client<br/>turns agent messages into items ⑨"]
    agents["Claude · Cursor · Antigravity ⑬"]
    daemon -->|"owner-only socket"| door
    door --> owner
    owner --> hub
    hub --> log
    owner --> acp
    acp -->|"ACP"| agents
  end
  central["Central · which machine, who may read, approvals ⑩"]
  gw -->|"QUIC · one stream per watch"| daemon
  door -.-> central
  class screen,agents slot6
  class shim,gc,gw,door,owner,hub,acp,central slot2
  class daemon,log slot5
""")
arch_table = md('sys-parts', 'Each part: its one job, what it owns, and its state today', ['Part', 'Its one job', 'Owns', 'Today'], [
 ('OpenCode screen', 'Draw a session and take keys', 'Nothing of ours: a copy of the session, and its own picker and drafts', 'Works, unchanged, pinned'),
 ('Shim', 'Translate: Router items into OpenCode messages and events; OpenCode calls into Router commands', 'The mapping, and one in-memory copy of the session per launch', 'Text only; refuses every command'),
 ('Gateway client', 'Typed calls over the socket', 'Nothing', 'Generated from older hand-made shapes'),
 ('Gateway', 'One local socket for every TUI on the machine; one connection to each session machine', 'Open calls and streams, in memory', 'Runs, against a sample source'),
 ('Daemon', 'Carry calls to the Router on its machine; join bounded watch calls into one stream', 'Open streams, in memory', 'Not built'),
 ('Router: session owner', 'Decide every command for one session, in order', 'Turns, queued prompts, settings, running state', 'Built; no door takes the screen\'s ids or a named turn'),
 ('Router: hub, log, view, search', 'Number, save and serve what happened', 'The session\'s events: the truth', 'Hub in memory keeps only the latest per item; log designed and prototyped, not in the Router'),
 ('Router: ACP client', 'Turn each agent\'s messages into one item shape', 'The meaning of an item', 'Drops tool name, input, output and diffs'),
 ('Central', 'Say which machine a session is on, admit readers, hold approvals', 'Enrollment and approval requests', 'Approvals not wired to this path on today\'s build'),
])
flow_down = mm('sys-flow-down', 'Data flows one way, down. Purple: the only two places it changes shape. Red: not built', """
flowchart TB
  agent["Agent"]
  acp["ACP client · reshape 1<br/>partial updates become one whole item"]
  hub["Session owner and hub<br/>the event gets its number"]
  log[("Event log · the truth<br/>view and search derived in the same save")]
  carry["Daemon → QUIC → gateway<br/>carry the same bytes, one frame each"]
  proj[("Shim's copy · reshape 2<br/>items become OpenCode messages")]
  store[("Screen's copy")]
  agent -->|"ACP updates"| acp
  acp -->|"item"| hub
  hub -->|"save"| log
  hub -->|"live: item + position"| carry
  log -. "history for a new reader" .-> carry
  carry --> proj
  proj -->|"pages of whole messages"| store
  proj -->|"events that edit rows"| store
  class acp,proj slot4
  class log slot5
  class agent,hub,carry,store slot1
""")
flow_table = md('sys-flow-table', 'Each hop on the way down: what it carries, where it can queue, and today', ['Hop', 'Carries', 'Where it waits when the reader is slow', 'Today'], [
 ('Agent to ACP client', 'ACP updates', 'The agent\'s own pipe', 'Works'),
 ('ACP client to hub', 'Items, whole latest state', 'Nothing: in one process', 'Old one-text item'),
 ('Hub to a reader', 'Events with numbers', 'A bounded channel per session; a reader that falls behind is cut off and must start again (`provider_session_event_hub.rs:48`, `:75`)', 'Works; with the log, a slow reader continues from its position instead'),
 ('Router to daemon to gateway', 'The same records, unchanged', 'QUIC flow control per stream', 'Daemon not built; QUIC proven only against a test peer'),
 ('Gateway to shim', 'The same records', 'The socket', 'Works for text'),
 ('Shim to screen', 'OpenCode pages and events', 'Nothing: in one process; the screen applies events in 10 ms batches', 'Text only today; tools, thinking, approvals and questions drawn in the experiment'),
])
flow_up = mm('sys-flow-up', 'A command goes up and stores nothing on the way. Its effect comes back down the read path', """
sequenceDiagram
  participant T as Screen
  participant S as Shim
  participant R as Router
  participant A as Agent
  T->>T: show the row at once, under its own id
  T->>S: OpenCode call
  S->>R: typed command, carried unchanged
  R->>R: decide: accept, refuse or queue
  R-->>S: outcome: accepted, refused, unknown
  R->>A: send
  A-->>R: updates
  R-->>S: events, down the read path
  S-->>T: the same id comes back
  Note over S,R: gateway and daemon keep no session data
""")
own = mm('sys-ownership', 'One truth, three copies, each with its refresh rule. Red: places where a copy talks back', """
flowchart TB
  truth[("Router's event log<br/>the only truth · one writer")]
  view[("Router's view and search<br/>derived in the same save<br/>can be thrown away and rebuilt")]
  proj[("Shim's copy<br/>refreshed by the watch<br/>rebuilt on 'start again'")]
  store[("Screen's copy<br/>replaced by pages on open and reconnect<br/>edited by events in between")]
  back1["The screen makes message ids"]
  back2["The screen sends a model with every prompt"]
  back3["The shim invents step ends and zero usage"]
  truth --> view --> proj --> store
  store -.-> back1
  store -.-> back2
  proj -.-> back3
  class back1,back2,back3 slot5
  class truth,view,proj,store slot2
""")
own_table = md('sys-own-table', 'Each truth: its one owner, its copies, and where two writers meet today', ['Truth', 'Owner', 'Copies, and how each is refreshed', 'Where two writers meet today'], [
 ('What happened in a session', 'The Router', 'Shim: by the watch. Screen: by pages, then events', 'The shim makes up a step end, "stop" and zero tokens for every reply (`open-code-stream.ts:113-125`)'),
 ('The order of events', 'The Router\'s hub, one counter per session', 'The shim remembers its last position', 'None. The screen never sorts by number'),
 ('A prompt\'s id', 'Today two: the screen makes one, the Router makes another', 'None', 'This is finding 5. One id, made by the caller and admitted by the Router, removes it'),
 ('Whether a session is running', 'The Router\'s session owner', 'The screen\'s running flag', 'None; the copy is simply never refreshed (finding 4)'),
 ('Model, mode, effort', 'The harness reports; the session owner decides', 'The screen\'s picker: the session\'s model unless you changed it', 'The screen sends a model with every prompt. A stale copy would undo another client\'s change unless the shim sends only real changes, with the model it expected'),
 ('A session\'s cost and token totals', 'The Router', 'The screen\'s session info, re-read at each turn start and end', 'Two sources: a usage event and the session read. The shim answers zero today, so the event\'s number is wiped (finding 17)'),
 ('Pending approvals', 'Central', 'The screen\'s prompt list', 'None known. Who refreshes the copy is not established'),
 ('The shape of an item', 'One Rust type', 'Generated TypeScript', 'Today the TUI repo has its own hand-made contract crate: the same shape written twice'),
])
loops = mm('sys-loops', 'Two links, two different recoveries, and one place with no repair', """
flowchart TB
  subgraph l1["Screen and shim · same process"]
    direction TB
    a1["Stream ends"] --> a2["Screen throws its copy away"] --> a3["Asks for pages again"]
  end
  subgraph l2["Shim and Router · across machines"]
    direction TB
    b1["Connection drops, or the reader fell behind"] --> b2["Continue after the last position"]
    b2 --> b3["If the position is gone: start again<br/>today this restarts the whole screen"]
  end
  subgraph l3["No repair today"]
    direction TB
    c1["One event the screen cannot apply"] --> c2["Its batch is lost, silently"] --> c3["Screen and shim now disagree<br/>until the next reconnect"]
  end
  l1 ~~~ l2
  l2 ~~~ l3
  class c1,c2,c3 slot5
  class a1,a2,a3,b1,b2,b3 slot1
""")
fail_table = md('sys-fail-table', 'What can fail, who notices, and what repairs it', ['What fails', 'Who notices', 'Repair today', 'Gap'], [
 ('The connection between machines drops', 'Gateway and shim', 'Open a new watch; the whole screen restarts (`render-attachment.ts:106-136`)', 'Continue from a position without restarting the screen'),
 ('The Router restarts', 'Shim, by a changed history number', 'Start again from a fresh view', 'With the log on disk, history survives; today it does not'),
 ('A reader falls behind', 'The hub', 'The reader is cut off and starts again', 'With the log, it reads on from its position'),
 ('An event the screen cannot apply', 'Nobody: seen on the real screen', 'None; events in the same 10 ms are lost with it', 'The shim checks every event first; on doubt it ends the stream so the screen refetches'),
 ('A page that lacks the reply in progress', 'Nobody: the reply vanishes (seen)', 'None', 'Pages and events come from one copy in the shim, so a page always holds what events have shown'),
 ('The reply to a command is lost', 'Shim', 'None: commands are refused today', 'Outcome "unknown", looked up by the id the screen made; never sent twice'),
 ('A long session is opened', 'You', 'Waits for the whole history', 'Serve the newest page first (finding 2); not measured'),
 ('Two screens change the model', 'Nobody', 'Not possible today', 'The owner decides; a change carries the model it expected'),
])
pinned = md('t-summary', 'Each finding, the part it sits on, and the kind of problem it is', ['#', 'Finding', 'Sits on', 'Kind', 'Seen or read'], [
 ('1', 'Pages rebuild a session; events only edit it', 'Screen, shim', 'How copies are refreshed', 'Seen'),
 ('2', 'The screen wants 20 messages; the contract sends all first', 'Shim, Router door', 'Flow: cost of opening', 'Read; not measured'),
 ('3', 'A tool row needs three events in order', 'Screen', 'Contract of reshape 2', 'Seen'),
 ('4', 'Never shows "running"', 'Screen, shim', 'A copy never refreshed', 'Read'),
 ('5', 'A prompt never leaves; the screen makes the id', 'Shim, Router door', 'Two owners of one id', 'Seen'),
 ('6', 'One bad event loses its neighbours, silently', 'Screen', 'A loop with no repair', 'Seen'),
 ('7', 'The startup second is a wait for the terminal', 'TUI process', 'Latency', 'Gap seen; cause read'),
 ('8', 'Commands can be removed without changing OpenCode', 'Shim, our app', 'Boundary with OpenCode', 'Read; one lever not run'),
 ('9', 'The typed item exists; nothing fills it', 'Router: ACP client', 'Reshape 1 is missing', 'Read on main'),
 ('10', 'Approvals refused on this build; they belong to Central', 'Central, Router', 'A flow with no path yet', 'Read on main'),
 ('11', 'Most M4 commands exist; three doors are missing', 'Router: session door', 'Commands up', 'Read on main'),
 ('12', 'Specta is in 11 crates, none of them session crates; the item exports cleanly', 'Gateway client', 'One shape, written twice', 'Read on main; export run in scratch'),
 ('13', 'Antigravity shares the ACP path, with four differences', 'Router: ACP client', 'Reshape 1, per agent', 'Read on main'),
 ('14', 'By default every tool is folded into one summary line', 'Screen, our profile', 'Boundary with OpenCode', 'Seen'),
 ('15', 'Live text is drawn by its block number', 'Screen, shim', 'Contract of reshape 2', 'Seen'),
 ('16', 'The exact requests for an approval, a question, a prompt and an interrupt', 'Shim', 'Commands up', 'Seen'),
 ('17', 'Cost is wiped at every turn boundary', 'Shim, screen', 'A copy with two sources', 'Seen'),
])
questions = md('sys-questions', 'Six questions the system view raises. Each will come to you alone, drawn, with its cost', ['Question', 'What it trades'], [
 ('Does a session open with its newest page, or its whole history?', 'Speed of opening against one simple contract. Needs a number first'),
 ('Who makes a prompt\'s id?', 'A Router door that admits the caller\'s id against a mapping kept in the shim that cannot survive a lost reply'),
 ('Which part asks Central about approvals for a screen?', 'The Router as the single path against the gateway talking to Central itself'),
 ('What repairs a screen that disagrees with the shim?', 'Checking every event before sending against forcing a refetch on doubt; probably both'),
 ('Where is live text joined when a reader is slow?', 'At the Router, the daemon or the shim; it decides what a slow link costs'),
 ('One session per TUI process, or many?', 'Today one. Tabs, child sessions and a picker need many, and one copy per session'),
])
SYSTEM = ('<h2 id="system">The system</h2>\n<h3 id="h-sys-arch">The parts and what is built</h3>\n' + arch + arch_table
  + '<h3 id="h-sys-down">Data goes down</h3>\n' + flow_down + flow_table
  + '<h3 id="h-sys-up">Commands go up</h3>\n' + flow_up
  + '<p>The Router is the only writer. A command is a request; the screen learns its effect the same way every other reader does. The row the screen shows early is a guess that the echo confirms.</p>\n'
  + '<h3 id="h-sys-own">Who owns each truth</h3>\n' + own + own_table
  + '<h3 id="h-sys-loops">Where it breaks, and what repairs it</h3>\n' + loops + fail_table
  + '<h2 id="pinned">The findings on the system</h2>\n' + pinned
  + '<h2 id="questions">What the system view asks next</h2>\n' + questions)
summary = SYSTEM

body = '<h2 id="one-by-one">The findings one by one</h2>\n'
parts = [('The screen', F[0:4]), ('Sending and failing', F[4:7]), ('Making it ours', F[7:8]), ('The Router', F[8:12]), ('Added by the screen experiment', F[12:16])]
for name, fs in parts:
    body += f'<p><strong>{name}</strong></p>\n'
    for anchor, title, diagram, know, means in fs:
        body += f'<h3 id="{anchor}">{html.escape(title)}</h3>\n{diagram}{facts("k-" + anchor, know, means)}'
    if name == 'Making it ours':
        body += '''<h3 id="f-branding">Where the screen still says OpenCode</h3>\n''' + md('t-branding', 'Each OpenCode label a person sees, and how it goes', ['What you see', 'How it goes'], [
            ('"Getting started · Connect provider" card', 'The shim reports one connected gateway; the card\'s own condition then hides it'),
            ('The window title "OpenCode"', 'A setting in our profile: terminal title off'),
            ('"Continue opencode -s …" on exit, and the logo', 'Swap two small modules at build (42 and 9 lines)'),
            ('"Open docs"', 'A fixed address in the source; no lever found'),
            ('Update prompts', 'None appear: our app passes no updater'),
        ]) + '<p>Read by a helper from the TUI source; I opened the card\'s condition. The session picker has its own limit: it asks by project and search text, and today\'s shim answers every folder with the one sample folder, so a picker across sessions needs that reworked.</p>\n'
    if name == 'The Router':
        body += '<h3 id="f-antigravity">13 · Antigravity shares the ACP path, with four differences</h3>\n' + ant

page = f'''<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>The system, and the findings on it · 3 December</title>
<link rel="stylesheet" href="https://demistify.getagentstudio.dev/v1/theme.css">
<script type="module" src="https://demistify.getagentstudio.dev/v1/runtime.js"></script>
</head>
<body>
<ex-nav for="content"></ex-nav>
<ex-document id="content">
<p><a href="index.html">Daemon, Gateway, and TUI</a> · <a href="2026-12-03-one-pager.html">One page: learned, proposed, my work</a> · <a href="opencode-surface-map.html">The surface map</a></p>
<h1>The system, and the findings on it</h1>
<p>M3/M4 Lead. The system first, then seventeen findings pinned to it. Nothing is decided on this page.</p>

<ex-callout title="The short version" tone="tldr">
<p>One truth lives in the Router and flows one way down through three copies. The findings are mostly about those copies: how each is refreshed, where one talks back, and the one place a copy can go wrong with nothing to repair it.</p>
</ex-callout>

<ex-callout title="How far to trust this" tone="risk">
<p>Findings 1, 3, 5, 6, 7 and 14 to 17 were seen on the real screen, most of them driven by a scripted shim with made-up content. Finding 12 was run in a scratch copy of the Router. Findings 2, 4, 8 to 11 and 13 are read from code. Nothing has been timed, and the daemon, QUIC and a real agent are in none of it.</p>
</ex-callout>

{summary}
{body}
<h2 id="sources">Sources</h2>
<ul>
<li><a href="../../evidence/2026-12-03-opencode-surface-map/README.md">The evidence folder</a>: the run's trace and screen captures, the route and command inventories, the Router report for main, and the investigation notes on hiding, branding and startup.</li>
<li><a href="../../evidence/2026-12-03-opencode-screen-events/NOTES.md">The survey of every screen event</a>, and <a href="../../evidence/2026-12-03-opencode-surface-map/screen-experiment/NOTES.md">the experiment that drove the real screen</a> with its scenarios and captures.</li>
<li>The work log of the Central &amp; Mac project, tag <code>stream:m3-m4-tui</code>, changes 545 to 576.</li>
</ul>
</ex-document>
</body>
</html>
'''
open(OUT, 'w', encoding='utf-8').write(page)
print('wrote', OUT, len(page))
