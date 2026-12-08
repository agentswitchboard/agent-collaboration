//! x5 spike: what the full-text index holds (scope) and when it is written (timing).
//! Prints counts, sizes, times and pass/fail only; never session text or sampled words.
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
type Inputs = BTreeMap<String, Vec<String>>;

// ---------------------------------------------------------------- scopes

#[derive(Clone, Copy, Debug, PartialEq)]
enum IndexScope {
    /// No search index at all.
    S0,
    /// user_message + agent_message text.
    S1,
    /// S1 + tool name + capped "what it was asked" string from body.input.raw.
    S2,
    /// S2 + output.text.
    S3,
    /// Reference only: exactly what x2 indexed (name + whole input.raw + output.text, no cap).
    S3x2,
}
impl IndexScope {
    fn parse(s: &str) -> IndexScope {
        match s { "S0" => IndexScope::S0, "S1" => IndexScope::S1, "S2" => IndexScope::S2, "S3" => IndexScope::S3, "S3x2" => IndexScope::S3x2, _ => panic!("scope {s}") }
    }
    fn has_index(self) -> bool { self != IndexScope::S0 }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum IndexTiming {
    /// FTS insert inside the event transaction.
    Same,
    /// Separate batch transaction every 100 ms of wall time or 64 pending events.
    Batch,
    /// Batch only when no event arrived for 500 ms, and at end of input.
    Idle,
    /// Variant of Idle for a replay without real gaps: assume >= 500 ms idle before each new user turn.
    IdleAtTurn,
}
impl IndexTiming {
    fn parse(s: &str) -> IndexTiming {
        match s { "same" => IndexTiming::Same, "batch" => IndexTiming::Batch, "idle" => IndexTiming::Idle, "idle-turn" => IndexTiming::IdleAtTurn, _ => panic!("timing {s}") }
    }
}

/// Fields used for the S2 "what it was asked" string, taken from body.input.raw (an object, or a string holding a JSON object).
/// A raw value that is a plain (non-JSON) string is used whole: in this input that is Codex `exec` (the code-mode script/command).
const ASKED_FIELDS: [&str; 12] = ["command", "cmd", "file_path", "notebook_path", "path", "paths", "glob_pattern", "target_directory", "pattern", "glob", "query", "url"];
const ASKED_CAP_BYTES: usize = 2048;

fn cap_utf8(s: &str, cap: usize) -> &str {
    if s.len() <= cap { return s; }
    let mut end = cap; while !s.is_char_boundary(end) { end -= 1; } &s[..end]
}

fn value_text(v: &Value) -> String {
    match v { Value::String(s) => s.clone(), Value::Null => String::new(), o => o.to_string() }
}

fn tool_asked_string(raw: &Value) -> String {
    let parsed;
    let raw = match raw {
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(v @ Value::Object(_)) => { parsed = v; &parsed }
            _ => return cap_utf8(s, ASKED_CAP_BYTES).to_string(),
        },
        other => other,
    };
    let Value::Object(fields) = raw else { return String::new() };
    let mut parts: Vec<String> = Vec::new();
    for name in ASKED_FIELDS {
        match fields.get(name) {
            Some(Value::String(s)) => parts.push(s.clone()),
            Some(Value::Array(a)) => parts.push(a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" ")),
            _ => {}
        }
    }
    cap_utf8(&parts.join(" "), ASKED_CAP_BYTES).to_string()
}

struct ParsedEvent { turn: i64, kind: String, item_id: String, state: String, search_columns: Option<[String; 3]> }

fn parse_event(line: &str, scope: IndexScope) -> ParsedEvent {
    let v: Value = serde_json::from_str(line).expect("event json");
    let kind = v["kind"].as_str().unwrap_or("").to_string();
    let state = v["state"].as_str().unwrap_or("").to_string();
    let body = &v["body"];
    let search_columns = if state != "finished" || !scope.has_index() { None } else {
        match (kind.as_str(), scope) {
            ("user_message", _) => Some([value_text(&body["text"]), String::new(), String::new()]),
            ("agent_message", _) => Some([String::new(), value_text(&body["text"]), String::new()]),
            ("tool_call", IndexScope::S2) => Some([String::new(), String::new(), format!("{} {}", value_text(&body["name"]), tool_asked_string(&body["input"]["raw"]))]),
            ("tool_call", IndexScope::S3) => Some([String::new(), String::new(), format!("{} {} {}", value_text(&body["name"]), tool_asked_string(&body["input"]["raw"]), value_text(&body["output"]["text"]))]),
            ("tool_call", IndexScope::S3x2) => Some([String::new(), String::new(), format!("{} {} {}", value_text(&body["name"]), value_text(&body["input"]["raw"]), value_text(&body["output"]["text"]))]),
            _ => None,
        }
    };
    ParsedEvent { turn: v["turn"].as_i64().unwrap_or(0), kind, item_id: v["id"].as_str().unwrap_or("").to_string(), state, search_columns }
}

// ---------------------------------------------------------------- store

const LOG_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS events(session TEXT NOT NULL, seq INTEGER NOT NULL, turn INTEGER NOT NULL, kind TEXT NOT NULL,
  item_id TEXT NOT NULL, format_version INTEGER NOT NULL, encoding TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY(session, seq));
