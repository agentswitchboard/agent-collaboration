// Frame-size experiment (x1). Copied from inputs/reshape-and-measure.mjs; normalise/sample/walk/z reused unchanged.
// Prints numbers only, never content. Usage: node frame-size.mjs <workdir> [--dump-session <kind>]
// Deciding rule (written before the run): recommended policy = smallest T whose level-3 ratio is within 10% of the
// whole-session level-3 ratio for >= 2 of 3 agent kinds AND whose p99 single-frame decompress time < 5 ms.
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
const pct = (a, p) => { a = [...a].sort((x, y) => x - y); return a[Math.min(a.length - 1, Math.floor(a.length * p))]; };
const median = (a) => pct(a, 0.5);
const KiB_T = [16, 64, 256, 1024, 4096];
// Build frames for one session: returns array of Buffers (raw frame bytes).
// turns are consecutive runs of equal `turn` (turn only increments in normalise).
function turnGroups(bufs, s) { const g = []; let cur = null, curTurn;
  s.forEach((e, i) => { if (cur === null || e.turn !== curTurn) { cur = []; g.push(cur); curTurn = e.turn; } cur.push(bufs[i]); });
  return g.map(t => Buffer.concat(t)); }
function framesFor(policy, turnBufs, whole) {
  if (policy === 'turn') return turnBufs;
  if (policy === 'session') return [whole];
  const T = policy * KiB; const out = []; let acc = [], accLen = 0;
  for (const t of turnBufs) { acc.push(t); accLen += t.length; if (accLen >= T) { out.push(Buffer.concat(acc)); acc = []; accLen = 0; } }
  if (acc.length) out.push(Buffer.concat(acc)); return out; }
const policies = ['turn', ...KiB_T, 'session'];
const pname = (p) => p === 'turn' ? 'per-turn' : p === 'session' ? 'whole-session' : (p >= 1024 ? (p / 1024) + ' MiB' : p + ' KiB');
const dumpIdx = process.argv.indexOf('--dump-session');
if (dumpIdx > 0) { // D: write one session's 64 KiB-target frames as raw files for the seekable check (session-derived; deleted after)
  const k = process.argv[dumpIdx + 1]; const ss = sessions[k].map(s => s.map(e => Buffer.from(JSON.stringify(e) + '\n')));
  const pick = sessions[k].map((s, i) => [i, ss[i].reduce((a, b) => a + b.length, 0)]).sort((a, b) => a[1] - b[1]);
  const [idx] = pick[Math.min(pick.length - 1, Math.floor(pick.length * Number(process.env.PICK ?? 0.5)))]; const s = sessions[k][idx]; const bufs = ss[idx];
  const fr = framesFor(64, turnGroups(bufs, s), Buffer.concat(bufs)); const dir = path.join(S, 'd-frames'); fs.rmSync(dir, { recursive: true, force: true }); fs.mkdirSync(dir);
  fr.forEach((f, i) => fs.writeFileSync(path.join(dir, String(i).padStart(5, '0')), f));
  console.log(JSON.stringify({ kind: k, frames: fr.length, rawBytes: fr.reduce((a, b) => a + b.length, 0), frameSizes: fr.map(f => f.length) }));
  process.exit(0); }
const PASSES = Number(process.env.PASSES ?? 5); const results = {};
console.log('kind   sess events rawMiB | policy         ratio3  frames  rawP50   rawP99   rawMax  | decP50ms decP99ms (median of ' + PASSES + ' passes)');
for (const k in sessions) {
  const all = sessions[k].map(s => { const bufs = s.map(e => Buffer.from(JSON.stringify(e) + '\n')); const whole = Buffer.concat(bufs); return { whole, turns: turnGroups(bufs, s) }; });
  const raw = all.reduce((a, x) => a + x.whole.length, 0); const nev = sessions[k].reduce((a, s) => a + s.length, 0); results[k] = { raw, sessions: all.length, events: nev, policies: {} };
  for (const p of policies) {
    const frames = all.flatMap(x => framesFor(p, x.turns, x.whole)); const comp = frames.map(f => z(f, 3));
    const csum = comp.reduce((a, c) => a + c.length, 0) + 16 * frames.length; const sizes = frames.map(f => f.length);
    for (const c of comp) zlib.zstdDecompressSync(c); // warm-up
    const p50s = [], p99s = [], best = comp.map(() => Infinity);
    for (let pass = 0; pass < PASSES; pass++) { const ts = comp.map((c, i) => { const a = process.hrtime.bigint(); zlib.zstdDecompressSync(c); const t = Number(process.hrtime.bigint() - a) / 1e6; if (t < best[i]) best[i] = t; return t; });
      p50s.push(pct(ts, .5)); p99s.push(pct(ts, .99)); }
    const r = { ratio: raw / csum, frames: frames.length, p50: pct(sizes, .5), p99: pct(sizes, .99), max: Math.max(...sizes), dP50: median(p50s), dP99: median(p99s), dP99passes: p99s, bestP99: pct(best, .99), bestMax: Math.max(...best) };
    results[k].policies[pname(p)] = r;
    console.log(k.padEnd(6), String(all.length).padStart(4), String(nev).padStart(6), (raw / 2 ** 20).toFixed(1).padStart(6), '|', pname(p).padEnd(14), r.ratio.toFixed(2).padStart(6) + 'x', String(r.frames).padStart(7), String(r.p50).padStart(8), String(r.p99).padStart(8), String(r.max).padStart(8), ' |', r.dP50.toFixed(3).padStart(8), r.dP99.toFixed(3).padStart(8), ' | minOfPasses p99', r.bestP99.toFixed(3).padStart(7), 'max', r.bestMax.toFixed(3).padStart(7));
  }
}
if (process.env.SKIP_C) { fs.writeFileSync(path.join(S, 'results-' + (process.env.TAG ?? 'b') + '.json'), JSON.stringify(results, null, 1)); process.exit(0); }
console.log('\nC: level sweep (ratio incl. 16 B/frame index; compress MB/s = raw MB / total compress time, median of 3 passes)');
console.log('kind   policy   | L3 ratio  MB/s | L9 ratio  MB/s | L19 ratio MB/s');
for (const k in sessions) { const all = sessions[k].map(s => { const bufs = s.map(e => Buffer.from(JSON.stringify(e) + '\n')); return { whole: Buffer.concat(bufs), turns: turnGroups(bufs, s) }; });
  const raw = all.reduce((a, x) => a + x.whole.length, 0); const row = [];
  for (const T of [256, 1024]) { const frames = all.flatMap(x => framesFor(T, x.turns, x.whole)); const cells = [];
    for (const L of [3, 9, 19]) { const times = []; let csum = 0;
      for (let pass = 0; pass < 3; pass++) { csum = 0; const a = process.hrtime.bigint(); for (const f of frames) csum += z(f, L).length; times.push(Number(process.hrtime.bigint() - a) / 1e9); }
      csum += 16 * frames.length; const r = raw / csum, mbs = raw / 1e6 / median(times); cells.push((r.toFixed(2) + 'x').padStart(8) + mbs.toFixed(0).padStart(6));
      results[k]['C_' + pname(T) + '_L' + L] = { ratio: r, mbs }; }
    console.log(k.padEnd(6), pname(T).padEnd(8), '|', cells.join(' |')); } }
fs.writeFileSync(path.join(S, 'results.json'), JSON.stringify(results, null, 1));
