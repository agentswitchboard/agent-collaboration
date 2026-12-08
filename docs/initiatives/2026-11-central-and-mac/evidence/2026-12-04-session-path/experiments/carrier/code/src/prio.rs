//! Priority-on-reconnect experiment: six sessions on one QUIC connection; which one goes first when the link returns.
//! Sender = QUIC server (session machine). Receiver = QUIC client (near side). Numbered filler only.
//! Session 0 = F (in view at the start), 1..=5 = B1..B5. B1..B3 produce live text at 47/s x 23 B, F at 363/s x 5 B, B4/B5 silent.
//! Treatments (--treat): equal | prio | sched | schedg | status | switch (switch runs on schedg; --switch-mode leave|reset).
use std::{
    collections::{BTreeMap, VecDeque},
    net::SocketAddr,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use anyhow::{anyhow, bail, Result};
use bytes::Bytes;
use quinn::{ClientConfig, Endpoint, SendStream, VarInt};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use tokio::{sync::mpsc, time::Instant};

use crate::common::*;

const NS: usize = 6;
const ALPH: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const CHUNK: usize = 4096;
const MARGIN: u64 = 16 * 1024;
const RESERVE: u64 = 8 * 1024;
const STATUS_REC: usize = 100;

fn live_spec(s: usize) -> (f64, usize) {
    match s {
        0 => (363.0, 5),
        1..=3 => (47.0, 23),
        _ => (0.0, 0),
    }
}

pub fn text_byte(s: usize, o: u64) -> u8 {
    let x = (o ^ ((s as u64) << 40)).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (o >> 5);
    ALPH[(x % ALPH.len() as u64) as usize]
}

/// Bulk filler: depends on session, kind and offset, so a byte delivered on the wrong stream or at the wrong offset is caught.
pub fn bulk_byte(s: usize, kind: u8, o: u64) -> u8 {
    let x = ((o / 3) ^ ((s as u64) << 48) ^ ((kind as u64) << 56)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (x >> 56) as u8 ^ (o as u8)
}

pub(crate) fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

pub(crate) fn cpu_us() -> u64 {
    unsafe {
        let mut r: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut r);
        (r.ru_utime.tv_sec as u64 * 1_000_000 + r.ru_utime.tv_usec as u64) + (r.ru_stime.tv_sec as u64 * 1_000_000 + r.ru_stime.tv_usec as u64)
    }
}

pub(crate) fn w2i(anchor_i: Instant, anchor_w: u64, w: u64) -> Instant {
    if w >= anchor_w {
        anchor_i + Duration::from_micros(w - anchor_w)
    } else {
        anchor_i
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Live,
    Catch,
    Hist,
    Status,
}
impl Kind {
    fn tag(self) -> u8 {
        match self {
            Kind::Live => b'L',
            Kind::Catch => b'C',
            Kind::Hist => b'H',
            Kind::Status => b'T',
        }
    }
}

fn bulk_data(s: usize, kind: Kind, n: usize, attempt: u8) -> Vec<u8> {
    let mut v = Vec::with_capacity(n + 3);
    v.extend_from_slice(&[kind.tag(), s as u8, attempt]);
    for o in 0..n as u64 {
        v.push(bulk_byte(s, kind.tag(), o));
    }
    v
}

enum Ev {
    Live(usize, Vec<u8>),
    Status(Vec<u8>),
}

#[derive(Clone)]
struct Cfg {
    treat: String,
    reset_on_switch: bool,
    catch: usize,
    hist: usize,
    cap_bps: f64,
    tr_w: u64,
    switch_w: Option<u64>,
    switch_to: usize,
}

// ------------------------------------------------------------------ sender
pub async fn send(a: Args) -> Result<()> {
    let listen: SocketAddr = a.req("listen")?.parse()?;
    let log = Log::open(a.req("out")?)?;
    exit_on_signal(log.clone());
    let ck = rcgen::generate_simple_self_signed(vec!["localhost".to_string()])?;
    let cert_der: CertificateDer<'static> = ck.cert.der().clone();
    let key = PrivatePkcs8KeyDer::from(ck.signing_key.serialize_der());
    let cert_path = a.req("cert")?;
    std::fs::write(format!("{cert_path}.tmp"), cert_der.as_ref())?;
    std::fs::rename(format!("{cert_path}.tmp"), cert_path)?;
    let mut sc = quinn::ServerConfig::with_single_cert(vec![cert_der], key.into())?;
    let (tc, tc_dbg) = transport(&a)?;
    sc.transport_config(tc);
    let ep = quinn::Endpoint::server(sc, listen)?;
    log.ev(format!("{{\"k\":\"start\",\"t\":{},\"transport\":{}}}", now_us(), jstr(&tc_dbg)));
    let incoming = ep.accept().await.ok_or_else(|| anyhow!("no connection"))?;
    let conn = incoming.await?;
    let r = send_conn(&a, conn.clone(), log.clone()).await;
    if let Err(e) = &r {
        log.ev(format!("{{\"k\":\"conn_err\",\"t\":{},\"e\":{}}}", now_us(), jstr(&format!("{e:#}"))));
    }
    let reason = conn.closed().await;
    log.ev(format!(
        "{{\"k\":\"closed\",\"t\":{},\"reason\":{},\"cpu_us\":{},\"stats\":{}}}",
        now_us(),
        jstr(&format!("{reason:?}")),
        cpu_us(),
        stats_json(&conn)
    ));
    log.flush();
    Ok(())
}

async fn send_conn(a: &Args, conn: quinn::Connection, log: Arc<Log>) -> Result<()> {
    let (mut ctl_tx, mut ctl_rx) = conn.accept_bi().await?;
    let mut hello = [0u8; 8];
    ctl_rx.read_exact(&mut hello).await?;
    if u64::from_le_bytes(hello) != HELLO_MAGIC {
        bail!("bad hello");
    }
    let treat = a.req("treat")?.to_string();
    let scenario = a.opt("scenario").unwrap_or("reconnect").to_string();
    let live_secs = a.f("live-secs", 20.0);
    let anchor_i = Instant::now();
    let anchor_w = now_us();
    let (out_start_w, tr_w) = if scenario == "cold" {
        (None, anchor_w)
    } else {
        let p = a.req("relay-first")?;
        let first: u64 = loop {
            if let Ok(s) = std::fs::read_to_string(p) {
                if let Ok(v) = s.trim().parse() {
                    break v;
                }
            }
            if anchor_i.elapsed() > Duration::from_secs(10) {
                bail!("no relay first-packet file");
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        let at = a.u("blackout-at-ms", 4000) * 1000;
        let len = a.u("blackout-ms", 5000) * 1000;
        (Some(first + at), first + at + len)
    };
    let switch_w = match treat.as_str() {
        "switch" => Some(tr_w + a.u("switch-at-ms", 3000) * 1000),
        "status" => Some(tr_w + a.u("switch-at-ms", 10000) * 1000),
        _ => None,
    };
    let switch_to = if treat == "status" { 1 } else { 3 };
    let cfg = Cfg {
        treat: treat.clone(),
        reset_on_switch: a.opt("switch-mode") == Some("reset"),
        catch: a.u("catch-bytes", 100_000) as usize,
        hist: a.u("hist-bytes", 500_000) as usize,
        cap_bps: a.f("cap-bps", 0.0),
        tr_w,
        switch_w,
        switch_to,
    };
    log.ev(format!(
        "{{\"k\":\"plan\",\"t\":{anchor_w},\"tr\":{tr_w},\"out_start\":{},\"switch\":{},\"switch_to\":{switch_to},\"treat\":{},\"scenario\":{},\"mode\":{},\"cap\":{}}}",
        out_start_w.unwrap_or(0),
        switch_w.unwrap_or(0),
        jstr(&treat),
        jstr(&scenario),
        jstr(a.opt("switch-mode").unwrap_or("-")),
        cfg.cap_bps
    ));

    // delivery-rate reports from the receiver: [u64 bytes][u64 t_us] every 50 ms
    let rate = Arc::new(AtomicU64::new(0));
    {
        let rate = rate.clone();
        tokio::spawn(async move {
            let mut hist: VecDeque<(u64, u64)> = VecDeque::new();
            let mut rates: VecDeque<(u64, u64)> = VecDeque::new();
            let mut b = [0u8; 16];
            while ctl_rx.read_exact(&mut b).await.is_ok() {
                let bytes = u64::from_le_bytes(b[..8].try_into().unwrap());
                let t = u64::from_le_bytes(b[8..].try_into().unwrap());
                hist.push_back((t, bytes));
                while hist.len() > 2 && hist[1].0 + 200_000 <= t {
                    hist.pop_front();
                }
                let (t0, b0) = hist[0];
                if t > t0 + 150_000 {
                    let r = (bytes - b0) as f64 / ((t - t0) as f64 / 1e6);
                    rates.push_back((t, r as u64));
                }
                while rates.front().map(|x| x.0 + 1_000_000 < t).unwrap_or(false) {
                    rates.pop_front();
                }
                rate.store(rates.iter().map(|x| x.1).max().unwrap_or(0), Ordering::SeqCst);
            }
        });
    }

    let view = Arc::new(AtomicUsize::new(0));
    let uses_dg = matches!(treat.as_str(), "schedg" | "status" | "switch");
    let sched = matches!(treat.as_str(), "sched" | "schedg" | "status" | "switch");
    let shared: Arc<Vec<Mutex<Vec<u8>>>> = Arc::new((0..NS).map(|_| Mutex::new(Vec::new())).collect());
    let done = Arc::new(AtomicUsize::new(0));

    // datagram task (DG+R): 20 ms tick, [s][u64 start][last 128 bytes]; repeats 30 ms and 100 ms after the last when no new text
    let dg_task = if uses_dg {
        let (shared, view, conn, log, done) = (shared.clone(), view.clone(), conn.clone(), log.clone(), done.clone());
        let k = a.u("k", 128) as usize;
        Some(tokio::spawn(async move {
            let tick = 20_000u64;
            let mut last_len = [0usize; NS];
            let mut last_dg: Option<Bytes> = None;
            let mut last_sent = 0u64;
            let mut reps = 0u8;
            let mut next_rep: Option<u64> = None;
            let mut cur = usize::MAX;
            let (mut sent, mut rsent) = (0u64, 0u64);
            loop {
                let now = now_us();
                let nt = (now / tick + 1) * tick;
                let wake = next_rep.map(|r| r.min(nt)).unwrap_or(nt);
                if wake > now {
                    tokio::time::sleep(Duration::from_micros(wake - now)).await;
                }
                let now = now_us();
                let v = view.load(Ordering::SeqCst);
                if v != cur {
                    cur = v;
                    last_dg = None;
                    next_rep = None;
                }
                let (len, dg) = {
                    let t = shared[v].lock().unwrap();
                    let len = t.len();
                    if len > last_len[v] && now + 500 >= nt {
                        let start = len.saturating_sub(k);
                        let mut d = Vec::with_capacity(9 + k);
                        d.push(v as u8);
                        d.extend_from_slice(&(start as u64).to_le_bytes());
                        d.extend_from_slice(&t[start..]);
                        (len, Some(Bytes::from(d)))
                    } else {
                        (len, None)
                    }
                };
                if let Some(d) = dg {
                    let _ = conn.send_datagram(d.clone());
                    sent += 1;
                    last_len[v] = len;
                    last_dg = Some(d);
                    last_sent = now;
                    reps = 2;
                    next_rep = Some(now + 30_000);
                } else if let Some(r) = next_rep {
                    if now + 500 >= r {
                        if len == last_len[v] {
                            if let Some(d) = &last_dg {
                                let _ = conn.send_datagram(d.clone());
                                rsent += 1;
                            }
                            reps -= 1;
                            next_rep = if reps == 1 { Some(last_sent + 100_000) } else { None };
                        } else {
                            next_rep = None;
                        }
                    }
                }
                if done.load(Ordering::SeqCst) == 1 && next_rep.is_none() {
                    break;
                }
            }
            log.ev(format!("{{\"k\":\"dg_stats\",\"sent\":{sent},\"repeats\":{rsent}}}"));
        }))
    } else {
        None
    };

    // writer side
    let (ev_tx, ev_rx) = mpsc::unbounded_channel::<Ev>();
    let mut live_txs: Vec<Option<mpsc::UnboundedSender<Vec<u8>>>> = (0..NS).map(|_| None).collect();
    let mut writer_tasks = Vec::new();
    let sched_task = if sched {
        let (conn, log, cfg, rate, view) = (conn.clone(), log.clone(), cfg.clone(), rate.clone(), view.clone());
        Some(tokio::spawn(async move {
            if let Err(e) = scheduler(conn, log.clone(), cfg, rate, view, ev_rx, anchor_i, anchor_w).await {
                log.ev(format!("{{\"k\":\"sched_err\",\"t\":{},\"e\":{}}}", now_us(), jstr(&format!("{e:#}"))));
            }
        }))
    } else {
        drop(ev_rx);
        let prio = treat == "prio";
        for s in 0..NS {
            if live_spec(s).0 == 0.0 {
                continue;
            }
            let mut st = conn.open_uni().await?;
            if prio {
                st.set_priority(if s == 0 { 2 } else { 1 })?;
            }
            st.write_all(&[b'L', s as u8, 0]).await?;
            let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
            live_txs[s] = Some(tx);
            let log = log.clone();
            writer_tasks.push(tokio::spawn(async move {
                while let Some(b) = rx.recv().await {
                    if let Err(e) = st.write_all(&b).await {
                        log.ev(format!("{{\"k\":\"write_err\",\"s\":{s},\"e\":{}}}", jstr(&e.to_string())));
                        return;
                    }
                }
            }));
        }
        // bulk at T_r: all catch-ups opened first, then all histories; everything written at once
        let (conn, log, cfg) = (conn.clone(), log.clone(), cfg.clone());
        writer_tasks.push(tokio::spawn(async move {
            tokio::time::sleep_until(w2i(anchor_i, anchor_w, cfg.tr_w)).await;
            let mut hs = Vec::new();
            for kind in [Kind::Catch, Kind::Hist] {
                for s in 0..NS {
                    let Ok(mut st) = conn.open_uni().await else { return };
                    if prio {
                        let p = match (kind, s) {
                            (Kind::Catch, 0) => 2,
                            (Kind::Catch, _) => 1,
                            _ => 0,
                        };
                        let _ = st.set_priority(p);
                    }
                    let n = if kind == Kind::Catch { cfg.catch } else { cfg.hist };
                    let data = bulk_data(s, kind, n, 0);
                    let log = log.clone();
                    hs.push(tokio::spawn(async move {
                        let _ = st.write_all(&data).await;
                        log.ev(format!("{{\"k\":\"handed\",\"s\":{s},\"kind\":\"{}\",\"a\":0,\"t\":{}}}", kind.tag() as char, now_us()));
                        let _ = st.finish();
                        let _ = st.stopped().await;
                    }));
                }
            }
            for h in hs {
                let _ = h.await;
            }
        }));
        None
    };

    // status ticker (status treatment): 1 record/s for every active session not in view
    if treat == "status" {
        let (ev_tx, view) = (ev_tx.clone(), view.clone());
        let end_w = tr_w + (live_secs * 1e6) as u64;
        let out = out_start_w;
        tokio::spawn(async move {
            let mut seq = 0u32;
            let mut t = anchor_w + 1_000_000;
            while t < end_w {
                tokio::time::sleep_until(w2i(anchor_i, anchor_w, t)).await;
                let paused = matches!(out, Some(o) if t >= o && t < tr_w);
                if !paused {
                    let v = view.load(Ordering::SeqCst);
                    for s in 0..NS {
                        if s == v || live_spec(s).0 == 0.0 {
                            continue;
                        }
                        let mut r = vec![0x2eu8; STATUS_REC];
                        r[0] = s as u8;
                        r[1..5].copy_from_slice(&seq.to_le_bytes());
                        r[5..13].copy_from_slice(&now_us().to_le_bytes());
                        seq += 1;
                        if ev_tx.send(Ev::Status(r)).is_err() {
                            return;
                        }
                    }
                }
                t += 1_000_000;
                if t >= tr_w && matches!(out, Some(o) if t < tr_w + 1 && o <= t) {
                    t = tr_w;
                }
            }
        });
    }

    // live producers: warm-up from connect to the blackout start (reconnect), pause during it, then T_r .. T_r + live_secs
    let mut prods = Vec::new();
    let start_w = if scenario == "cold" { tr_w } else { anchor_w + 50_000 };
    for s in 0..NS {
        let (r, piece) = live_spec(s);
        if r == 0.0 {
            continue;
        }
        let (log, shared, ev_tx, ltx) = (log.clone(), shared.clone(), ev_tx.clone(), live_txs[s].take());
        let end_w = tr_w + (live_secs * 1e6) as u64;
        prods.push(tokio::spawn(async move {
            let mut text: Vec<u8> = Vec::new();
            let mut i = 0u64;
            let mut k = 0u64;
            loop {
                let mut w = start_w + (k as f64 * 1e6 / r) as u64;
                if let Some(o) = out_start_w {
                    if w >= o && w < tr_w {
                        // skip the blackout: resume the grid at T_r
                        let k2 = ((tr_w - start_w) as f64 * r / 1e6).ceil() as u64;
                        k = k2;
                        w = start_w + (k as f64 * 1e6 / r) as u64;
                    }
                }
                if w >= end_w {
                    break;
                }
                tokio::time::sleep_until(w2i(anchor_i, anchor_w, w)).await;
                let st = text.len() as u64;
                for o in st..st + piece as u64 {
                    text.push(text_byte(s, o));
                }
                let b = text[st as usize..].to_vec();
                shared[s].lock().unwrap().extend_from_slice(&b);
                let t = now_us();
                log.ev(format!("{{\"k\":\"p\",\"s\":{s},\"i\":{i},\"e\":{},\"t\":{t}}}", text.len()));
                match &ltx {
                    Some(tx) => {
                        let _ = tx.send(b);
                    }
                    None => {
                        let _ = ev_tx.send(Ev::Live(s, b));
                    }
                }
                i += 1;
                k += 1;
            }
            (s, text.len() as u64, fnv(&text))
        }));
    }
    drop(ev_tx);
    let mut totals = [(0u64, fnv(&[])); NS];
    for p in prods {
        let (s, n, h) = p.await?;
        totals[s] = (n, h);
    }
    done.store(1, Ordering::SeqCst);
    // end message: per session live total and hash, which sessions' live text must be complete, how many bulk streams must complete
    let mut m = Vec::new();
    for s in 0..NS {
        m.extend_from_slice(&totals[s].0.to_le_bytes());
        m.extend_from_slice(&totals[s].1.to_le_bytes());
        let must = if treat == "status" { s == 1 } else { live_spec(s).0 > 0.0 };
        m.push(must as u8);
    }
    m.push(if treat == "status" { 4 } else { (2 * NS) as u8 });
    ctl_tx.write_all(&m).await?;
    log.ev(format!("{{\"k\":\"produced_all\",\"t\":{}}}", now_us()));
    if let Some(t) = dg_task {
        let _ = t.await;
    }
    if let Some(t) = sched_task {
        let _ = t.await;
    }
    for t in writer_tasks {
        let _ = t.await;
    }
    Ok(())
}

struct Flow {
    s: usize,
    kind: Kind,
    attempt: u8,
    st: Option<SendStream>,
    pending: Vec<u8>,
    off: usize,
    finish_when_empty: bool,
    finished: bool,
    dead: bool,
}

fn class_of(f: &Flow, v: usize, treat: &str) -> u8 {
    if f.dead || f.finished {
        return 0;
    }
    let status = treat == "status";
    match (f.kind, f.s == v) {
        (Kind::Live, true) | (Kind::Catch, true) => 1,
        (Kind::Status, _) => 2,
        (Kind::Live, false) => {
            if status {
                0
            } else {
                2
            }
        }
        (Kind::Catch, false) => {
            if status {
                0
            } else {
                3
            }
        }
        (Kind::Hist, true) => 4,
        (Kind::Hist, false) => {
            // status: a history already started for a viewed session finishes in the background; nothing new starts
            if status && f.off <= 3 {
                0
            } else {
                5
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn scheduler(
    conn: quinn::Connection,
    log: Arc<Log>,
    cfg: Cfg,
    rate: Arc<AtomicU64>,
    view: Arc<AtomicUsize>,
    mut rx: mpsc::UnboundedReceiver<Ev>,
    anchor_i: Instant,
    anchor_w: u64,
) -> Result<()> {
    let treat = cfg.treat.as_str();
    let mut flows: Vec<Flow> = Vec::new();
    // flows 0..NS: live per session; NS: status
    for s in 0..NS {
        flows.push(Flow { s, kind: Kind::Live, attempt: 0, st: None, pending: vec![b'L', s as u8, 0], off: 0, finish_when_empty: false, finished: false, dead: live_spec(s).0 == 0.0 });
    }
    flows.push(Flow { s: 0xff, kind: Kind::Status, attempt: 0, st: None, pending: vec![b'T', 0xff, 0], off: 0, finish_when_empty: false, finished: false, dead: treat != "status" });
    let mut v = 0usize;
    let mut bulk_added = false;
    let mut switched = cfg.switch_w.is_none();
    let mut rx_open = true;
    let mut tokens = 0.0f64;
    let mut last_tok = Instant::now();
    let mut w_cur: u64 = 64 * 1024;
    let mut last_w_update = Instant::now() - Duration::from_secs(1);
    let mut last_rate_log = Instant::now();
    let add_bulk = |flows: &mut Vec<Flow>, s: usize, kind: Kind, attempt: u8| {
        let n = if kind == Kind::Catch { cfg.catch } else { cfg.hist };
        flows.push(Flow { s, kind, attempt, st: None, pending: bulk_data(s, kind, n, attempt), off: 0, finish_when_empty: true, finished: false, dead: false });
    };
    loop {
        let now_w = now_us();
        if !bulk_added && now_w >= cfg.tr_w {
            bulk_added = true;
            if treat == "status" {
                add_bulk(&mut flows, 0, Kind::Catch, 0);
                add_bulk(&mut flows, 0, Kind::Hist, 0);
            } else {
                for s in 0..NS {
                    add_bulk(&mut flows, s, Kind::Catch, 0);
                }
                for s in 0..NS {
                    add_bulk(&mut flows, s, Kind::Hist, 0);
                }
            }
            log.ev(format!("{{\"k\":\"bulk_queued\",\"t\":{}}}", now_us()));
        }
        if !switched && now_w >= cfg.switch_w.unwrap() {
            switched = true;
            let to = cfg.switch_to;
            // what is mid-write right now (partly handed to quinn)
            let mut mid = Vec::new();
            for (i, f) in flows.iter().enumerate() {
                if matches!(f.kind, Kind::Catch | Kind::Hist) && !f.dead && f.off > 3 && f.off < f.pending.len() && f.s != to {
                    mid.push(i);
                }
            }
            let mids: Vec<String> = mid.iter().map(|&i| format!("[{},\"{}\",{},{}]", flows[i].s, flows[i].kind.tag() as char, flows[i].off, flows[i].pending.len())).collect();
            v = to;
            view.store(to, Ordering::SeqCst);
            if treat == "status" {
                add_bulk(&mut flows, to, Kind::Catch, 0);
                add_bulk(&mut flows, to, Kind::Hist, 0);
            }
            let mut resets = Vec::new();
            if cfg.reset_on_switch {
                for i in mid {
                    let (s, kind, attempt) = (flows[i].s, flows[i].kind, flows[i].attempt);
                    if let Some(st) = flows[i].st.as_mut() {
                        let _ = st.reset(VarInt::from_u32(7));
                    }
                    flows[i].dead = true;
                    resets.push(format!("[{s},\"{}\",{}]", kind.tag() as char, flows[i].off));
                    add_bulk(&mut flows, s, kind, attempt + 1);
                }
            }
            log.ev(format!("{{\"k\":\"switch\",\"t\":{},\"to\":{to},\"mid\":[{}],\"reset\":[{}]}}", now_us(), mids.join(","), resets.join(",")));
        }
        // window and rate
        let r_meas = rate.load(Ordering::SeqCst) as f64;
        let r = if cfg.cap_bps > 0.0 { cfg.cap_bps } else { r_meas };
        if last_w_update.elapsed() >= Duration::from_millis(10) {
            last_w_update = Instant::now();
            let ps = conn.stats().path;
            let min_rtt = ps.min_rtt.as_secs_f64();
            let k = if cfg.cap_bps > 0.0 { 1.0 } else { 2.0 };
            w_cur = ((k * r * min_rtt) as u64).max(48 * 1024) + MARGIN;
            if last_rate_log.elapsed() >= Duration::from_millis(100) {
                last_rate_log = Instant::now();
                log.ev(format!("{{\"k\":\"rate\",\"t\":{},\"r\":{},\"rm\":{},\"w\":{w_cur},\"cwnd\":{},\"rtt\":{},\"min_rtt\":{}}}", now_us(), r as u64, r_meas as u64, ps.cwnd, ps.rtt.as_micros(), ps.min_rtt.as_micros()));
            }
        }
        let pace = r / 4.0;
        let depth = (pace * 0.010).max(2400.0);
        let nowi = Instant::now();
        tokens = (tokens + pace * (nowi - last_tok).as_secs_f64()).min(depth);
        last_tok = nowi;
        // pick
        let mut pick: Option<(u8, usize)> = None;
        for c in 1..=5u8 {
            let mut best: Option<usize> = None;
            for (i, f) in flows.iter().enumerate() {
                if f.off >= f.pending.len() || class_of(f, v, treat) != c {
                    continue;
                }
                if c == 4 && tokens < 1200.0f64.min((f.pending.len() - f.off) as f64) {
                    continue;
                }
                let better = match best {
                    None => true,
                    // class 1: live before catch-up; otherwise lowest session, then creation order
                    Some(b) => c == 1 && f.kind == Kind::Live && flows[b].kind != Kind::Live,
                };
                if better {
                    best = Some(i);
                }
            }
            if let Some(b) = best {
                pick = Some((c, b));
                break;
            }
        }
        // timers
        let mut next_timer: Option<u64> = None;
        if !bulk_added {
            next_timer = Some(cfg.tr_w);
        }
        if !switched {
            next_timer = Some(next_timer.map(|x| x.min(cfg.switch_w.unwrap())).unwrap_or(cfg.switch_w.unwrap()));
        }
        let paced_waiting = flows.iter().any(|f| f.off < f.pending.len() && class_of(f, v, treat) == 4);
        let tok_wake = if paced_waiting && pick.map(|p| p.0 > 4).unwrap_or(true) { Some(Instant::now() + Duration::from_millis(2)) } else { None };
        let timer_at = next_timer.map(|w| w2i(anchor_i, anchor_w, w));
        let wake = match (timer_at, tok_wake) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let Some((c, fi)) = pick else {
            if !rx_open && bulk_added && switched && !paced_waiting {
                break;
            }
            enum W {
                Ev(Option<Ev>),
                Timer,
            }
            let w = tokio::select! {
                biased;
                e = rx.recv(), if rx_open => W::Ev(e),
                _ = tokio::time::sleep_until(wake.unwrap_or(Instant::now() + Duration::from_millis(50))) => W::Timer,
            };
            if let W::Ev(e) = w {
                handle_ev(&mut flows, e, &mut rx_open);
            }
            continue;
        };
        if flows[fi].st.is_none() {
            let st = conn.open_uni().await?;
            flows[fi].st = Some(st);
        }
        let low = c >= 3;
        conn.set_send_window(if low { w_cur - RESERVE } else { w_cur });
        let mut n = (flows[fi].pending.len() - flows[fi].off).min(CHUNK);
        if c == 4 {
            n = n.min(tokens as usize).max(1);
        }
        enum O {
            Ev(Option<Ev>),
            Timer,
            Wrote(std::result::Result<usize, quinn::WriteError>),
        }
        let out = {
            let f = &mut flows[fi];
            let (off, st) = (f.off, f.st.as_mut().unwrap());
            let fut = st.write(&f.pending[off..off + n]);
            let timer = wake.unwrap_or(Instant::now() + Duration::from_secs(3600));
            tokio::select! {
                biased;
                e = rx.recv(), if rx_open => O::Ev(e),
                _ = tokio::time::sleep_until(timer), if timer_at.is_some() => O::Timer,
                r = fut => O::Wrote(r),
            }
        };
        match out {
            O::Ev(e) => handle_ev(&mut flows, e, &mut rx_open),
            O::Timer => {}
            O::Wrote(Ok(w)) => {
                let f = &mut flows[fi];
                f.off += w;
                if c == 4 {
                    tokens -= w as f64;
                }
                if f.off >= f.pending.len() {
                    if f.finish_when_empty {
                        let st = f.st.as_mut().unwrap();
                        let _ = st.finish();
                        f.finished = true;
                        log.ev(format!("{{\"k\":\"handed\",\"s\":{},\"kind\":\"{}\",\"a\":{},\"t\":{}}}", f.s, f.kind.tag() as char, f.attempt, now_us()));
                    } else if f.off > 1 << 16 {
                        f.pending.drain(..f.off);
                        f.off = 0;
                    }
                }
            }
            O::Wrote(Err(e)) => {
                log.ev(format!("{{\"k\":\"write_err\",\"s\":{},\"kind\":\"{}\",\"e\":{}}}", flows[fi].s, flows[fi].kind.tag() as char, jstr(&e.to_string())));
                flows[fi].dead = true;
            }
        }
    }
    // keep finished streams alive until the peer has everything
    for f in flows.iter_mut() {
        if let Some(st) = f.st.as_mut() {
            if !f.dead && f.kind == Kind::Live {
                let _ = st.finish();
            }
        }
    }
    for f in flows.iter_mut() {
        if let Some(st) = f.st.as_mut() {
            if !f.dead {
                let _ = st.stopped().await;
            }
        }
    }
    Ok(())
}

fn handle_ev(flows: &mut [Flow], e: Option<Ev>, rx_open: &mut bool) {
    match e {
        None => *rx_open = false,
        Some(Ev::Live(s, b)) => flows[s].pending.extend_from_slice(&b),
        Some(Ev::Status(r)) => flows[NS].pending.extend_from_slice(&r),
    }
}

// ------------------------------------------------------------------ receiver
struct View {
    prefix: u64,
    ahead: BTreeMap<u64, u64>,
}
impl View {
    fn add(&mut self, start: u64, end: u64) -> bool {
        if end <= self.prefix {
            return false;
        }
        if start > self.prefix {
            let e = self.ahead.entry(start).or_insert(end);
            if *e < end {
                *e = end;
            }
            return false;
        }
        self.prefix = end;
        loop {
            let keys: Vec<u64> = self.ahead.range(..=self.prefix).map(|(k, _)| *k).collect();
            if keys.is_empty() {
                break;
            }
            for s in keys {
                let e = self.ahead.remove(&s).unwrap();
                if e > self.prefix {
                    self.prefix = e;
                }
            }
        }
        true
    }
}

struct Sess {
    buf: Vec<u8>,
    bad: u64,
    view: View,
}

struct RxState {
    sess: Vec<Sess>,
    bulk_done: usize,
    bulk_bad: u64,
}

fn apply_live(st: &Mutex<RxState>, log: &Log, s: usize, start: u64, bytes: &[u8], src: char) {
    let end = start + bytes.len() as u64;
    let t = now_us();
    let mut g = st.lock().unwrap();
    let ss = &mut g.sess[s];
    if ss.buf.len() < end as usize {
        ss.buf.resize(end as usize, 0);
    }
    for (j, b) in bytes.iter().enumerate() {
        if *b != text_byte(s, start + j as u64) {
            ss.bad += 1;
        }
    }
    ss.buf[start as usize..end as usize].copy_from_slice(bytes);
    if ss.view.add(start, end) {
        let n = ss.view.prefix;
        drop(g);
        log.ev(format!("{{\"k\":\"v\",\"s\":{s},\"t\":{t},\"n\":{n},\"src\":\"{src}\"}}"));
    }
}

pub async fn recv(a: Args) -> Result<()> {
    let addr: SocketAddr = a.req("connect")?.parse()?;
    let log = Log::open(a.req("out")?)?;
    exit_on_signal(log.clone());
    let cert_path = a.req("cert")?;
    let cert = loop {
        match std::fs::read(cert_path) {
            Ok(c) => break c,
            Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut roots = rustls::RootCertStore::empty();
    roots.add(CertificateDer::from(cert))?;
    let mut cc = ClientConfig::with_root_certificates(Arc::new(roots))?;
    let (tc, tc_dbg) = transport(&a)?;
    cc.transport_config(tc);
    let mut ep = Endpoint::client("127.0.0.1:0".parse()?)?;
    ep.set_default_client_config(cc);
    log.ev(format!("{{\"k\":\"start\",\"t\":{},\"transport\":{}}}", now_us(), jstr(&tc_dbg)));
    let conn = ep.connect(addr, "localhost")?.await?;
    log.ev(format!("{{\"k\":\"connected\",\"t\":{}}}", now_us()));
    let (mut ctl_tx, mut ctl_rx) = conn.open_bi().await?;
    ctl_tx.write_all(&HELLO_MAGIC.to_le_bytes()).await?;
    let st = Arc::new(Mutex::new(RxState {
        sess: (0..NS).map(|_| Sess { buf: Vec::new(), bad: 0, view: View { prefix: 0, ahead: BTreeMap::new() } }).collect(),
        bulk_done: 0,
        bulk_bad: 0,
    }));
    let rx_bytes = Arc::new(AtomicU64::new(0));
    // delivery reports
    {
        let rx_bytes = rx_bytes.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let mut m = [0u8; 16];
                m[..8].copy_from_slice(&rx_bytes.load(Ordering::SeqCst).to_le_bytes());
                m[8..].copy_from_slice(&now_us().to_le_bytes());
                if ctl_tx.write_all(&m).await.is_err() {
                    return;
                }
            }
        });
    }
    // datagrams
    {
        let (conn, st, log, rx_bytes) = (conn.clone(), st.clone(), log.clone(), rx_bytes.clone());
        tokio::spawn(async move {
            while let Ok(d) = conn.read_datagram().await {
                rx_bytes.fetch_add(d.len() as u64, Ordering::SeqCst);
                if d.len() < 9 || d[0] as usize >= NS {
                    continue;
                }
                let start = u64::from_le_bytes(d[1..9].try_into().unwrap());
                apply_live(&st, &log, d[0] as usize, start, &d[9..], 'd');
            }
        });
    }
    // uni streams
    {
        let (conn, st, log, rx_bytes) = (conn.clone(), st.clone(), log.clone(), rx_bytes.clone());
        tokio::spawn(async move {
            while let Ok(mut s) = conn.accept_uni().await {
                let (st, log, rx_bytes) = (st.clone(), log.clone(), rx_bytes.clone());
                tokio::spawn(async move {
                    let mut h = [0u8; 3];
                    if s.read_exact(&mut h).await.is_err() {
                        return;
                    }
                    rx_bytes.fetch_add(3, Ordering::SeqCst);
                    let (tag, sid, att) = (h[0], h[1] as usize, h[2]);
                    match tag {
                        b'L' => loop {
                            match s.read_chunk(64 * 1024, true).await {
                                Ok(Some(ch)) => {
                                    rx_bytes.fetch_add(ch.bytes.len() as u64, Ordering::SeqCst);
                                    apply_live(&st, &log, sid, ch.offset - 3, &ch.bytes, 's');
                                }
                                Ok(None) => break,
                                Err(e) => {
                                    log.ev(format!("{{\"k\":\"live_err\",\"s\":{sid},\"e\":{}}}", jstr(&e.to_string())));
                                    break;
                                }
                            }
                        },
                        b'C' | b'H' => {
                            let t0 = now_us();
                            log.ev(format!("{{\"k\":\"bf\",\"s\":{sid},\"kind\":\"{}\",\"a\":{att},\"t\":{t0}}}", tag as char));
                            let mut got = 0u64;
                            let mut bad = 0u64;
                            loop {
                                match s.read_chunk(64 * 1024, true).await {
                                    Ok(Some(ch)) => {
                                        rx_bytes.fetch_add(ch.bytes.len() as u64, Ordering::SeqCst);
                                        let o0 = ch.offset - 3;
                                        if o0 != got {
                                            bad += 1;
                                        }
                                        for (j, b) in ch.bytes.iter().enumerate() {
                                            if *b != bulk_byte(sid, tag, o0 + j as u64) {
                                                bad += 1;
                                            }
                                        }
                                        got += ch.bytes.len() as u64;
                                    }
                                    Ok(None) => {
                                        let t = now_us();
                                        log.ev(format!("{{\"k\":\"bd\",\"s\":{sid},\"kind\":\"{}\",\"a\":{att},\"t\":{t},\"n\":{got},\"bad\":{bad}}}", tag as char));
                                        let mut g = st.lock().unwrap();
                                        g.bulk_done += 1;
                                        g.bulk_bad += bad;
                                        break;
                                    }
                                    Err(e) => {
                                        log.ev(format!("{{\"k\":\"br\",\"s\":{sid},\"kind\":\"{}\",\"a\":{att},\"t\":{},\"got\":{got},\"e\":{}}}", tag as char, now_us(), jstr(&e.to_string())));
                                        break;
                                    }
                                }
                            }
                        }
                        b'T' => {
                            let mut r = [0u8; STATUS_REC];
                            while s.read_exact(&mut r).await.is_ok() {
                                rx_bytes.fetch_add(STATUS_REC as u64, Ordering::SeqCst);
                                let seq = u32::from_le_bytes(r[1..5].try_into().unwrap());
                                let p = u64::from_le_bytes(r[5..13].try_into().unwrap());
                                log.ev(format!("{{\"k\":\"st\",\"s\":{},\"seq\":{seq},\"p\":{p},\"t\":{}}}", r[0], now_us()));
                            }
                        }
                        _ => {}
                    }
                });
            }
        });
    }
    let mut m = [0u8; NS * 17 + 1];
    ctl_rx.read_exact(&mut m).await?;
    let t_end = now_us();
    let mut tot = [(0u64, 0u64, false); NS];
    for s in 0..NS {
        let b = &m[s * 17..s * 17 + 17];
        tot[s] = (u64::from_le_bytes(b[..8].try_into().unwrap()), u64::from_le_bytes(b[8..16].try_into().unwrap()), b[16] == 1);
    }
    let nbulk = m[NS * 17] as usize;
    let deadline = Instant::now() + Duration::from_millis(a.u("drain-ms", 60_000));
    loop {
        let ok = {
            let g = st.lock().unwrap();
            g.bulk_done >= nbulk && (0..NS).all(|s| !tot[s].2 || g.sess[s].view.prefix >= tot[s].0)
        };
        if ok || Instant::now() > deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let g = st.lock().unwrap();
    let mut per = Vec::new();
    let mut all_ok = g.bulk_done >= nbulk && g.bulk_bad == 0;
    for s in 0..NS {
        let ss = &g.sess[s];
        let p = ss.view.prefix as usize;
        let full = p as u64 >= tot[s].0;
        let hash_ok = !full || fnv(&ss.buf[..tot[s].0 as usize]) == tot[s].1;
        let ok = ss.bad == 0 && hash_ok && (full || !tot[s].2);
        all_ok &= ok;
        per.push(format!("{{\"s\":{s},\"prefix\":{p},\"total\":{},\"must\":{},\"bad\":{},\"hash_ok\":{hash_ok},\"ok\":{ok}}}", tot[s].0, tot[s].2, ss.bad));
    }
    log.ev(format!(
        "{{\"k\":\"final\",\"t\":{},\"t_end_msg\":{t_end},\"bulk_done\":{},\"bulk_expected\":{nbulk},\"bulk_bad\":{},\"all_ok\":{all_ok},\"sess\":[{}],\"cpu_us\":{},\"stats\":{}}}",
        now_us(),
        g.bulk_done,
        g.bulk_bad,
        per.join(","),
        cpu_us(),
        stats_json(&conn)
    ));
    drop(g);
    conn.close(0u32.into(), b"done");
    ep.wait_idle().await;
    log.flush();
    Ok(())
}
