//! Spike: per-session append-only event log, hot SQLite tier + cold zstd segment files.
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone, Debug, PartialEq)]
pub struct StoredEvent {
    pub seq: i64,
    pub turn: i64,
    pub kind: String,
    pub item_id: String,
    pub format_version: i64,
    pub encoding: String,
    pub body: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SealFailPoint { PartialFrame, BeforeFsync, BeforeCommit, AfterCommit }

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SyncMode { Normal, Full }

pub struct StoreOptions { pub sync: SyncMode, pub items_body_copy: bool }
impl Default for StoreOptions { fn default() -> Self { Self { sync: SyncMode::Normal, items_body_copy: false } } }

pub struct Store {
    pub conn: Connection,
    pub segment_dir: PathBuf,
    pub seal_fail_point: Option<SealFailPoint>,
    items_body_copy: bool,
}

#[derive(Debug, Clone)]
pub struct SealOutcome { pub frame_no: i64, pub first_seq: i64, pub last_seq: i64, pub compressed_len: i64, pub raw_len: i64, pub truncated_garbage_bytes: u64 }

#[derive(Debug, Clone, PartialEq)]
pub struct ItemRow { pub item_id: String, pub place: i64, pub turn: i64, pub kind: String, pub state: String, pub latest_seq: i64 }

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS events(session TEXT NOT NULL, seq INTEGER NOT NULL, turn INTEGER NOT NULL, kind TEXT NOT NULL,
  item_id TEXT NOT NULL, format_version INTEGER NOT NULL, encoding TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY(session, seq));
CREATE TABLE IF NOT EXISTS segments(session TEXT NOT NULL, frame_no INTEGER NOT NULL, first_seq INTEGER NOT NULL, last_seq INTEGER NOT NULL,
  file_offset INTEGER NOT NULL, compressed_len INTEGER NOT NULL, raw_len INTEGER NOT NULL, encoding TEXT NOT NULL, PRIMARY KEY(session, frame_no));
CREATE INDEX IF NOT EXISTS segments_by_seq ON segments(session, last_seq);
";
const INDEX_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS items(session TEXT NOT NULL, item_id TEXT NOT NULL, place INTEGER NOT NULL, turn INTEGER NOT NULL, kind TEXT NOT NULL,
  state TEXT NOT NULL, latest_seq INTEGER NOT NULL, PRIMARY KEY(session, item_id));
CREATE UNIQUE INDEX IF NOT EXISTS items_by_place ON items(session, place);
CREATE VIRTUAL TABLE IF NOT EXISTS fts USING fts5(user_text, reply_text, tool_text, content='');
CREATE TABLE IF NOT EXISTS fts_map(rowid INTEGER PRIMARY KEY, session TEXT NOT NULL, seq INTEGER NOT NULL, UNIQUE(session, seq));
";
const INDEX_SCHEMA_BODY_COPY: &str = "
CREATE TABLE IF NOT EXISTS items(session TEXT NOT NULL, item_id TEXT NOT NULL, place INTEGER NOT NULL, turn INTEGER NOT NULL, kind TEXT NOT NULL,
  state TEXT NOT NULL, latest_seq INTEGER NOT NULL, body TEXT, PRIMARY KEY(session, item_id));
CREATE UNIQUE INDEX IF NOT EXISTS items_by_place ON items(session, place);
CREATE VIRTUAL TABLE IF NOT EXISTS fts USING fts5(user_text, reply_text, tool_text, content='');
CREATE TABLE IF NOT EXISTS fts_map(rowid INTEGER PRIMARY KEY, session TEXT NOT NULL, seq INTEGER NOT NULL, UNIQUE(session, seq));
";

/// Fields the store needs from an incoming event line.
pub struct ParsedEvent { pub seq: i64, pub turn: i64, pub kind: String, pub item_id: String, pub state: String, pub fts: Option<[String; 3]> }

pub fn parse_event_line(line: &str) -> Res<ParsedEvent> {
    let v: serde_json::Value = serde_json::from_str(line)?;
    let kind = v["kind"].as_str().unwrap_or("").to_string();
    let state = v["state"].as_str().unwrap_or("").to_string();
    let body = &v["body"];
    let s = |x: &serde_json::Value| match x { serde_json::Value::String(s) => s.clone(), serde_json::Value::Null => String::new(), o => o.to_string() };
    let fts = if state == "finished" {
        match kind.as_str() {
            "user_message" => Some([s(&body["text"]), String::new(), String::new()]),
            "agent_message" => Some([String::new(), s(&body["text"]), String::new()]),
            "tool_call" => Some([String::new(), String::new(), format!("{} {} {}", s(&body["name"]), s(&body["input"]["raw"]), s(&body["output"]["text"]))]),
            _ => None,
        }
    } else { None };
    Ok(ParsedEvent { seq: v["seq"].as_i64().unwrap_or(0), turn: v["turn"].as_i64().unwrap_or(0), kind, item_id: v["id"].as_str().unwrap_or("").to_string(), state, fts })
}

// ---------- frame codec ----------
fn put_str(out: &mut Vec<u8>, s: &str) { out.extend_from_slice(&(s.len() as u32).to_le_bytes()); out.extend_from_slice(s.as_bytes()); }
pub fn encode_frame_raw(evs: &[StoredEvent]) -> Vec<u8> {
    let mut out = Vec::new();
    for e in evs {
        out.extend_from_slice(&e.seq.to_le_bytes()); out.extend_from_slice(&e.turn.to_le_bytes()); out.extend_from_slice(&e.format_version.to_le_bytes());
        put_str(&mut out, &e.kind); put_str(&mut out, &e.item_id); put_str(&mut out, &e.encoding); put_str(&mut out, &e.body);
    }
    out
}
pub fn decode_frame_raw(mut b: &[u8]) -> Res<Vec<StoredEvent>> {
    fn i64_(b: &mut &[u8]) -> Res<i64> { if b.len() < 8 { return Err("short frame".into()); } let v = i64::from_le_bytes(b[..8].try_into()?); *b = &b[8..]; Ok(v) }
    fn str_(b: &mut &[u8]) -> Res<String> { if b.len() < 4 { return Err("short frame".into()); } let n = u32::from_le_bytes(b[..4].try_into()?) as usize; *b = &b[4..];
        if b.len() < n { return Err("short frame".into()); } let s = String::from_utf8(b[..n].to_vec())?; *b = &b[n..]; Ok(s) }
    let mut out = Vec::new();
    while !b.is_empty() {
        let seq = i64_(&mut b)?; let turn = i64_(&mut b)?; let format_version = i64_(&mut b)?;
        let kind = str_(&mut b)?; let item_id = str_(&mut b)?; let encoding = str_(&mut b)?; let body = str_(&mut b)?;
        out.push(StoredEvent { seq, turn, kind, item_id, format_version, encoding, body });
    }
    Ok(out)
}

#[derive(Debug, Clone)]
struct SegRow { frame_no: i64, first_seq: i64, last_seq: i64, file_offset: i64, compressed_len: i64, raw_len: i64 }

fn read_event_row(r: &rusqlite::Row) -> rusqlite::Result<StoredEvent> {
    Ok(StoredEvent { seq: r.get(0)?, turn: r.get(1)?, kind: r.get(2)?, item_id: r.get(3)?, format_version: r.get(4)?, encoding: r.get(5)?, body: r.get(6)? })
}

impl Store {
    pub fn open(db: &Path, segment_dir: &Path, opts: StoreOptions) -> Res<Store> {
        std::fs::create_dir_all(segment_dir)?;
        let conn = Connection::open(db)?;
        conn.busy_timeout(std::time::Duration::from_secs(30))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", match opts.sync { SyncMode::Normal => "NORMAL", SyncMode::Full => "FULL" })?;
        // Attribution toggles for check 7 only (not part of the design).
        if let Ok(v) = std::env::var("TS_AUTOCKPT") { conn.pragma_update(None, "wal_autocheckpoint", v.parse::<i64>()?)?; }
        if std::env::var("TS_FULLFSYNC").is_ok() { conn.pragma_update(None, "fullfsync", "ON")?; conn.pragma_update(None, "checkpoint_fullfsync", "ON")?; }
        conn.execute_batch(SCHEMA)?;
        conn.execute_batch(if opts.items_body_copy { INDEX_SCHEMA_BODY_COPY } else { INDEX_SCHEMA })?;
        if let Ok(v) = std::env::var("TS_FTS_AUTOMERGE") { conn.execute("INSERT INTO fts(fts, rank) VALUES('automerge', ?1)", [v.parse::<i64>()?])?; }
        if let Ok(v) = std::env::var("TS_FTS_CRISISMERGE") { conn.execute("INSERT INTO fts(fts, rank) VALUES('crisismerge', ?1)", [v.parse::<i64>()?])?; }
        Ok(Store { conn, segment_dir: segment_dir.to_path_buf(), seal_fail_point: None, items_body_copy: opts.items_body_copy })
    }

