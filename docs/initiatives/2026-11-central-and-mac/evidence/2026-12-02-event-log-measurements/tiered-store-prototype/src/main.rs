//! Spike driver: checks 1-9. Prints counts, sizes, times and pass/fail only; never session text.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tiered_store::*;

type Inputs = BTreeMap<String, Vec<String>>;

fn load_inputs(dir: &Path) -> Inputs {
    let mut m = BTreeMap::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.extension().map(|x| x == "jsonl").unwrap_or(false) {
            let name = p.file_stem().unwrap().to_string_lossy().to_string();
            let lines: Vec<String> = std::fs::read_to_string(&p).unwrap().lines().map(|s| s.to_string()).collect();
            m.insert(name, lines);
        }
    }
    m
}

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self { Rng(seed.max(1)) }
    fn next(&mut self) -> u64 { let mut x = self.0; x ^= x << 13; x ^= x >> 7; x ^= x << 17; self.0 = x; x }
    fn below(&mut self, n: u64) -> u64 { self.next() % n.max(1) }
}

fn fresh_dir(root: &Path, name: &str) -> PathBuf { let d = root.join(name); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap(); d }
fn open(dir: &Path, sync: SyncMode) -> Store { Store::open(&dir.join("db.sqlite"), &dir.join("seg"), StoreOptions { sync, items_body_copy: false }).unwrap() }

fn pct(v: &mut Vec<f64>, p: f64) -> f64 { v.sort_by(|a, b| a.partial_cmp(b).unwrap()); v[((v.len() as f64 * p) as usize).min(v.len() - 1)] }

fn load_all(store: &mut Store, inputs: &Inputs) -> usize {
    let mut n = 0;
    for (s, lines) in inputs { for (i, l) in lines.iter().enumerate() { let seq = store.append(s, l).unwrap(); assert_eq!(seq, i as i64 + 1); n += 1; } }
    n
}

/// Every seq 1..last readable exactly once, in order, byte-identical, via read_after in chunks.
fn verify_session(store: &Store, s: &str, expected: &[String], chunk: usize) -> Result<usize, String> {
    let last = store.last_seq(s).map_err(|e| e.to_string())?;
    if last as usize > expected.len() { return Err(format!("last_seq {last} > input {}", expected.len())); }
    let mut cursor = 0i64;
    loop {
        let evs = store.read_after(s, cursor, chunk).map_err(|e| e.to_string())?;
        if evs.is_empty() { break; }
        for e in evs {
            if e.seq != cursor + 1 { return Err(format!("gap/repeat: expected seq {} got {}", cursor + 1, e.seq)); }
            if e.body != expected[(e.seq - 1) as usize] { return Err(format!("body mismatch at seq {}", e.seq)); }
            cursor = e.seq;
        }
    }
    if cursor != last { return Err(format!("read stopped at {cursor}, last_seq {last}")); }
    Ok(last as usize)
}

