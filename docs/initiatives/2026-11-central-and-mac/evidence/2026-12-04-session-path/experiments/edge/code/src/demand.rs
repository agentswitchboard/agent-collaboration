//! Demand fetch-ahead experiment: scrolling back inside the viewed session while pages are fetched ahead.
//! Sender = QUIC server (session machine). Receiver = QUIC client (near side, holds the reader model).
//! Synthetic filler only. Session 0 = F (in view), 1..=5 = B1..B5 (status only; B1 gets live text after a MOVE).
//!
//! Scheduler order (one order, looked up at every hand-over to QUIC):
//!   1 viewed live text  2 requested page  3 status records  4 nearby pages (paced)  5 other pages (N = all, paced)
//! Control stream, client -> machine:  'r'[u64 rx bytes][u64 t]  rate report every 50 ms
//!   'D'[s u8][oldest held i16][reader i16][n u8]   demand (n = 255 means all)
//!   'Q'[s u8][page u8][bytes u32]                    requested page (place 2)
//!   'N'[s u8][page u8][bytes u32]                    PULL: ordinary page request (place 4)
//!   'E'                                              run over
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use anyhow::{anyhow, bail, Result};
use bytes::Bytes;
use quinn::{ClientConfig, Endpoint, SendStream, VarInt};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use tokio::{
    sync::{mpsc, Notify},
    time::Instant,
};

use crate::common::*;
use crate::prio::{bulk_byte, cpu_us, fnv, text_byte, w2i};

const NS: usize = 6;
const CHUNK: usize = 4096;
const MARGIN: u64 = 16 * 1024;
const RESERVE: u64 = 8 * 1024;
const STATUS_REC: usize = 100;
const LIVE_RATE: f64 = 363.0;
const LIVE_PIECE: usize = 5;
const ALL: u8 = 255;

fn page_tag(pg: u8) -> u8 {
    0x80 | (pg & 0x7f)
}

