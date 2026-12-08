import json, sys, collections, html, os
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from route_verdicts import V
from event_verdicts import E
from screen_commands import C
SP = os.path.dirname(HERE)
TUI = '/Users/shravansunder/code/projects/agentswitchboard-tui'
OUT = os.path.expanduser('~/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-daemon-gateway-tui/opencode-surface-map.html')

routes = json.load(open(f'{SP}/map/routes-callsites.json'))['routes']
cmds = json.load(open(f'{SP}/map/tui-commands.json'))
actions = cmds['actions']
ROUTER = open(f'{HERE}/router_section.html').read() if os.path.exists(f'{HERE}/router_section.html') else ''

STAGE = {'S1': 'M3 Stage 1', 'S2': 'M3 Stage 2', 'M4': 'M4', 'later': 'After M4', 'never': '—'}
RV = {'read': 'From the Router', 'send': 'To the Router', 'local': 'Shim alone', 'no': 'Not offered', 'ask': 'Yours to choose'}
EV = {'emit': 'Send', 'no': 'Never send', 'ask': 'Yours to choose'}
CV = {'keep': 'Keep', 'router': 'Needs the Router', 'hide': 'Hide', 'ask': 'Yours to choose'}

def cell(s):
    return str(s).replace('|', '\\|').replace('<', '&lt;').replace('>', '&gt;').replace('\n', ' ')
def md(id, label, rows, header):
    out = ['| ' + ' | '.join(header) + ' |', '|' + '---|' * len(header)]
    out += ['| ' + ' | '.join(cell(c) for c in r) + ' |' for r in rows]
    body = '\n'.join(out)
    assert '</script' not in body
    return f'<ex-markdown id="{id}" label="{html.escape(label, quote=True)}"><script type="text/markdown">\n{body}\n</script></ex-markdown>\n'
def mm(id, label, src, canvas=False):
    w = ' data-width="canvas"' if canvas else ''
    assert '</script' not in src
    return f'<ex-mermaid id="{id}"{w} label="{html.escape(label, quote=True)}"><script type="text/plain">\n{src.strip()}\n</script></ex-mermaid>\n'
def details(summary, inner, open_=False):
    return f'<details{" open" if open_ else ""}><summary>{html.escape(summary)}</summary>\n{inner}</details>\n'

# ---------- counts
rc = collections.Counter(v[0] for v in V.values())
rcs = collections.Counter((v[0], v[1]) for v in V.values())
ec = collections.Counter(e[4] for e in E)
called = collections.Counter(r['calledByTui'] for r in routes)
full = [a for a in actions if not a['whatItDoes'].startswith('[mini]')]
mini = [a for a in actions if a['whatItDoes'].startswith('[mini]')]
local = [a for a in full if a['localOnly']]
server = [a for a in full if not a['localOnly']]
auto = [r for r in routes if r['trigger'] in ('startup', 'session-open', 'event-driven', 'background-poll')]

# ---------- routes table, grouped
GROUPS = [
 ('The session and its transcript', ['event.subscribe','session.messages','session.message','session.get','session.list','session.active','session.inbox.list','session.permission.list','session.permission.get','permission.request.list','session.form.list','session.form.get','form.list','session.view','session.environment']),
 ('Driving a session', ['session.prompt','session.interrupt','session.permission.reply','session.form.reply','session.form.cancel','session.switchModel','session.switchAgent','session.command','session.skill','session.create','session.inbox.update','session.inbox.cancel','session.update','session.compact']),
 ('What the composer needs', ['agent.list','agent.get','model.list','model.default','provider.list','provider.get','command.list','skill.list','reference.list']),
 ('Where the session runs', ['location.get','location.reload','project.list','project.update','fs.list','fs.find','fs.read','fs.write','fs.watch','fs.unwatch','vcs.get','vcs.base','vcs.status','vcs.branch.list','vcs.diff','vcs.init']),
 ('The app itself', ['server.info','config.get','plugin.list','rpc.call','migration.v1.status','usage.limits','integration.list','permission.saved.list','mcp.list','mcp.resource.catalog','shell.list']),
]
placed = {k for _, ks in GROUPS for k in ks}
rest = collections.defaultdict(list)
REST_NAMES = {'session':'Session features we do not carry','integration':'Provider sign-in','credential':'Provider sign-in','permission':'Saved approval rules','mcp':'MCP server management','websearch':'Web search setting','shell':'OpenCode shells','pty':'Terminals','persistentPty':'Terminals','artifacts':'OpenCode artifacts','automation':'OpenCode automations','generate':'OpenCode model calls','voice':'Voice','blob':'Stored bytes','media':'Stored bytes','job':'OpenCode jobs','debug':'OpenCode server debugging','worktree':'Worktrees','server':'Pairing','config':'OpenCode configuration','plugin':'Plugin packages'}
for k in V:
    if k not in placed:
        rest[REST_NAMES.get(k.split('.')[0], 'Other')].append(k)