/// No event in both tiers; segments contiguous; hot contiguous after cold. Returns unindexed garbage bytes in the file.
fn tier_check(store: &Store, s: &str) -> Result<u64, String> {
    let c = &store.conn;
    let segs: Vec<(i64, i64, i64, i64, i64)> = c.prepare("SELECT frame_no,first_seq,last_seq,file_offset,compressed_len FROM segments WHERE session=?1 ORDER BY frame_no").unwrap()
        .query_map([s], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap().collect::<Result<_, _>>().unwrap();
    let (mut prev_last, mut prev_end, mut prev_no) = (0i64, 0i64, 0i64);
    for (no, f, l, off, len) in &segs {
        if *no != prev_no + 1 || *f != prev_last + 1 || *off != prev_end || l < f { return Err(format!("segment chain broken at frame {no}")); }
        prev_no = *no; prev_last = *l; prev_end = off + len;
    }
    let both: i64 = c.query_row("SELECT count(*) FROM events WHERE session=?1 AND seq<=?2", rusqlite::params![s, prev_last], |r| r.get(0)).unwrap();
    if both != 0 { return Err(format!("{both} events in both tiers")); }
    let (mn, mx, n): (Option<i64>, Option<i64>, i64) = c.query_row("SELECT min(seq),max(seq),count(*) FROM events WHERE session=?1", [s], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    if let (Some(mn), Some(mx)) = (mn, mx) { if mn != prev_last + 1 || mx - mn + 1 != n { return Err("hot tier not contiguous after cold".into()); } }
    let flen = std::fs::metadata(store.segment_path(s)).map(|m| m.len()).unwrap_or(0);
    if (flen as i64) < prev_end { return Err("segment file shorter than indexed end".into()); }
    Ok(flen - prev_end as u64)
}

/// items and FTS consistent with the events present (no effect without event, no event without effect).
fn index_check(store: &Store, s: &str, events: &[StoredEvent]) -> Result<(), String> {
    let mut exp: HashMap<String, ItemRow> = HashMap::new();
    let mut place = 0;
    let mut fts_exp = BTreeSet::new();
    for e in events {
        let p = parse_event_line(&e.body).unwrap();
        let r = exp.entry(p.item_id.clone()).or_insert_with(|| { place += 1; ItemRow { item_id: p.item_id.clone(), place, turn: 0, kind: String::new(), state: String::new(), latest_seq: 0 } });
        r.turn = p.turn; r.kind = p.kind.clone(); r.state = p.state.clone(); r.latest_seq = e.seq;
        if p.fts.is_some() { fts_exp.insert(e.seq); }
    }
    let mut exp: Vec<ItemRow> = exp.into_values().collect(); exp.sort_by_key(|r| r.place);
    let got = store.items(s).map_err(|e| e.to_string())?;
    if got != exp { return Err(format!("items mismatch: {} rows vs {} expected", got.len(), exp.len())); }
    let fts_got: BTreeSet<i64> = store.conn.prepare("SELECT seq FROM fts_map WHERE session=?1").unwrap().query_map([s], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
    if fts_got != fts_exp { return Err(format!("fts_map mismatch: {} vs {} expected", fts_got.len(), fts_exp.len())); }
    Ok(())
}

fn fts_global_check(store: &Store) -> Result<(), String> {
    let c = &store.conn;
    let a: i64 = c.query_row("SELECT count(*) FROM fts_map WHERE rowid NOT IN (SELECT rowid FROM fts)", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    let b: i64 = c.query_row("SELECT count(*) FROM fts WHERE rowid NOT IN (SELECT rowid FROM fts_map)", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if a != 0 || b != 0 { return Err(format!("fts/fts_map rowid mismatch {a}/{b}")); }
    c.execute("INSERT INTO fts(fts, rank) VALUES('integrity-check', 0)", []).map_err(|e| format!("fts integrity-check: {e}"))?;
    Ok(())
}

fn read_all(store: &Store, s: &str) -> Vec<StoredEvent> {
    let mut out = Vec::new(); let mut c = 0;
    loop { let v = store.read_after(s, c, 5000).unwrap(); if v.is_empty() { break; } c = v.last().unwrap().seq; out.extend(v); }
    out
}

fn check1(inputs: &Inputs, root: &Path) {
    let d = fresh_dir(root, "c1"); let mut st = open(&d, SyncMode::Normal);
    let n = load_all(&mut st, inputs);
    let mut ok_hot = 0; let mut fail = Vec::new();
    for (s, l) in inputs { match verify_session(&st, s, l, 1000) { Ok(k) if k == l.len() => ok_hot += k, Ok(k) => fail.push(format!("{s}: {k}/{}", l.len())), Err(e) => fail.push(format!("{s}: {e}")) } }
    let mut frames = 0; for s in inputs.keys() { frames += st.seal_all(s, 0).unwrap(); }
    let hot_left: i64 = st.conn.query_row("SELECT count(*) FROM events", [], |r| r.get(0)).unwrap();
    let mut ok_cold = 0;
    for (s, l) in inputs { match verify_session(&st, s, l, 1000) { Ok(k) if k == l.len() => ok_cold += k, Ok(k) => fail.push(format!("{s} sealed: {k}/{}", l.len())), Err(e) => fail.push(format!("{s} sealed: {e}")) }
        if let Err(e) = tier_check(&st, s) { fail.push(format!("{s} tier: {e}")); } }
    println!("CHECK1 {} sessions={} appended={} verified_hot={} frames={} sealed_events={} hot_left={} verified_after_seal={} failures={:?}",
        if fail.is_empty() { "PASS" } else { "FAIL" }, inputs.len(), n, ok_hot, frames, n as i64 - hot_left, hot_left, ok_cold, fail);
}

fn sealable(st: &Store, s: &str) -> bool {
    let t: i64 = st.conn.query_row("SELECT count(DISTINCT turn) FROM events WHERE session=?1", [s], |r| r.get(0)).unwrap(); t > 1
}

fn check2(inputs: &Inputs, root: &Path, runs: usize) {
    let d = fresh_dir(root, "c2");
    { let mut st = open(&d, SyncMode::Normal); load_all(&mut st, inputs); }
    let exe = std::env::current_exe().unwrap();
    let names: Vec<&String> = inputs.keys().collect();
    let mut rr = 0usize;
    let mut all_ok = true;
    for point in ["partial", "before-fsync", "before-commit", "after-commit"] {
        let (mut aborted, mut ok, mut garbage_seen, mut garbage_truncated, mut fails) = (0, 0, 0u64, 0u64, Vec::<String>::new());
        let mut sessions_used = BTreeSet::new();
        let mut attempts = 0;
        while aborted < runs && attempts < runs * 10 {
            attempts += 1;
            let s = names[rr % names.len()].clone(); rr += 1;
            { let st = open(&d, SyncMode::Normal); if !sealable(&st, &s) { continue; } }
            let status = Command::new(&exe).args(["child-seal", d.to_str().unwrap(), &s, point]).status().unwrap();
            if status.success() || status.code().is_some() { fails.push(format!("child did not abort: {status:?}")); continue; }
            aborted += 1; sessions_used.insert(s.clone());
            let mut st = open(&d, SyncMode::Normal);
            let r1 = verify_session(&st, &s, &inputs[&s], 333).and_then(|_| tier_check(&st, &s));
            let r2 = r1.clone().and_then(|g| { garbage_seen += g; st.seal_once(&s, 0).map_err(|e| e.to_string()) })
                .and_then(|o| { if let Some(o) = &o { garbage_truncated += o.truncated_garbage_bytes; } verify_session(&st, &s, &inputs[&s], 333) })
                .and_then(|_| tier_check(&st, &s));
            match r2 { Ok(_) => ok += 1, Err(e) => fails.push(format!("{s}: {e}")) }
        }
        let pass = fails.is_empty() && aborted >= runs;
        all_ok &= pass;
        println!("CHECK2 point={point} {} aborted_runs={aborted} sessions={} verified_ok={ok} garbage_bytes_seen_after_crash={garbage_seen} garbage_bytes_truncated_by_next_seal={garbage_truncated} failures={:?}",
            if pass { "PASS" } else { "FAIL" }, sessions_used.len(), fails);
    }
    let st = open(&d, SyncMode::Normal);
    let mut f = 0; let mut segs = 0i64;
    for (s, l) in inputs { if verify_session(&st, s, l, 500).is_err() || tier_check(&st, s).is_err() { f += 1; } }
    segs += st.conn.query_row::<i64, _, _>("SELECT count(*) FROM segments", [], |r| r.get(0)).unwrap();
    println!("CHECK2 final all-session verify: {} sessions_failing={f} segments_total={segs}", if f == 0 && all_ok { "PASS" } else { "FAIL" });
}

fn child_seal(dir: &str, s: &str, point: &str) {
    let d = PathBuf::from(dir); let mut st = open(&d, SyncMode::Normal);
    st.seal_fail_point = Some(match point { "partial" => SealFailPoint::PartialFrame, "before-fsync" => SealFailPoint::BeforeFsync, "before-commit" => SealFailPoint::BeforeCommit, _ => SealFailPoint::AfterCommit });
    match st.seal_once(s, 0) { Ok(None) => std::process::exit(3), Ok(Some(_)) => std::process::exit(0), Err(_) => std::process::exit(4) }
}

fn child_append(dir: &str, events: &str) {
    let inputs = load_inputs(Path::new(events));
    let d = PathBuf::from(dir); let mut st = open(&d, SyncMode::Normal);
    for (s, lines) in &inputs { let last = st.last_seq(s).unwrap() as usize; for l in &lines[last..] { st.append(s, l).unwrap(); } }
    std::process::exit(0);
}

fn check3(inputs: &Inputs, root: &Path, events_dir: &Path, kills_wanted: usize) {
    let exe = std::env::current_exe().unwrap();
    let mut rng = Rng::new(Instant::now().elapsed().as_nanos() as u64 ^ 0x9e3779b97f4a7c15 ^ std::process::id() as u64);
    let mut d = fresh_dir(root, "c3");
    let (mut kills, mut completed, mut fails, mut events_at_kill) = (0, 0, Vec::<String>::new(), Vec::<f64>::new());
    let mut verified_events = 0usize; let mut prev_total = 0usize; let mut kills_with_progress = 0;
    while kills < kills_wanted {
        let mut child = Command::new(&exe).args(["child-append", d.to_str().unwrap(), events_dir.to_str().unwrap()]).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(30 + rng.below(400)));
        let killed = matches!(child.try_wait().unwrap(), None);
        if killed { child.kill().unwrap(); kills += 1; }
        let _ = child.wait();
        let st = open(&d, SyncMode::Normal);
        let mut total = 0;
        for (s, l) in inputs {
            match verify_session(&st, s, l, 2000) { Ok(k) => total += k, Err(e) => fails.push(format!("{s}: {e}")) }
            let evs = read_all(&st, s);
            if let Err(e) = index_check(&st, s, &evs) { fails.push(format!("{s}: {e}")); }
        }
        if let Err(e) = fts_global_check(&st) { fails.push(e); }
        verified_events += total; events_at_kill.push(total as f64); if killed && total > prev_total { kills_with_progress += 1; } prev_total = total;
        if !killed { completed += 1; drop(st); d = fresh_dir(root, "c3"); prev_total = 0; }
    }
    let total_in: usize = inputs.values().map(|v| v.len()).sum();
    println!("CHECK3 {} sigkills={kills} kills_after_progress={kills_with_progress} completed_loads_restarted={completed} events_present_at_kill p50={} max={} of {total_in} events_verified_total={verified_events} failures={:?}",
        if fails.is_empty() { "PASS" } else { "FAIL" }, pct(&mut events_at_kill.clone(), 0.5), pct(&mut events_at_kill, 1.0), &fails[..fails.len().min(5)]);
}

fn check4(inputs: &Inputs, root: &Path, with_appender: bool) {
    let d = fresh_dir(root, if with_appender { "c4b" } else { "c4a" });
    let inputs = Arc::new(inputs.clone());
    {
        let mut st = open(&d, SyncMode::Normal);
        for (s, l) in inputs.iter() { let n = if with_appender { l.len() / 2 } else { l.len() }; for x in &l[..n] { st.append(s, x).unwrap(); } }
    }
    let done = Arc::new(AtomicBool::new(false));
    let appender_done = Arc::new(AtomicBool::new(!with_appender));
    let reads = Arc::new(AtomicU64::new(0)); let seen = Arc::new(AtomicU64::new(0)); let scans = Arc::new(AtomicU64::new(0));
    let errors = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let mut hs = Vec::new();
    if with_appender {
        let (d, inputs, ad) = (d.clone(), inputs.clone(), appender_done.clone());
        hs.push(std::thread::spawn(move || {
            let mut st = open(&d, SyncMode::Normal);
            let mut more = true;
            while more { more = false;
                for (s, l) in inputs.iter() { let last = st.last_seq(s).unwrap() as usize; let end = (last + 20).min(l.len()); for x in &l[last..end] { st.append(s, x).unwrap(); } if end < l.len() { more = true; } } }
            ad.store(true, Ordering::SeqCst);
        }));
    }
    let frames = Arc::new(AtomicU64::new(0));
    { // sealer
        let (d, inputs, done, ad, frames, errors) = (d.clone(), inputs.clone(), done.clone(), appender_done.clone(), frames.clone(), errors.clone());
        hs.push(std::thread::spawn(move || {
            let mut st = open(&d, SyncMode::Normal);
            loop {
                let fin = ad.load(Ordering::SeqCst);
                let mut n = 0;
                for s in inputs.keys() { match st.seal_once(s, 0) { Ok(Some(_)) => n += 1, Ok(None) => {}, Err(e) => errors.lock().unwrap().push(format!("seal {s}: {e}")) } }
                frames.fetch_add(n, Ordering::SeqCst);
                if n == 0 && fin { break; }
            }
            done.store(true, Ordering::SeqCst);
        }));
    }
    for t in 0..2u64 {
        let (d, inputs, done, reads, seen, scans, errors) = (d.clone(), inputs.clone(), done.clone(), reads.clone(), seen.clone(), scans.clone(), errors.clone());
        hs.push(std::thread::spawn(move || {
            let st = open(&d, SyncMode::Normal);
            let names: Vec<&String> = inputs.keys().collect();
            let mut rng = Rng::new(0xabcdef + t);
            let mut final_pass = false;
            loop {
                let last_round = done.load(Ordering::SeqCst);
                for (i, s) in names.iter().enumerate() {
                    if !last_round && i % 3 != (t as usize) % 3 && rng.below(2) == 0 { continue; }
                    let exp = &inputs[*s]; let mut cursor = 0i64;
                    loop {
                        let chunk = 1 + rng.below(300) as usize;
                        match st.read_after(s, cursor, chunk) {
                            Ok(v) => { reads.fetch_add(1, Ordering::Relaxed); if v.is_empty() { break; }
                                for e in v { if e.seq != cursor + 1 { errors.lock().unwrap().push(format!("{s}: expected {} got {}", cursor + 1, e.seq)); return; }
                                    if e.body != exp[(e.seq - 1) as usize] { errors.lock().unwrap().push(format!("{s}: body mismatch {}", e.seq)); return; }
                                    cursor = e.seq; seen.fetch_add(1, Ordering::Relaxed); } }
                            Err(e) => { errors.lock().unwrap().push(format!("{s}: read error {e}")); return; }
                        }
                    }
                    if last_round && cursor as usize != exp.len() { errors.lock().unwrap().push(format!("{s}: final scan ended at {cursor}")); }
                    scans.fetch_add(1, Ordering::Relaxed);
                }
                if final_pass { break; }
                if last_round { final_pass = true; }
            }
        }));
    }
    let t0 = Instant::now();
    for h in hs { h.join().unwrap(); }
    let e = errors.lock().unwrap();
    println!("CHECK4 variant={} {} reads={} events_checked={} full_scans={} frames_sealed_during_reads={} secs={:.1} errors={:?}",
        if with_appender { "seal+append+2readers" } else { "seal+2readers" }, if e.is_empty() { "PASS" } else { "FAIL" },
        reads.load(Ordering::SeqCst), seen.load(Ordering::SeqCst), scans.load(Ordering::SeqCst), frames.load(Ordering::SeqCst), t0.elapsed().as_secs_f64(), &e[..e.len().min(5)]);
}

fn sample_words(st: &Store, n: usize) -> Vec<String> {
    st.conn.execute_batch("CREATE VIRTUAL TABLE IF NOT EXISTS temp.vocab USING fts5vocab(main, fts, 'row');").unwrap();
    let all: Vec<String> = st.conn.prepare("SELECT term FROM temp.vocab WHERE doc BETWEEN 2 AND 2000 AND length(term) >= 5").unwrap()
        .query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
    let all: Vec<String> = all.into_iter().filter(|t| t.chars().all(|c| c.is_ascii_alphabetic())).collect();
    let mut rng = Rng::new(42); (0..n).map(|_| all[rng.below(all.len() as u64) as usize].clone()).collect()
}

const COLUMN_FILTERS: [&[&str]; 5] = [&[], &["user_text"], &["reply_text"], &["tool_text"], &["user_text", "reply_text"]];

fn check5(inputs: &Inputs, root: &Path) {
    let d = fresh_dir(root, "c5"); let mut st = open(&d, SyncMode::Normal);
    load_all(&mut st, inputs);
    for s in inputs.keys() { st.seal_all(s, 0).unwrap(); }
    let words = sample_words(&st, 20);
    let snap_items: Vec<Vec<ItemRow>> = inputs.keys().map(|s| st.items(s).unwrap()).collect();
    let snap_map: BTreeSet<(String, i64)> = st.conn.prepare("SELECT session, seq FROM fts_map").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap();
    let q = |st: &Store| -> Vec<Vec<(String, i64)>> { words.iter().enumerate().flat_map(|(i, w)| { let w = w.clone(); let f = COLUMN_FILTERS[i % 5]; let g = COLUMN_FILTERS[(i + 2) % 5];
        vec![st.search(&[&w], f).unwrap(), st.search(&[&w], g).unwrap()] }).collect() };
    let snap_search = q(&st);
    let hits: usize = snap_search.iter().map(|v| v.len()).sum();
    let t0 = Instant::now();
    st.rebuild_index().unwrap();
    let secs = t0.elapsed().as_secs_f64();
    let items_eq = inputs.keys().zip(&snap_items).all(|(s, v)| &st.items(s).unwrap() == v);
    let map_now: BTreeSet<(String, i64)> = st.conn.prepare("SELECT session, seq FROM fts_map").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap();
    let search_now = q(&st);
    let search_eq = search_now == snap_search;
    let item_rows: usize = snap_items.iter().map(|v| v.len()).sum();
    let fts_ok = fts_global_check(&st);
    println!("CHECK5 {} item_rows={item_rows} items_identical={items_eq} fts_map_rows={} fts_map_identical={} words=20 queries={} total_hits={hits} search_identical={search_eq} fts_integrity={:?} rebuild_secs={secs:.2}",
        if items_eq && search_eq && map_now == snap_map && fts_ok.is_ok() { "PASS" } else { "FAIL" }, snap_map.len(), map_now == snap_map, snap_search.len(), fts_ok);
}

fn check6(inputs: &Inputs, root: &Path, stamp_original_turn: bool) {
    let d = fresh_dir(root, if stamp_original_turn { "c6b" } else { "c6a" }); let mut st = open(&d, SyncMode::Normal);
    load_all(&mut st, inputs);
    for s in inputs.keys() { st.seal_all(s, 0).unwrap(); }
    let mut fails = Vec::new(); let mut done = 0; let mut stale_hits = 0; let mut newest_turn_sealed = 0;
    for (k, (s, lines)) in inputs.iter().enumerate().filter(|(k, _)| k % 9 == 0) {
        let _ = k;
        let cold_last: i64 = st.conn.query_row("SELECT coalesce(max(last_seq),0) FROM segments WHERE session=?1", [s], |r| r.get(0)).unwrap();
        // first agent_message / user_message item in the cold tier
        let Some(idx) = (0..cold_last as usize).find(|&i| { let p = parse_event_line(&lines[i]).unwrap(); p.kind == "agent_message" || p.kind == "user_message" }) else { continue };
        let mut v: serde_json::Value = serde_json::from_str(&lines[idx]).unwrap();
        let before = st.last_seq(s).unwrap();
        let newest_turn = parse_event_line(lines.last().unwrap()).unwrap().turn;
        let marker = format!("zqcorrectionmarker{k}");
        v["seq"] = serde_json::json!(before + 1);
        if !stamp_original_turn { v["turn"] = serde_json::json!(newest_turn); }
        v["body"]["text"] = serde_json::json!(marker.clone());
        let line = v.to_string();
        let item_id = v["id"].as_str().unwrap().to_string();
        let place_before = st.items(s).unwrap().into_iter().find(|r| r.item_id == item_id).unwrap().place;
        let seq = st.append(s, &line).unwrap();
        let got = st.read_item(s, &item_id).unwrap();
        if got.as_deref() != Some(line.as_str()) { fails.push(format!("{s}: read_item not new body")); }
        let all = read_all(&st, s);
        let both = all.iter().filter(|e| e.item_id == item_id).count();
        if both != 2 || all.len() != lines.len() + 1 || all[idx].body != lines[idx] || all.last().unwrap().body != line { fails.push(format!("{s}: read_after did not return both events ({both})")); }
        let place_after = st.items(s).unwrap().into_iter().find(|r| r.item_id == item_id).unwrap().place;
        if place_after != place_before { fails.push(format!("{s}: place moved")); }
        if st.search(&[&marker], &[]).unwrap() != vec![(s.clone(), seq)] { fails.push(format!("{s}: new body not searchable")); }
        // stale hit: the old body's seq is still in fts_map
        let old_in_fts: i64 = st.conn.query_row("SELECT count(*) FROM fts_map WHERE session=?1 AND seq=?2", rusqlite::params![s, idx as i64 + 1], |r| r.get(0)).unwrap();
        stale_hits += old_in_fts;
        // seal again: does the sealer keep the newest real turn hot?
        let hot_newest_before: i64 = st.conn.query_row("SELECT count(*) FROM events WHERE session=?1 AND turn=?2", rusqlite::params![s, newest_turn], |r| r.get(0)).unwrap();
        st.seal_all(s, 0).unwrap();
        let hot_newest_after: i64 = st.conn.query_row("SELECT count(*) FROM events WHERE session=?1 AND turn=?2", rusqlite::params![s, newest_turn], |r| r.get(0)).unwrap();
        if hot_newest_before > 0 && hot_newest_after == 0 { newest_turn_sealed += 1; }
        if let Err(e) = tier_check(&st, s) { fails.push(format!("{s}: tier {e}")); }
        let mut exp = lines.clone(); exp.push(line.clone());
        if let Err(e) = verify_session(&st, s, &exp, 400) { fails.push(format!("{s}: after reseal {e}")); }
        if st.read_item(s, &item_id).unwrap().as_deref() != Some(line.as_str()) { fails.push(format!("{s}: read_item after reseal")); }
        done += 1;
    }
    println!("CHECK6 variant={} {} corrections={done} stale_fts_hits_for_superseded_body={stale_hits} sessions_where_reseal_sealed_the_real_newest_turn={newest_turn_sealed} failures={:?}",
        if stamp_original_turn { "correction-carries-original-turn" } else { "correction-carries-current-turn" }, if fails.is_empty() { "PASS" } else { "FAIL" }, fails);
}

fn timed_load(inputs: &Inputs, root: &Path, sync: SyncMode, interleave: usize) -> (Vec<f64>, f64) {
    let d = fresh_dir(root, "c7"); let mut st = open(&d, sync);
    let names: Vec<&String> = inputs.keys().collect();
    let mut order: Vec<(&String, &String)> = Vec::new();
    for group in names.chunks(interleave) {
        let mut idx = vec![0usize; group.len()];
        loop { let mut any = false; for (g, s) in group.iter().enumerate() { if idx[g] < inputs[*s].len() { order.push((s, &inputs[*s][idx[g]])); idx[g] += 1; any = true; } } if !any { break; } }
    }
    let mut times = Vec::with_capacity(order.len());
    let t0 = Instant::now();
    let mut buckets: BTreeMap<usize, Vec<f64>> = BTreeMap::new();
    for (s, l) in order { let t = Instant::now(); st.append(s, l).unwrap(); let us = t.elapsed().as_secs_f64() * 1e6; times.push(us);
        let b = match l.len() { 0..=4095 => 0, 4096..=32767 => 1, _ => 2 }; buckets.entry(b).or_default().push(us); }
    if std::env::var("TS_BUCKETS").is_ok() { for (b, mut v) in buckets { let n = v.len(); eprintln!("BUCKET {} n={n} p50_us={:.0} p99_us={:.0}", ["<4KiB", "4-32KiB", ">=32KiB"][b], pct(&mut v, 0.5), pct(&mut v, 0.99)); } }
    (times, t0.elapsed().as_secs_f64())
}

fn check7(inputs: &Inputs, root: &Path) {
    for sync in [SyncMode::Normal, SyncMode::Full] { for il in [1usize, 10] {
        let _ = timed_load(inputs, root, sync, il); // warm-up pass (page cache, allocator)
        let (mut t, secs) = timed_load(inputs, root, sync, il);
        let n = t.len();
        println!("CHECK7 sync={sync:?} interleaved_sessions={il} appends={n} p50_us={:.1} p99_us={:.1} max_us={:.1} mean_us={:.1} total_secs={secs:.2}",
            pct(&mut t, 0.5), pct(&mut t, 0.99), pct(&mut t, 1.0), t.iter().sum::<f64>() / n as f64);
    } }
}

fn file_size(p: &Path) -> u64 { std::fs::metadata(p).map(|m| m.len()).unwrap_or(0) }
fn dir_size(p: &Path) -> (u64, usize) { let mut t = 0; let mut n = 0; if let Ok(rd) = std::fs::read_dir(p) { for e in rd { t += e.unwrap().metadata().unwrap().len(); n += 1; } } (t, n) }
fn compact(st: &Store) { st.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM; PRAGMA wal_checkpoint(TRUNCATE);").unwrap(); }

fn lat(f: &mut dyn FnMut() -> usize, n: usize) -> (f64, f64, usize) {
    let mut v = Vec::new(); let mut got = 0;
    for _ in 0..n { let t = Instant::now(); got = f(); v.push(t.elapsed().as_secs_f64() * 1e6); }
    (pct(&mut v.clone(), 0.5), pct(&mut v, 0.99), got)
}

fn check8_9(inputs: &Inputs, root: &Path) {
    let raw_lines: u64 = inputs.values().flatten().map(|l| l.len() as u64).sum();
    let n_events: usize = inputs.values().map(|v| v.len()).sum();
    // (iii) body-copy variant
    { let d = fresh_dir(root, "c8iii"); let mut st = Store::open(&d.join("db.sqlite"), &d.join("seg"), StoreOptions { sync: SyncMode::Normal, items_body_copy: true }).unwrap();
      load_all(&mut st, inputs); compact(&st); println!("CHECK8 (iii) hot, items carries latest body copy: sqlite_bytes={}", file_size(&d.join("db.sqlite"))); }
    let d = fresh_dir(root, "c8"); let mut st = open(&d, SyncMode::Normal);
    load_all(&mut st, inputs); compact(&st);
    let hot = file_size(&d.join("db.sqlite"));
    println!("CHECK8 baseline raw_event_bytes={raw_lines} (+{} newline bytes as JSONL) events={n_events}", n_events);
    println!("CHECK8 (i) hot only: sqlite_bytes={hot} ratio_vs_raw={:.2}", hot as f64 / raw_lines as f64);
    // check 9 hot
    let largest = inputs.iter().max_by_key(|(_, v)| v.len()).unwrap().0.clone();
    let n_items = st.items(&largest).unwrap().len() as i64;
    let mid = n_items / 2 - 25;
    let (p50, p99, got) = lat(&mut || st.page(&largest, mid, 50).unwrap().len(), 200);
    println!("CHECK9 largest_session events={} items={n_items} page(from={mid},50) HOT p50_us={p50:.0} p99_us={p99:.0} items_returned={got}", inputs[&largest].len());
    // seal
    let t0 = Instant::now(); let mut frames = 0; for s in inputs.keys() { frames += st.seal_all(s, 0).unwrap(); } let seal_secs = t0.elapsed().as_secs_f64();
    let boundary: i64 = st.conn.query_row("SELECT min(seq) FROM events WHERE session=?1", [&largest], |r| r.get(0)).unwrap();
    let after = boundary - 251;
    let frame_raws: Vec<f64> = st.conn.prepare("SELECT raw_len FROM segments").unwrap().query_map([], |r| r.get::<_, i64>(0)).unwrap().map(|x| x.unwrap() as f64).collect();
    compact(&st);
    let sq = file_size(&d.join("db.sqlite")); let (seg, nseg) = dir_size(&d.join("seg"));
    let hot_events: i64 = st.conn.query_row("SELECT count(*) FROM events", [], |r| r.get(0)).unwrap();
    println!("CHECK8 (ii) sealed all but newest turn: sqlite_bytes={sq} segment_bytes={seg} segment_files={nseg} total={} ratio_vs_raw={:.2} frames={frames} hot_events_left={hot_events} seal_secs={seal_secs:.1} frame_raw_bytes p50={} p99={} max={}",
        sq + seg, (sq + seg) as f64 / raw_lines as f64, pct(&mut frame_raws.clone(), 0.5), pct(&mut frame_raws.clone(), 0.99), pct(&mut frame_raws.clone(), 1.0));
    { let (hb, mx, unsealed): (i64, i64, i64) = st.conn.query_row("SELECT (SELECT sum(length(body)) FROM events), (SELECT max(c) FROM (SELECT count(*) c FROM events GROUP BY session)), (SELECT count(DISTINCT session) FROM events WHERE session NOT IN (SELECT session FROM segments))", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
      let fts_rows: i64 = st.conn.query_row("SELECT count(*) FROM fts_map", [], |r| r.get(0)).unwrap();
      println!("CHECK8 (ii) detail: hot_raw_bytes_left={hb} max_hot_events_in_one_session={mx} sessions_never_sealed={unsealed} fts_rows={fts_rows}");
      // read_after spanning the boundary in the session with the longest hot tail
      let (s2, b2, tail): (String, i64, i64) = st.conn.query_row("SELECT session, min(seq), count(*) c FROM events WHERE session IN (SELECT session FROM segments) GROUP BY session HAVING min(seq) > 251 ORDER BY c DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
      let (p50, p99, got) = lat(&mut || st.read_after(&s2, b2 - 251, 500).unwrap().len(), 200);
      println!("CHECK9 read_after(boundary-251, 500) in session with longest hot tail ({tail} hot events, {} total): p50_us={p50:.0} p99_us={p99:.0} events_returned={got}", inputs[&s2].len()); }
    let (p50, p99, got) = lat(&mut || st.page(&largest, mid, 50).unwrap().len(), 200);
    println!("CHECK9 page(from={mid},50) COLD p50_us={p50:.0} p99_us={p99:.0} items_returned={got}");
    let (p50, p99, got) = lat(&mut || st.read_after(&largest, after, 500).unwrap().len(), 200);
    println!("CHECK9 read_after(boundary-251, 500) spanning tiers p50_us={p50:.0} p99_us={p99:.0} events_returned={got} (hot tail of that session = {} events)", inputs[&largest].len() as i64 - boundary + 1);
    // same read_after on hot-only DB for comparison
    let d2 = fresh_dir(root, "c9hot"); let mut st2 = open(&d2, SyncMode::Normal);
    for x in &inputs[&largest] { st2.append(&largest, x).unwrap(); }
    let (p50, p99, got) = lat(&mut || st2.read_after(&largest, after, 500).unwrap().len(), 200);
    println!("CHECK9 read_after(same range, 500) HOT p50_us={p50:.0} p99_us={p99:.0} events_returned={got}");
    // frame-size variant: frames of whole turns up to >= 256 KiB raw
    let d3 = fresh_dir(root, "c8big"); let mut st3 = open(&d3, SyncMode::Normal);
    load_all(&mut st3, inputs); let mut fr = 0; for s in inputs.keys() { fr += st3.seal_all(s, 256 * 1024).unwrap(); } compact(&st3);
    let sq3 = file_size(&d3.join("db.sqlite")); let (seg3, _) = dir_size(&d3.join("seg"));
    println!("CHECK8 (ii-b) sealed, frames >= 256KiB raw of whole turns: sqlite_bytes={sq3} segment_bytes={seg3} total={} frames={fr}", sq3 + seg3);
    let (p50, p99, got) = lat(&mut || st3.page(&largest, mid, 50).unwrap().len(), 200);
    println!("CHECK9 page(from={mid},50) COLD 256KiB-frames p50_us={p50:.0} p99_us={p99:.0} items_returned={got}");
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a[1].as_str() {
        "child-seal" => child_seal(&a[2], &a[3], &a[4]),
        "child-append" => child_append(&a[2], &a[3]),
        "fts-delete-probe" => {
            let c = rusqlite::Connection::open_in_memory().unwrap();
            let v: String = c.query_row("SELECT sqlite_version()", [], |r| r.get(0)).unwrap();
            c.execute_batch("CREATE VIRTUAL TABLE a USING fts5(x, content=''); INSERT INTO a(rowid,x) VALUES(1,'alpha beta');
                             CREATE VIRTUAL TABLE b USING fts5(x, content='', contentless_delete=1); INSERT INTO b(rowid,x) VALUES(1,'alpha beta');").unwrap();
            let plain = c.execute("DELETE FROM a WHERE rowid=1", []).map(|_| "ok".to_string()).unwrap_or_else(|e| format!("error: {e}"));
            let with_flag = c.execute("DELETE FROM b WHERE rowid=1", []).map(|_| "ok".to_string()).unwrap_or_else(|e| format!("error: {e}"));
            let left: i64 = c.query_row("SELECT count(*) FROM b WHERE b MATCH 'alpha'", [], |r| r.get(0)).unwrap();
            println!("sqlite_version={v} delete_from_contentless={plain} delete_with_contentless_delete=1 -> {with_flag}, hits_after={left}");
        }
        cmd => {
            let events = PathBuf::from(&a[2]); let root = PathBuf::from(&a[3]);
            std::fs::create_dir_all(&root).unwrap();
            let inputs = load_inputs(&events);
            let which: Vec<&str> = if cmd == "all" { vec!["1", "2", "3", "4", "5", "6", "7", "8"] } else { cmd.split(',').collect() };
            for c in which { let t = Instant::now(); match c {
                "1" => check1(&inputs, &root),
                "2" => check2(&inputs, &root, 25),
                "3" => check3(&inputs, &root, &events, 50),
                "4" => { check4(&inputs, &root, false); check4(&inputs, &root, true); }
                "5" => check5(&inputs, &root),
                "6" => { check6(&inputs, &root, false); check6(&inputs, &root, true); }
                "7" => check7(&inputs, &root),
                "7x" => { let (mut t, secs) = timed_load(&inputs, &root, if std::env::var("TS_FULL").is_ok() { SyncMode::Full } else { SyncMode::Normal }, 1);
                    let n = t.len(); let over1ms = t.iter().filter(|x| **x > 1000.0).count();
                    println!("CHECK7x env={} appends={n} p50_us={:.1} p90_us={:.1} p99_us={:.1} max_us={:.1} mean_us={:.1} over_1ms={over1ms} total_secs={secs:.2}",
                        std::env::vars().filter(|(k, _)| k.starts_with("TS_")).map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(","),
                        pct(&mut t, 0.5), pct(&mut t, 0.9), pct(&mut t, 0.99), pct(&mut t, 1.0), t.iter().sum::<f64>() / n as f64); }
                "8" | "9" => check8_9(&inputs, &root),
                _ => panic!("unknown check {c}"),
            } eprintln!("(check {c} took {:.1}s)", t.elapsed().as_secs_f64()); }
        }
    }
}