fn page_data(s: usize, pg: u8, n: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(n + 3);
    v.extend_from_slice(&[b'P', s as u8, pg]);
    let tag = page_tag(pg);
    for o in 0..n as u64 {
        v.push(bulk_byte(s, tag, o));
    }
    v
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pc {
    Requested,
    Nearby,
    Other,
}
impl Pc {
    fn name(self) -> &'static str {
        match self {
            Pc::Requested => "requested",
            Pc::Nearby => "nearby",
            Pc::Other => "other",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fk {
    Live,
    Status,
    Page,
}

struct Flow {
    s: usize,
    kind: Fk,
    pg: u8,
    pc: Pc,
    st: Option<SendStream>,
    pending: Vec<u8>,
    off: usize,
    finish_when_empty: bool,
    finished: bool,
    dead: bool,
    abandoned: bool,
    handed_total: u64,
}

enum Data {
    Live(usize, Vec<u8>),
    Status(Vec<u8>),
}

#[derive(Debug)]
enum Ctl {
    Demand { s: usize, oldest: i32, reader: i32, n: u8 },
    Req { s: usize, pg: u8, bytes: usize },
    Pull { s: usize, pg: u8, bytes: usize },
    End,
}

#[derive(Clone)]
struct Cfg {
    cap_bps: f64,
    npages: i32,
    page_bytes: usize,
    paced: bool,
    pull: bool,
    rate_floor: f64,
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
    let anchor_i = Instant::now();
    let anchor_w = now_us();
    let cfg = Cfg {
        cap_bps: a.f("cap-bps", 0.0),
        npages: a.u("npages", 60) as i32,
        page_bytes: a.u("page-bytes", 50_000) as usize,
        paced: a.u("paced", 1) == 1,
        pull: a.opt("mode") == Some("pull"),
        rate_floor: a.f("rate-floor", 1_048_576.0),
    };
    log.ev(format!(
        "{{\"k\":\"plan\",\"t\":{anchor_w},\"cap\":{},\"npages\":{},\"page_bytes\":{},\"paced\":{},\"pull\":{}}}",
        cfg.cap_bps, cfg.npages, cfg.page_bytes, cfg.paced, cfg.pull
    ));

    let rate = Arc::new(AtomicU64::new(0));
    let (ctl_ev_tx, ctl_ev_rx) = mpsc::unbounded_channel::<Ctl>();
    // control reader: rate reports, demand, requests, end
    {
        let (rate, log) = (rate.clone(), log.clone());
        tokio::spawn(async move {
            let mut hist: VecDeque<(u64, u64)> = VecDeque::new();
            let mut rates: VecDeque<(u64, u64)> = VecDeque::new();
            loop {
                let mut ty = [0u8; 1];
                if ctl_rx.read_exact(&mut ty).await.is_err() {
                    return;
                }
                match ty[0] {
                    b'r' => {
                        let mut b = [0u8; 16];
                        if ctl_rx.read_exact(&mut b).await.is_err() {
                            return;
                        }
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
                    b'D' => {
                        let mut b = [0u8; 6];
                        if ctl_rx.read_exact(&mut b).await.is_err() {
                            return;
                        }
                        let s = b[0] as usize;
                        let oldest = i16::from_le_bytes([b[1], b[2]]) as i32;
                        let reader = i16::from_le_bytes([b[3], b[4]]) as i32;
                        let n = b[5];
                        log.ev(format!("{{\"k\":\"rx_D\",\"t\":{},\"s\":{s},\"oldest\":{oldest},\"reader\":{reader},\"n\":{n}}}", now_us()));
                        let _ = ctl_ev_tx.send(Ctl::Demand { s, oldest, reader, n });
                    }
                    b'Q' | b'N' => {
                        let mut b = [0u8; 6];
                        if ctl_rx.read_exact(&mut b).await.is_err() {
                            return;
                        }
                        let s = b[0] as usize;
                        let pg = b[1];
                        let bytes = u32::from_le_bytes(b[2..6].try_into().unwrap()) as usize;
                        log.ev(format!("{{\"k\":\"rx_{}\",\"t\":{},\"s\":{s},\"pg\":{pg},\"bytes\":{bytes}}}", ty[0] as char, now_us()));
                        let _ = ctl_ev_tx.send(if ty[0] == b'Q' { Ctl::Req { s, pg, bytes } } else { Ctl::Pull { s, pg, bytes } });
                    }
                    b'E' => {
                        log.ev(format!("{{\"k\":\"rx_E\",\"t\":{}}}", now_us()));
                        let _ = ctl_ev_tx.send(Ctl::End);
                    }
                    other => {
                        log.ev(format!("{{\"k\":\"ctl_bad\",\"t\":{},\"b\":{other}}}", now_us()));
                        return;
                    }
                }
            }
        });
    }

    let view = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let b1_start = Arc::new(AtomicU64::new(0));
    let shared: Arc<Vec<Mutex<Vec<u8>>>> = Arc::new((0..NS).map(|_| Mutex::new(Vec::new())).collect());

    // datagram task (as the priority experiment): 20 ms tick, [s][u64 start][last 128 bytes]; repeats 30 ms and 100 ms after the last
    let dg_task = {
        let (shared, view, conn, log, stop) = (shared.clone(), view.clone(), conn.clone(), log.clone(), stop.clone());
        let k = a.u("k", 128) as usize;
        tokio::spawn(async move {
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
                    let n = d.len();
                    let _ = conn.send_datagram(d.clone());
                    log.ev(format!("{{\"k\":\"h\",\"t\":{},\"s\":{v},\"kind\":\"live\",\"pg\":-1,\"n\":{n},\"dg\":1}}", now_us()));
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
                                log.ev(format!("{{\"k\":\"h\",\"t\":{},\"s\":{v},\"kind\":\"live\",\"pg\":-1,\"n\":{},\"dg\":2}}", now_us(), d.len()));
                                rsent += 1;
                            }
                            reps -= 1;
                            next_rep = if reps == 1 { Some(last_sent + 100_000) } else { None };
                        } else {
                            next_rep = None;
                        }
                    }
                }
                if stop.load(Ordering::SeqCst) && next_rep.is_none() {
                    break;
                }
            }
            log.ev(format!("{{\"k\":\"dg_stats\",\"sent\":{sent},\"repeats\":{rsent}}}"));
        })
    };

    let (data_tx, data_rx) = mpsc::unbounded_channel::<Data>();
    let sched_task = {
        let (conn, log, cfg, rate, view, stop, b1_start) = (conn.clone(), log.clone(), cfg.clone(), rate.clone(), view.clone(), stop.clone(), b1_start.clone());
        tokio::spawn(async move {
            let mut s = Sched::new(conn, log.clone(), cfg, rate, view, stop, b1_start);
            if let Err(e) = s.run(data_rx, ctl_ev_rx).await {
                log.ev(format!("{{\"k\":\"sched_err\",\"t\":{},\"e\":{}}}", now_us(), jstr(&format!("{e:#}"))));
            }
        })
    };

    // status ticker: one 100-byte record per second for every session not in view
    {
        let (data_tx, view, stop) = (data_tx.clone(), view.clone(), stop.clone());
        tokio::spawn(async move {
            let mut seq = 0u32;
            let mut t = anchor_w + 1_000_000;
            loop {
                while now_us() < t {
                    if stop.load(Ordering::SeqCst) {
                        return;
                    }
                    let rem = t.saturating_sub(now_us()).min(50_000);
                    tokio::time::sleep(Duration::from_micros(rem)).await;
                }
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                let v = view.load(Ordering::SeqCst);
                for s in 0..NS {
                    if s == v {
                        continue;
                    }
                    let mut r = vec![0x2eu8; STATUS_REC];
                    r[0] = s as u8;
                    r[1..5].copy_from_slice(&seq.to_le_bytes());
                    r[5..13].copy_from_slice(&now_us().to_le_bytes());
                    seq += 1;
                    if data_tx.send(Data::Status(r)).is_err() {
                        return;
                    }
                }
                t += 1_000_000;
            }
        });
    }

    // live producers: F from the start; B1 from the moment the machine receives a move to B1
    let mut prods = Vec::new();
    for s in 0..2usize {
        let (log, shared, data_tx, stop, b1_start) = (log.clone(), shared.clone(), data_tx.clone(), stop.clone(), b1_start.clone());
        prods.push(tokio::spawn(async move {
            let start_w = if s == 0 {
                anchor_w + 50_000
            } else {
                loop {
                    if stop.load(Ordering::SeqCst) {
                        return (s, 0u64, fnv(&[]));
                    }
                    let v = b1_start.load(Ordering::SeqCst);
                    if v != 0 {
                        break v;
                    }
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
            };
            let mut text: Vec<u8> = Vec::new();
            let mut k = 0u64;
            loop {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let w = start_w + (k as f64 * 1e6 / LIVE_RATE) as u64;
                tokio::time::sleep_until(w2i(anchor_i, anchor_w, w)).await;
                let st = text.len() as u64;
                for o in st..st + LIVE_PIECE as u64 {
                    text.push(text_byte(s, o));
                }
                let b = text[st as usize..].to_vec();
                shared[s].lock().unwrap().extend_from_slice(&b);
                let t = now_us();
                log.ev(format!("{{\"k\":\"p\",\"s\":{s},\"i\":{k},\"e\":{},\"t\":{t}}}", text.len()));
                let _ = data_tx.send(Data::Live(s, b));
                k += 1;
            }
            (s, text.len() as u64, fnv(&text))
        }));
    }
    drop(data_tx);
    let mut totals = [(0u64, fnv(&[])); NS];
    for p in prods {
        let (s, n, h) = p.await?;
        totals[s] = (n, h);
    }
    // end message: per session live total and hash, and whether that session's live text must be complete
    let fv = view.load(Ordering::SeqCst);
    let mut m = Vec::new();
    for s in 0..NS {
        m.extend_from_slice(&totals[s].0.to_le_bytes());
        m.extend_from_slice(&totals[s].1.to_le_bytes());
        m.push((s == fv) as u8);
    }
    ctl_tx.write_all(&m).await?;
    log.ev(format!("{{\"k\":\"produced_all\",\"t\":{}}}", now_us()));
    let _ = dg_task.await;
    let _ = sched_task.await;
    Ok(())
}

