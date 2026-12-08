//! x6 spike: does the session event log share a SQLite file with the awaited "operations" writes, or get its own?
//! Usage: file_arrangement <A|B|C|D> <full|ff> <events_dir> <data_dir> <round>
//! Prints one JSON line of numbers. Never prints event content.
use rusqlite::{params, Connection, ErrorCode, TransactionBehavior};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

struct PreparedEvent { session: Arc<str>, seq: i64, turn: i64, kind: String, item_id: String, state: String, line: String }

enum Work {
    SaveEvent(PreparedEvent),
    AdmitOperation { operation_id: String },
    MarkOperationMaybeSent { operation_id: String },
}
/// A request plus the channel the waiting task blocks on until commit returns. Reply carries SQLITE_BUSY retries.
struct Request { work: Work, reply: SyncSender<u32> }

/// One writer thread's inbox. FIFO, or operations-first when `operations_first` is set (arrangement C).
struct WriterQueue { state: Mutex<(VecDeque<Request>, VecDeque<Request>, bool)>, ready: Condvar, operations_first: bool }
impl WriterQueue {
    fn new(operations_first: bool) -> Arc<Self> { Arc::new(Self { state: Mutex::new((VecDeque::new(), VecDeque::new(), false)), ready: Condvar::new(), operations_first }) }
    fn submit(&self, r: Request) {
        let mut g = self.state.lock().unwrap();
        let is_op = !matches!(r.work, Work::SaveEvent(_));
        if self.operations_first && is_op { g.0.push_back(r) } else { g.1.push_back(r) }
        self.ready.notify_one();
    }
    fn close(&self) { self.state.lock().unwrap().2 = true; self.ready.notify_all(); }
    fn next(&self) -> Option<Request> {
        let mut g = self.state.lock().unwrap();
        loop {
            if let Some(r) = g.0.pop_front() { return Some(r); }
            if let Some(r) = g.1.pop_front() { return Some(r); }
            if g.2 { return None; }
            g = self.ready.wait(g).unwrap();
        }
    }
    /// Submit and block until the writer has committed. Returns (latency, busy retries).
    fn call(&self, work: Work) -> (Duration, u32) {
        let (tx, rx) = sync_channel(1);
        let t = Instant::now();
        self.submit(Request { work, reply: tx });
        let busy = rx.recv().expect("writer gone");
        (t.elapsed(), busy)
    }
}

const EVENT_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS events(session TEXT NOT NULL, seq INTEGER NOT NULL, turn INTEGER NOT NULL, kind TEXT NOT NULL,
  item_id TEXT NOT NULL, format_version INTEGER NOT NULL, encoding TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY(session, seq));
CREATE TABLE IF NOT EXISTS items(session TEXT NOT NULL, item_id TEXT NOT NULL, place INTEGER NOT NULL, turn INTEGER NOT NULL, kind TEXT NOT NULL,
  state TEXT NOT NULL, latest_seq INTEGER NOT NULL, PRIMARY KEY(session, item_id));
CREATE UNIQUE INDEX IF NOT EXISTS items_by_place ON items(session, place);";
const OPERATIONS_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS provider_operations(operation_id TEXT PRIMARY KEY, stage TEXT, admitted_at_ms INTEGER, dispatched_at_ms INTEGER, updated_at_ms INTEGER);";

fn open_connection(db: &Path, fullfsync: bool) -> Res<Connection> {
    let c = Connection::open(db)?;
    c.busy_timeout(Duration::from_secs(5))?;
    c.pragma_update(None, "journal_mode", "WAL")?;
    c.pragma_update(None, "synchronous", "FULL")?;
    if fullfsync { c.pragma_update(None, "fullfsync", "ON")?; }
    Ok(c)
}
fn now_ms() -> i64 { SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64 }
fn is_busy(e: &rusqlite::Error) -> bool { matches!(e.sqlite_error_code(), Some(ErrorCode::DatabaseBusy) | Some(ErrorCode::DatabaseLocked)) }

