// x7: how much of what tools touched is also named in the session's messages?
// Usage: node measure-overlap.mjs <events-dir>
// Prints numbers and tool names only. Never prints session text, paths, commands or sampled words.
import fs from 'node:fs'; import path from 'node:path'; import crypto from 'node:crypto';

const eventsDir = process.argv[2];
if (!eventsDir) { console.error('usage: node measure-overlap.mjs <events-dir>'); process.exit(2); }
const KINDS = ['claude', 'codex', 'cursor'];

// ---- S2 "what it was asked" rule, copied from search-scope/NOTES.md ----
const ASKED_FIELDS = ['command', 'cmd', 'file_path', 'notebook_path', 'path', 'paths', 'glob_pattern',
  'target_directory', 'pattern', 'glob', 'query', 'url'];
const ASKED_CAP_BYTES = 2048;
function capUtf8(text, capBytes) {
  const buf = Buffer.from(text, 'utf8'); if (buf.length <= capBytes) return text;
  let end = capBytes; while (end > 0 && (buf[end] & 0xc0) === 0x80) end--; // back off to a UTF-8 boundary
  return buf.subarray(0, end).toString('utf8');
}
function parseRawInput(raw) { // -> { object } | { plain } | {}
  if (typeof raw === 'string') {
    try { const parsed = JSON.parse(raw); if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) return { object: parsed }; } catch {}
    return { plain: raw };
  }
  if (raw && typeof raw === 'object' && !Array.isArray(raw)) return { object: raw };
  return {};
}
function askedString(input) {
  const parsed = parseRawInput(input?.raw);
  if (parsed.plain !== undefined) return capUtf8(parsed.plain, ASKED_CAP_BYTES);
  if (!parsed.object) return '';
  const parts = [];
  for (const field of ASKED_FIELDS) { const value = parsed.object[field];
    if (typeof value === 'string') parts.push(value);
    else if (Array.isArray(value)) parts.push(value.filter((x) => typeof x === 'string').join(' ')); }
  return capUtf8(parts.join(' '), ASKED_CAP_BYTES);
}

// ---- tool classification ----
const FILE_CHANGING_TOOLS = new Set(['Edit', 'Write', 'NotebookEdit', 'MultiEdit', 'StrReplace', 'Delete', 'EditNotebook']);
const FILE_READING_TOOLS = new Set(['Read']);
const PATH_FIELDS = ['file_path', 'notebook_path', 'path'];
const AGENT_MESSAGE_TOOLS = { SendMessage: ['message', 'content'], SubagentHandback: ['message'],
  'mcp__agent-router__message_send': ['message'], send_message: ['message'] };
const SUBAGENT_PROMPT_TOOLS = new Set(['Agent', 'Task']);

function tokenSet(text, into) {
  for (const token of text.toLowerCase().split(/[^\p{L}\p{N}_]+/u)) {
    if (token.length >= 4 && [...token].length >= 4 && /\p{L}/u.test(token)) into.add(token);
  }
  return into;
}
const basenameOf = (p) => { const trimmed = p.replace(/[\\/]+$/, ''); const segs = trimmed.split(/[\\/]/); return segs[segs.length - 1] ?? ''; };
const lastTwoSegmentsOf = (p) => { const segs = p.replace(/[\\/]+$/, '').split(/[\\/]/).filter(Boolean); return segs.slice(-2).join('/'); };
const pct = (n, d) => (d ? (100 * n / d).toFixed(1) + '%' : 'n/a');
const fmt = (n) => n.toLocaleString('en-US');