    pub fn segment_path(&self, session: &str) -> PathBuf { self.segment_dir.join(format!("{session}.seg")) }

    fn last_seq_tx(tx: &Connection, session: &str) -> Res<i64> {
        let hot: Option<i64> = tx.query_row("SELECT max(seq) FROM events WHERE session=?1", [session], |r| r.get(0))?;
        let cold: Option<i64> = tx.query_row("SELECT max(last_seq) FROM segments WHERE session=?1", [session], |r| r.get(0))?;
        Ok(hot.unwrap_or(0).max(cold.unwrap_or(0)))
    }
    pub fn last_seq(&self, session: &str) -> Res<i64> {
        let tx = self.conn.unchecked_transaction()?; let v = Self::last_seq_tx(&tx, session)?; tx.commit()?; Ok(v)
    }

    /// One append = one transaction: event row + items upsert + FTS insert (finished items).
    pub fn append(&mut self, session: &str, line: &str) -> Res<i64> {
        let p = parse_event_line(line)?;
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let seq = Self::last_seq_tx(&tx, session)? + 1;
        tx.prepare_cached("INSERT INTO events(session,seq,turn,kind,item_id,format_version,encoding,body) VALUES(?1,?2,?3,?4,?5,1,'json',?6)")?
            .execute(params![session, seq, p.turn, p.kind, p.item_id, line])?;
        Self::apply_index_effects(&tx, session, seq, &p, line, self.items_body_copy)?;
        tx.commit()?;
        Ok(seq)
    }

