import { D2, MultiSet, filter, orderByWithFractionalIndex, output } from '@tanstack/db-ivm'
import type { Item, Session, V2View, V3View } from './common'

// The differential dataflow layer used directly. A change is a retraction of the old row (-1) and an
// assertion of the new row (+1), so the caller must keep the old row to retract it.
function keyedPipeline<T extends { id: string }>(build: (input: any) => any) {
  const graph = new D2()
  const input = graph.newInput<[string, T]>()
  const current = new Map<string, T>()
  const result = new Map<string, [T, string]>() // key -> [row, fractional index]
  build(input).pipe(output((msg: MultiSet<[string, [T, string]]>) => {
    for (const [[key, entry], mult] of msg.getInner()) { if (mult > 0) result.set(key, entry); else if (result.get(key)?.[0] === entry[0]) result.delete(key) }
  }))
  graph.finalize()
  const send = (rows: T[]) => {
    const changes: [[string, T], number][] = []
    for (const row of rows) { const old = current.get(row.id); if (old) changes.push([[row.id, old], -1]); changes.push([[row.id, row], 1]); current.set(row.id, row) }
    input.sendData(new MultiSet(changes)); graph.run()
  }
  const ordered = () => [...result.values()].sort((a, b) => (a[1] < b[1] ? -1 : 1)).map((e) => e[0])
  return { send, ordered }
}

export function ivmV2(limit: number): V2View {
  const p = keyedPipeline<Item>((input) => input.pipe(
    filter(([, it]: [string, Item]) => it.sessionId === 'session-1'),
    orderByWithFractionalIndex((it: Item) => it.seq, { limit, comparator: (a: number, b: number) => b - a }),
  ))
  return { load: p.send, insert: (it) => p.send([it]), update: (it) => p.send([it]), window: p.ordered }
}

export function ivmV3(project: string): V3View {
  const p = keyedPipeline<Session>((input) => input.pipe(
    filter(([, s]: [string, Session]) => s.project === project),
    orderByWithFractionalIndex((s: Session) => s, { comparator: (a: Session, b: Session) => b.lastActivity - a.lastActivity || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0) }),
  ))
  return { load: p.send, update: (s) => p.send([s]), view: p.ordered }
}
