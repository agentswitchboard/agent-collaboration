import type { Item, Session, V2View, V3View } from './common'

// V2: items arrive in seq order, so the session is an append-only array; the window is its tail.
export function handV2(limit: number): V2View {
  const ordered: Item[] = []
  const positionById = new Map<string, number>()
  let window: Item[] = []
  const refreshWindow = () => { window = ordered.slice(-limit).reverse() }
  return {
    load(items) { for (const it of items) { positionById.set(it.id, ordered.length); ordered.push(it) } refreshWindow() },
    insert(item) { positionById.set(item.id, ordered.length); ordered.push(item); refreshWindow() },
    update(item) {
      const pos = positionById.get(item.id)!
      ordered[pos] = item
      if (pos >= ordered.length - limit) window[ordered.length - 1 - pos] = item
    },
    window: () => window,
  }
}

// V3: a map of every session plus one sorted array for the filtered project, newest first.
const newestFirst = (a: Session, b: Session) => b.lastActivity - a.lastActivity || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0)
function findIndex(arr: Session[], s: Session) {
  let lo = 0, hi = arr.length
  while (lo < hi) { const mid = (lo + hi) >> 1; if (newestFirst(arr[mid], s) < 0) lo = mid + 1; else hi = mid }
  return lo
}
export function handV3(project: string): V3View {
  const byId = new Map<string, Session>()
  const view: Session[] = []
  return {
    load(sessions) { for (const s of sessions) { byId.set(s.id, s); if (s.project === project) view.push(s) } view.sort(newestFirst) },
    update(s) {
      const old = byId.get(s.id)
      byId.set(s.id, s)
      if (old && old.project === project) view.splice(findIndex(view, old), 1)
      if (s.project === project) view.splice(findIndex(view, s), 0, s)
    },
    view: () => view,
  }
}
