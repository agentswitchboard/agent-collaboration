// Builds per-round and median tables from results.jsonl. Numbers only.
import fs from 'node:fs';
const rows = fs.readFileSync(process.argv[2], 'utf8').split('\n').filter(l => l.startsWith('{')).map(l => JSON.parse(l));
const cfgs = ['A:full','B:full','C:full','D:full','A:ff','B:ff','C:ff','D:ff'];
const name = c => c.replace(':full', ' FULL').replace(':ff', ' FULL+fullfsync');
const f = x => x.toFixed(1);
const med = a => { const s = [...a].sort((x, y) => x - y); return s.length ? (s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length/2 - 1] + s[s.length/2]) / 2) : NaN; };
console.log('| Config | Round | load1 start/end | ops p50 / p99 / max ms | ops >5 / >50 / >500 ms | event p50 / p99 / max ms | events saved | ops done (prompts) | BUSY | events wall s |');
console.log('|---|---|---|---|---|---|---|---|---|---|');
for (const c of cfgs) for (const r of rows.filter(r => `${r.arr}:${r.sync}` === c).sort((a, b) => a.round - b.round))
  console.log(`| ${name(c)} | ${r.round} | ${r.load1_start} / ${r.load1_end} | ${f(r.ops.p50_ms)} / ${f(r.ops.p99_ms)} / ${f(r.ops.max_ms)} | ${r.ops.over5} / ${r.ops.over50} / ${r.ops.over500} | ${f(r.events.p50_ms)} / ${f(r.events.p99_ms)} / ${f(r.events.max_ms)} | ${r.events_saved} | ${r.operations_done} | ${r.busy_events + r.busy_ops} | ${r.events_wall_s} |`);
console.log('\nMedian of rounds\n');
console.log('| Config | rounds | ops p50 / p99 / max ms | ops >5 / >50 / >500 (median) | any round >500 ms | event p50 / p99 / max ms | events saved | ops done | BUSY total |');
console.log('|---|---|---|---|---|---|---|---|---|');
for (const c of cfgs) { const rs = rows.filter(r => `${r.arr}:${r.sync}` === c); if (!rs.length) { console.log(`| ${name(c)} | 0 | NOT RUN |||||||`); continue; }
  const m = (k, s) => med(rs.map(r => r[k][s]));
  console.log(`| ${name(c)} | ${rs.length} | ${f(m('ops','p50_ms'))} / ${f(m('ops','p99_ms'))} / ${f(m('ops','max_ms'))} | ${m('ops','over5')} / ${m('ops','over50')} / ${m('ops','over500')} | ${rs.some(r => r.ops.over500 > 0) ? 'yes' : 'no'} | ${f(m('events','p50_ms'))} / ${f(m('events','p99_ms'))} / ${f(m('events','max_ms'))} | ${med(rs.map(r => r.events_saved))} | ${med(rs.map(r => r.operations_done))} | ${rs.reduce((a, r) => a + r.busy_events + r.busy_ops, 0)} |`); }