struct Sched {
    conn: quinn::Connection,
    log: Arc<Log>,
    cfg: Cfg,
    rate: Arc<AtomicU64>,
    view_a: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    b1_start: Arc<AtomicU64>,
    flows: Vec<Flow>,
    v: usize,
    last_queued: [i32; NS],
    ended: bool,
}

impl Sched {
    fn new(conn: quinn::Connection, log: Arc<Log>, cfg: Cfg, rate: Arc<AtomicU64>, view_a: Arc<AtomicUsize>, stop: Arc<AtomicBool>, b1_start: Arc<AtomicU64>) -> Sched {
        let mut flows = Vec::new();
        for s in 0..NS {
            flows.push(Flow { s, kind: Fk::Live, pg: 0, pc: Pc::Other, st: None, pending: vec![b'L', s as u8, 0], off: 0, finish_when_empty: false, finished: false, dead: s >= 2, abandoned: false, handed_total: 0 });
        }
        flows.push(Flow { s: 0xff, kind: Fk::Status, pg: 0, pc: Pc::Other, st: None, pending: vec![b'T', 0xff, 0], off: 0, finish_when_empty: false, finished: false, dead: false, abandoned: false, handed_total: 0 });
        Sched { conn, log, cfg, rate, view_a, stop, b1_start, flows, v: 0, last_queued: [-1; NS], ended: false }
    }

    fn class_of(&self, f: &Flow) -> u8 {
        if f.dead || f.finished || f.abandoned {
            return 0;
        }
        match f.kind {
            Fk::Live => {
                if f.s == self.v {
                    1
                } else {
                    0
                }
            }
            Fk::Status => 3,
            Fk::Page => match f.pc {
                Pc::Requested => 2,
                Pc::Nearby => 4,
                Pc::Other => 5,
            },
        }
    }

    fn find_page(&self, s: usize, pg: u8) -> Option<usize> {
        self.flows.iter().position(|f| f.kind == Fk::Page && f.s == s && f.pg == pg && !f.abandoned && !f.dead)
    }

    fn add_page(&mut self, s: usize, pg: u8, bytes: usize, pc: Pc) {
        self.flows.push(Flow { s, kind: Fk::Page, pg, pc, st: None, pending: page_data(s, pg, bytes), off: 0, finish_when_empty: true, finished: false, dead: false, abandoned: false, handed_total: 0 });
        if (pg as i32) > self.last_queued[s] {
            self.last_queued[s] = pg as i32;
        }
        self.log.ev(format!("{{\"k\":\"queue\",\"t\":{},\"s\":{s},\"pg\":{pg},\"kind\":\"{}\",\"bytes\":{bytes}}}", now_us(), pc.name()));
    }

    fn abandon_pages(&mut self, only_s: Option<usize>, why: &str) {
        let mut ab = Vec::new();
        for f in self.flows.iter_mut() {
            if f.kind == Fk::Page && !f.finished && !f.dead && !f.abandoned && only_s.map(|s| s == f.s).unwrap_or(true) {
                f.abandoned = true;
                ab.push(format!("[{},{},{},{}]", f.s, f.pg, f.off.saturating_sub(3), f.pending.len() - 3));
            }
        }
        self.log.ev(format!("{{\"k\":\"abandon\",\"why\":\"{why}\",\"t\":{},\"pages\":[{}]}}", now_us(), ab.join(",")));
    }

    fn on_ctl(&mut self, c: Ctl) {
        match c {
            Ctl::Demand { s, oldest, reader, n } => {
                if s != self.v {
                    let old = self.v;
                    self.abandon_pages(Some(old), "move");
                    self.v = s;
                    self.view_a.store(s, Ordering::SeqCst);
                    if s == 1 && self.b1_start.load(Ordering::SeqCst) == 0 {
                        self.b1_start.store(now_us(), Ordering::SeqCst);
                    }
                    self.log.ev(format!("{{\"k\":\"move\",\"t\":{},\"from\":{old},\"to\":{s}}}", now_us()));
                }
                if self.cfg.pull || self.ended {
                    return;
                }
                let last = self.cfg.npages - 1;
                let target = if n == ALL { last } else { (reader + n as i32).min(last) };
                let from = self.last_queued[s].max(oldest).max(reader) + 1;
                let pc = if n == ALL { Pc::Other } else { Pc::Nearby };
                for p in from..=target {
                    self.add_page(s, p as u8, self.cfg.page_bytes, pc);
                }
            }
            Ctl::Req { s, pg, bytes } => {
                if self.ended {
                    return;
                }
                match self.find_page(s, pg) {
                    Some(i) => {
                        let f = &mut self.flows[i];
                        if f.off < f.pending.len() {
                            let was = f.pc;
                            f.pc = Pc::Requested;
                            self.log.ev(format!("{{\"k\":\"promote\",\"t\":{},\"s\":{s},\"pg\":{pg},\"was\":\"{}\",\"handed\":{},\"len\":{}}}", now_us(), was.name(), f.off.saturating_sub(3), f.pending.len() - 3));
                        } else {
                            self.log.ev(format!("{{\"k\":\"req_inflight\",\"t\":{},\"s\":{s},\"pg\":{pg}}}", now_us()));
                        }
                    }
                    None => self.add_page(s, pg, bytes, Pc::Requested),
                }
            }
            Ctl::Pull { s, pg, bytes } => {
                if self.ended {
                    return;
                }
                if self.find_page(s, pg).is_none() {
                    self.add_page(s, pg, bytes, Pc::Nearby);
                }
            }
            Ctl::End => {
                self.ended = true;
                self.stop.store(true, Ordering::SeqCst);
                self.abandon_pages(None, "end");
            }
        }
    }