function newStats() {
  return { sessions: 0, events: 0, toolCalls: 0, messageItems: 0, messageBytes: 0,
    // A
    pathPairs: 0, pathFull: 0, pathLastTwo: 0, pathBase: 0, pathBaseTrivial: 0,
    changedPairs: 0, changedBase: 0, readPairs: 0, readBase: 0, otherPairs: 0, otherBase: 0,
    sessionsWithPaths: 0, sessionsWithUnmentionedBase: 0, codexExecCalls: 0,
    negPathFound: 0, negPathTried: 0, posMsgFound: 0, posMsgTried: 0,
    // B
    cmdPairs: 0, cmd200: 0, cmd40: 0, cmdShorterThan40: 0, negCmdFound: 0, cmdUniquePrefixPairs: 0, cmdUniquePrefix40: 0, cmdDistinctPrefixes: 0,
    // C
    tokM: 0, tokQonly: 0, tokOonly: 0, tokUnion: 0,
    // D
    agentMsg: {}, subagentPrompt: {}, collabShell: { calls: 0, bytes: 0, over2048: 0 },
    codexExecMentions: { send_message: 0, spawn_agent: 0 } };
}
const bump = (obj, name, bytes) => { obj[name] ??= { calls: 0, bytes: 0 }; obj[name].calls++; obj[name].bytes += bytes; };

const statsByKind = Object.fromEntries([...KINDS, 'all'].map((k) => [k, newStats()]));
const files = fs.readdirSync(eventsDir).filter((f) => f.endsWith('.jsonl')).sort();