    pub fn apply_index_effects(tx: &Connection, session: &str, seq: i64, p: &ParsedEvent, line: &str, body_copy: bool) -> Res<()> {
        if body_copy {
            tx.prepare_cached("INSERT INTO items(session,item_id,place,turn,kind,state,latest_seq,body) VALUES(?1,?2,(SELECT coalesce(max(place),0)+1 FROM items WHERE session=?1),?3,?4,?5,?6,?7)
              ON CONFLICT(session,item_id) DO UPDATE SET turn=excluded.turn, kind=excluded.kind, state=excluded.state, latest_seq=excluded.latest_seq, body=excluded.body")?
              .execute(params![session, p.item_id, p.turn, p.kind, p.state, seq, line])?;
        } else {
            tx.prepare_cached("INSERT INTO items(session,item_id,place,turn,kind,state,latest_seq) VALUES(?1,?2,(SELECT coalesce(max(place),0)+1 FROM items WHERE session=?1),?3,?4,?5,?6)
              ON CONFLICT(session,item_id) DO UPDATE SET turn=excluded.turn, kind=excluded.kind, state=excluded.state, latest_seq=excluded.latest_seq")?
              .execute(params![session, p.item_id, p.turn, p.kind, p.state, seq])?;
        }
        if let Some(cols) = p.fts.as_ref().filter(|_| std::env::var_os("TS_NO_FTS").is_none()) {
            tx.prepare_cached("INSERT INTO fts_map(session,seq) VALUES(?1,?2)")?.execute(params![session, seq])?;
            let rowid = tx.last_insert_rowid();
            tx.prepare_cached("INSERT INTO fts(rowid,user_text,reply_text,tool_text) VALUES(?1,?2,?3,?4)")?.execute(params![rowid, cols[0], cols[1], cols[2]])?;
        }
        Ok(())
    }

    fn read_frame(&self, session: &str, s: &SegRow) -> Res<Vec<StoredEvent>> {
        let mut f = File::open(self.segment_path(session))?;
        f.seek(SeekFrom::Start(s.file_offset as u64))?;
        let mut buf = vec![0u8; s.compressed_len as usize];
        f.read_exact(&mut buf)?;
        let raw = zstd::bulk::decompress(&buf, s.raw_len as usize)?;
        if raw.len() as i64 != s.raw_len { return Err("raw_len mismatch".into()); }
        let evs = decode_frame_raw(&raw)?;
        if evs.first().map(|e| e.seq) != Some(s.first_seq) || evs.last().map(|e| e.seq) != Some(s.last_seq) { return Err("frame seq range mismatch".into()); }
        Ok(evs)
    }

    fn segs_after(tx: &Connection, session: &str, after: i64) -> Res<Vec<SegRow>> {
        let mut st = tx.prepare_cached("SELECT frame_no,first_seq,last_seq,file_offset,compressed_len,raw_len FROM segments WHERE session=?1 AND last_seq>?2 ORDER BY first_seq")?;
        let rows = st.query_map(params![session, after], |r| Ok(SegRow { frame_no: r.get(0)?, first_seq: r.get(1)?, last_seq: r.get(2)?, file_offset: r.get(3)?, compressed_len: r.get(4)?, raw_len: r.get(5)? }))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Events with seq > after, in order, across cold then hot, inside one read snapshot.
    pub fn read_after(&self, session: &str, after: i64, limit: usize) -> Res<Vec<StoredEvent>> {
        // Negative control: TS_NO_SNAPSHOT=1 runs the cold and hot queries in separate implicit snapshots.
        let no_snapshot = std::env::var("TS_NO_SNAPSHOT").is_ok();
        let tx = if no_snapshot { None } else { Some(self.conn.unchecked_transaction()?) };
        let tx_conn: &Connection = match &tx { Some(t) => t, None => &self.conn };
        let tx = tx_conn;
        let mut out = Vec::new();
        let mut cursor = after;
        for s in Self::segs_after(&tx, session, after)? {
            if out.len() >= limit { break; }
            for e in self.read_frame(session, &s)? { if e.seq > cursor && out.len() < limit { cursor = e.seq; out.push(e); } }
        }
        if out.len() < limit {
            let mut st = tx.prepare_cached("SELECT seq,turn,kind,item_id,format_version,encoding,body FROM events WHERE session=?1 AND seq>?2 ORDER BY seq LIMIT ?3")?;
            for e in st.query_map(params![session, cursor, (limit - out.len()) as i64], read_event_row)? { out.push(e?); }
        }
        Ok(out)
    }

    fn event_at(&self, tx: &Connection, session: &str, seq: i64, cache: &mut HashMap<i64, Vec<StoredEvent>>) -> Res<Option<StoredEvent>> {
        let hot = tx.prepare_cached("SELECT seq,turn,kind,item_id,format_version,encoding,body FROM events WHERE session=?1 AND seq=?2")?
            .query_row(params![session, seq], read_event_row).optional()?;
        if hot.is_some() { return Ok(hot); }
        let seg = tx.prepare_cached("SELECT frame_no,first_seq,last_seq,file_offset,compressed_len,raw_len FROM segments WHERE session=?1 AND last_seq>=?2 ORDER BY last_seq LIMIT 1")?
            .query_row(params![session, seq], |r| Ok(SegRow { frame_no: r.get(0)?, first_seq: r.get(1)?, last_seq: r.get(2)?, file_offset: r.get(3)?, compressed_len: r.get(4)?, raw_len: r.get(5)? })).optional()?;
        let Some(seg) = seg else { return Ok(None) };
        if seg.first_seq > seq { return Ok(None); }
        if !cache.contains_key(&seg.frame_no) { let evs = self.read_frame(session, &seg)?; cache.insert(seg.frame_no, evs); }
        Ok(cache[&seg.frame_no].iter().find(|e| e.seq == seq).cloned())
    }

    pub fn read_item(&self, session: &str, item_id: &str) -> Res<Option<String>> {
        let tx = self.conn.unchecked_transaction()?;
        let seq: Option<i64> = tx.query_row("SELECT latest_seq FROM items WHERE session=?1 AND item_id=?2", params![session, item_id], |r| r.get(0)).optional()?;
        let out = match seq { Some(s) => self.event_at(&tx, session, s, &mut HashMap::new())?.map(|e| e.body), None => None };
        tx.commit()?;
        Ok(out)
    }

    /// Items by place with the body of their latest event.
    pub fn page(&self, session: &str, from_place: i64, count: i64) -> Res<Vec<(i64, String, String)>> {
        let tx = self.conn.unchecked_transaction()?;
        let rows: Vec<(i64, String, i64)> = tx.prepare_cached("SELECT place,item_id,latest_seq FROM items WHERE session=?1 AND place>=?2 ORDER BY place LIMIT ?3")?
            .query_map(params![session, from_place, count], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
        let mut cache = HashMap::new();
        let mut out = Vec::with_capacity(rows.len());
        for (place, id, seq) in rows {
            let e = self.event_at(&tx, session, seq, &mut cache)?.ok_or("item points at missing event")?;
            out.push((place, id, e.body));
        }
        tx.commit()?;
        Ok(out)
    }

    /// words: AND of quoted tokens; columns: optional column filter.
    pub fn search(&self, words: &[&str], columns: &[&str]) -> Res<Vec<(String, i64)>> {
        let expr = words.iter().map(|w| format!("\"{}\"", w.replace('"', "\"\""))).collect::<Vec<_>>().join(" AND ");
        let q = if columns.is_empty() { expr } else { format!("{{{}}} : ({})", columns.join(" "), expr) };
        let mut st = self.conn.prepare_cached("SELECT m.session, m.seq FROM fts JOIN fts_map m ON m.rowid = fts.rowid WHERE fts MATCH ?1 ORDER BY m.session, m.seq")?;
        let r = st.query_map([q], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<Vec<_>, _>>()?;
        Ok(r)
    }

    /// Seal the oldest run of whole hot turns (never the newest turn) into one zstd-3 frame.
    /// target_raw: keep adding whole turns until the frame's raw size reaches this (0 = one turn per frame).
    pub fn seal_once(&mut self, session: &str, target_raw: usize) -> Res<Option<SealOutcome>> {
        // read phase (own snapshot)
        let (evs, end, frame_no) = {
            let tx = self.conn.unchecked_transaction()?;
            let newest_turn: Option<i64> = tx.query_row("SELECT turn FROM events WHERE session=?1 ORDER BY seq DESC LIMIT 1", [session], |r| r.get(0)).optional()?;
            let Some(newest_turn) = newest_turn else { return Ok(None) };
            let cutoff: i64 = tx.query_row("SELECT min(seq) FROM events WHERE session=?1 AND turn=?2", params![session, newest_turn], |r| r.get(0))?;
            let mut st = tx.prepare("SELECT seq,turn,kind,item_id,format_version,encoding,body FROM events WHERE session=?1 AND seq<?2 ORDER BY seq")?;
            let candidates: Vec<StoredEvent> = st.query_map(params![session, cutoff], read_event_row)?.collect::<Result<_, _>>()?;
            drop(st);
            if candidates.is_empty() { return Ok(None) }
            let mut take = 0; let mut raw = 0usize;
            while take < candidates.len() {
                let t = candidates[take].turn;
                while take < candidates.len() && candidates[take].turn == t { raw += candidates[take].body.len() + 64; take += 1; }
                if raw >= target_raw { break; }
            }
            let evs: Vec<StoredEvent> = candidates[..take].to_vec();
            let last: Option<(i64, i64, i64, i64)> = tx.query_row("SELECT frame_no,last_seq,file_offset,compressed_len FROM segments WHERE session=?1 ORDER BY frame_no DESC LIMIT 1", [session], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).optional()?;
            let (end, frame_no, last_seq) = match last { Some((f, ls, o, l)) => ((o + l) as u64, f + 1, ls), None => (0, 1, 0) };
            if evs[0].seq != last_seq + 1 { return Err(format!("hot/cold not contiguous: first hot {} last cold {}", evs[0].seq, last_seq).into()); }
            for w in evs.windows(2) { if w[1].seq != w[0].seq + 1 { return Err("gap in hot run".into()); } }
            tx.commit()?;
            (evs, end, frame_no)
        };
        let raw = encode_frame_raw(&evs);
        let comp = zstd::bulk::compress(&raw, 3)?;
        // write frame: truncate to last indexed end (drops any unindexed garbage), append, fsync
        let path = self.segment_path(session);
        let mut f = OpenOptions::new().create(true).read(true).write(true).open(&path)?;
        let file_len = f.metadata()?.len();
        let garbage = file_len.saturating_sub(end);
        if file_len < end { return Err(format!("segment file shorter ({file_len}) than indexed end ({end})").into()); }
        f.set_len(end)?;
        f.seek(SeekFrom::Start(end))?;
        if self.seal_fail_point == Some(SealFailPoint::PartialFrame) { f.write_all(&comp[..comp.len() / 2])?; std::process::abort(); }
        f.write_all(&comp)?;
        if self.seal_fail_point == Some(SealFailPoint::BeforeFsync) { std::process::abort(); }
        f.sync_all()?;
        if self.seal_fail_point == Some(SealFailPoint::BeforeCommit) { std::process::abort(); }
        let (first_seq, last_seq) = (evs[0].seq, evs[evs.len() - 1].seq);
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("INSERT INTO segments(session,frame_no,first_seq,last_seq,file_offset,compressed_len,raw_len,encoding) VALUES(?1,?2,?3,?4,?5,?6,?7,'zstd3')",
            params![session, frame_no, first_seq, last_seq, end as i64, comp.len() as i64, raw.len() as i64])?;
        let n = tx.execute("DELETE FROM events WHERE session=?1 AND seq BETWEEN ?2 AND ?3", params![session, first_seq, last_seq])?;
        if n != evs.len() { return Err(format!("deleted {n} rows, expected {}", evs.len()).into()); }
        tx.commit()?;
        if self.seal_fail_point == Some(SealFailPoint::AfterCommit) { std::process::abort(); }
        Ok(Some(SealOutcome { frame_no, first_seq, last_seq, compressed_len: comp.len() as i64, raw_len: raw.len() as i64, truncated_garbage_bytes: garbage }))
    }

    pub fn seal_all(&mut self, session: &str, target_raw: usize) -> Res<usize> {
        let mut n = 0; while self.seal_once(session, target_raw)?.is_some() { n += 1; } Ok(n)
    }

    pub fn sessions(&self) -> Res<Vec<String>> {
        let mut st = self.conn.prepare("SELECT session FROM events UNION SELECT session FROM segments ORDER BY 1")?;
        let r = st.query_map([], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?; Ok(r)
    }

    pub fn items(&self, session: &str) -> Res<Vec<ItemRow>> {
        let mut st = self.conn.prepare_cached("SELECT item_id,place,turn,kind,state,latest_seq FROM items WHERE session=?1 ORDER BY place")?;
        let r = st.query_map([session], |r| Ok(ItemRow { item_id: r.get(0)?, place: r.get(1)?, turn: r.get(2)?, kind: r.get(3)?, state: r.get(4)?, latest_seq: r.get(5)? }))?.collect::<Result<Vec<_>, _>>()?;
        Ok(r)
    }

    /// Drop items + FTS and rebuild them from the log across both tiers.
    pub fn rebuild_index(&mut self) -> Res<()> {
        let sessions = self.sessions()?;
        self.conn.execute_batch("DROP TABLE items; DROP TABLE fts; DROP TABLE fts_map;")?;
        self.conn.execute_batch(INDEX_SCHEMA)?;
        for s in sessions {
            let mut after = 0;
            loop {
                let evs = self.read_after(&s, after, 2000)?;
                if evs.is_empty() { break; }
                let tx: Transaction = self.conn.transaction()?;
                for e in &evs { let p = parse_event_line(&e.body)?; Self::apply_index_effects(&tx, &s, e.seq, &p, &e.body, false)?; after = e.seq; }
                tx.commit()?;
            }
        }
        Ok(())
    }
}