CREATE TABLE IF NOT EXISTS items(session TEXT NOT NULL, item_id TEXT NOT NULL, place INTEGER NOT NULL, turn INTEGER NOT NULL, kind TEXT NOT NULL,
  state TEXT NOT NULL, latest_seq INTEGER NOT NULL, PRIMARY KEY(session, item_id));
CREATE UNIQUE INDEX IF NOT EXISTS items_by_place ON items(session, place);
";
fn search_schema(contentless_delete: bool) -> String {
    format!("CREATE VIRTUAL TABLE IF NOT EXISTS fts USING fts5(user_text, reply_text, tool_text, content=''{});
CREATE TABLE IF NOT EXISTS fts_map(rowid INTEGER PRIMARY KEY, session TEXT NOT NULL, seq INTEGER NOT NULL, UNIQUE(session, seq));
CREATE TABLE IF NOT EXISTS search_progress(session TEXT PRIMARY KEY, indexed_through_seq INTEGER NOT NULL);",
        if contentless_delete { ", contentless_delete=1" } else { "" })
}

struct PendingSearchRow { session: String, seq: i64, columns: [String; 3], appended_at: Instant, append_ordinal: u64 }

#[derive(Default)]
struct TimingStats {
    event_tx_us: Vec<f64>,
    /// event tx + any batch the same call ran (what the caller waits for).
    caller_us: Vec<f64>,
    batch_tx_us: Vec<f64>,
    batch_rows: Vec<f64>,
    lag_events: Vec<f64>,
    lag_ms: Vec<f64>,
}

struct SearchStore {
    conn: Connection,
    scope: IndexScope,
    timing: IndexTiming,
    delete_replaced: bool,
    pending: Vec<PendingSearchRow>,
    /// sessions appended to since the last batch, with their newest seq.
    touched_since_batch: HashMap<String, i64>,
    last_batch_at: Instant,
    last_event_at: Instant,
    appended: u64,
    stats: TimingStats,
}

fn open_conn(db: &Path) -> Res<Connection> {
    let conn = Connection::open(db)?;
    conn.busy_timeout(Duration::from_secs(30))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    Ok(conn)
}

impl SearchStore {
    fn open(db: &Path, scope: IndexScope, timing: IndexTiming, contentless_delete: bool) -> Res<SearchStore> {
        let conn = open_conn(db)?;
        conn.execute_batch(LOG_SCHEMA)?;
        if scope.has_index() { conn.execute_batch(&search_schema(contentless_delete))?; }
        Ok(SearchStore { conn, scope, timing, delete_replaced: contentless_delete, pending: Vec::new(), touched_since_batch: HashMap::new(),
            last_batch_at: Instant::now(), last_event_at: Instant::now(), appended: 0, stats: TimingStats::default() })
    }

    fn last_seq(&self, session: &str) -> Res<i64> {
        Ok(self.conn.query_row("SELECT coalesce(max(seq),0) FROM events WHERE session=?1", [session], |r| r.get(0))?)
    }

    fn insert_search_row(tx: &Connection, session: &str, seq: i64, columns: &[String; 3]) -> Res<()> {
        tx.prepare_cached("INSERT INTO fts_map(session,seq) VALUES(?1,?2)")?.execute(params![session, seq])?;
        let rowid = tx.last_insert_rowid();
        tx.prepare_cached("INSERT INTO fts(rowid,user_text,reply_text,tool_text) VALUES(?1,?2,?3,?4)")?.execute(params![rowid, columns[0], columns[1], columns[2]])?;
        Ok(())
    }