for (const fileName of files) {
  const kind = fileName.split('-')[0]; if (!KINDS.includes(kind)) continue;
  const events = fs.readFileSync(path.join(eventsDir, fileName), 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
  const targets = [statsByKind[kind], statsByKind.all];
  const add = (field, n = 1) => { for (const t of targets) t[field] += n; };
  add('sessions'); add('events', events.length);

  const messageParts = [];
  const pathKindsBySessionPath = new Map(); // lowercased path -> Set('changed'|'read'|'other')
  const commandSet = new Set();
  const M = new Set(), Q = new Set(), O = new Set();
  for (const e of events) {
    if (e.state !== 'finished') continue;
    if (e.kind === 'user_message' || e.kind === 'agent_message') { const t = e.body?.text ?? ''; messageParts.push(t); add('messageItems'); add('messageBytes', Buffer.byteLength(t)); continue; }
    if (e.kind !== 'tool_call') continue;
    add('toolCalls');
    const name = e.body?.name ?? '';
    const parsed = parseRawInput(e.body?.input?.raw);
    const asked = askedString(e.body?.input);
    tokenSet(name + ' ' + asked, Q);
    if (typeof e.body?.output?.text === 'string') tokenSet(e.body.output.text, O);

    if (kind === 'codex' && name === 'exec') { add('codexExecCalls');
      const script = parsed.plain ?? '';
      for (const key of ['send_message', 'spawn_agent']) if (script.includes(key)) for (const t of targets) t.codexExecMentions[key]++; }

    // A: path-like fields
    if (parsed.object) {
      const paths = [];
      for (const f of PATH_FIELDS) if (typeof parsed.object[f] === 'string' && parsed.object[f].trim()) paths.push(parsed.object[f].trim());
      if (Array.isArray(parsed.object.paths)) for (const p of parsed.object.paths) if (typeof p === 'string' && p.trim()) paths.push(p.trim());
      const role = FILE_CHANGING_TOOLS.has(name) ? 'changed' : FILE_READING_TOOLS.has(name) ? 'read' : 'other';
      for (const p of paths) { const key = p.toLowerCase(); if (!pathKindsBySessionPath.has(key)) pathKindsBySessionPath.set(key, new Set()); pathKindsBySessionPath.get(key).add(role); }
    }
    // B: shell commands
    let command = null;
    if (parsed.object) { const c = parsed.object.command ?? parsed.object.cmd; if (typeof c === 'string') command = c; else if (Array.isArray(c)) command = c.filter((x) => typeof x === 'string').join(' '); }
    else if (kind === 'codex' && name === 'exec' && parsed.plain !== undefined) command = parsed.plain;
    if (command !== null && command.trim()) {
      commandSet.add(command.trim());
      if (command.includes('agent-collaboration') && (command.includes(' message send') || command.includes(' conversation prompt') || command.includes(' post '))) {
        const bytes = Buffer.byteLength(command);
        for (const t of targets) { t.collabShell.calls++; t.collabShell.bytes += bytes; if (bytes > ASKED_CAP_BYTES) t.collabShell.over2048++; }
      }
    }
    // D: prose to someone else, not indexed by S2
    if (parsed.object) {
      const fields = AGENT_MESSAGE_TOOLS[name];
      if (fields) { // agent-router message_send carries { kind, sender, text } in `message`; count its text
        const prose = (v) => typeof v === 'string' ? v : (v && typeof v === 'object' && typeof v.text === 'string' ? v.text : null);
        const values = [...new Set(fields.map((f) => prose(parsed.object[f])).filter((v) => v !== null))];
        const bytes = values.reduce((a, v) => a + Buffer.byteLength(v), 0); for (const t of targets) bump(t.agentMsg, name, bytes); }
      if (SUBAGENT_PROMPT_TOOLS.has(name) && typeof parsed.object.prompt === 'string') for (const t of targets) bump(t.subagentPrompt, name, Buffer.byteLength(parsed.object.prompt));
      if (name === 'CallDynamicTool' && parsed.object.toolName === 'Task') {
        let args = parsed.object.arguments; if (typeof args === 'string') { try { args = JSON.parse(args); } catch {} }
        if (args && typeof args.prompt === 'string') for (const t of targets) bump(t.subagentPrompt, 'CallDynamicTool:Task', Buffer.byteLength(args.prompt));
      }
    }
  }

  const messageText = messageParts.join('\n').toLowerCase();
  tokenSet(messageText, M);
  // positive control: a 30-character slice of the message text must be found
  if (messageText.length > 60) { add('posMsgTried'); const at = Math.floor(messageText.length / 2); if (messageText.includes(messageText.slice(at, at + 30))) add('posMsgFound'); }

  // A
  if (pathKindsBySessionPath.size) add('sessionsWithPaths');
  let anyUnmentionedBase = false;
  for (const [p, roles] of pathKindsBySessionPath) {
    add('pathPairs');
    const base = basenameOf(p); const trivialBase = base === '' || base === '.' || base === '..' || base === '~';
    if (trivialBase) add('pathBaseTrivial');
    if (messageText.includes(p)) add('pathFull');
    if (messageText.includes(lastTwoSegmentsOf(p))) add('pathLastTwo');
    const baseFound = !trivialBase && messageText.includes(base);
    if (baseFound) add('pathBase'); else if (!trivialBase) anyUnmentionedBase = true;
    const role = roles.has('changed') ? 'changed' : roles.has('read') ? 'read' : 'other';
    add(role + 'Pairs'); if (baseFound) add(role + 'Base');
    add('negPathTried'); if (messageText.includes(p + '-nc' + crypto.randomBytes(6).toString('hex'))) add('negPathFound');
  }
  if (anyUnmentionedBase) add('sessionsWithUnmentionedBase');

  // B
  const prefixCount = new Map(); // first-40 prefixes shared by many commands (cd <repo> && ..., code-mode boilerplate) inflate B2
  for (const c of commandSet) { const p40 = c.toLowerCase().slice(0, 40); prefixCount.set(p40, (prefixCount.get(p40) ?? 0) + 1); }
  add('cmdDistinctPrefixes', prefixCount.size);
  for (const c of commandSet) {
    const lc = c.toLowerCase(); add('cmdPairs');
    if (prefixCount.get(lc.slice(0, 40)) === 1) { add('cmdUniquePrefixPairs'); if (messageText.includes(lc.slice(0, 40))) add('cmdUniquePrefix40'); }
    if (messageText.includes(lc.slice(0, 200))) add('cmd200');
    if (messageText.includes(lc.slice(0, 40))) add('cmd40');
    if (lc.length < 40) add('cmdShorterThan40');
    if (messageText.includes(lc.slice(0, 200) + '-nc' + crypto.randomBytes(6).toString('hex'))) add('negCmdFound');
  }

  // C
  let qOnly = 0, oOnly = 0; const union = new Set(M);
  for (const t of Q) { if (!M.has(t)) { qOnly++; union.add(t); } }
  for (const t of O) { if (!M.has(t) && !Q.has(t)) { oOnly++; union.add(t); } }
  add('tokM', M.size); add('tokQonly', qOnly); add('tokOonly', oOnly); add('tokUnion', union.size);
}

// ---- report ----
for (const k of [...KINDS, 'all']) {
  const s = statsByKind[k];
  console.log(`\n== ${k}`);
  console.log(`input: sessions ${s.sessions}, events ${fmt(s.events)}, tool calls ${fmt(s.toolCalls)}, message items ${fmt(s.messageItems)}, message bytes ${fmt(s.messageBytes)}`);
  console.log(`A files: (session,path) pairs ${fmt(s.pathPairs)}; sessions with >=1 pair ${s.sessionsWithPaths}`);
  console.log(`  A1 full path in messages ${fmt(s.pathFull)} (${pct(s.pathFull, s.pathPairs)}); last-two-segments ${fmt(s.pathLastTwo)} (${pct(s.pathLastTwo, s.pathPairs)})`);
  console.log(`  A2 basename in messages ${fmt(s.pathBase)} (${pct(s.pathBase, s.pathPairs)}); trivial basenames (empty . .. ~) ${s.pathBaseTrivial}`);
  console.log(`  A2 split: changed ${fmt(s.changedBase)}/${fmt(s.changedPairs)} (${pct(s.changedBase, s.changedPairs)}); read ${fmt(s.readBase)}/${fmt(s.readPairs)} (${pct(s.readBase, s.readPairs)}); other (search/dir/etc) ${fmt(s.otherBase)}/${fmt(s.otherPairs)} (${pct(s.otherBase, s.otherPairs)})`);
  console.log(`  A3 sessions with >=1 touched basename in no message ${s.sessionsWithUnmentionedBase}/${s.sessionsWithPaths} (${pct(s.sessionsWithUnmentionedBase, s.sessionsWithPaths)})`);
  if (k === 'codex' || k === 'all') console.log(`  codex exec calls (plain script, no path field) ${fmt(s.codexExecCalls)}`);
  console.log(`B commands: (session,command) pairs ${fmt(s.cmdPairs)}; first 200 chars in messages ${fmt(s.cmd200)} (${pct(s.cmd200, s.cmdPairs)}); first 40 chars ${fmt(s.cmd40)} (${pct(s.cmd40, s.cmdPairs)}); commands shorter than 40 chars ${fmt(s.cmdShorterThan40)}`);
  console.log(`  B2 diagnostic: distinct first-40 prefixes per session summed ${fmt(s.cmdDistinctPrefixes)}; pairs whose prefix is unique in its session ${fmt(s.cmdUniquePrefixPairs)}, of those first 40 chars in messages ${fmt(s.cmdUniquePrefix40)} (${pct(s.cmdUniquePrefix40, s.cmdUniquePrefixPairs)})`);
  console.log(`C tokens: |M| ${fmt(s.tokM)} (${pct(s.tokM, s.tokUnion)}); |Q\\M| ${fmt(s.tokQonly)} (${pct(s.tokQonly, s.tokUnion)}); |O\\(M+Q)| ${fmt(s.tokOonly)} (${pct(s.tokOonly, s.tokUnion)}); |M+Q+O| ${fmt(s.tokUnion)}`);
  const list = (o) => Object.entries(o).map(([n, v]) => `${n} ${v.calls} calls ${fmt(v.bytes)} B`).join('; ') || 'none';
  console.log(`D(i) agent-to-agent messages: ${list(s.agentMsg)}`);
  console.log(`D(ii) sub-agent prompts: ${list(s.subagentPrompt)}`);
  console.log(`D(iii) agent-collaboration send/prompt/post shell commands: ${s.collabShell.calls} calls ${fmt(s.collabShell.bytes)} B; over 2,048 B (tail cut) ${s.collabShell.over2048}`);
  if (k === 'codex') console.log(`D codex exec scripts mentioning send_message ${s.codexExecMentions.send_message}, spawn_agent ${s.codexExecMentions.spawn_agent}`);
  console.log(`controls: random-suffix path found ${s.negPathFound}/${fmt(s.negPathTried)}; random-suffix command found ${s.negCmdFound}/${fmt(s.cmdPairs)}; mid-message 30-char slice found ${s.posMsgFound}/${s.posMsgTried}`);
}
