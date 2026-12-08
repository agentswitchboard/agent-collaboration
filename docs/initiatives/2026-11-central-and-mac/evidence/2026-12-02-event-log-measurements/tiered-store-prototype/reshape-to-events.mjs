// Compression placement experiment. Prints numbers only, never content.
// Deciders written before the run:
//  H1 row-at-write is worth it only if row+dict ratio >= 0.6 x per-turn-frame ratio AND costs < 50us/row.
//  H2 one shared dictionary is enough only if it loses < 25% ratio vs a per-agent dictionary.
//  H3 ship-time whole-session zstd-19 must beat per-turn frames zstd-3 by > 15% to justify non-seekable shipping.
import fs from 'node:fs'; import os from 'node:os'; import path from 'node:path'; import zlib from 'node:zlib';
import { execFileSync } from 'node:child_process'; import crypto from 'node:crypto';
const S = process.argv[2]; const H = os.homedir();
const KiB = 1024, OUT = 64*KiB, HEAD = 48*KiB, TAIL = 16*KiB, RAW = 64*KiB;
const cut = (s) => { if (typeof s !== 'string') s = JSON.stringify(s ?? ''); const b = Buffer.byteLength(s);
  return b <= OUT ? { text: s } : { text: s.slice(0, HEAD) + s.slice(-TAIL), cut: true, fullBytes: b }; };
const cutIn = (v) => { const s = typeof v === 'string' ? v : JSON.stringify(v ?? null); const b = Buffer.byteLength(s);
  return b <= RAW ? { raw: v } : { tooLarge: true, bytes: b }; };
const txt = (c) => typeof c === 'string' ? c : Array.isArray(c) ? c.map(x => x.text ?? x.content ?? '').filter(x => typeof x === 'string').join('\n') : '';
function walk(dir, ext, out = []) { let es; try { es = fs.readdirSync(dir, { withFileTypes: true }); } catch { return out; }
  for (const e of es) { const p = path.join(dir, e.name); if (e.isDirectory()) walk(p, ext, out); else if (p.endsWith(ext)) out.push(p); } return out; }
function sample(files, n, min, max) { const s = files.map(f => [f, fs.statSync(f).size]).filter(x => x[1] >= min && x[1] <= max).sort((a, b) => b[1] - a[1]);
  const k = Math.max(1, Math.floor(s.length / n)); return s.filter((_, i) => i % k === 0).slice(0, n).map(x => x[0]); }
// normalise one harness log into Router-shaped item events: {seq,id,turn,kind,body}
function normalise(file, kind) {
  const ev = []; let turn = 0, seq = 0; const open = new Map();
  const emit = (k, body, agentId) => ev.push({ seq: ++seq, id: crypto.randomUUID(), agentId, turn, kind: k, state: 'finished', body });
  const lines = fs.readFileSync(file, 'utf8').split('\n');
  for (const line of lines) { if (!line) continue; let o; try { o = JSON.parse(line); } catch { continue; }
    if (kind === 'claude' || kind === 'cursor') {
      const role = kind === 'claude' ? o.type : o.role; const c = o.message?.content; if (role !== 'user' && role !== 'assistant') continue;
      const blocks = typeof c === 'string' ? [{ type: 'text', text: c }] : Array.isArray(c) ? c : [];
      for (const b of blocks) {
        if (b.type === 'text') { if (role === 'user') { turn++; emit('user_message', { text: b.text }); } else emit('agent_message', { text: b.text }); }
        else if (b.type === 'thinking') emit('agent_thought', { text: b.thinking ?? '' });
        else if (b.type === 'tool_use') { if (kind === 'cursor') emit('tool_call', { name: b.name, input: cutIn(b.input), status: 'completed' }, b.id);
          else open.set(b.id, { name: b.name, input: cutIn(b.input) }); }
        else if (b.type === 'tool_result') { const t = open.get(b.tool_use_id) ?? {}; open.delete(b.tool_use_id);
          emit('tool_call', { ...t, status: b.is_error ? 'failed' : 'completed', output: cut(txt(b.content)) }, b.tool_use_id); }
      }
    } else if (kind === 'codex') {
      if (o.type !== 'response_item') continue; const p = o.payload ?? {};
      if (p.type === 'message') { const t = txt(p.content); if (p.role === 'user') { turn++; emit('user_message', { text: t }); } else if (p.role === 'assistant') emit('agent_message', { text: t }); }
      else if (p.type === 'reasoning') emit('agent_thought', { text: txt(p.summary) });
      else if (p.call_id && ('arguments' in p || 'input' in p || 'action' in p)) open.set(p.call_id, { name: p.name ?? p.type, input: cutIn(p.arguments ?? p.input ?? p.action) });
      else if (p.call_id && 'output' in p) { const t = open.get(p.call_id) ?? {}; open.delete(p.call_id); emit('tool_call', { ...t, status: 'completed', output: cut(p.output) }, p.call_id); }
    }
  }
  return ev;
}
const sources = {
  claude: sample(walk(path.join(H, '.claude/projects'), '.jsonl'), 40, 300e3, 80e6),
  codex: sample(walk(path.join(H, '.codex/sessions/2026'), '.jsonl'), 40, 300e3, 80e6),
  cursor: sample(walk(path.join(H, '.cursor/projects'), '.jsonl').filter(f => f.includes('agent-transcripts')), 40, 30e3, 80e6),
};
const sessions = {}; for (const k in sources) sessions[k] = sources[k].map(f => normalise(f, k)).filter(e => e.length > 20);
// spike edit: write one JSONL file of events per session; print counts only
const outDir = path.join(S, 'events'); fs.mkdirSync(outDir, { recursive: true });
let total = 0, bytes = 0;
for (const k in sessions) sessions[k].forEach((s, i) => { const data = s.map(e => JSON.stringify(e) + '\n').join('');
  fs.writeFileSync(path.join(outDir, `${k}-${i}.jsonl`), data); total += s.length; bytes += Buffer.byteLength(data); });
for (const k in sessions) console.log(k, 'sessions', sessions[k].length, 'events', sessions[k].reduce((a, s) => a + s.length, 0));
console.log('total events', total, 'bytes', bytes);
