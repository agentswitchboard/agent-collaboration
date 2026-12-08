//! Edge experiments (4 Dec 2026). Extends the demand experiment (copied, not shared).
//! A: live text of the viewed session sent as datagrams in one of several modes (R128, ACKDIFF, ACKDIFF-NEW, STREAM),
//!    with the full record always on the ordered stream. Receiver confirms its contiguous prefix by datagram.
//! B: WINDOW: the demand message carries "reader at the tail"; away from the tail the viewed session's order flips.
//! Synthetic filler only. Session 0 = viewed session; 1..=5 = other sessions (status only).
//!
//! Scheduler order, normal (and WINDOW at the tail):
//!   1 viewed live stream  2 requested page  3 status  4 nearby pages (paced unless --paced 0)  5 other pages
//! WINDOW away from the tail:
//!   1 requested page  2 nearby pages (not paced)  3 status  4 viewed live stream (paced at a quarter of the link)
//! Datagrams machine -> client: 'L'[s u8][u64 start][bytes]   live text from `start`
//!                              'G'[s u8][u64 X]              "tail has grown to offset X" (WINDOW away, 1 a second)
//! Datagrams client -> machine: 'A'[u32 seq][u64 prefix][u64 t]  confirmation of the contiguous prefix of session 0
//! Control stream, client -> machine: 'r'[u64 rx bytes][u64 t] | 'D'[s][oldest i16][reader i16][n u8][at_tail u8]
//!                                    | 'Q'[s][page u8][bytes u32] | 'E'
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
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
const PIECE_AVG: f64 = 4.65;
const BURST_BYTES: usize = 20_000;
const BURST_EVERY_US: u64 = 4_000_000;
const DG_HDR: usize = 10;
const ACKDIFF_MAX: usize = 1150;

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
}
impl Pc {
    fn name(self) -> &'static str {
        match self {
            Pc::Requested => "requested",
            Pc::Nearby => "nearby",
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
    Live(Vec<u8>),
    Status(Vec<u8>),
}

#[derive(Debug)]
enum Ctl {
    Demand { s: usize, oldest: i32, reader: i32, n: u8, at_tail: bool },
    Req { s: usize, pg: u8, bytes: usize },
    End,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DgMode {
    R128,
    AckDiff,
    AckDiffNew,
    Stream,
}

#[derive(Clone)]
struct Cfg {
    cap_bps: f64,
    npages: i32,
    page_bytes: usize,
    paced: bool,
    window: bool,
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
        window: a.opt("arr") == Some("window"),
        rate_floor: a.f("rate-floor", 1_048_576.0),
    };
    let dg_mode = match a.opt("dg").unwrap_or("r128") {
        "r128" => DgMode::R128,
        "ackdiff" => DgMode::AckDiff,
        "ackdiffnew" => DgMode::AckDiffNew,
        "stream" => DgMode::Stream,
        o => bail!("unknown --dg {o}"),
    };
    let bursty = a.opt("pattern") == Some("bursty");
    log.ev(format!(
        "{{\"k\":\"plan\",\"t\":{anchor_w},\"cap\":{},\"npages\":{},\"page_bytes\":{},\"paced\":{},\"window\":{},\"dg\":\"{:?}\",\"bursty\":{bursty},\"max_dg\":{}}}",
        cfg.cap_bps, cfg.npages, cfg.page_bytes, cfg.paced, cfg.window, dg_mode, conn.max_datagram_size().unwrap_or(0)
    ));

