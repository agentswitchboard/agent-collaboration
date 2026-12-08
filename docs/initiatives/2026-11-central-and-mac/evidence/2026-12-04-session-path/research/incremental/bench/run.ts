// Usage: bun run.ts <v2|v3> <hand|sqlite|tsdb|ivm> <seconds>
import { makeItems, makeSessions, paced, rand, randomStatus, stats, text, type Item } from './common'
import { handV2, handV3 } from './impl-hand'
import { sqliteV2, sqliteV3 } from './impl-sqlite'
import { tsdbV2, tsdbV3 } from './impl-tsdb'
import { ivmV2, ivmV3 } from './impl-ivm'

const [view, impl, secondsArg] = process.argv.slice(2)
const seconds = Number(secondsArg ?? 30)
const gc = () => { Bun.gc(true); Bun.gc(true) }
const mem = () => { gc(); const m = process.memoryUsage(); return { heap: m.heapUsed, rss: m.rss } }

let result: any
if (view === 'v2') {
  const items = makeItems(10_206)
  const before = mem()
  const v = ({ hand: handV2, sqlite: sqliteV2, tsdb: tsdbV2, ivm: ivmV2 } as any)[impl](20)
  const tl = performance.now(); v.load(items); const loadMs = performance.now() - tl
  const after = mem()
  let newest: Item = items[items.length - 1]
  let nextSeq = items.length
  const samples = await paced(seconds, [
    { rate: 363, fn: (i) => { newest = { ...newest, text: text(300 + (i % 500), i) }; v.update(newest) } },
    { rate: 0.5, fn: () => { newest = { id: 'item-' + nextSeq, sessionId: 'session-1', seq: nextSeq++, text: text(400, nextSeq) }; v.insert(newest) } },
  ])
  const w = v.window()
  const ok = w.length === 20 && w[0].id === newest.id && w[0].text === newest.text && w.every((r: Item, k: number) => r.seq === newest.seq - k)
  result = { view, impl, loadMs, heapMB: (after.heap - before.heap) / 2 ** 20, rssMB: (after.rss - before.rss) / 2 ** 20, ...stats(samples), correct: ok }
} else {
  const sessions = makeSessions(2_000, 10)
  const byId = new Map(sessions.map((s) => [s.id, s]))
  const before = mem()
  const v = ({ hand: handV3, sqlite: sqliteV3, tsdb: tsdbV3, ivm: ivmV3 } as any)[impl]('proj-3')
  const tl = performance.now(); v.load(sessions); const loadMs = performance.now() - tl
  const after = mem()
  let clock = 1_000_000
  const samples = await paced(seconds, [
    { rate: 50, fn: () => { const id = 'sess-' + Math.floor(rand() * 2_000); const s = { ...byId.get(id)!, lastActivity: ++clock, status: randomStatus() }; byId.set(id, s); v.update(s) } },
  ])
  const expected = [...byId.values()].filter((s) => s.project === 'proj-3').sort((a, b) => b.lastActivity - a.lastActivity || (a.id < b.id ? -1 : 1))
  const got = v.view()
  const ok = got.length === expected.length && got.every((s: any, k: number) => s.id === expected[k].id && s.status === expected[k].status && s.lastActivity === expected[k].lastActivity)
  result = { view, impl, loadMs, heapMB: (after.heap - before.heap) / 2 ** 20, rssMB: (after.rss - before.rss) / 2 ** 20, ...stats(samples), correct: ok }
}
console.log(JSON.stringify(result))
process.exit(0)