bysdk = {r['sdk']: r for r in routes}
TRIG = {'startup':'At startup','session-open':'When a session opens','event-driven':'On an event','background-poll':'Polled','user-action':'On a user action','never':'Never','reconnect-or-invalidate':'On reconnect'}
def route_rows(keys):
    rows = []
    for k in keys:
        r = bysdk[k]; v = V[k]
        when = TRIG[r['trigger']]
        if r['calledByTui'] == 'plugin-or-optional-only': when = 'Optional path only'
        rows.append((f"`{r['method']} {r['route'].replace('/api','')}`", when, RV[v[0]], STAGE[v[1]], v[2], v[3] if v[3] != 'none' else '—'))
    return rows
RH = ['Route', 'The screen calls it', 'Verdict', 'When', 'What we do', 'Needs from the Router']
routes_html = ''
for i, (name, keys) in enumerate(GROUPS):
    routes_html += details(f'{name} · {len(keys)} routes', md(f'routes-{i}', name, route_rows(keys), RH), open_=(i < 2))
for j, (name, keys) in enumerate(sorted(rest.items(), key=lambda kv: -len(kv[1]))):
    routes_html += details(f'{name} · {len(keys)} routes · not offered', md(f'routes-rest-{j}', name, route_rows(keys), RH))

# ---------- events table
ev_groups = collections.OrderedDict()
for g, name, saved, does, verdict, stage, src in E:
    ev_groups.setdefault(g, []).append((f'`{name}`', 'Saved' if saved == 'saved' else 'Live only', does, EV[verdict], STAGE[stage], src))
EH = ['Event', 'In OpenCode it is', 'What the screen does with it', 'Verdict', 'When', 'What the shim builds it from']
events_html = ''
for i, (g, rows) in enumerate(ev_groups.items()):
    events_html += details(f'{g} · {len(rows)} events', md(f'events-{i}', g, rows, EH), open_=(g in ('Reply', 'Reply text', 'Tool', 'Turn')))

# ---------- commands seen on screen
cmd_rows = [(t, how, under, CV[v], STAGE[st], note) for t, how, under, v, st, note in C]
cmd_html = md('screen-commands', 'Every command on the running screen', cmd_rows, ['Command', 'How you reach it', 'What it does underneath', 'Verdict', 'When', 'What we do'])
cc = collections.Counter(c[3] for c in C)

# ---------- all actions, derived
acc2sdk = {r['clientAccessor']: r['sdk'] for r in routes}
acc2sdk.update({'file.read': 'fs.read', 'media.read': 'media.get'})
def call_verdict(name):
    sdk = acc2sdk.get(name) or (name if name in V else None)
    if sdk is None:
        base = name.split(' ')[0]
        sdk = acc2sdk.get(base) or (base if base in V else None)
    return (name, V[sdk][0], V[sdk][1]) if sdk else (name, '?', '?')