    /// Append one event. Returns the seq. Runs any batch this call triggers (timed separately).
    fn append(&mut self, session: &str, line: &str) -> Res<i64> {
        let parsed = parse_event(line, self.scope);
        let call_started = Instant::now();
        // An idle timer would have fired before this event arrived.
        let idle_due = match self.timing {
            IndexTiming::Idle => self.last_event_at.elapsed() >= Duration::from_millis(500),
            IndexTiming::IdleAtTurn => parsed.kind == "user_message" && parsed.turn > 1,
            _ => false,
        };
        if idle_due && (!self.pending.is_empty() || !self.touched_since_batch.is_empty()) { self.run_search_batch()?; }
        let event_started = Instant::now();
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let seq: i64 = tx.prepare_cached("SELECT coalesce(max(seq),0)+1 FROM events WHERE session=?1")?.query_row([session], |r| r.get(0))?;
        tx.prepare_cached("INSERT INTO events(session,seq,turn,kind,item_id,format_version,encoding,body) VALUES(?1,?2,?3,?4,?5,1,'json',?6)")?
            .execute(params![session, seq, parsed.turn, parsed.kind, parsed.item_id, line])?;
        let replaced_seq: Option<i64> = if self.delete_replaced {
            tx.prepare_cached("SELECT latest_seq FROM items WHERE session=?1 AND item_id=?2")?.query_row(params![session, parsed.item_id], |r| r.get(0)).optional()?
        } else { None };
        tx.prepare_cached("INSERT INTO items(session,item_id,place,turn,kind,state,latest_seq) VALUES(?1,?2,(SELECT coalesce(max(place),0)+1 FROM items WHERE session=?1),?3,?4,?5,?6)
              ON CONFLICT(session,item_id) DO UPDATE SET turn=excluded.turn, kind=excluded.kind, state=excluded.state, latest_seq=excluded.latest_seq")?
            .execute(params![session, parsed.item_id, parsed.turn, parsed.kind, parsed.state, seq])?;
        if let Some(old_seq) = replaced_seq {
            let old_rowid: Option<i64> = tx.prepare_cached("SELECT rowid FROM fts_map WHERE session=?1 AND seq=?2")?.query_row(params![session, old_seq], |r| r.get(0)).optional()?;
            if let Some(rowid) = old_rowid {
                tx.prepare_cached("DELETE FROM fts WHERE rowid=?1")?.execute([rowid])?;
                tx.prepare_cached("DELETE FROM fts_map WHERE rowid=?1")?.execute([rowid])?;
            }
        }
        if self.timing == IndexTiming::Same {
            if let Some(cols) = &parsed.search_columns { Self::insert_search_row(&tx, session, seq, cols)?; }
        }
        tx.commit()?;
        self.stats.event_tx_us.push(event_started.elapsed().as_secs_f64() * 1e6);
        self.appended += 1;
        self.last_event_at = Instant::now();
        if self.timing != IndexTiming::Same && self.scope.has_index() {
            if let Some(cols) = parsed.search_columns {
                self.pending.push(PendingSearchRow { session: session.to_string(), seq, columns: cols, appended_at: self.last_event_at, append_ordinal: self.appended });
            }
            self.touched_since_batch.insert(session.to_string(), seq);
            if self.timing == IndexTiming::Batch && (self.pending.len() >= 64 || self.last_batch_at.elapsed() >= Duration::from_millis(100)) {
                self.run_search_batch()?;
            }
        }
        self.stats.caller_us.push(call_started.elapsed().as_secs_f64() * 1e6);
        Ok(seq)
    }

    /// Insert every pending search row and advance search_progress, in one transaction.
    fn run_search_batch(&mut self) -> Res<()> {
        let started = Instant::now();
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for row in &self.pending { Self::insert_search_row(&tx, &row.session, row.seq, &row.columns)?; }
        for (session, seq) in &self.touched_since_batch {
            tx.prepare_cached("INSERT INTO search_progress(session,indexed_through_seq) VALUES(?1,?2) ON CONFLICT(session) DO UPDATE SET indexed_through_seq=excluded.indexed_through_seq")?
                .execute(params![session, seq])?;
        }
        tx.commit()?;
        let committed = Instant::now();
        self.stats.batch_tx_us.push((committed - started).as_secs_f64() * 1e6);
        self.stats.batch_rows.push(self.pending.len() as f64);
        for row in &self.pending {
            self.stats.lag_events.push((self.appended - row.append_ordinal) as f64);
            self.stats.lag_ms.push((committed - row.appended_at).as_secs_f64() * 1e3);
        }
        self.pending.clear();
        self.touched_since_batch.clear();
        self.last_batch_at = Instant::now();
        Ok(())
    }

    fn finish_input(&mut self) -> Res<()> {
        if self.timing != IndexTiming::Same && self.scope.has_index() && (!self.pending.is_empty() || !self.touched_since_batch.is_empty()) { self.run_search_batch()?; }
        Ok(())
    }

    /// After reopen: index every event above each session's search_progress, in one transaction.
    fn catch_up(&mut self) -> Res<usize> {
        let sessions: Vec<String> = self.conn.prepare("SELECT DISTINCT session FROM events ORDER BY 1")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut indexed = 0;
        for session in sessions {
            let from: i64 = tx.query_row("SELECT indexed_through_seq FROM search_progress WHERE session=?1", [&session], |r| r.get(0)).optional()?.unwrap_or(0);
            let rows: Vec<(i64, String)> = tx.prepare_cached("SELECT seq, body FROM events WHERE session=?1 AND seq>?2 ORDER BY seq")?
                .query_map(params![session, from], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
            let Some(last) = rows.last().map(|r| r.0) else { continue };
            for (seq, body) in &rows {
                if let Some(cols) = parse_event(body, self.scope).search_columns { Self::insert_search_row(&tx, &session, *seq, &cols)?; indexed += 1; }
            }
            tx.execute("INSERT INTO search_progress(session,indexed_through_seq) VALUES(?1,?2) ON CONFLICT(session) DO UPDATE SET indexed_through_seq=excluded.indexed_through_seq", params![session, last])?;
        }
        tx.commit()?;
        Ok(indexed)
    }
}

// ---------------------------------------------------------------- helpers

fn load_inputs(dir: &Path) -> Inputs {
    let mut m = BTreeMap::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.extension().map(|x| x == "jsonl").unwrap_or(false) {
            let name = p.file_stem().unwrap().to_string_lossy().to_string();
            m.insert(name, std::fs::read_to_string(&p).unwrap().lines().map(|s| s.to_string()).collect());
        }
    }
    m
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 { let mut x = self.0; x ^= x << 13; x ^= x >> 7; x ^= x << 17; self.0 = x; x }
    fn below(&mut self, n: u64) -> u64 { self.next() % n.max(1) }
}

fn fresh_dir(root: &Path, name: &str) -> PathBuf { let d = root.join(name); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap(); d }
fn pct(v: &[f64], p: f64) -> f64 { if v.is_empty() { return f64::NAN; } let mut s = v.to_vec(); s.sort_by(|a, b| a.partial_cmp(b).unwrap()); s[((s.len() as f64 * p) as usize).min(s.len() - 1)] }
fn file_size(p: &Path) -> u64 { std::fs::metadata(p).map(|m| m.len()).unwrap_or(0) }
fn loadavg() -> String { String::from_utf8_lossy(&Command::new("sysctl").args(["-n", "vm.loadavg"]).output().unwrap().stdout).trim().to_string() }

fn replay(store: &mut SearchStore, inputs: &Inputs) {
    for (session, lines) in inputs {
        let start = store.last_seq(session).unwrap() as usize;
        for (i, line) in lines.iter().enumerate().skip(start) { let seq = store.append(session, line).unwrap(); assert_eq!(seq, i as i64 + 1); }
    }
    store.finish_input().unwrap();
}

/// Bytes per table/index from dbstat, grouped: search (fts shadow tables + fts_map + search_progress) vs the rest.
fn dbstat_bytes(conn: &Connection) -> BTreeMap<String, i64> {
    conn.prepare("SELECT name, sum(pgsize) FROM dbstat GROUP BY name").unwrap()
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).unwrap().collect::<Result<_, _>>().unwrap()
}
fn search_bytes(stat: &BTreeMap<String, i64>) -> (i64, i64) {
    let fts: i64 = stat.iter().filter(|(k, _)| k.starts_with("fts_") && !k.starts_with("fts_map")).map(|(_, v)| v).sum();
    let map: i64 = stat.iter().filter(|(k, _)| k.starts_with("fts_map") || k.contains("autoindex_fts_map")).map(|(_, v)| v).sum();
    (fts, map)
}

