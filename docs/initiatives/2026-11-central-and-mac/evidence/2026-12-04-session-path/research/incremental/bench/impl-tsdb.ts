import { BTreeIndex, createCollection, createLiveQueryCollection, eq } from '@tanstack/db'
import type { Item, Session, V2View, V3View } from './common'

// A source collection fed through the sync interface, the way a sync adapter would feed it.
function syncedCollection<T extends object>(id: string, getKey: (row: T) => string) {
  let sync: any
  const collection = createCollection<T, string>({ id, getKey, sync: { sync: (params) => { sync = params } }, startSync: true })
  const apply = (type: 'insert' | 'update', rows: T[]) => { sync.begin(); for (const value of rows) sync.write({ type, value }); sync.commit() }
  return { collection, load: (rows: T[]) => { apply('insert', rows); sync.markReady() }, insert: (row: T) => apply('insert', [row]), update: (row: T) => apply('update', [row]) }
}

// V2: live query ordered by seq, newest first, limited to the window size.
export function tsdbV2(limit: number): V2View {
  const source = syncedCollection<Item>('items', (r) => r.id)
  source.collection.createIndex((row) => row.seq, { indexType: BTreeIndex })
  const live = createLiveQueryCollection({
    startSync: true,
    query: (q) => q.from({ it: source.collection }).where(({ it }) => eq(it.sessionId, 'session-1')).orderBy(({ it }) => it.seq, 'desc').limit(limit),
  })
  live.subscribeChanges(() => {}) // a subscriber, as a screen would have; without one the live query is collected after gcTime
  return { load: source.load, insert: source.insert, update: source.update, window: () => live.toArray as Item[] }
}

// V3: live query filtered by project, ordered by last activity, newest first.
export function tsdbV3(project: string): V3View {
  const source = syncedCollection<Session>('sessions', (r) => r.id)
  const live = createLiveQueryCollection({
    startSync: true,
    query: (q) => q.from({ s: source.collection }).where(({ s }) => eq(s.project, project)).orderBy(({ s }) => s.lastActivity, 'desc').orderBy(({ s }) => s.id, 'asc'),
  })
  live.subscribeChanges(() => {}) // a subscriber, as a screen would have; without one the live query is collected after gcTime
  return { load: source.load, update: source.update, view: () => live.toArray as Session[] }
}