    let rate = Arc::new(AtomicU64::new(0));
    let (ctl_ev_tx, ctl_ev_rx) = mpsc::unbounded_channel::<Ctl>();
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
                        let mut b = [0u8; 7];
                        if ctl_rx.read_exact(&mut b).await.is_err() {
                            return;
                        }
                        let s = b[0] as usize;
                        let oldest = i16::from_le_bytes([b[1], b[2]]) as i32;
                        let reader = i16::from_le_bytes([b[3], b[4]]) as i32;
                        let n = b[5];
                        let at_tail = b[6] == 1;
                        log.ev(format!("{{\"k\":\"rx_D\",\"t\":{},\"s\":{s},\"oldest\":{oldest},\"reader\":{reader},\"n\":{n},\"at_tail\":{at_tail}}}", now_us()));
                        let _ = ctl_ev_tx.send(Ctl::Demand { s, oldest, reader, n, at_tail });
                    }
                    b'Q' => {
                        let mut b = [0u8; 6];
                        if ctl_rx.read_exact(&mut b).await.is_err() {
                            return;
                        }
                        let s = b[0] as usize;
                        let pg = b[1];
                        let bytes = u32::from_le_bytes(b[2..6].try_into().unwrap()) as usize;
                        log.ev(format!("{{\"k\":\"rx_Q\",\"t\":{},\"s\":{s},\"pg\":{pg},\"bytes\":{bytes}}}", now_us()));
                        let _ = ctl_ev_tx.send(Ctl::Req { s, pg, bytes });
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

    let stop = Arc::new(AtomicBool::new(false));
    let away = Arc::new(AtomicBool::new(false));
    let confirmed = Arc::new(AtomicU64::new(0));
    let shared: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));

    // confirmations from the receiver (datagrams client -> machine)
    {
        let (conn, log, confirmed) = (conn.clone(), log.clone(), confirmed.clone());
        tokio::spawn(async move {
            while let Ok(d) = conn.read_datagram().await {
                if d.len() < 21 || d[0] != b'A' {
                    continue;
                }
                let seq = u32::from_le_bytes(d[1..5].try_into().unwrap());
                let off = u64::from_le_bytes(d[5..13].try_into().unwrap());
                let ts = u64::from_le_bytes(d[13..21].try_into().unwrap());
                let prev = confirmed.fetch_max(off, Ordering::SeqCst);
                log.ev(format!("{{\"k\":\"ackh\",\"t\":{},\"seq\":{seq},\"off\":{off},\"ts\":{ts},\"adv\":{}}}", now_us(), off > prev));
            }
        });
    }

    // datagram task: one 20 ms tick for every mode
    let dg_task = {
        let (shared, conn, log, stop, away, confirmed) = (shared.clone(), conn.clone(), log.clone(), stop.clone(), away.clone(), confirmed.clone());
        let k = a.u("k", 128) as usize;
        tokio::spawn(async move {
            let tick = 20_000u64;
            let mut last_len = 0usize;
            let mut last_dg: Option<Bytes> = None;
            let mut last_sent = 0u64;
            let mut reps = 0u8;
            let mut next_rep: Option<u64> = None;
            let mut next_tail: Option<u64> = None;
            let mut alt_new = false;
            let mut last_max = 0usize;
            let (mut sent, mut rsent, mut errs) = (0u64, 0u64, 0u64);
            let send = |d: Bytes, start: u64, n: usize, r: u8, log: &Log, errs: &mut u64| {
                let sz = d.len();
                let res = conn.send_datagram(d);
                if res.is_err() {
                    *errs += 1;
                }
                log.ev(format!("{{\"k\":\"dg\",\"t\":{},\"o\":{start},\"n\":{n},\"r\":{r},\"sz\":{sz},\"ok\":{}}}", now_us(), res.is_ok()));
            };
            loop {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let now = now_us();
                let nt = (now / tick + 1) * tick;
                let wake = next_rep.map(|r| r.min(nt)).unwrap_or(nt);
                if wake > now {
                    tokio::time::sleep(Duration::from_micros(wake - now)).await;
                }
                let now = now_us();
                if dg_mode == DgMode::Stream {
                    continue;
                }
                if away.load(Ordering::SeqCst) {
                    // WINDOW away from the tail: live datagrams stop; one "tail has grown to X" a second
                    last_dg = None;
                    next_rep = None;
                    let nt0 = *next_tail.get_or_insert(now + 1_000_000);
                    if now + 500 >= nt0 {
                        let x = shared.lock().unwrap().len() as u64;
                        let mut d = vec![b'G', 0u8];
                        d.extend_from_slice(&x.to_le_bytes());
                        let sz = d.len();
                        let res = conn.send_datagram(Bytes::from(d));
                        log.ev(format!("{{\"k\":\"dgtail\",\"t\":{},\"x\":{x},\"sz\":{sz},\"ok\":{}}}", now_us(), res.is_ok()));
                        next_tail = Some(nt0 + 1_000_000);
                    }
                    continue;
                }
                next_tail = None;
                let maxdg = conn.max_datagram_size().unwrap_or(0);
                if maxdg != last_max {
                    last_max = maxdg;
                    log.ev(format!("{{\"k\":\"maxdg\",\"t\":{now},\"v\":{maxdg}}}"));
                }
                match dg_mode {
                    DgMode::R128 => {
                        // as the priority experiment: [last k bytes] on a 20 ms tick when the text grew; repeats at 30 and 100 ms
                        let (len, dg) = {
                            let t = shared.lock().unwrap();
                            let len = t.len();
                            if len > last_len && now + 500 >= nt {
                                let start = len.saturating_sub(k);
                                let mut d = Vec::with_capacity(DG_HDR + k);
                                d.push(b'L');
                                d.push(0u8);
                                d.extend_from_slice(&(start as u64).to_le_bytes());
                                d.extend_from_slice(&t[start..]);
                                (len, Some((Bytes::from(d), start as u64, len - start)))
                            } else {
                                (len, None)
                            }
                        };
                        if let Some((d, start, n)) = dg {
                            send(d.clone(), start, n, 0, &log, &mut errs);
                            sent += 1;
                            last_len = len;
                            last_dg = Some(d);
                            last_sent = now;
                            reps = 2;
                            next_rep = Some(now + 30_000);
                        } else if let Some(r) = next_rep {
                            if now + 500 >= r {
                                if len == last_len {
                                    if let Some(d) = &last_dg {
                                        let start = u64::from_le_bytes(d[2..10].try_into().unwrap());
                                        send(d.clone(), start, d.len() - DG_HDR, 3 - reps, &log, &mut errs);
                                        rsent += 1;
                                    }
                                    reps -= 1;
                                    next_rep = if reps == 1 { Some(last_sent + 100_000) } else { None };
                                } else {
                                    next_rep = None;
                                }
                            }
                        }
                    }
                    DgMode::AckDiff | DgMode::AckDiffNew => {
                        let cap = ACKDIFF_MAX.min(maxdg.saturating_sub(DG_HDR));
                        let c = confirmed.load(Ordering::SeqCst) as usize;
                        let dg = {
                            let t = shared.lock().unwrap();
                            let len = t.len();
                            if len > c && cap > 0 {
                                let (s0, e0) = if len - c <= cap {
                                    (c, len)
                                } else if dg_mode == DgMode::AckDiffNew && alt_new {
                                    (len - cap, len)
                                } else {
                                    (c, c + cap)
                                };
                                if len - c > cap {
                                    alt_new = !alt_new;
                                }
                                let mut d = Vec::with_capacity(DG_HDR + e0 - s0);
                                d.push(b'L');
                                d.push(0u8);
                                d.extend_from_slice(&(s0 as u64).to_le_bytes());
                                d.extend_from_slice(&t[s0..e0]);
                                Some((Bytes::from(d), s0 as u64, e0 - s0))
                            } else {
                                None
                            }
                        };
                        if let Some((d, start, n)) = dg {
                            send(d, start, n, 0, &log, &mut errs);
                            sent += 1;
                        }
                    }
                    DgMode::Stream => {}
                }
            }
            log.ev(format!("{{\"k\":\"dg_stats\",\"sent\":{sent},\"repeats\":{rsent},\"errs\":{errs}}}"));
        })
    };

    let (data_tx, data_rx) = mpsc::unbounded_channel::<Data>();
    let sched_task = {
        let (conn, log, cfg, rate, stop, away) = (conn.clone(), log.clone(), cfg.clone(), rate.clone(), stop.clone(), away.clone());
        tokio::spawn(async move {
            let mut s = Sched::new(conn, log.clone(), cfg, rate, stop, away);
            if let Err(e) = s.run(data_rx, ctl_ev_rx).await {
                log.ev(format!("{{\"k\":\"sched_err\",\"t\":{},\"e\":{}}}", now_us(), jstr(&format!("{e:#}"))));
            }
        })
    };

    // status ticker: one 100-byte record per second for each of the five other sessions
    {
        let (data_tx, stop) = (data_tx.clone(), stop.clone());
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
                for s in 1..NS {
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

    // live producer for session 0: FAST = 363 pieces a second averaging 4.65 bytes; BURSTY adds 20,000 bytes at once every 4 s
    let prod = {
        let (log, shared, data_tx, stop) = (log.clone(), shared.clone(), data_tx.clone(), stop.clone());
        tokio::spawn(async move {
            let start_w = anchor_w + 50_000;
            let mut next_burst = start_w + BURST_EVERY_US;
            let mut text: Vec<u8> = Vec::new();
            let mut k = 0u64;
            let mut i = 0u64;
            loop {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let w = start_w + (k as f64 * 1e6 / LIVE_RATE) as u64;
                let (n, burst) = if bursty && next_burst <= w {
                    tokio::time::sleep_until(w2i(anchor_i, anchor_w, next_burst)).await;
                    next_burst += BURST_EVERY_US;
                    (BURST_BYTES, true)
                } else {
                    tokio::time::sleep_until(w2i(anchor_i, anchor_w, w)).await;
                    let n = ((k + 1) as f64 * PIECE_AVG).floor() as usize - (k as f64 * PIECE_AVG).floor() as usize;
                    k += 1;
                    (n, false)
                };
                let st = text.len() as u64;
                for o in st..st + n as u64 {
                    text.push(text_byte(0, o));
                }
                let b = text[st as usize..].to_vec();
                shared.lock().unwrap().extend_from_slice(&b);
                let t = now_us();
                log.ev(format!("{{\"k\":\"p\",\"s\":0,\"i\":{i},\"o\":{st},\"e\":{},\"t\":{t},\"b\":{}}}", text.len(), burst as u8));
                let _ = data_tx.send(Data::Live(b));
                i += 1;
            }
            (text.len() as u64, fnv(&text))
        })
    };
    drop(data_tx);
    let (n0, h0) = prod.await?;
    let mut m = Vec::new();
    for s in 0..NS {
        let (n, h) = if s == 0 { (n0, h0) } else { (0, fnv(&[])) };
        m.extend_from_slice(&n.to_le_bytes());
        m.extend_from_slice(&h.to_le_bytes());
        m.push((s == 0) as u8);
    }
    ctl_tx.write_all(&m).await?;
    log.ev(format!("{{\"k\":\"produced_all\",\"t\":{},\"total\":{n0}}}", now_us()));
    let _ = dg_task.await;
    let _ = sched_task.await;
    Ok(())
}

struct Sched {
    conn: quinn::Connection,
    log: Arc<Log>,
    cfg: Cfg,
    rate: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    away_a: Arc<AtomicBool>,
    away: bool,
    flows: Vec<Flow>,
    last_queued: [i32; NS],
    ended: bool,
}

impl Sched {
    fn new(conn: quinn::Connection, log: Arc<Log>, cfg: Cfg, rate: Arc<AtomicU64>, stop: Arc<AtomicBool>, away_a: Arc<AtomicBool>) -> Sched {
        let mut flows = Vec::new();
        flows.push(Flow { s: 0, kind: Fk::Live, pg: 0, pc: Pc::Nearby, st: None, pending: vec![b'L', 0, 0], off: 0, finish_when_empty: false, finished: false, dead: false, abandoned: false, handed_total: 0 });
        flows.push(Flow { s: 0xff, kind: Fk::Status, pg: 0, pc: Pc::Nearby, st: None, pending: vec![b'T', 0xff, 0], off: 0, finish_when_empty: false, finished: false, dead: false, abandoned: false, handed_total: 0 });
        Sched { conn, log, cfg, rate, stop, away_a, away: false, flows, last_queued: [-1; NS], ended: false }
    }

    fn flipped(&self) -> bool {
        self.cfg.window && self.away
    }

    fn class_of(&self, f: &Flow) -> u8 {
        if f.dead || f.finished || f.abandoned {
            return 0;
        }
        let fl = self.flipped();
        match f.kind {
            Fk::Live => {
                if fl {
                    4
                } else {
                    1
                }
            }
            Fk::Status => 3,
            Fk::Page => match (f.pc, fl) {
                (Pc::Requested, true) => 1,
                (Pc::Nearby, true) => 2,
                (Pc::Requested, false) => 2,
                (Pc::Nearby, false) => 4,
            },
        }
    }

    fn is_paced(&self, c: u8) -> bool {
        if self.flipped() {
            c == 4
        } else {
            c >= 4 && self.cfg.paced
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

    fn abandon_pages(&mut self, why: &str) {
        let mut ab = Vec::new();
        for f in self.flows.iter_mut() {
            if f.kind == Fk::Page && !f.finished && !f.dead && !f.abandoned {
                f.abandoned = true;
                ab.push(format!("[{},{},{},{}]", f.s, f.pg, f.off.saturating_sub(3), f.pending.len() - 3));
            }
        }
        self.log.ev(format!("{{\"k\":\"abandon\",\"why\":\"{why}\",\"t\":{},\"pages\":[{}]}}", now_us(), ab.join(",")));
    }

    fn on_ctl(&mut self, c: Ctl) {
        match c {
            Ctl::Demand { s, oldest, reader, n, at_tail } => {
                if self.away == at_tail {
                    self.away = !at_tail;
                    // datagram side follows only in WINDOW
                    if self.cfg.window {
                        self.away_a.store(self.away, Ordering::SeqCst);
                    }
                    self.log.ev(format!("{{\"k\":\"mode\",\"t\":{},\"away\":{},\"flipped\":{}}}", now_us(), self.away, self.flipped()));
                }
                if self.ended {
                    return;
                }
                let last = self.cfg.npages - 1;
                let target = (reader + n as i32).min(last);
                let from = self.last_queued[s].max(oldest).max(reader) + 1;
                for p in from..=target {
                    self.add_page(s, p as u8, self.cfg.page_bytes, Pc::Nearby);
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
            Ctl::End => {
                self.ended = true;
                self.stop.store(true, Ordering::SeqCst);
                self.abandon_pages("end");
            }
        }
    }

    fn on_data(&mut self, d: Data) {
        match d {
            Data::Live(b) => self.flows[0].pending.extend_from_slice(&b),
            Data::Status(r) => self.flows[1].pending.extend_from_slice(&r),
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
            // window and rate exactly as the demand experiment (capped links use the known cap)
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
                    self.log.ev(format!("{{\"k\":\"rate\",\"t\":{},\"r\":{},\"rm\":{},\"rc\":{},\"w\":{w_cur},\"cwnd\":{},\"rtt\":{},\"min_rtt\":{},\"dgbuf\":{}}}", now_us(), r as u64, r_meas as u64, r_cwnd as u64, ps.cwnd, ps.rtt.as_micros(), ps.min_rtt.as_micros(), self.conn.datagram_send_buffer_space()));
                }
            }
            let pace = r / 4.0;
            let depth = (pace * 0.010).max(2400.0);
            let nowi = Instant::now();
            tokens = (tokens + pace * (nowi - last_tok).as_secs_f64()).min(depth);
            last_tok = nowi;
            let mut pick: Option<(u8, usize)> = None;
            for c in 1..=5u8 {
                let mut best: Option<usize> = None;
                for (i, f) in self.flows.iter().enumerate() {
                    if f.off >= f.pending.len() || self.class_of(f) != c {
                        continue;
                    }
                    if self.is_paced(c) && tokens < 1200.0f64.min((f.pending.len() - f.off) as f64) {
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
            let paced_waiting = self.flows.iter().any(|f| f.off < f.pending.len() && { let c = self.class_of(f); c > 0 && self.is_paced(c) });
            let tok_wake = if paced_waiting && pick.map(|p| !self.is_paced(p.0)).unwrap_or(true) { Some(Instant::now() + Duration::from_millis(2)) } else { None };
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
            let paced_now = self.is_paced(c);
            let mut n = (self.flows[fi].pending.len() - self.flows[fi].off).min(CHUNK);
            if paced_now {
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
                    let hdr = 3usize.saturating_sub(f.handed_total as usize).min(w);
                    let o = (f.handed_total as usize + hdr).saturating_sub(3);
                    let pg: i32 = if f.kind == Fk::Page { f.pg as i32 } else { -1 };
                    let s: i32 = if f.kind == Fk::Status { -1 } else { f.s as i32 };
                    self.log.ev(format!("{{\"k\":\"h\",\"t\":{},\"s\":{s},\"kind\":\"{pcname}\",\"pg\":{pg},\"o\":{o},\"n\":{},\"hdr\":{hdr},\"c\":{c}}}", now_us(), w));
                    f.off += w;
                    f.handed_total += w as u64;
                    if paced_now {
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
    /// per byte: which path delivered it first (0 none, 1 datagram, 2 stream)
    first: Vec<u8>,
    first_dg: u64,
    first_st: u64,
    dup_dg: u64,
    dup_st: u64,
}

struct CState {
    sess: Vec<Sess>,
    held: HashMap<(usize, u8), u64>,
    requested: HashSet<(usize, u8)>,
    page_bad: u64,
    pages_done: u64,
    reader: i32,
    n: u8,
    npages: i32,
    at_tail: bool,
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
        let mut m = vec![b'D', 0u8];
        m.extend_from_slice(&(self.oldest_held(0) as i16).to_le_bytes());
        m.extend_from_slice(&(self.reader as i16).to_le_bytes());
        m.push(self.n);
        m.push(self.at_tail as u8);
        m
    }
    fn page_msg(s: usize, pg: i32, bytes: usize) -> Vec<u8> {
        let mut m = vec![b'Q', s as u8, pg as u8];
        m.extend_from_slice(&(bytes as u32).to_le_bytes());
        m
    }
}

fn apply_live(st: &Mutex<CState>, log: &Log, s: usize, start: u64, bytes: &[u8], src: char) {
    let end = start + bytes.len() as u64;
    let t = now_us();
    let mut g = st.lock().unwrap();
    let ss = &mut g.sess[s];
    if ss.buf.len() < end as usize {
        ss.buf.resize(end as usize, 0);
        ss.first.resize(end as usize, 0);
    }
    let code = if src == 'd' { 1u8 } else { 2u8 };
    let mut new = 0u64;
    for (j, b) in bytes.iter().enumerate() {
        let o = start as usize + j;
        if *b != text_byte(s, o as u64) {
            ss.bad += 1;
        }
        if ss.first[o] == 0 {
            ss.first[o] = code;
            new += 1;
        }
    }
    if code == 1 {
        ss.first_dg += new;
        ss.dup_dg += bytes.len() as u64 - new;
    } else {
        ss.first_st += new;
        ss.dup_st += bytes.len() as u64 - new;
    }
    ss.buf[start as usize..end as usize].copy_from_slice(bytes);
    let before = ss.view.prefix;
    let adv = ss.view.add(start, end);
    let n = ss.view.prefix;
    drop(g);
    log.ev(format!("{{\"k\":\"a\",\"t\":{t},\"s\":{s},\"kind\":\"live\",\"pg\":-1,\"o\":{start},\"n\":{},\"new\":{new},\"src\":\"{src}\"}}", bytes.len()));
    if adv {
        log.ev(format!("{{\"k\":\"v\",\"s\":{s},\"t\":{t},\"from\":{before},\"n\":{n},\"src\":\"{src}\"}}"));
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

    let scenario = a.opt("scenario").unwrap_or("live").to_string();
    let n: u8 = a.u("n", 3) as u8;
    let t_page_us = a.u("t-ms", 500) * 1000;
    let read_n = a.u("read-pages", 30) as i32;
    let scroll_w = anchor_w + a.u("scroll-at-ms", 3000) * 1000;
    let page_bytes = a.u("page-bytes", 50_000) as usize;
    let npages = a.u("npages", 60) as i32;
    let ack_ms = a.u("ack-ms", 0);
    let dur_us = a.u("dur-ms", 30_000) * 1000;
    let stay_us = a.u("stay-ms", 2000) * 1000;
    let after_us = a.u("after-ms", 15_000) * 1000;
    let outage_at = a.opt_u("outage-at-ms");
    let outage_len = a.u("outage-ms", 0);
    let trigger = a.opt("trigger").map(|s| s.to_string());
    log.ev(format!(
        "{{\"k\":\"plan\",\"t\":{anchor_w},\"scenario\":{},\"n\":{n},\"t_page_us\":{t_page_us},\"read_n\":{read_n},\"scroll\":{scroll_w},\"page_bytes\":{page_bytes},\"ack_ms\":{ack_ms},\"dur_us\":{dur_us},\"stay_us\":{stay_us},\"after_us\":{after_us},\"outage_at_ms\":{},\"outage_ms\":{outage_len}}}",
        jstr(&scenario),
        outage_at.map(|v| v as i64).unwrap_or(-1)
    ));
    // the relay starts its blackout at this wall-clock time (both directions)
    if let (Some(at), Some(p)) = (outage_at, &trigger) {
        let w = anchor_w + at * 1000;
        let _ = std::fs::write(format!("{p}.tmp"), format!("{w}"));
        let _ = std::fs::rename(format!("{p}.tmp"), p);
        log.ev(format!("{{\"k\":\"outage_plan\",\"t0\":{w},\"t1\":{}}}", w + outage_len * 1000));
    }

    let st = Arc::new(Mutex::new(CState {
        sess: (0..NS).map(|_| Sess { buf: Vec::new(), bad: 0, view: View { prefix: 0, ahead: BTreeMap::new() }, first: Vec::new(), first_dg: 0, first_st: 0, dup_dg: 0, dup_st: 0 }).collect(),
        held: HashMap::new(),
        requested: HashSet::new(),
        page_bad: 0,
        pages_done: 0,
        reader: -1,
        n,
        npages,
        at_tail: true,
    }));
    let notify = Arc::new(Notify::new());
    let rx_bytes = Arc::new(AtomicU64::new(0));

    let (ctl_q, mut ctl_qrx) = mpsc::unbounded_channel::<(Vec<u8>, &'static str)>();
    {
        let log = log.clone();
        tokio::spawn(async move {
            while let Some((m, what)) = ctl_qrx.recv().await {
                if what != "r" {
                    // demand messages: log the at_tail flag and reader position carried
                    let dm = m.iter().position(|b| *b == b'D').filter(|i| m.len() >= i + 8);
                    let extra = match dm {
                        Some(i) if what != "end" => format!(",\"reader\":{},\"at_tail\":{}", i16::from_le_bytes([m[i + 4], m[i + 5]]), m[i + 7]),
                        _ => String::new(),
                    };
                    log.ev(format!("{{\"k\":\"tx_ctl\",\"t\":{},\"what\":\"{what}\",\"bytes\":{}{extra}}}", now_us(), m.len()));
                }
                if ctl_tx.write_all(&m).await.is_err() {
                    return;
                }
            }
        });
    }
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
    // confirmations: every ack-ms, the contiguous prefix of session 0 as a datagram
    let ack_stop = Arc::new(AtomicBool::new(false));
    if ack_ms > 0 {
        let (conn, st, log, ack_stop) = (conn.clone(), st.clone(), log.clone(), ack_stop.clone());
        tokio::spawn(async move {
            let mut iv = tokio::time::interval(Duration::from_millis(ack_ms));
            iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut seq = 0u32;
            loop {
                iv.tick().await;
                if ack_stop.load(Ordering::SeqCst) {
                    return;
                }
                let off = st.lock().unwrap().sess[0].view.prefix;
                let t = now_us();
                let mut d = vec![b'A'];
                d.extend_from_slice(&seq.to_le_bytes());
                d.extend_from_slice(&off.to_le_bytes());
                d.extend_from_slice(&t.to_le_bytes());
                let sz = d.len();
                let ok = conn.send_datagram(Bytes::from(d)).is_ok();
                log.ev(format!("{{\"k\":\"ack\",\"t\":{t},\"seq\":{seq},\"off\":{off},\"sz\":{sz},\"ok\":{ok}}}"));
                seq += 1;
            }
        });
    }
    // datagrams machine -> client
    {
        let (conn, st, log, rx_bytes) = (conn.clone(), st.clone(), log.clone(), rx_bytes.clone());
        tokio::spawn(async move {
            while let Ok(d) = conn.read_datagram().await {
                rx_bytes.fetch_add(d.len() as u64, Ordering::SeqCst);
                if d.len() < DG_HDR || d[1] as usize >= NS {
                    continue;
                }
                let x = u64::from_le_bytes(d[2..10].try_into().unwrap());
                match d[0] {
                    b'L' => apply_live(&st, &log, d[1] as usize, x, &d[DG_HDR..], 'd'),
                    b'G' => {
                        let p = st.lock().unwrap().sess[0].view.prefix;
                        log.ev(format!("{{\"k\":\"tailg\",\"t\":{},\"x\":{x},\"prefix\":{p}}}", now_us()));
                    }
                    _ => {}
                }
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
                                        let kind = if st.lock().unwrap().requested.contains(&(sid, pg)) { "requested" } else { "nearby" };
                                        log.ev(format!("{{\"k\":\"a\",\"t\":{t},\"s\":{sid},\"kind\":\"{kind}\",\"pg\":{pg},\"n\":{},\"off\":{o0}}}", ch.bytes.len()));
                                    }
                                    Ok(None) => {
                                        let t = now_us();
                                        let mut g = st.lock().unwrap();
                                        if got != page_bytes as u64 {
                                            bad += 1;
                                        }
                                        g.page_bad += bad;
                                        g.pages_done += 1;
                                        let before = g.oldest_held(sid);
                                        g.held.insert((sid, pg), t);
                                        let after = g.oldest_held(sid);
                                        let mut m = Vec::new();
                                        if sid == 0 && after != before && !g.at_tail {
                                            m.extend_from_slice(&g.demand_msg());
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

    match scenario.as_str() {
        "window" => {
            // view opens at the tail: demand with N pages ahead (as the demand experiment, which starts fetching at view open)
            let m = st.lock().unwrap().demand_msg();
            send_ctl(m, "demand0");
            tokio::time::sleep_until(w2i(anchor_i, anchor_w, scroll_w)).await;
            let mut t_next = now_us();
            let mut last_arrived = t_next;
            for k in 0..read_n {
                tokio::time::sleep_until(w2i(anchor_i, anchor_w, t_next)).await;
                let reached = now_us();
                let (held, m) = {
                    let mut g = st.lock().unwrap();
                    g.reader = k;
                    g.at_tail = false;
                    let held = g.held.contains_key(&(0, k as u8));
                    let mut m = Vec::new();
                    if !held {
                        g.requested.insert((0, k as u8));
                        m.extend_from_slice(&CState::page_msg(0, k, page_bytes));
                    }
                    m.extend_from_slice(&g.demand_msg());
                    (held, m)
                };
                send_ctl(m, if k == 0 { "leave_tail" } else if held { "reader" } else { "request" });
                if k == 0 {
                    let p = st.lock().unwrap().sess[0].view.prefix;
                    log.ev(format!("{{\"k\":\"leave\",\"t\":{reached},\"prefix\":{p}}}"));
                }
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
                t_next = arrived + t_page_us;
                last_arrived = arrived;
            }
            // at the top for stay-ms, then the jump back to the tail
            let jump_w = last_arrived + stay_us;
            tokio::time::sleep_until(w2i(anchor_i, anchor_w, jump_w)).await;
            let (m, p) = {
                let mut g = st.lock().unwrap();
                g.at_tail = true;
                g.reader = -1;
                (g.demand_msg(), g.sess[0].view.prefix)
            };
            let tj = now_us();
            send_ctl(m, "jump_back");
            log.ev(format!("{{\"k\":\"jump\",\"t\":{tj},\"prefix\":{p}}}"));
            rlog.ev(format!("{{\"k\":\"jump\",\"t\":{tj},\"prefix\":{p}}}"));
            tokio::time::sleep_until(w2i(anchor_i, anchor_w, tj + after_us)).await;
            log.ev(format!("{{\"k\":\"reader_done\",\"t\":{}}}", now_us()));
        }
        _ => {
            // "live": nothing but live text and status for dur-ms
            tokio::time::sleep_until(w2i(anchor_i, anchor_w, anchor_w + dur_us)).await;
            log.ev(format!("{{\"k\":\"reader_done\",\"t\":{}}}", now_us()));
        }
    }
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
    ack_stop.store(true, Ordering::SeqCst);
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
        per.push(format!(
            "{{\"s\":{s},\"prefix\":{p},\"total\":{},\"must\":{},\"bad\":{},\"hash_ok\":{hash_ok},\"ok\":{ok},\"first_dg\":{},\"first_st\":{},\"dup_dg\":{},\"dup_st\":{}}}",
            tot[s].0, tot[s].2, ss.bad, ss.first_dg, ss.first_st, ss.dup_dg, ss.dup_st
        ));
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
    Ok(())
}