    fn on_data(&mut self, d: Data) {
        match d {
            Data::Live(s, b) => self.flows[s].pending.extend_from_slice(&b),
            Data::Status(r) => self.flows[NS].pending.extend_from_slice(&r),
        }
    }

    async fn run(&mut self, mut data_rx: mpsc::UnboundedReceiver<Data>, mut ctl_rx: mpsc::UnboundedReceiver<Ctl>) -> Result<()> {
        let mut data_open = true;
        let mut ctl_open = true;
        let mut tokens = 0.0f64;
        let mut last_tok = Instant::now();
        let mut w_cur: u64 = 64 * 1024;
        let mut last_w_update = Instant::now() - Duration::from_secs(1);
        let mut last_rate_log = Instant::now() - Duration::from_secs(1);
        loop {
            // window and rate. Capped links: the known cap (as SCHED). Uncapped (good): the receiver-reported delivery rate
            // (as SCHED: max of 150-200 ms samples over the last 1 s) with a floor of --rate-floor (default 1 MiB/s).
            // Without a floor the measured rate collapses when only paced work flows (pace = r/4 of what pace delivers);
            // quinn's BBR cwnd / min_rtt read ~4.7 GB/s in smoke runs, so it is logged (rc) but not used.
            let r_meas = self.rate.load(Ordering::SeqCst) as f64;
            let ps = self.conn.stats().path;
            let min_rtt = ps.min_rtt.as_secs_f64().max(1e-3);
            let r_cwnd = ps.cwnd as f64 / min_rtt;
            let r = if self.cfg.cap_bps > 0.0 { self.cfg.cap_bps } else { r_meas.max(self.cfg.rate_floor) };
            if last_w_update.elapsed() >= Duration::from_millis(10) {
                last_w_update = Instant::now();
                let k = if self.cfg.cap_bps > 0.0 { 1.0 } else { 2.0 };
                w_cur = ((k * r * min_rtt) as u64).max(48 * 1024) + MARGIN;
                if last_rate_log.elapsed() >= Duration::from_millis(100) {
                    last_rate_log = Instant::now();
                    self.log.ev(format!("{{\"k\":\"rate\",\"t\":{},\"r\":{},\"rm\":{},\"rc\":{},\"w\":{w_cur},\"cwnd\":{},\"rtt\":{},\"min_rtt\":{}}}", now_us(), r as u64, r_meas as u64, r_cwnd as u64, ps.cwnd, ps.rtt.as_micros(), ps.min_rtt.as_micros()));
                }
            }
            let pace = r / 4.0;
            let depth = (pace * 0.010).max(2400.0);
            let nowi = Instant::now();
            tokens = (tokens + pace * (nowi - last_tok).as_secs_f64()).min(depth);
            last_tok = nowi;
            // pick: first class with something to send; within a class, live before anything, then creation order
            let mut pick: Option<(u8, usize)> = None;
            for c in 1..=5u8 {
                let mut best: Option<usize> = None;
                for (i, f) in self.flows.iter().enumerate() {
                    if f.off >= f.pending.len() || self.class_of(f) != c {
                        continue;
                    }
                    if c >= 4 && self.cfg.paced && tokens < 1200.0f64.min((f.pending.len() - f.off) as f64) {
                        continue;
                    }
                    if best.is_none() {
                        best = Some(i);
                    }
                }
                if let Some(b) = best {
                    pick = Some((c, b));
                    break;
                }
            }
            let paced_waiting = self.cfg.paced && self.flows.iter().any(|f| f.off < f.pending.len() && self.class_of(f) >= 4);
            let tok_wake = if paced_waiting && pick.map(|p| p.0 > 3).unwrap_or(true) { Some(Instant::now() + Duration::from_millis(2)) } else { None };
            let Some((c, fi)) = pick else {
                let hi_pending = self.flows.iter().any(|f| f.off < f.pending.len() && matches!(self.class_of(f), 1..=3));
                if self.ended && !data_open && !hi_pending {
                    break;
                }
                enum W {
                    Data(Option<Data>),
                    Ctl(Option<Ctl>),
                    Timer,
                }
                let w = tokio::select! {
                    biased;
                    c = ctl_rx.recv(), if ctl_open => W::Ctl(c),
                    d = data_rx.recv(), if data_open => W::Data(d),
                    _ = tokio::time::sleep_until(tok_wake.unwrap_or(Instant::now() + Duration::from_millis(50))) => W::Timer,
                };
                match w {
                    W::Data(Some(d)) => self.on_data(d),
                    W::Data(None) => data_open = false,
                    W::Ctl(Some(c)) => self.on_ctl(c),
                    W::Ctl(None) => ctl_open = false,
                    W::Timer => {}
                }
                continue;
            };
            if self.flows[fi].st.is_none() {
                let st = self.conn.open_uni().await?;
                self.flows[fi].st = Some(st);
            }
            let low = c >= 3;
            self.conn.set_send_window(if low { w_cur - RESERVE } else { w_cur });
            let mut n = (self.flows[fi].pending.len() - self.flows[fi].off).min(CHUNK);
            if c >= 4 && self.cfg.paced {
                n = n.min(tokens as usize).max(1);
            }
            enum O {
                Data(Option<Data>),
                Ctl(Option<Ctl>),
                Wrote(std::result::Result<usize, quinn::WriteError>),
            }
            let out = {
                let f = &mut self.flows[fi];
                let (off, st) = (f.off, f.st.as_mut().unwrap());
                let fut = st.write(&f.pending[off..off + n]);
                tokio::select! {
                    biased;
                    c = ctl_rx.recv(), if ctl_open => O::Ctl(c),
                    d = data_rx.recv(), if data_open => O::Data(d),
                    r = fut => O::Wrote(r),
                }
            };
            match out {
                O::Data(Some(d)) => self.on_data(d),
                O::Data(None) => data_open = false,
                O::Ctl(Some(c)) => self.on_ctl(c),
                O::Ctl(None) => ctl_open = false,
                O::Wrote(Ok(w)) => {
                    let pcname = {
                        let f = &self.flows[fi];
                        match f.kind {
                            Fk::Live => "live",
                            Fk::Status => "status",
                            Fk::Page => f.pc.name(),
                        }
                    };
                    let f = &mut self.flows[fi];
                    let hdr = if f.kind == Fk::Page { 3usize.saturating_sub(f.off).min(w) } else { 0 };
                    let pg: i32 = if f.kind == Fk::Page { f.pg as i32 } else { -1 };
                    let s: i32 = if f.kind == Fk::Status { -1 } else { f.s as i32 };
                    self.log.ev(format!("{{\"k\":\"h\",\"t\":{},\"s\":{s},\"kind\":\"{pcname}\",\"pg\":{pg},\"n\":{},\"hdr\":{hdr},\"c\":{c}}}", now_us(), w));
                    f.off += w;
                    f.handed_total += w as u64;
                    if c >= 4 && self.cfg.paced {
                        tokens -= w as f64;
                    }
                    if f.off >= f.pending.len() {
                        if f.finish_when_empty {
                            let st = f.st.as_mut().unwrap();
                            let _ = st.finish();
                            f.finished = true;
                            self.log.ev(format!("{{\"k\":\"handed\",\"s\":{},\"pg\":{},\"kind\":\"{pcname}\",\"t\":{}}}", f.s, f.pg, now_us()));
                        } else if f.off > 1 << 16 {
                            f.pending.drain(..f.off);
                            f.off = 0;
                        }
                    }
                }
                O::Wrote(Err(e)) => {
                    self.log.ev(format!("{{\"k\":\"write_err\",\"s\":{},\"pg\":{},\"e\":{}}}", self.flows[fi].s, self.flows[fi].pg, jstr(&e.to_string())));
                    self.flows[fi].dead = true;
                }
            }
        }
        // abandoned or unfinished pages: reset (whatever is still inside QUIC is discarded); live and status: finish
        for f in self.flows.iter_mut() {
            if let Some(st) = f.st.as_mut() {
                if f.kind == Fk::Page && !f.finished && !f.dead {
                    let _ = st.reset(VarInt::from_u32(9));
                    f.dead = true;
                } else if f.kind != Fk::Page && !f.dead {
                    let _ = st.finish();
                }
            }
        }
        for f in self.flows.iter_mut() {
            if let Some(st) = f.st.as_mut() {
                if !f.dead {
                    let _ = tokio::time::timeout(Duration::from_secs(30), st.stopped()).await;
                }
            }
        }
        self.log.ev(format!("{{\"k\":\"sched_done\",\"t\":{}}}", now_us()));
        Ok(())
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

/// Client-side state shared by the reader, the stream readers and the control writer.
struct CState {
    sess: Vec<Sess>,
    held: HashMap<(usize, u8), u64>,
    expected: HashMap<(usize, u8), usize>,
    requested: HashSet<(usize, u8)>,
    page_bad: u64,
    pages_done: u64,
    view: usize,
    reader: i32,
    n: u8,
    npages: i32,
    page_bytes: usize,
    pull: bool,
    pull_next: i32,
    pull_out: Option<i32>,
    demand_on: bool,
}

impl CState {
    fn oldest_held(&self, s: usize) -> i32 {
        let mut p = -1;
        while self.held.contains_key(&(s, (p + 1) as u8)) && p + 1 < self.npages {
            p += 1;
        }
        p
    }
    fn demand_msg(&self) -> Vec<u8> {
        let mut m = vec![b'D', self.view as u8];
        m.extend_from_slice(&(self.oldest_held(self.view) as i16).to_le_bytes());
        m.extend_from_slice(&(self.reader as i16).to_le_bytes());
        m.push(self.n);
        m
    }
    fn page_msg(ty: u8, s: usize, pg: i32, bytes: usize) -> Vec<u8> {
        let mut m = vec![ty, s as u8, pg as u8];
        m.extend_from_slice(&(bytes as u32).to_le_bytes());
        m
    }
    fn limit(&self) -> i32 {
        if self.n == ALL {
            self.npages - 1
        } else {
            (self.reader + self.n as i32).min(self.npages - 1)
        }
    }
    /// PULL: one cursor request outstanding at a time, for the next page not held within reader + N.
    fn pull_kick(&mut self) -> Vec<u8> {
        if !self.pull || !self.demand_on || self.pull_out.is_some() {
            return vec![];
        }
        let lim = self.limit();
        while self.pull_next <= lim && self.held.contains_key(&(self.view, self.pull_next as u8)) {
            self.pull_next += 1;
        }
        if self.pull_next <= lim {
            self.pull_out = Some(self.pull_next);
            self.expected.insert((self.view, self.pull_next as u8), self.page_bytes);
            return Self::page_msg(b'N', self.view, self.pull_next, self.page_bytes);
        }
        vec![]
    }
}

fn apply_live(st: &Mutex<CState>, log: &Log, s: usize, start: u64, bytes: &[u8], src: char) {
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
    let adv = ss.view.add(start, end);
    let n = ss.view.prefix;
    drop(g);
    log.ev(format!("{{\"k\":\"a\",\"t\":{t},\"s\":{s},\"kind\":\"live\",\"pg\":-1,\"n\":{},\"dg\":{}}}", bytes.len(), (src == 'd') as u8));
    if adv {
        log.ev(format!("{{\"k\":\"v\",\"s\":{s},\"t\":{t},\"n\":{n},\"src\":\"{src}\"}}"));
    }
}

async fn wait_held(st: &Mutex<CState>, notify: &Notify, key: (usize, u8), deadline: Instant) -> Option<u64> {
    loop {
        let fut = notify.notified();
        if let Some(t) = st.lock().unwrap().held.get(&key) {
            return Some(*t);
        }
        if Instant::now() >= deadline {
            return None;
        }
        let _ = tokio::time::timeout_at(deadline, fut).await;
    }
}

pub async fn recv(a: Args) -> Result<()> {
    let addr: SocketAddr = a.req("connect")?.parse()?;
    let log = Log::open(a.req("out")?)?;
    let rlog = Log::open(a.req("reader-out")?)?;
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
    let anchor_i = Instant::now();
    let anchor_w = now_us();
    log.ev(format!("{{\"k\":\"connected\",\"t\":{anchor_w}}}"));
    let (mut ctl_tx, mut ctl_rx) = conn.open_bi().await?;
    ctl_tx.write_all(&HELLO_MAGIC.to_le_bytes()).await?;

    let scenario = a.opt("scenario").unwrap_or("scroll").to_string();
    let n_arg = a.opt("n").unwrap_or("3");
    let n: u8 = if n_arg == "all" { ALL } else { n_arg.parse()? };
    let t_page_us = a.u("t-ms", 500) * 1000;
    let read_n = a.u("read-pages", 30) as i32;
    let scroll_w = anchor_w + a.u("scroll-at-ms", 3000) * 1000;
    let demand_at_scroll = a.opt("demand-start") == Some("scroll");
    let page_bytes = a.u("page-bytes", 50_000) as usize;
    let npages = a.u("npages", 60) as i32;
    let pull = a.opt("mode") == Some("pull");
    let move_at = a.opt_u("move-at-page").map(|v| v as i32);
    let outage_at = a.opt_u("outage-at-page").map(|v| v as i32);
    let trigger = a.opt("trigger").map(|s| s.to_string());
    let tail_cap_us = a.u("tail-cap-ms", 50_000) * 1000;
    log.ev(format!(
        "{{\"k\":\"plan\",\"t\":{anchor_w},\"scenario\":{},\"n\":{n},\"t_page_us\":{t_page_us},\"read_n\":{read_n},\"scroll\":{scroll_w},\"demand_at_scroll\":{demand_at_scroll},\"page_bytes\":{page_bytes},\"pull\":{pull}}}",
        jstr(&scenario)
    ));

    let st = Arc::new(Mutex::new(CState {
        sess: (0..NS).map(|_| Sess { buf: Vec::new(), bad: 0, view: View { prefix: 0, ahead: BTreeMap::new() } }).collect(),
        held: HashMap::new(),
        expected: HashMap::new(),
        requested: HashSet::new(),
        page_bad: 0,
        pages_done: 0,
        view: 0,
        reader: -1,
        n: if scenario == "scroll" || scenario == "move" || scenario == "outage" { n } else { 0 },
        npages,
        page_bytes,
        pull,
        pull_next: 0,
        pull_out: None,
        demand_on: false,
    }));
    let notify = Arc::new(Notify::new());
    let rx_bytes = Arc::new(AtomicU64::new(0));

    // control writer: every message is one write; a request and its demand are concatenated into one write
    let (ctl_q, mut ctl_qrx) = mpsc::unbounded_channel::<(Vec<u8>, &'static str)>();
    {
        let log = log.clone();
        tokio::spawn(async move {
            while let Some((m, what)) = ctl_qrx.recv().await {
                if what != "r" {
                    log.ev(format!("{{\"k\":\"tx_ctl\",\"t\":{},\"what\":\"{what}\",\"bytes\":{}}}", now_us(), m.len()));
                }
                if ctl_tx.write_all(&m).await.is_err() {
                    return;
                }
            }
        });
    }
    // delivery reports
    {
        let (rx_bytes, ctl_q) = (rx_bytes.clone(), ctl_q.clone());
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let mut m = vec![b'r'];
                m.extend_from_slice(&rx_bytes.load(Ordering::SeqCst).to_le_bytes());
                m.extend_from_slice(&now_us().to_le_bytes());
                if ctl_q.send((m, "r")).is_err() {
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
        let (conn, st, log, rx_bytes, notify, ctl_q) = (conn.clone(), st.clone(), log.clone(), rx_bytes.clone(), notify.clone(), ctl_q.clone());
        tokio::spawn(async move {
            while let Ok(mut s) = conn.accept_uni().await {
                let (st, log, rx_bytes, notify, ctl_q) = (st.clone(), log.clone(), rx_bytes.clone(), notify.clone(), ctl_q.clone());
                tokio::spawn(async move {
                    let mut h = [0u8; 3];
                    if s.read_exact(&mut h).await.is_err() {
                        return;
                    }
                    rx_bytes.fetch_add(3, Ordering::SeqCst);
                    let (tag, sid, pg) = (h[0], h[1] as usize, h[2]);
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
                        b'P' => {
                            log.ev(format!("{{\"k\":\"ps\",\"s\":{sid},\"pg\":{pg},\"t\":{}}}", now_us()));
                            let tagb = page_tag(pg);
                            let mut got = 0u64;
                            let mut bad = 0u64;
                            loop {
                                match s.read_chunk(64 * 1024, true).await {
                                    Ok(Some(ch)) => {
                                        let t = now_us();
                                        rx_bytes.fetch_add(ch.bytes.len() as u64, Ordering::SeqCst);
                                        let o0 = ch.offset - 3;
                                        if o0 != got {
                                            bad += 1;
                                        }
                                        for (j, b) in ch.bytes.iter().enumerate() {
                                            if *b != bulk_byte(sid, tagb, o0 + j as u64) {
                                                bad += 1;
                                            }
                                        }
                                        got += ch.bytes.len() as u64;
                                        let kind = {
                                            let g = st.lock().unwrap();
                                            if g.requested.contains(&(sid, pg)) {
                                                "requested"
                                            } else if g.n == ALL {
                                                "other"
                                            } else {
                                                "nearby"
                                            }
                                        };
                                        log.ev(format!("{{\"k\":\"a\",\"t\":{t},\"s\":{sid},\"kind\":\"{kind}\",\"pg\":{pg},\"n\":{},\"off\":{o0}}}", ch.bytes.len()));
                                    }
                                    Ok(None) => {
                                        let t = now_us();
                                        let mut g = st.lock().unwrap();
                                        let exp = g.expected.get(&(sid, pg)).copied().unwrap_or(g.page_bytes);
                                        if got != exp as u64 {
                                            bad += 1;
                                        }
                                        g.page_bad += bad;
                                        g.pages_done += 1;
                                        let before = g.oldest_held(sid);
                                        g.held.insert((sid, pg), t);
                                        let after = g.oldest_held(sid);
                                        let mut m = Vec::new();
                                        if g.pull && g.pull_out == Some(pg as i32) && sid == g.view {
                                            g.pull_out = None;
                                            g.pull_next = g.pull_next.max(pg as i32 + 1);
                                        }
                                        if sid == g.view && after != before && g.demand_on {
                                            m.extend_from_slice(&g.demand_msg());
                                        }
                                        if sid == g.view {
                                            m.extend_from_slice(&g.pull_kick());
                                        }
                                        drop(g);
                                        log.ev(format!("{{\"k\":\"pd\",\"s\":{sid},\"pg\":{pg},\"t\":{t},\"n\":{got},\"bad\":{bad}}}"));
                                        notify.notify_waiters();
                                        if !m.is_empty() {
                                            let _ = ctl_q.send((m, "held"));
                                        }
                                        break;
                                    }
                                    Err(e) => {
                                        log.ev(format!("{{\"k\":\"pr\",\"s\":{sid},\"pg\":{pg},\"t\":{},\"got\":{got},\"e\":{}}}", now_us(), jstr(&e.to_string())));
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
                                log.ev(format!("{{\"k\":\"st\",\"s\":{},\"seq\":{seq},\"p\":{p},\"t\":{},\"n\":{STATUS_REC}}}", r[0], now_us()));
                            }
                        }
                        _ => {}
                    }
                });
            }
        });
    }

    let send_ctl = |m: Vec<u8>, what: &'static str| {
        let _ = ctl_q.send((m, what));
    };
    let start_demand = |st: &Mutex<CState>| {
        let mut g = st.lock().unwrap();
        g.demand_on = true;
        let mut m = g.demand_msg();
        m.extend_from_slice(&g.pull_kick());
        m
    };

    // ---------------- reader model
    let end_deadline = anchor_i + Duration::from_secs(a.u("max-secs", 110));
    match scenario.as_str() {
        "scroll" | "outage" | "move" => {
            if !demand_at_scroll {
                let m = start_demand(&st);
                send_ctl(m, "demand0");
            }
            tokio::time::sleep_until(w2i(anchor_i, anchor_w, scroll_w)).await;
            if demand_at_scroll {
                let m = start_demand(&st);
                send_ctl(m, "demand0");
            }
            let mut last_page = -1;
            let mut t_next = now_us();
            let mut reader_done_w = 0u64;
            for k in 0..read_n {
                tokio::time::sleep_until(w2i(anchor_i, anchor_w, t_next)).await;
                let reached = now_us();
                if move_at == Some(k) {
                    // the view moves to B1: request B1's newest page and send the demand in one write
                    let m = {
                        let mut g = st.lock().unwrap();
                        g.view = 1;
                        g.reader = -1;
                        g.pull_next = 0;
                        g.pull_out = None;
                        g.requested.insert((1, 0));
                        g.expected.insert((1, 0), page_bytes);
                        let mut m = CState::page_msg(b'Q', 1, 0, page_bytes);
                        m.extend_from_slice(&g.demand_msg());
                        m
                    };
                    send_ctl(m, "move");
                    log.ev(format!("{{\"k\":\"move\",\"t\":{reached},\"to\":1,\"at_page\":{k}}}"));
                    let dl = Instant::now() + Duration::from_secs(20);
                    let arr = wait_held(&st, &notify, (1, 0), dl).await;
                    log.ev(format!("{{\"k\":\"b1_page\",\"t\":{},\"ms\":{}}}", arr.unwrap_or(0), arr.map(|x| (x as i64 - reached as i64) as f64 / 1000.0).unwrap_or(-1.0)));
                    let end = (reached + 5_000_000).max(arr.unwrap_or(0) + 3_000_000);
                    tokio::time::sleep_until(w2i(anchor_i, anchor_w, end)).await;
                    reader_done_w = reached;
                    break;
                }
                if outage_at == Some(k) {
                    if let Some(p) = &trigger {
                        let _ = std::fs::write(format!("{p}.tmp"), format!("{reached}"));
                        let _ = std::fs::rename(format!("{p}.tmp"), p);
                    }
                    log.ev(format!("{{\"k\":\"outage_trigger\",\"t\":{reached},\"at_page\":{k}}}"));
                }
                let (held, m) = {
                    let mut g = st.lock().unwrap();
                    g.reader = k;
                    let held = g.held.contains_key(&(0, k as u8));
                    let mut m = Vec::new();
                    if !held {
                        g.requested.insert((0, k as u8));
                        g.expected.insert((0, k as u8), page_bytes);
                        if g.pull && g.pull_out.is_none() {
                            g.pull_out = Some(k);
                            g.pull_next = g.pull_next.max(k);
                        }
                        m.extend_from_slice(&CState::page_msg(b'Q', 0, k, page_bytes));
                    }
                    m.extend_from_slice(&g.demand_msg());
                    m.extend_from_slice(&g.pull_kick());
                    (held, m)
                };
                send_ctl(m, if held { "reader" } else { "request" });
                let arrived = if held {
                    reached
                } else {
                    let dl = Instant::now() + Duration::from_secs(60);
                    match wait_held(&st, &notify, (0, k as u8), dl).await {
                        Some(t) => t.max(reached),
                        None => {
                            log.ev(format!("{{\"k\":\"reader_timeout\",\"pg\":{k},\"t\":{}}}", now_us()));
                            now_us()
                        }
                    }
                };
                let wait_ms = (arrived - reached) as f64 / 1000.0;
                rlog.ev(format!("{{\"pg\":{k},\"t\":{reached},\"held\":{held},\"wait_ms\":{wait_ms:.3},\"t_arrived\":{arrived}}}"));
                last_page = k;
                t_next = arrived + t_page_us;
                reader_done_w = t_next;
            }
            if move_at.is_none() || last_page + 1 == read_n {
                tokio::time::sleep_until(w2i(anchor_i, anchor_w, reader_done_w)).await;
                log.ev(format!("{{\"k\":\"reader_done\",\"t\":{reader_done_w},\"last_page\":{last_page}}}"));
                // tail: until every page the demand calls for (up to last page + N) has arrived, or the cap
                let target = {
                    let g = st.lock().unwrap();
                    if g.n == ALL {
                        npages - 1
                    } else {
                        (last_page + g.n as i32).min(npages - 1)
                    }
                };
                let dl = Instant::now() + Duration::from_micros(tail_cap_us);
                for p in 0..=target {
                    if wait_held(&st, &notify, (0, p as u8), dl).await.is_none() {
                        log.ev(format!("{{\"k\":\"tail_cap\",\"t\":{},\"pg\":{p}}}", now_us()));
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        }
        "home" => {
            // the reader jumps to the top: requested pages of home-bytes each, one after another
            tokio::time::sleep_until(w2i(anchor_i, anchor_w, scroll_w)).await;
            let hb = a.u("home-bytes", 500_000) as usize;
            for k in 0..a.u("home-pages", 6) as i32 {
                let reached = now_us();
                {
                    let mut g = st.lock().unwrap();
                    g.requested.insert((0, k as u8));
                    g.expected.insert((0, k as u8), hb);
                }
                send_ctl(CState::page_msg(b'Q', 0, k, hb), "request");
                let dl = Instant::now() + Duration::from_secs(60);
                let arrived = wait_held(&st, &notify, (0, k as u8), dl).await.unwrap_or_else(now_us);
                rlog.ev(format!("{{\"pg\":{k},\"t\":{reached},\"held\":false,\"wait_ms\":{:.3},\"t_arrived\":{arrived},\"bytes\":{hb}}}", (arrived - reached) as f64 / 1000.0));
            }
            log.ev(format!("{{\"k\":\"reader_done\",\"t\":{}}}", now_us()));
            tokio::time::sleep(Duration::from_millis(1000)).await;
        }
        _ => {
            // base: no scrolling at all
            let end = scroll_w + a.u("base-secs", 15) * 1_000_000;
            tokio::time::sleep_until(w2i(anchor_i, anchor_w, end)).await;
            log.ev(format!("{{\"k\":\"reader_done\",\"t\":{}}}", now_us()));
        }
    }
    let _ = end_deadline;
    send_ctl(vec![b'E'], "end");

    let mut m = [0u8; NS * 17];
    ctl_rx.read_exact(&mut m).await?;
    let t_end = now_us();
    let mut tot = [(0u64, 0u64, false); NS];
    for s in 0..NS {
        let b = &m[s * 17..s * 17 + 17];
        tot[s] = (u64::from_le_bytes(b[..8].try_into().unwrap()), u64::from_le_bytes(b[8..16].try_into().unwrap()), b[16] == 1);
    }
    let deadline = Instant::now() + Duration::from_millis(a.u("drain-ms", 30_000));
    loop {
        let ok = {
            let g = st.lock().unwrap();
            (0..NS).all(|s| !tot[s].2 || g.sess[s].view.prefix >= tot[s].0)
        };
        if ok || Instant::now() > deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let g = st.lock().unwrap();
    let mut per = Vec::new();
    let mut all_ok = g.page_bad == 0;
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
        "{{\"k\":\"final\",\"t\":{},\"t_end_msg\":{t_end},\"pages_done\":{},\"page_bad\":{},\"all_ok\":{all_ok},\"sess\":[{}],\"cpu_us\":{},\"stats\":{}}}",
        now_us(),
        g.pages_done,
        g.page_bad,
        per.join(","),
        cpu_us(),
        stats_json(&conn)
    ));
    drop(g);
    conn.close(0u32.into(), b"done");
    let _ = tokio::time::timeout(Duration::from_secs(3), ep.wait_idle()).await;
    log.flush();
    rlog.flush();
    let _ = anchor_i;
    Ok(())
}