// ---------------------------------------------------------------- part 1 + 2: timed loads

fn timed_load(inputs: &Inputs, root: &Path, scope: IndexScope, timing: IndexTiming, run: usize, measure_size: bool) {
    let dir = fresh_dir(root, "load");
    let db = dir.join("db.sqlite");
    let mut store = SearchStore::open(&db, scope, timing, false).unwrap();
    let t0 = Instant::now();
    replay(&mut store, inputs);
    let secs = t0.elapsed().as_secs_f64();
    let s = &store.stats;
    let rows: i64 = if scope.has_index() { store.conn.query_row("SELECT count(*) FROM fts_map", [], |r| r.get(0)).unwrap() } else { 0 };
    let mut line = format!("LOAD scope={scope:?} timing={timing:?} run={run} appends={} secs={secs:.1} indexed_rows={rows} event_tx_us p50={:.0} p99={:.0} max={:.0} caller_us p50={:.0} p99={:.0} max={:.0}",
        s.event_tx_us.len(), pct(&s.event_tx_us, 0.5), pct(&s.event_tx_us, 0.99), pct(&s.event_tx_us, 1.0), pct(&s.caller_us, 0.5), pct(&s.caller_us, 0.99), pct(&s.caller_us, 1.0));
    line += &format!(" event_tx_p90_us={:.0} event_tx_over_1ms={} caller_p90_us={:.0} caller_over_1ms={}", pct(&s.event_tx_us, 0.9), s.event_tx_us.iter().filter(|x| **x > 1000.0).count(),
        pct(&s.caller_us, 0.9), s.caller_us.iter().filter(|x| **x > 1000.0).count());
    if timing != IndexTiming::Same {
        line += &format!(" batches={} batch_rows p50={:.0} max={:.0} batch_tx_us p50={:.0} p99={:.0} max={:.0} lag_events p50={:.0} p99={:.0} max={:.0} lag_ms p50={:.1} p99={:.1} max={:.1}",
            s.batch_tx_us.len(), pct(&s.batch_rows, 0.5), pct(&s.batch_rows, 1.0), pct(&s.batch_tx_us, 0.5), pct(&s.batch_tx_us, 0.99), pct(&s.batch_tx_us, 1.0),
            pct(&s.lag_events, 0.5), pct(&s.lag_events, 0.99), pct(&s.lag_events, 1.0), pct(&s.lag_ms, 0.5), pct(&s.lag_ms, 0.99), pct(&s.lag_ms, 1.0));
    }
    line += &format!(" loadavg={}", loadavg());
    println!("{line}");
    if measure_size {
        store.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
        let ckpt_bytes = file_size(&db);
        let (fts_b, map_b) = search_bytes(&dbstat_bytes(&store.conn));
        store.conn.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
        let vac_bytes = file_size(&db);
        let (fts_v, map_v) = search_bytes(&dbstat_bytes(&store.conn));
        println!("SIZE scope={scope:?} file_after_checkpoint={ckpt_bytes} file_after_vacuum={vac_bytes} dbstat_fts_shadow={fts_b} dbstat_fts_map={map_b} vacuumed_fts_shadow={fts_v} vacuumed_fts_map={map_v} indexed_rows={rows}");
    }
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- crash check (T-batch)

fn child_load(dir: &str, events: &str, scope: &str) {
    let inputs = load_inputs(Path::new(events));
    let mut store = SearchStore::open(&PathBuf::from(dir).join("db.sqlite"), IndexScope::parse(scope), IndexTiming::Batch, false).unwrap();
    store.catch_up().unwrap();
    replay(&mut store, &inputs);
    std::process::exit(0);
}

fn search_hits(conn: &Connection, fts: &str, map: &str, word: &str) -> BTreeSet<(String, i64)> {
    let q = format!("\"{}\"", word.replace('"', "\"\""));
    conn.prepare(&format!("SELECT m.session, m.seq FROM {fts} f JOIN {map} m ON m.rowid = f.rowid WHERE f.{} MATCH ?1", fts.rsplit('.').next().unwrap())).unwrap()
        .query_map([q], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap()
}

/// Returns failure strings; also (sessions trailing before catch-up, rows indexed by catch-up, total hits compared).
fn verify_after_kill(dir: &Path, inputs: &Inputs, scope: IndexScope, rng: &mut Rng) -> (Vec<String>, usize, usize, usize, usize) {
    let mut fails = Vec::new();
    let mut store = SearchStore::open(&dir.join("db.sqlite"), scope, IndexTiming::Batch, false).unwrap();
    let mut events_present = 0usize; let mut trailing_sessions = 0usize;
    for (session, lines) in inputs {
        // (a) seqs 1..max with no gap, bodies byte-identical to input
        let rows: Vec<(i64, String)> = store.conn.prepare("SELECT seq, body FROM events WHERE session=?1 ORDER BY seq").unwrap()
            .query_map([session], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap();
        for (i, (seq, body)) in rows.iter().enumerate() {
            if *seq != i as i64 + 1 { fails.push(format!("{session}: gap at {}", i + 1)); break; }
            if body != &lines[i] { fails.push(format!("{session}: body differs at {seq}")); break; }
        }
        events_present += rows.len();
        let max_seq = rows.last().map(|r| r.0).unwrap_or(0);
        // (b) progress never claims more than is indexed
        let progress: i64 = store.conn.query_row("SELECT indexed_through_seq FROM search_progress WHERE session=?1", [session], |r| r.get(0)).optional().unwrap().unwrap_or(0);
        if progress > max_seq { fails.push(format!("{session}: progress {progress} > max seq {max_seq}")); }
        if progress < max_seq { trailing_sessions += 1; }
        let mapped: BTreeSet<i64> = store.conn.prepare("SELECT seq FROM fts_map WHERE session=?1").unwrap().query_map([session], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
        let expected_through_progress: BTreeSet<i64> = rows.iter().filter(|(seq, body)| *seq <= progress && parse_event(body, scope).search_columns.is_some()).map(|r| r.0).collect();
        let mapped_through_progress: BTreeSet<i64> = mapped.iter().copied().filter(|s| *s <= progress).collect();
        if mapped_through_progress != expected_through_progress { fails.push(format!("{session}: indexed rows <= progress differ (expected {} got {})", expected_through_progress.len(), mapped_through_progress.len())); }
        if mapped.iter().any(|s| *s > progress) { fails.push(format!("{session}: fts_map has rows above progress")); }
    }
    let map_rowids: BTreeSet<i64> = store.conn.prepare("SELECT rowid FROM fts_map").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
    let fts_rowids: BTreeSet<i64> = store.conn.prepare("SELECT rowid FROM fts").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
    if map_rowids != fts_rowids { fails.push(format!("fts rowids ({}) != fts_map rowids ({})", fts_rowids.len(), map_rowids.len())); }
    // (c) catch-up once, then compare against a from-scratch rebuild
    let caught_up = store.catch_up().unwrap();
    store.conn.execute_batch("DROP TABLE IF EXISTS temp.rb_vocab; DROP TABLE IF EXISTS temp.rb_fts; DROP TABLE IF EXISTS temp.rb_map;
        CREATE VIRTUAL TABLE temp.rb_fts USING fts5(user_text, reply_text, tool_text, content='');
        CREATE TABLE temp.rb_map(rowid INTEGER PRIMARY KEY, session TEXT NOT NULL, seq INTEGER NOT NULL);
        CREATE VIRTUAL TABLE temp.rb_vocab USING fts5vocab(temp, rb_fts, 'row');").unwrap();
    {
        let tx = store.conn.unchecked_transaction().unwrap();
        let mut read = tx.prepare("SELECT session, seq, body FROM events ORDER BY session, seq").unwrap();
        let all: Vec<(String, i64, String)> = read.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().collect::<Result<_, _>>().unwrap();
        drop(read);
        for (session, seq, body) in all {
            if let Some(c) = parse_event(&body, scope).search_columns {
                tx.execute("INSERT INTO temp.rb_map(session,seq) VALUES(?1,?2)", params![session, seq]).unwrap();
                let rowid = tx.last_insert_rowid();
                tx.execute("INSERT INTO temp.rb_fts(rowid,user_text,reply_text,tool_text) VALUES(?1,?2,?3,?4)", params![rowid, c[0], c[1], c[2]]).unwrap();
            }
        }
        tx.commit().unwrap();
    }
    let live_pairs: BTreeSet<(String, i64)> = store.conn.prepare("SELECT session, seq FROM fts_map").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap();
    let rebuilt_pairs: BTreeSet<(String, i64)> = store.conn.prepare("SELECT session, seq FROM temp.rb_map").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap();
    if live_pairs != rebuilt_pairs { fails.push(format!("after catch-up indexed (session,seq) set {} != rebuild {}", live_pairs.len(), rebuilt_pairs.len())); }
    let vocab: Vec<String> = store.conn.prepare("SELECT term FROM temp.rb_vocab WHERE doc BETWEEN 2 AND 2000 AND length(term) >= 5").unwrap()
        .query_map([], |r| r.get(0)).unwrap().collect::<Result<Vec<String>, _>>().unwrap().into_iter().filter(|t| t.chars().all(|c| c.is_ascii_alphabetic())).collect();
    let mut hits_compared = 0;
    let mut words_compared = 0;
    if !vocab.is_empty() {
        for _ in 0..20 {
            let word = &vocab[rng.below(vocab.len() as u64) as usize];
            let live = search_hits(&store.conn, "main.fts", "main.fts_map", word);
            let rebuilt = search_hits(&store.conn, "temp.rb_fts", "temp.rb_map", word);
            hits_compared += rebuilt.len(); words_compared += 1;
            if live != rebuilt { fails.push(format!("word sample differs: live {} rebuilt {}", live.len(), rebuilt.len())); }
        }
    }
    for (session, _) in inputs {
        let max_seq = store.last_seq(session).unwrap();
        let progress: i64 = store.conn.query_row("SELECT indexed_through_seq FROM search_progress WHERE session=?1", [session], |r| r.get(0)).optional().unwrap().unwrap_or(0);
        if max_seq > 0 && progress != max_seq { fails.push(format!("{session}: after catch-up progress {progress} != max {max_seq}")); }
    }
    if words_compared < 20 { fails.push(format!("only {words_compared} words compared")); }
    store.conn.execute_batch("DROP TABLE temp.rb_vocab; DROP TABLE temp.rb_fts; DROP TABLE temp.rb_map;").unwrap();
    (fails, trailing_sessions, caught_up, hits_compared, events_present)
}

fn crash_check(inputs: &Inputs, root: &Path, events_dir: &Path, scope: IndexScope, kills_wanted: usize) {
    let exe = std::env::current_exe().unwrap();
    let mut rng = Rng(Instant::now().elapsed().as_nanos() as u64 ^ 0x9e3779b97f4a7c15 ^ ((std::process::id() as u64) << 20) | 1);
    let mut word_rng = Rng(0x5eed);
    let dir = fresh_dir(root, "crash");
    let total_in: usize = inputs.values().map(|v| v.len()).sum();
    let (mut kills, mut completed_loads) = (0, 0);
    let mut fails: Vec<String> = Vec::new();
    let (mut kills_with_trailing, mut caught_up_total, mut hits_total) = (0, 0, 0);
    let mut present_at_kill = Vec::new();
    while kills < kills_wanted {
        let mut child = Command::new(&exe).args(["child-load", dir.to_str().unwrap(), events_dir.to_str().unwrap(), &format!("{scope:?}")]).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(100 + rng.below(4000)));
        let killed = child.try_wait().unwrap().is_none();
        if killed { child.kill().unwrap(); kills += 1; } // std kill = SIGKILL on Unix
        let status = child.wait().unwrap();
        if !killed && !status.success() { fails.push(format!("child exited {status:?}")); }
        let (f, trailing, caught_up, hits, present) = verify_after_kill(&dir, inputs, scope, &mut word_rng);
        fails.extend(f);
        if killed { present_at_kill.push(present as f64); if trailing > 0 { kills_with_trailing += 1; } caught_up_total += caught_up; hits_total += hits; }
        if present == total_in { completed_loads += 1; let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap(); }
    }
    println!("CRASH scope={scope:?} {} sigkills={kills} kills_with_search_trailing_log={kills_with_trailing} rows_indexed_by_catch_up_total={caught_up_total} word_queries=20/kill hits_compared_total={hits_total} completed_loads_restarted={completed_loads} events_present_at_kill p50={:.0} max={:.0} of {total_in} failures={:?}",
        if fails.is_empty() { "PASS" } else { "FAIL" }, pct(&present_at_kill, 0.5), pct(&present_at_kill, 1.0), &fails[..fails.len().min(5)]);
    let _ = std::fs::remove_dir_all(&dir);
}


// ---------------------------------------------------------------- part 3: forgetting replaced text

fn fts_shadow_bytes(conn: &Connection) -> i64 { search_bytes(&dbstat_bytes(conn)).0 }

fn forget_check(inputs: &Inputs, root: &Path, scope: IndexScope, step: usize, rounds: usize) {
    let version: String = Connection::open_in_memory().unwrap().query_row("SELECT sqlite_version()", [], |r| r.get(0)).unwrap();
    let dir = fresh_dir(root, "forget");
    let db = dir.join("db.sqlite");
    let mut store = SearchStore::open(&db, scope, IndexTiming::Same, true).unwrap();
    replay(&mut store, inputs);
    let built_rows: i64 = store.conn.query_row("SELECT count(*) FROM fts_map", [], |r| r.get(0)).unwrap();
    store.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
    let size_built = fts_shadow_bytes(&store.conn);
    // Replacement set: every second finished message item (user/agent) across all sessions, in input order.
    let mut messages: Vec<(String, String, String, i64)> = Vec::new(); // session, item id, kind, seq
    for (session, lines) in inputs { for (i, l) in lines.iter().enumerate() {
        let p = parse_event(l, scope);
        if (p.kind == "user_message" || p.kind == "agent_message") && p.search_columns.is_some() { messages.push((session.clone(), p.item_id, p.kind, i as i64 + 1)); }
    } }
    let replaced: Vec<usize> = (0..messages.len()).step_by(step).collect();
    let replaced_keys: HashMap<(String, i64), usize> = replaced.iter().enumerate().map(|(n, &i)| ((messages[i].0.clone(), messages[i].3), n)).collect();
    // Test words: terms in exactly one indexed row, where that row is a replaced item.
    store.conn.execute_batch("CREATE VIRTUAL TABLE temp.vocab USING fts5vocab(main, fts, 'row');").unwrap();
    let singles: Vec<String> = store.conn.prepare("SELECT term FROM temp.vocab WHERE doc = 1 AND length(term) >= 6").unwrap()
        .query_map([], |r| r.get(0)).unwrap().collect::<Result<Vec<String>, _>>().unwrap().into_iter().filter(|t| t.chars().all(|c| c.is_ascii_lowercase())).collect();
    let mut rng = Rng(0xfeed);
    let mut old_words: Vec<String> = Vec::new();
    let mut old_word_owner: Vec<usize> = Vec::new(); // index into `messages` of the only item whose original body has the word
    let mut tries = 0;
    while old_words.len() < 50 && tries < 20000 && !singles.is_empty() {
        tries += 1;
        let w = &singles[rng.below(singles.len() as u64) as usize];
        let hits = search_hits(&store.conn, "main.fts", "main.fts_map", w);
        if hits.len() == 1 && replaced_keys.contains_key(hits.iter().next().unwrap()) && !old_words.contains(w) { old_words.push(w.clone()); old_word_owner.push(replaced[replaced_keys[hits.iter().next().unwrap()]]); }
    }
    store.conn.execute_batch("DROP TABLE temp.vocab;").unwrap();
    // Replace: new body text = the next message's text (a different item) + a unique marker word.
    let mut replace_us = Vec::new();
    let mut new_seq_by_marker: Vec<(String, String, i64)> = Vec::new();
    let mut earlier_markers: Vec<String> = Vec::new();
    for round in 0..rounds {
    earlier_markers.extend(new_seq_by_marker.drain(..).map(|m| m.0));
    for (n, &i) in replaced.iter().enumerate() {
        let (session, item_id, kind, seq) = &messages[i];
        let donor = &messages[(i + 1 + round) % messages.len()];
        let donor_line = &inputs[&donor.0][(donor.3 - 1) as usize];
        let donor_text = value_text(&serde_json::from_str::<Value>(donor_line).unwrap()["body"]["text"]);
        let old: Value = serde_json::from_str(&inputs[session][(*seq - 1) as usize]).unwrap();
        let marker = format!("zqreplacedmarker{n}r{round}x");
        let next_seq = store.last_seq(session).unwrap() + 1;
        let line = serde_json::json!({ "seq": next_seq, "id": item_id, "turn": old["turn"], "kind": kind, "state": "finished", "body": { "text": format!("{donor_text} {marker}") } }).to_string();
        let t = Instant::now();
        let got = store.append(session, &line).unwrap();
        replace_us.push(t.elapsed().as_secs_f64() * 1e6);
        assert_eq!(got, next_seq);
        new_seq_by_marker.push((marker, session.clone(), got));
    }
    }
    let mut earlier_markers_found = 0;
    for m in &earlier_markers { if !search_hits(&store.conn, "main.fts", "main.fts_map", m).is_empty() { earlier_markers_found += 1; } }
    let mut old_found = 0; let mut new_missing = 0;
    let replaced_set: BTreeSet<usize> = replaced.iter().copied().collect();
    let latest_seq_of = |conn: &Connection, idx: usize| -> (String, i64) { let (s, id, _, _) = &messages[idx];
        (s.clone(), conn.query_row("SELECT latest_seq FROM items WHERE session=?1 AND item_id=?2", params![s, id], |r| r.get(0)).unwrap()) };
    let expected_old_word_hits = |conn: &Connection, owner: usize| -> BTreeSet<(String, i64)> {
        let k = (owner + messages.len() * rounds - rounds) % messages.len();
        if replaced_set.contains(&k) { [latest_seq_of(conn, k)].into_iter().collect() } else { BTreeSet::new() } };
    let mut old_hits_unexpected = 0;
    for (w, &owner) in old_words.iter().zip(&old_word_owner) {
        let hits = search_hits(&store.conn, "main.fts", "main.fts_map", w);
        let (os, _, _, oseq) = &messages[owner]; let own_new = latest_seq_of(&store.conn, owner);
        if hits.contains(&(os.clone(), *oseq)) || hits.contains(&own_new) { old_found += 1; }
        if hits != expected_old_word_hits(&store.conn, owner) { old_hits_unexpected += 1; }
    }
    for (marker, session, seq) in &new_seq_by_marker {
        let hits = search_hits(&store.conn, "main.fts", "main.fts_map", marker);
        if hits.len() != 1 || !hits.contains(&(session.clone(), *seq)) { new_missing += 1; }
    }
    let final_rows: i64 = store.conn.query_row("SELECT count(*) FROM fts_map", [], |r| r.get(0)).unwrap();
    let integrity = store.conn.execute("INSERT INTO fts(fts, rank) VALUES('integrity-check', 0)", []).map(|_| "ok".to_string()).unwrap_or_else(|e| format!("error: {e}"));
    store.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
    let size_after_replace = fts_shadow_bytes(&store.conn);
    let t = Instant::now();
    store.conn.execute("INSERT INTO fts(fts) VALUES('optimize')", []).unwrap();
    let optimize_ms = t.elapsed().as_secs_f64() * 1e3;
    store.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
    let size_after_optimize = fts_shadow_bytes(&store.conn);
    let mut old_found_after_opt = 0;
    for (w, &owner) in old_words.iter().zip(&old_word_owner) {
        let hits = search_hits(&store.conn, "main.fts", "main.fts_map", w);
        let (os, _, _, oseq) = &messages[owner]; let own_new = latest_seq_of(&store.conn, owner);
        if hits.contains(&(os.clone(), *oseq)) || hits.contains(&own_new) || hits != expected_old_word_hits(&store.conn, owner) { old_found_after_opt += 1; }
    }
    // Fresh build of the same final state: index only each item's latest event, in input/log order, 2,000 rows per transaction.
    let fresh_db = dir.join("fresh.sqlite");
    let fresh = open_conn(&fresh_db).unwrap();
    fresh.execute_batch(&search_schema(true)).unwrap();
    {
        let latest: Vec<(String, i64, String)> = store.conn.prepare("SELECT e.session, e.seq, e.body FROM items i JOIN events e ON e.session=i.session AND e.seq=i.latest_seq ORDER BY e.session, e.seq").unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().collect::<Result<_, _>>().unwrap();
        for chunk in latest.chunks(2000) {
            let tx = fresh.unchecked_transaction().unwrap();
            for (session, seq, body) in chunk { if let Some(c) = parse_event(body, scope).search_columns { SearchStore::insert_search_row(&tx, session, *seq, &c).unwrap(); } }
            tx.commit().unwrap();
        }
    }
    let fresh_rows: i64 = fresh.query_row("SELECT count(*) FROM fts_map", [], |r| r.get(0)).unwrap();
    fresh.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
    let size_fresh = fts_shadow_bytes(&fresh);
    fresh.execute("INSERT INTO fts(fts) VALUES('optimize')", []).unwrap();
    fresh.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
    let size_fresh_optimized = fts_shadow_bytes(&fresh);
    let within = |a: i64, b: i64| ((a - b).abs() as f64) / (b as f64) <= 0.05;
    println!("FORGET sqlite_version={version} scope={scope:?} contentless_delete=1 built_rows={built_rows} replaced_items={} rounds={rounds} earlier_round_markers={} earlier_round_markers_found={earlier_markers_found} replacements={} replace_append_us p50={:.0} p99={:.0} max={:.0} old_only_words_tested={} old_words_still_found_in_their_item={old_found} old_word_hits_not_as_expected={old_hits_unexpected} new_marker_words={} new_marker_missing={new_missing} integrity_check={integrity} rows_after={final_rows} fresh_rows={fresh_rows} old_words_wrong_after_optimize={old_found_after_opt}",
        replaced.len(), earlier_markers.len(), replace_us.len(), pct(&replace_us, 0.5), pct(&replace_us, 0.99), pct(&replace_us, 1.0), old_words.len(), new_seq_by_marker.len());
    println!("FORGET_SIZE fts_shadow_bytes built={size_built} after_replace={size_after_replace} after_optimize={size_after_optimize} (optimize {optimize_ms:.0} ms) fresh_build={size_fresh} fresh_build_optimized={size_fresh_optimized} optimized_vs_fresh={:+.1}% {} optimized_vs_fresh_optimized={:+.1}% {}",
        (size_after_optimize - size_fresh) as f64 * 100.0 / size_fresh as f64, if within(size_after_optimize, size_fresh) { "WITHIN_5%" } else { "NOT_WITHIN_5%" },
        (size_after_optimize - size_fresh_optimized) as f64 * 100.0 / size_fresh_optimized as f64, if within(size_after_optimize, size_fresh_optimized) { "WITHIN_5%" } else { "NOT_WITHIN_5%" });
    drop(fresh); drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- main

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a[1] == "child-load" { child_load(&a[2], &a[3], &a[4]); }
    let events = PathBuf::from(&a[2]); let root = PathBuf::from(&a[3]);
    std::fs::create_dir_all(&root).unwrap();
    let inputs = load_inputs(&events);
    let bytes: usize = inputs.values().flatten().map(|l| l.len()).sum();
    println!("INPUT sessions={} events={} bytes={bytes} loadavg={}", inputs.len(), inputs.values().map(|v| v.len()).sum::<usize>(), loadavg());
    match a[1].as_str() {
        // load <scope> <timing> <run> [size]
        "load" => timed_load(&inputs, &root, IndexScope::parse(&a[4]), IndexTiming::parse(&a[5]), a[6].parse().unwrap(), a.get(7).map(|s| s == "size").unwrap_or(false)),
        "crash" => crash_check(&inputs, &root, &events, IndexScope::parse(&a[4]), a[5].parse().unwrap()),
        "forget" => forget_check(&inputs, &root, IndexScope::parse(&a[4]), a[5].parse().unwrap(), a[6].parse().unwrap()),
        "scope-stats" => {
            // indexed text bytes per scope and column (counts only)
            for scope in [IndexScope::S1, IndexScope::S2, IndexScope::S3, IndexScope::S3x2] {
                let (mut rows, mut b) = (0usize, [0usize; 3]);
                for l in inputs.values().flatten() { if let Some(c) = parse_event(l, scope).search_columns { rows += 1; for k in 0..3 { b[k] += c[k].len(); } } }
                println!("SCOPE_TEXT scope={scope:?} rows={rows} user_text_bytes={} reply_text_bytes={} tool_text_bytes={} total={}", b[0], b[1], b[2], b.iter().sum::<usize>());
            }
        }
        c => panic!("unknown command {c}"),
    }
}
