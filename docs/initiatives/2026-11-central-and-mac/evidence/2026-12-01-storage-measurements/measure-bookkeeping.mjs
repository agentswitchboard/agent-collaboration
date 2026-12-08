// Break Claude session-log bytes down by record type (and attachment/system subtype). Numbers only.
import fs from 'node:fs';
const by = new Map(); let total = 0;
const add = (k, n) => { by.set(k, (by.get(k) ?? 0) + n); total += n; };
for (const f of process.argv.slice(2)) for (const line of fs.readFileSync(f, 'utf8').split('\n')) {
  if (!line) continue; let r; try { r = JSON.parse(line); } catch { continue; }
  const n = Buffer.byteLength(line);
  let k = r.type ?? '?';
  if (k === 'attachment') k += ':' + (r.attachment?.type ?? '?');
  if (k === 'system') k += ':' + (r.subtype ?? '?');
  if (k === 'user' || k === 'assistant') {
    // bytes of the record that are not message content: envelope fields repeated on every line
    const content = Buffer.byteLength(JSON.stringify(r.message?.content ?? ''));
    add(k + ' (content)', content); add(k + ' (envelope: ids, cwd, version, usage...)', n - content); continue;
  }
  add(k, n);
}
for (const [k, v] of [...by].sort((a, b) => b[1] - a[1]).slice(0, 14)) console.log(`${(100 * v / total).toFixed(1).padStart(5)}%  ${(v / 1048576).toFixed(1).padStart(6)} MiB  ${k}`);