fn execute_work(conn: &mut Connection, work: &Work) -> rusqlite::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    match work {
        Work::SaveEvent(e) => {
            tx.prepare_cached("INSERT INTO events(session,seq,turn,kind,item_id,format_version,encoding,body) VALUES(?1,?2,?3,?4,?5,1,'json',?6)")?
                .execute(params![&*e.session, e.seq, e.turn, e.kind, e.item_id, e.line])?;
            tx.prepare_cached("INSERT INTO items(session,item_id,place,turn,kind,state,latest_seq) VALUES(?1,?2,(SELECT coalesce(max(place),0)+1 FROM items WHERE session=?1),?3,?4,?5,?6)
              ON CONFLICT(session,item_id) DO UPDATE SET turn=excluded.turn, kind=excluded.kind, state=excluded.state, latest_seq=excluded.latest_seq")?
                .execute(params![&*e.session, e.item_id, e.turn, e.kind, e.state, e.seq])?;
        }
        Work::AdmitOperation { operation_id } => {
            let t = now_ms();
            tx.prepare_cached("INSERT INTO provider_operations(operation_id,stage,admitted_at_ms,dispatched_at_ms,updated_at_ms) VALUES(?1,'admitted',?2,NULL,?2)")?
                .execute(params![operation_id, t])?;
        }
        Work::MarkOperationMaybeSent { operation_id } => {
            let t = now_ms();
            tx.prepare_cached("UPDATE provider_operations SET stage='may_have_been_sent', dispatched_at_ms=?2, updated_at_ms=?2 WHERE operation_id=?1")?
                .execute(params![operation_id, t])?;
        }
    }
    tx.commit()
}

fn spawn_writer(mut conn: Connection, queue: Arc<WriterQueue>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        while let Some(req) = queue.next() {
            let mut busy = 0u32;
            loop {
                match execute_work(&mut conn, &req.work) {
                    Ok(()) => break,
                    Err(e) if is_busy(&e) => { busy += 1; if busy > 20 { panic!("busy forever"); } }
                    Err(e) => panic!("write failed: {e}"),
                }
            }
            let _ = req.reply.send(busy);
        }
    })
}

/// SplitMix64: seeded, identical across arrangements.
struct SplitMix(u64);
impl SplitMix { fn next(&mut self) -> u64 { self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15); let mut z = self.0;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9); z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB); z ^ (z >> 31) } }

fn load_sessions(dir: &Path) -> Res<Vec<Vec<PreparedEvent>>> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "jsonl")).collect();
    files.sort();
    let mut out = Vec::new();
    for f in files {
        let session: Arc<str> = Arc::from(f.file_stem().unwrap().to_string_lossy().as_ref());
        let mut evs = Vec::new();
        for (i, line) in std::fs::read_to_string(&f)?.lines().enumerate() {
            let v: serde_json::Value = serde_json::from_str(line)?;
            evs.push(PreparedEvent { session: session.clone(), seq: i as i64 + 1, turn: v["turn"].as_i64().unwrap_or(0),
                kind: v["kind"].as_str().unwrap_or("").into(), item_id: v["id"].as_str().unwrap_or("").into(),
                state: v["state"].as_str().unwrap_or("").into(), line: line.to_string() });
        }
        out.push(evs);
    }
    Ok(out)
}

fn stats(name: &str, v: &mut Vec<u64>) -> String {
    v.sort_unstable();
    let p = |q: f64| if v.is_empty() { 0.0 } else { v[((v.len() as f64 - 1.0) * q).round() as usize] as f64 / 1000.0 };
    let over = |ms: u64| v.iter().filter(|&&x| x > ms * 1000).count();
    format!("\"{name}\":{{\"n\":{},\"p50_ms\":{:.3},\"p99_ms\":{:.3},\"max_ms\":{:.3},\"over5\":{},\"over50\":{},\"over500\":{}}}",
        v.len(), p(0.5), p(0.99), v.last().copied().unwrap_or(0) as f64 / 1000.0, over(5), over(50), over(500))
}

