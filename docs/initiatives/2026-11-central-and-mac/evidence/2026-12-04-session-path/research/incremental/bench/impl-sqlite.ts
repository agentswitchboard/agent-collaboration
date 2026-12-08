import { Database } from 'bun:sqlite'
import type { Item, Session, V2View, V3View } from './common'

// V2: an indexed table; the window query runs again after every change.
export function sqliteV2(limit: number): V2View {
  const db = new Database(':memory:')
  db.run('CREATE TABLE items (id TEXT PRIMARY KEY, session_id TEXT, seq INTEGER, text TEXT)')
  db.run('CREATE INDEX items_by_session_seq ON items (session_id, seq)')
  const insert = db.prepare('INSERT INTO items VALUES ($id, $sessionId, $seq, $text)')
  const update = db.prepare('UPDATE items SET text = $text WHERE id = $id')
  const windowQuery = db.prepare('SELECT id, session_id AS sessionId, seq, text FROM items WHERE session_id = ? ORDER BY seq DESC LIMIT ?')
  let window: Item[] = []
  const rerun = () => { window = windowQuery.all('session-1', limit) as Item[] }
  return {
    load(items) { db.transaction(() => { for (const it of items) insert.run({ $id: it.id, $sessionId: it.sessionId, $seq: it.seq, $text: it.text }) })(); rerun() },
    insert(it) { insert.run({ $id: it.id, $sessionId: it.sessionId, $seq: it.seq, $text: it.text }); rerun() },
    update(it) { update.run({ $id: it.id, $text: it.text }); rerun() },
    window: () => window,
  }
}

// V3: an indexed table; the filtered, sorted query runs again after every change.
export function sqliteV3(project: string): V3View {
  const db = new Database(':memory:')
  db.run('CREATE TABLE sessions (id TEXT PRIMARY KEY, project TEXT, last_activity INTEGER, status TEXT, title TEXT)')
  db.run('CREATE INDEX sessions_by_project_activity ON sessions (project, last_activity DESC, id)')
  const insert = db.prepare('INSERT INTO sessions VALUES ($id, $project, $lastActivity, $status, $title)')
  const update = db.prepare('UPDATE sessions SET last_activity = $lastActivity, status = $status WHERE id = $id')
  const viewQuery = db.prepare('SELECT id, project, last_activity AS lastActivity, status, title FROM sessions WHERE project = ? ORDER BY last_activity DESC, id')
  let view: Session[] = []
  const rerun = () => { view = viewQuery.all(project) as Session[] }
  return {
    load(sessions) { db.transaction(() => { for (const s of sessions) insert.run({ $id: s.id, $project: s.project, $lastActivity: s.lastActivity, $status: s.status, $title: s.title }) })(); rerun() },
    update(s) { update.run({ $id: s.id, $lastActivity: s.lastActivity, $status: s.status }); rerun() },
    view: () => view,
  }
}
