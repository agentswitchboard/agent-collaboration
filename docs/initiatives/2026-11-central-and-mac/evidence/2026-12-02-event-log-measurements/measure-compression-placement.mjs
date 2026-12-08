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
const z = (b, level, dict) => zlib.zstdCompressSync(b, { params: { [zlib.constants.ZSTD_c_compressionLevel]: level }, ...(dict ? { dictionary: dict } : {}) });
const sources = {
  claude: sample(walk(path.join(H, '.claude/projects'), '.jsonl'), 40, 300e3, 80e6),
  codex: sample(walk(path.join(H, '.codex/sessions/2026'), '.jsonl'), 40, 300e3, 80e6),
  cursor: sample(walk(path.join(H, '.cursor/projects'), '.jsonl').filter(f => f.includes('agent-transcripts')), 40, 30e3, 80e6),
};
const sessions = {}; for (const k in sources) sessions[k] = sources[k].map(f => normalise(f, k)).filter(e => e.length > 20);
// dictionaries: trained on even-indexed sessions, tested on odd
const dicts = {}; const trainAll = [];
for (const k in sessions) { const dir = path.join(S, 'train-' + k); fs.rmSync(dir, { recursive: true, force: true }); fs.mkdirSync(dir);
  let n = 0; const files = [];
  sessions[k].forEach((s, i) => { if (i % 2) return; for (const e of s) { if (n >= 6000) break; const p = path.join(dir, 'e' + n++); const b = JSON.stringify(e); if (b.length < 60000) { fs.writeFileSync(p, b); files.push(p); } } });
  trainAll.push(...files.filter((_, i) => i % 3 === 0));
  const dp = path.join(S, k + '.dict'); execFileSync('zstd', ['--train', '--maxdict=112640', '-q', '-f', '-o', dp, ...files], { stdio: 'ignore' }); dicts[k] = fs.readFileSync(dp); }
{ const dp = path.join(S, 'all.dict'); execFileSync('zstd', ['--train', '--maxdict=112640', '-q', '-f', '-o', dp, ...trainAll], { stdio: 'ignore' }); dicts.all = fs.readFileSync(dp); }
const pct = (a, p) => { a = [...a].sort((x, y) => x - y); return a[Math.min(a.length - 1, Math.floor(a.length * p))]; };
console.log('kind      sess events  rawMiB rowP50 rowP99 | row  row+ownDict row+sharedDict turnFrame session-3 session-19 | us/row(dict) frame MB/s  dec MB/s');
for (const k in sessions) { const test = sessions[k].filter((_, i) => i % 2);
  let raw = 0, row = 0, rowOwn = 0, rowAll = 0, frame = 0, s3 = 0, s19 = 0, n = 0, tRow = 0n, tFrame = 0n, tDec = 0n; const sizes = [];
  for (const s of test) { const bufs = s.map(e => Buffer.from(JSON.stringify(e) + '\n')); const whole = Buffer.concat(bufs); raw += whole.length; n += bufs.length;
    for (const b of bufs) { sizes.push(b.length); row += z(b, 3).length; let t = process.hrtime.bigint(); rowOwn += z(b, 3, dicts[k]).length; tRow += process.hrtime.bigint() - t; rowAll += z(b, 3, dicts.all).length; }
    const turns = new Map(); s.forEach((e, i) => { if (!turns.has(e.turn)) turns.set(e.turn, []); turns.get(e.turn).push(bufs[i]); });
    for (const t of turns.values()) { const fb = Buffer.concat(t); let a = process.hrtime.bigint(); const c = z(fb, 3); tFrame += process.hrtime.bigint() - a; frame += c.length + 12; a = process.hrtime.bigint(); zlib.zstdDecompressSync(c); tDec += process.hrtime.bigint() - a; }
    s3 += z(whole, 3).length; s19 += z(whole, 19).length; }
  const r = (x) => (raw / x).toFixed(1).padStart(5) + 'x';
  console.log(k.padEnd(9), String(test.length).padStart(4), String(n).padStart(6), (raw / 2 ** 20).toFixed(1).padStart(7), String(pct(sizes, .5)).padStart(6), String(pct(sizes, .99)).padStart(6), '|', r(row), r(rowOwn).padStart(10), r(rowAll).padStart(13), r(frame).padStart(10), r(s3).padStart(9), r(s19).padStart(10), '|',
    (Number(tRow) / 1e3 / n).toFixed(1).padStart(10), (raw / 1e6 / (Number(tFrame) / 1e9)).toFixed(0).padStart(9), (raw / 1e6 / (Number(tDec) / 1e9)).toFixed(0).padStart(9)); }
for (const k in sessions) fs.writeFileSync(path.join(S, k + '.events'), sessions[k].filter((_, i) => i % 2).flatMap(s => s.map(e => JSON.stringify(e) + '\n')).join(''));
for (const k in sessions) fs.rmSync(path.join(S, 'train-' + k), { recursive: true, force: true });