ORDER = {'S1': 0, 'S2': 1, 'M4': 2, 'later': 3, 'never': 4}
def action_verdict(a):
    if a['localOnly'] or not a.get('sdkCalls'):
        return 'Keep · screen only'
    cv = [call_verdict(c) for c in a['sdkCalls']]
    kinds = {c[1] for c in cv}
    if kinds <= {'no'}: return 'Hide · every call is not offered'
    if '?' in kinds: return 'Unmatched call · check'
    served = [c for c in cv if c[1] in ('read', 'send', 'local')]
    stage = max((c[2] for c in served), key=lambda s: ORDER[s]) if served else 'never'
    parts = []
    if 'ask' in kinds: parts.append('needs your choice on ' + ', '.join(sorted(c[0] for c in cv if c[1] == 'ask')))
    if 'no' in kinds: parts.append('without ' + ', '.join(sorted(c[0] for c in cv if c[1] == 'no')))
    head = f'Works from {STAGE[stage]}' if served else 'Yours to choose'
    return head + (' · ' + '; '.join(parts) if parts else '')
SURF = {'palette':'Palette commands','slash':'Slash-only commands','keybind':'Key bindings','dialog':'Actions inside dialogs','composer':'Composer','prompt-reply':'Approval and question prompts','sidebar':'Sidebar','other':'Other (mouse, startup flags, panes)'}
by_surface = collections.defaultdict(list)
for a in full: by_surface[a['surface']].append(a)
unmatched = set()
all_html = ''
av_count = collections.Counter()
for s, name in SURF.items():
    rows = []
    for a in by_surface.get(s, []):
        av = action_verdict(a); av_count[av.split(' · ')[0]] += 1
        if av.startswith('Unmatched'): unmatched.update(c for c in a['sdkCalls'] if call_verdict(c)[1] == '?')
        rows.append((f"`{a['id']}`", a.get('title') or '', a.get('defaultKeybind') or (a.get('slash') or ''), ', '.join(a.get('sdkCalls') or []) or '—', av))
    all_html += details(f'{name} · {len(rows)}', md(f'actions-{s}', name, rows, ['Id in the source', 'Title', 'Key or slash', 'Calls', 'Derived verdict']))

# ---------- owner list
ask_routes = [(f"`{bysdk[k]['method']} {bysdk[k]['route'].replace('/api','')}`", STAGE[v[1]], v[2]) for k, v in V.items() if v[0] == 'ask']
ask_events = [(f'`{e[1]}`', STAGE[e[5]], e[6]) for e in E if e[4] == 'ask']

