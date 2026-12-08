// Build FTS5 indexes over real session text: (a) user+assistant prose, (b) prose + tool calls and output (cut to 64 KiB per D22). Sizes only.
import fs from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
const files = fs.readFileSync(process.argv[2], 'utf8').trim().split('\n');
const mk = (p) => { const d = new DatabaseSync(p); d.exec("PRAGMA journal_mode=OFF; CREATE VIRTUAL TABLE t USING fts5(body)"); return d; };
const msg = mk('fts-msg.db'), all = mk('fts-all.db');
const im = msg.prepare('INSERT INTO t(body) VALUES (?)'), ia = all.prepare('INSERT INTO t(body) VALUES (?)');
let proseB = 0, toolB = 0;
const cut = (s) => s.length > 65536 ? s.slice(0, 49152) + s.slice(-16384) : s;
msg.exec('BEGIN'); all.exec('BEGIN');
for (const f of files) for (const line of fs.readFileSync(f, 'utf8').split('\n')) {
  if (!line) continue; let r; try { r = JSON.parse(line); } catch { continue; }
  if (r.type !== 'user' && r.type !== 'assistant') continue;
  const c = r.message?.content;
  for (const b of typeof c === 'string' ? [{ type: 'text', text: c }] : c ?? []) {
    if (b.type === 'text' && b.text) { proseB += b.text.length; im.run(b.text); ia.run(b.text); }
    else if (b.type === 'tool_use') { const s = cut(JSON.stringify(b.input)); toolB += s.length; ia.run(s); }
    else if (b.type === 'tool_result') { const s = cut(typeof b.content === 'string' ? b.content : (b.content ?? []).filter(x => x.type === 'text').map(x => x.text).join('\n')); toolB += s.length; ia.run(s); }
  }
}
msg.exec('COMMIT'); all.exec('COMMIT'); msg.close(); all.close();
const mb = (n) => (n / 1048576).toFixed(1) + ' MiB';
console.log(`prose text ${mb(proseB)} -> FTS db ${mb(fs.statSync('fts-msg.db').size)}`);
console.log(`prose + tool text ${mb(proseB + toolB)} -> FTS db ${mb(fs.statSync('fts-all.db').size)}`);