fn main() -> Res<()> {
    let a: Vec<String> = std::env::args().collect();
    let (arrangement, sync, events_dir, data_dir, round) = (a[1].as_str(), a[2].as_str(), Path::new(&a[3]), Path::new(&a[4]), a[5].as_str());
    let fullfsync = match sync { "full" => false, "ff" => true, _ => panic!("sync must be full|ff") };
    const SLOTS: usize = 10; const SEED: u64 = 0x6_2026_1202; const MAX_GAP_US: u64 = 20_000; const OP_PERIOD: Duration = Duration::from_millis(200);
    let sessions = load_sessions(events_dir)?;
    let total_events: usize = sessions.iter().map(|s| s.len()).sum();
    std::fs::create_dir_all(data_dir)?;

    // Wire writers per arrangement. Both queues are FIFO except C (operations first).
    let shared = data_dir.join("shared.db");
    let (event_queue, op_queue, writers) = match arrangement {
        "A" => {
            let ev = open_connection(&data_dir.join("sessions.db"), fullfsync)?; ev.execute_batch(EVENT_SCHEMA)?;
            let op = open_connection(&data_dir.join("operations.db"), fullfsync)?; op.execute_batch(OPERATIONS_SCHEMA)?;
            let (qe, qo) = (WriterQueue::new(false), WriterQueue::new(false));
            let w = vec![spawn_writer(ev, qe.clone()), spawn_writer(op, qo.clone())];
            (qe, qo, w)
        }
        "B" | "C" => {
            let c = open_connection(&shared, fullfsync)?; c.execute_batch(OPERATIONS_SCHEMA)?; c.execute_batch(EVENT_SCHEMA)?;
            let q = WriterQueue::new(arrangement == "C");
            let w = vec![spawn_writer(c, q.clone())];
            (q.clone(), q, w)
        }
        "D" => {
            let ev = open_connection(&shared, fullfsync)?; ev.execute_batch(OPERATIONS_SCHEMA)?; ev.execute_batch(EVENT_SCHEMA)?;
            let op = open_connection(&shared, fullfsync)?;
            let (qe, qo) = (WriterQueue::new(false), WriterQueue::new(false));
            let w = vec![spawn_writer(ev, qe.clone()), spawn_writer(op, qo.clone())];
            (qe, qo, w)
        }
        _ => panic!("arrangement must be A|B|C|D"),
    };

    // Static session -> slot assignment and per-slot seeded RNG, so pacing is identical across arrangements.
    let mut slots: Vec<Vec<Vec<PreparedEvent>>> = (0..SLOTS).map(|_| Vec::new()).collect();
    for (i, s) in sessions.into_iter().enumerate() { slots[i % SLOTS].push(s); }
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let started = Instant::now();

    let op_thread = { let q = op_queue.clone(); let done = done.clone(); std::thread::spawn(move || {
        let (mut lat, mut busy, mut k) = (Vec::new(), 0u32, 0u64);
        let t0 = Instant::now();
        while !done.load(std::sync::atomic::Ordering::Relaxed) {
            let target = t0 + OP_PERIOD * k as u32;
            let now = Instant::now(); if target > now { std::thread::sleep(target - now); }
            let id = format!("op-{k}");
            let (d1, b1) = q.call(Work::AdmitOperation { operation_id: id.clone() });
            let (d2, b2) = q.call(Work::MarkOperationMaybeSent { operation_id: id });
            lat.push(d1.as_micros() as u64); lat.push(d2.as_micros() as u64); busy += b1 + b2; k += 1;
        }
        (lat, busy, k)
    }) };

    let emitters: Vec<_> = slots.into_iter().enumerate().map(|(slot, list)| { let q = event_queue.clone(); std::thread::spawn(move || {
        let mut rng = SplitMix(SEED ^ (slot as u64 + 1).wrapping_mul(0x1000_0001));
        let (mut lat, mut busy) = (Vec::new(), 0u32);
        for session in list { for ev in session {
            std::thread::sleep(Duration::from_micros(rng.next() % (MAX_GAP_US + 1)));
            let (d, b) = q.call(Work::SaveEvent(ev));
            lat.push(d.as_micros() as u64); busy += b;
        } }
        (lat, busy)
    }) }).collect();

    let (mut ev_lat, mut ev_busy) = (Vec::new(), 0u32);
    for e in emitters { let (l, b) = e.join().unwrap(); ev_lat.extend(l); ev_busy += b; }
    let events_elapsed = started.elapsed();
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    let (mut op_lat, op_busy, ops_done) = op_thread.join().unwrap();
    event_queue.close(); op_queue.close();
    for w in writers { w.join().unwrap(); }
    let wall = started.elapsed();
    assert_eq!(ev_lat.len(), total_events);
    println!("{{\"arr\":\"{arrangement}\",\"sync\":\"{sync}\",\"round\":{round},\"events_wall_s\":{:.1},\"wall_s\":{:.1},\"events_saved\":{},\"operations_done\":{ops_done},\"busy_events\":{ev_busy},\"busy_ops\":{op_busy},{},{}}}",
        events_elapsed.as_secs_f64(), wall.as_secs_f64(), ev_lat.len(), stats("ops", &mut op_lat), stats("events", &mut ev_lat));
    Ok(())
}