page = f'''<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Every OpenCode command, route and event, and what we do with it</title>
<link rel="stylesheet" href="https://demistify.getagentstudio.dev/v1/theme.css">
<script type="module" src="https://demistify.getagentstudio.dev/v1/runtime.js"></script>
</head>
<body>
<ex-nav for="content"></ex-nav>
<ex-document id="content">
<p><a href="index.html">Daemon, Gateway, and TUI</a> · <a href="specification.html">Specification</a> · <a href="program-design.html">Program design</a> · <a href="../2026-11-session-stream/index.html">Session stream</a></p>
<h1>Every OpenCode command, route and event, and what we do with it</h1>
<p>Written on 3 December 2026 by the M3/M4 Lead, for you to cross-check row by row. It is a map and a set of proposed verdicts, not a specification: nothing here is decided until you say so, and no rule on another page changes because of it.</p>

<ex-callout title="What this is" tone="tldr">
<p>The OpenCode screen can do {len(full)} things, call {len(routes)} routes and react to {len(E)} kinds of event. Every one has a row below with a proposed verdict, whether we want it or not. {rc['read'] + rc['send'] + rc['local']} routes get an answer from us; {rc['no']} are not offered; {rc['ask']} are yours to choose.</p>
</ex-callout>

<ex-callout title="What it was read from" tone="note">
<p>OpenCode at <code>521ceac</code> (the pinned submodule). The TUI app as run on 3 December from the working tree, whose shim matches draft <code>2c09749</code>. Router <code>main</code> at <code>7259892</code>. Three read-only helpers built the inventories; I opened a sample of their anchors and ran the TUI myself. The inventories, the run's trace and the verdict files are in <a href="../../evidence/2026-12-03-opencode-surface-map/README.md">the evidence folder</a>. What was not checked is listed <a href="#not-checked">at the end</a>.</p>
</ex-callout>

<h2 id="picture">The whole surface in one picture</h2>
{mm('surface-picture', 'Everything the screen can do passes through the shim, and each thing gets one of five verdicts', f"""
flowchart TB
  person["A person at the screen<br/>{len(full)} actions<br/>{len(local)} stay on the screen · {len(server)} call the server"]
  routes["{len(routes)} routes OpenCode defines<br/>the screen calls {called['yes']} of them"]
  events["{len(E)} event kinds the screen reacts to"]
  shim["Our shim<br/>the only part that knows OpenCode"]
  person --> routes
  routes --> shim
  shim --> events
  shim --> answer["We answer {rc['read'] + rc['send'] + rc['local']} routes<br/>{rc['read']} from the Router<br/>{rc['send']} to the Router<br/>{rc['local']} shim alone"]
  shim --> no["Not offered<br/>{rc['no']} routes"]
  shim --> ask["Yours to choose<br/>{rc['ask']} routes"]
  class person slot6
  class routes,events slot1
  class shim slot4
  class answer slot2
  class no slot5
  class ask slot7
""")}
{mm('verdict-chart', 'Routes by verdict', f"""
xychart-beta
  title "173 routes by proposed verdict"
  x-axis ["From Router", "To Router", "Shim alone", "Not offered", "Yours"]
  y-axis "Routes" 0 --> 130
  bar [{rc['read']}, {rc['send']}, {rc['local']}, {rc['no']}, {rc['ask']}]
""")}

<h2 id="verdicts">The five verdicts</h2>
{md('verdict-legend', 'What each verdict means', [
 ('From the Router', 'The shim answers with data the Router holds.', 'A Rust type exported with Specta, carried unchanged through daemon and gateway.'),
 ('To the Router', 'The shim turns the call into a Router command and reports the Router\'s real outcome.', 'A Rust request and outcome type; an outcome is never invented when a reply is lost.'),
 ('Shim alone', 'The shim answers truthfully by itself: our profile, the session\'s folder, an empty list that really is empty.', 'Nothing from the Router beyond what attach already gave.'),
 ('Not offered', 'An OpenCode feature we do not carry. The shim refuses it with OpenCode\'s own "not found", and its command is hidden where we can.', 'Nothing.'),
 ('Yours to choose', 'A product choice. I give a proposal in the row; it is not built until you pick.', 'Depends on the choice.'),
], ['Verdict', 'What it means', 'What it costs'])}

<h2 id="stages">When each part turns on</h2>
{mm('stages-picture', 'Four steps, each adding to what the screen can do', """
flowchart TB
  s1["M3 Stage 1 · recorded turns<br/>open a session, read the transcript with full tool rows,<br/>thinking, plans, usage, turn boundaries"]
  s2["M3 Stage 2 · live watch<br/>text and thinking arrive as they are written, 'running' shows,<br/>pending approvals and questions appear"]
  m4["M4 · driving a session<br/>prompt, interrupt, answer approvals and questions,<br/>model and effort, commands and skills, start a session"]
  later["After M4<br/>Codex and Claude's SDK behind the same item,<br/>child sessions, session picker, diff viewer"]
  s1 --> s2 --> m4 --> later
  class s1 slot3
  class s2 slot2
  class m4 slot4
  class later slot5
""")}
{md('stage-counts', 'How many routes and events turn on at each step', [
 ('M3 Stage 1', rcs[('read','S1')] + rcs[('local','S1')], sum(1 for e in E if e[4]=='emit' and e[5]=='S1')),
 ('M3 Stage 2', rcs[('read','S2')], sum(1 for e in E if e[4]=='emit' and e[5]=='S2')),
 ('M4', rcs[('read','M4')] + rcs[('send','M4')] + rcs[('local','M4')], sum(1 for e in E if e[4]=='emit' and e[5]=='M4')),
 ('After M4', rcs[('local','later')] + rcs[('read','later')], sum(1 for e in E if e[4]=='emit' and e[5]=='later')),
], ['Step', 'Routes we answer for the first time', 'Events we send for the first time'])}

<h2 id="journeys">The six journeys, from the screen inward</h2>
<p>Each picture starts at what the screen does and ends at what the Router must supply.</p>

<h3 id="journey-open">Opening a session (seen in the run)</h3>
{mm('journey-open-seq', 'What the screen asked for when it opened one session on 3 December', """
sequenceDiagram
  participant T as OpenCode screen
  participant S as Shim
  participant G as Gateway
  S->>G: inspect the session, then watch it
  G-->>S: history up to the cut
  T->>S: GET /fs/list (find the folder)
  Note over T,S: about 1 second passes here, cause not found
  T->>S: GET /event
  S-->>T: server.connected
  T->>S: GET /session/active, /location, /vcs, /project, /info
  T->>S: GET the session, its messages, inbox, permissions, forms
  S-->>T: the transcript as whole messages
  T->>S: GET agents, models, providers, commands, skills, and 7 more lists
  Note over T,S: 38 calls across 26 routes before the screen is quiet
""")}
<p>The screen builds a session from the message page, not from events. So the page the shim serves must already hold every tool and thinking part.</p>

<h3 id="journey-turn">One assistant turn with a tool</h3>
{mm('journey-turn-seq', 'Watch records on the left become OpenCode events on the right, in this order', """
sequenceDiagram
  participant R as Router watch
  participant S as Shim
  participant T as OpenCode screen
  R->>S: turn started
  S->>T: session.execution.started
  R->>S: item: assistant message, group G
  S->>T: session.step.started (creates message G)
  S->>T: session.text.started, then text.delta or text.ended
  R->>S: item: tool call, group G, running
  S->>T: session.tool.input.started (name picks the view)
  S->>T: session.tool.called (input fields)
  R->>S: same item, completed with output
  S->>T: session.tool.success (content, files, exit code)
  R->>S: usage reading, then turn ended
  S->>T: session.step.ended (tokens)
  S->>T: session.execution.succeeded
""")}
{md('turn-rules', 'Rules the screen enforces, each checked in its reducer', [
 ('A reply event for a message the screen does not have is dropped.', '`data.ts:544-553`', 'step.started for the group must go first, always.'),
 ('A tool row exists only after input.started; success is ignored unless the row is running.', '`data.ts:1102-1112`, `:1138`', 'A finished tool read from history still needs three events: input.started, called, success.'),
 ('text.ended replaces the last text part. The store ignores the block number, but the row layer draws live text by it.', '`data.ts:1092-1100`; `tui/src/routes/session/rows.ts:278-299`; seen in the experiment', 'The shim numbers each message\'s text and thinking blocks in order. A wrong number draws nothing until the next redraw.'),
 ('A completed tool must carry at least one content line.', '`session-message.ts:152`', '"No output reported" when the agent gave none.'),
 ('"Running" is set only by execution.started or the active-sessions read.', '`data.ts:745-760`, `:1193`', 'Today the shim sends session.status, which does nothing.'),
 ('The interrupted label needs the error text to be exactly "Step interrupted".', '`tui/routes/session/index.tsx:2036`', 'The shim uses that exact text for a cancelled turn.'),
], ['What the screen does', 'Where', 'What it means for the shim'])}

<h3 id="journey-reconnect">The connection drops and comes back</h3>
{mm('journey-reconnect-seq', 'The screen replays nothing: it throws its cache away and asks for pages again', """
sequenceDiagram
  participant T as OpenCode screen
  participant S as Shim
  participant G as Gateway
  Note over T: stream to the shim ends
  T->>T: mark every cached read stale
  T->>S: GET /event again
  S-->>T: server.connected
  T->>S: GET the session, messages, inbox, permissions, forms
  S-->>T: whole messages from the items the shim holds
  Note over S,G: separately, the shim's own watch may have dropped
  S->>G: watch, resume after my last position
  G-->>S: continue, or "start again"
  S-->>T: on "start again": a toast, then a fresh page set
""")}
<p>Two different drops exist. The screen-to-shim stream is in one process and rarely breaks. The shim-to-gateway watch is the one that crosses machines; the screen never sees its position numbers.</p>

<h3 id="journey-prompt">Sending a prompt (M4)</h3>
{mm('journey-prompt-seq', 'The screen makes the message id first and waits for the same id to come back', """
sequenceDiagram
  participant T as OpenCode screen
  participant S as Shim
  participant R as Router
  T->>T: make id msg_…, show the row as pending
  T->>S: POST /session/id/model (before every prompt)
  S->>R: set model and effort
  R-->>S: applied, partial, stale or refused
  T->>S: POST /session/id/prompt with that id
  S->>R: prompt, carrying the screen's id
  R-->>S: accepted, running, refused or unknown
  R->>S: item: user message for that input
  S->>T: session.inbox.enqueued with the same id
  S->>T: session.inbox.delivered
  S->>T: session.execution.started
""")}
<p>Seen in the run: with the model switch refused, the prompt is never sent. The composer sends the model switch before every prompt with no comparison (<code>tui/src/component/prompt/index.tsx:1286-1296</code>), so the shim must accept it even when nothing changed. The agent switch is sent only when the pick differs from the session's. The screen's own comment says admission must be safe to repeat with the same id (<code>data.ts:1777-1781</code>).</p>

<h3 id="journey-approval">An approval (shown in Stage 2, answered in M4)</h3>
{mm('journey-approval-seq', 'The prompt appears from an event or from the list read at attach, and leaves when anyone settles it', """
sequenceDiagram
  participant R as Router
  participant S as Shim
  participant T as OpenCode screen
  R->>S: pending approval this viewer may answer
  S->>T: permission.asked (action, resources, the tool it is about)
  T->>S: POST …/permission/id/reply (once, always or reject)
  S->>R: decide, with the choice the Router offered
  R-->>S: settled, or already settled by someone else
  R->>S: approval settled
  S->>T: permission.replied (the prompt leaves)
""")}

<h3 id="journey-interrupt">Interrupting (M4)</h3>
{mm('journey-interrupt-seq', 'Escape twice sends only a session id; the shim adds the turn it is showing', """
sequenceDiagram
  participant T as OpenCode screen
  participant S as Shim
  participant R as Router
  T->>S: POST /session/id/interrupt
  S->>R: interrupt turn N (the turn the shim last showed as running)
  R-->>S: confirmed, stale turn, refused or unknown
  R->>S: turn N ended, cancelled
  S->>T: session.step.failed with "Step interrupted"
  S->>T: session.execution.interrupted
""")}

<h2 id="routes">All {len(routes)} routes</h2>
<p>"The screen calls it" comes from reading every caller in the TUI source. {called['yes']} routes are called by the screen, {called['no']} are never called, and {called['plugin-or-optional-only']} only on optional paths. {len(auto)} are called without anyone pressing a key, so they must answer or the screen shows an error.</p>
{routes_html}

<h2 id="events">All {len(E)} event kinds</h2>
<p>The screen's reducer has 73 cases (<code>data.ts:743-1476</code>), handles two credential events outside them, and the app handles four <code>tui.*</code> events. The shim sends 8 kinds today. This proposes {ec['emit']}.</p>
{events_html}

<h2 id="commands">Every command on the running screen</h2>
<p>These {len(C)} rows are what a person meets: the 42 palette entries and 41 slash names captured from the run, plus what the composer does. {cc['keep']} work as they are, {cc['router']} work once the Router side exists, {cc['hide']} should be hidden, and {cc['ask']} are yours.</p>
{cmd_html}
<h3 id="hiding">How a command can be removed without changing OpenCode</h3>
{mm('hiding-levers', 'Four levers, cheapest first; one of them has not been run', """
flowchart TB
  a["Our profile's plugin list<br/>'-opencode.btw', '-opencode.stats', '-opencode.diffs'<br/>removes /btw, /stats, /diff"]
  b["What the shim answers<br/>no revert on the session: Redo is hidden<br/>persistentPty false: terminal commands are hidden<br/>one connected integration: 'Getting started' is hidden"]
  c["Our own plugin, added by swapping one 35-line module at build<br/>registers the same command id at higher priority, doing nothing<br/>read from the keymap source, not run yet"]
  d["No lever found<br/>shell mode '!', the Fork entry inside the message dialog,<br/>the 'Open docs' address"]
  a --> b --> c --> d
  class a,b slot3
  class c slot2
  class d slot5
""")}
<p>There is no setting that hides a command, and setting a key to "none" only removes the key. The plugin list is read at <code>tui/src/plugin/context.tsx:316-324</code>, the card's condition at <code>feature-plugins/sidebar/footer.tsx:18-23</code>; I opened both. The full table, one row per command, is in <a href="../../evidence/2026-12-03-opencode-surface-map/hiding-commands-branding-startup-NOTES.md">the investigation notes</a>. The exit line and the logo can change only by swapping two small modules (42 and 9 lines).</p>

<h2 id="actions">All {len(full)} actions in the source</h2>
<p>The verdict here is derived, not written by hand: an action that never leaves the screen is kept; one that calls the server takes the verdicts of the routes it calls. {len(local)} of {len(full)} never leave the screen. A further {len(mini)} actions belong to <code>opencode mini</code>, a second front end we do not ship, and are left out.</p>
{all_html}

{ROUTER}

<h2 id="yours">Rows that are yours to choose</h2>
{md('ask-routes', 'Routes with a product choice', ask_routes, ['Route', 'When it would matter', 'The choice and my proposal'])}
{md('ask-events', 'Events with a product choice', ask_events, ['Event', 'When it would matter', 'The choice'])}

<h2 id="not-checked">Not checked</h2>
<ul>
<li>Tools, thinking, an approval, a question, an interrupt, a reconnect and a sent prompt were driven on the real screen by a scripted shim with made-up content (<a href="../../evidence/2026-12-03-opencode-surface-map/screen-experiment/NOTES.md">experiment notes</a>). Not exercised: queued delivery, images, and the question-tool, skill, execute and web-search views. No real agent, gateway or Router was in that run.</li>
<li>The keys each tool view needs are now observed and listed in the experiment notes. Read, grep, glob, fetch and sub-agent rows never draw their output; a shell row shows an exit code only if it is in the output text.</li>
<li>When the reducer throws, the rest of that 10 ms batch of events is lost, the stream does not reconnect, and nothing is shown. Read from source; the screen experiment tests it.</li>
<li>The one-second pause at startup is very likely the screen waiting up to 1,000 ms for the terminal to report light or dark (<code>tui/src/app.tsx:316</code>). The app can hand the answer in and skip the wait (<code>app.tsx:202</code>, <code>:232</code>). Not timed.</li>
<li>Hiding a core command by registering the same id from our own plugin is read from source and has not been run.</li>
<li>"Never called" covers OpenCode's own code. A third-party plugin gets the whole client and could call any route; we bundle none.</li>
<li>Call sites inside <code>opencode mini</code> were listed from search results, not opened.</li>
</ul>
</ex-document>
</body>
</html>
'''
open(OUT, 'w', encoding='utf-8').write(page)
print('wrote', OUT, len(page), 'bytes')
print('routes', dict(rc), '| events', dict(ec), '| cmds', dict(cc))
print('actions full', len(full), 'local', len(local), 'server', len(server), 'mini', len(mini))
print('derived', dict(av_count)); print('unmatched calls', sorted(unmatched))
