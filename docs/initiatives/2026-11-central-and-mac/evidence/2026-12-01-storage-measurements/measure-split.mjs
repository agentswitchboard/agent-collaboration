// Split real Claude session logs into: user/assistant prose, thinking, tool calls+results, images, other. Numbers only.
import fs from 'node:fs';
const t = { prose: 0, thinking: 0, tool: 0, image: 0, other: 0 };
const len = (x) => Buffer.byteLength(typeof x === 'string' ? x : JSON.stringify(x ?? ''));
for (const f of process.argv.slice(2)) for (const line of fs.readFileSync(f, 'utf8').split('\n')) {
  if (!line) continue; let r; try { r = JSON.parse(line); } catch { continue; }
  const c = r?.message?.content;
  if (r.type !== 'user' && r.type !== 'assistant') { t.other += line.length; continue; }
  if (typeof c === 'string') { t.prose += len(c); continue; }
  for (const b of c ?? []) {
    if (b.type === 'text') t.prose += len(b.text);
    else if (b.type === 'thinking') t.thinking += len(b.thinking);
    else if (b.type === 'image') t.image += len(b.source?.data);
    else if (b.type === 'tool_use' || b.type === 'tool_result') {
      if (Array.isArray(b.content)) for (const x of b.content) { if (x.type === 'image') t.image += len(x.source?.data); else t.tool += len(x); }
      else t.tool += len(b.input ?? b.content);
    } else t.other += len(b);
  }
}
const sum = Object.values(t).reduce((a, b) => a + b, 0);
console.log(Object.entries(t).map(([k, v]) => `${k} ${(100 * v / sum).toFixed(1)}% (${(v / 1048576).toFixed(1)} MiB)`).join(' | '));
