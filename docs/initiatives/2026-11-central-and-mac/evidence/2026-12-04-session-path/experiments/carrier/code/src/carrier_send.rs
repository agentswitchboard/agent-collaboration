//! Machine side of the carrier comparison: source fixture, one shared ranked writer, preview carriers.
//!
//! Ranks (strict, first ready wins; each write is preceded by `set_send_window(ceiling)`):
//!   1 control (command decisions, final totals)        ceiling 96 KiB
//!   2 foreground preview (R stream per preview, R-ORDERED stream; D sends its datagram at the tick)  88 KiB
//!   3 foreground repair, session 0 watch (commits; continuous text in D-HIST)                        96 KiB
//!   4 requested page (<= 1,200 B a write)                                                            72 KiB
//!   5 other sessions' watches (ordered authoritative changes)                                        96 KiB
//!   6 background pages: catch-up and history (token bucket 64 KiB/s, burst 2,400 B, <= 1,200 B a write) 64 KiB
use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    task::{Context, Poll, Waker},
    time::Duration,
};

use anyhow::{anyhow, bail, Result};
use bytes::Bytes;
use quinn::{SendStream, VarInt};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use tokio::{sync::mpsc, time::Instant};

use crate::carrier::*;
use crate::common::*;
use crate::prio::{cpu_us, fnv, text_byte, w2i};

pub fn poll_once<F: Future>(f: F) -> Option<F::Output> {
    let mut f = std::pin::pin!(f);
    let mut cx = Context::from_waker(Waker::noop());
    match f.as_mut().poll(&mut cx) {
        Poll::Ready(v) => Some(v),
        Poll::Pending => None,
    }
}

const PART_PERIOD_US: u64 = 5_000_000;
const LIVE_RATE: f64 = 363.0;
const LIVE_PIECE: usize = 5;
const BG_RATE: f64 = 47.0;
const BG_PIECE: usize = 23;

/// Phase of the session-0 fixture at `rel` us after production start: grow 0-2.5 s, quiet but open
/// 2.5-3.5 s, grow 3.5-4.5 s, finalize at 4.5 s, no open part 4.5-5.0 s.
fn phase(rel: u64) -> (u32, u8) {
    let p = (rel / PART_PERIOD_US) as u32;
    let ph = rel % PART_PERIOD_US;
    let k = if ph < 2_500_000 || (3_500_000..4_500_000).contains(&ph) {
        0 // grow
    } else if ph < 3_500_000 {
        1 // quiet, open
    } else {
        2 // closed
    };
    (p, k)
}

struct Src {
    part: u32,
    open: bool,
    text: Vec<u8>,
    /// (part, len) of the last growth before a quiet-but-open phase (logical-frame loss "last")
    pre_quiet: Option<(u32, u32)>,
    finals: Vec<Vec<u8>>,
}

enum Ev {
    Commit(u32),
    Live0(u32, u32, Vec<u8>),
    Bg(usize, u32, Vec<u8>),
    Interest(u32, u64),
    PageReq(u32, u32, u64),
    Cmd(u32, u64),
    Final(Vec<u8>),
}

struct Acks {
    map: HashMap<u32, u32>,
    last_rx: u64,
    n: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
enum Fk {
    Ctl,
    Preview,
    Ordered,
    Repair,
    Watch,
    ReqPage,
    BgPage,
}

struct Flow {
    fk: Fk,
    rank: u8,
    ceil: u64,
    prio: i32,
    s: usize,
    st: Option<SendStream>,
    pending: Vec<u8>,
    off: usize,
    next: Option<Vec<u8>>,
    finish_when_empty: bool,
    finished: bool,
    dead: bool,
    part: u32,
    ver: u32,
    gen: u32,
    seq: u32,
    t_hand: u64,
    done: Option<Arc<AtomicBool>>,
    lossmark: bool,
    page_id: u32,
}

impl Flow {
    fn new(fk: Fk, s: usize, pending: Vec<u8>) -> Flow {
        let (rank, ceil, prio) = match fk {
            Fk::Ctl => (1, CEIL_CTL, 100),
            Fk::Preview | Fk::Ordered => (2, CEIL_PREVIEW, 90),
            Fk::Repair => (3, CEIL_CTL, 80),
            Fk::Watch if s == 0 => (3, CEIL_CTL, 80),
            Fk::ReqPage => (4, CEIL_PAGE, 70),
            Fk::Watch => (5, CEIL_CTL, 60),
            Fk::BgPage => (6, CEIL_BG, 50),
        };
        Flow { fk, rank, ceil, prio, s, st: None, pending, off: 0, next: None, finish_when_empty: !matches!(fk, Fk::Ctl | Fk::Watch | Fk::Ordered), finished: false, dead: false, part: 0, ver: 0, gen: 0, seq: 0, t_hand: 0, done: None, lossmark: false, page_id: 0 }
    }
    fn has_data(&self) -> bool {
        !self.dead && !self.finished && (self.off < self.pending.len() || self.next.is_some())
    }
    fn queued(&self) -> usize {
        self.pending.len().saturating_sub(self.off) + self.next.as_ref().map(|n| n.len()).unwrap_or(0)
    }
}

#[derive(Default, Debug)]
struct Cnt {
    previews: u64,
    pv_delta: u64,
    pv_oldest: u64,
    pv_newest: u64,
    oversize: u64,
    nobase: u64,
    rep_oversize: u64,
    rep_nobase: u64,
    rep_tail: u64,
    repairs_sent: u64,
    repairs_skipped: u64,
    credit_stall_ticks: u64,
    cap_stall_ticks: u64,
    replaced_unsent: u64,
    gate_events: u64,
    gated_ticks: u64,
    gated_us: u64,
    resets_expire: u64,
    reset_bytes_expire: u64,
    resets_focus: u64,
    reset_bytes_focus: u64,
    dg_ok: u64,
    dg_err: u64,
    dg_bytes: u64,
    peak_outstanding: u64,
    peak_appq: u64,
    peak_dgocc: u64,
    lossmarks: u64,
    acks_rx: u64,
}

struct Sched {
    conn: quinn::Connection,
    log: Arc<Log>,
    arm: Arm,
    flows: Vec<Flow>,
    src: Arc<Mutex<Src>>,
    acks: Arc<Mutex<Acks>>,
    cur_gen: u32,
    seq: u32,
    last_emit: Option<(u32, u32, u64)>,
    force_emit: bool,
    ring: VecDeque<u32>,
    ring_part: u32,
    alt_new: bool,
    repair_out: Option<(u32, u32, u64)>,
    repair_pending: bool,
    tail_done: Option<(u32, u32)>,
    first_marked: Option<u32>,
    last_marked: Option<(u32, u32)>,
    gated: bool,
    gate_since: u64,
    c: Cnt,
    bytes: HashMap<Fk, u64>,
    tokens: f64,
    last_tok: Instant,
    bg_pages: VecDeque<(usize, u32, usize)>,
    req_queue: Option<(u32, u32, u64)>,
    relay_ctl: Option<(std::net::UdpSocket, SocketAddr)>,
    lossmode: String,
    dg_buf: usize,
    tick_n: u64,
    credit_stalled_now: bool,
}

impl Sched {
    fn acked(&self, part: u32) -> u32 {
        self.acks.lock().unwrap().map.get(&part).copied().unwrap_or(0)
    }

    fn outstanding(&self) -> usize {
        self.flows.iter().filter(|f| f.fk == Fk::Preview && f.st.is_some() && !f.done.as_ref().map(|d| d.load(Ordering::SeqCst)).unwrap_or(false)).count()
    }

    fn signal_loss(&mut self, min_len: usize) {
        if let Some((s, to)) = &self.relay_ctl {
            let mut m = vec![b'D'];
            m.extend_from_slice(&(min_len as u32).to_le_bytes());
            let _ = s.send_to(&m, *to);
            self.c.lossmarks += 1;
            // let the relay's control thread arm the drop before quinn emits the packet
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn on_ev(&mut self, ev: Ev) {
        match ev {
            Ev::Commit(p) => {
                let text = self.src.lock().unwrap().finals[p as usize].clone();
                let len = text.len() as u32;
                let base = if self.arm == Arm::DHist { len } else { self.acked(p).min(len) };
                let mut r = vec![b'c'];
                r.extend_from_slice(&p.to_le_bytes());
                r.extend_from_slice(&len.to_le_bytes());
                r.extend_from_slice(&fnv(&text).to_le_bytes());
                r.extend_from_slice(&base.to_le_bytes());
                r.extend_from_slice(&(len - base).to_le_bytes());
                r.extend_from_slice(&text[base as usize..]);
                self.log.ev(format!("{{\"k\":\"commit\",\"t\":{},\"pt\":{p},\"len\":{len},\"base\":{base}}}", now_us()));
                self.watch(0).pending.extend_from_slice(&r);
            }
            Ev::Live0(p, off, b) => {
                let mut r = vec![b't'];
                r.extend_from_slice(&p.to_le_bytes());
                r.extend_from_slice(&off.to_le_bytes());
                r.extend_from_slice(&(b.len() as u32).to_le_bytes());
                r.extend_from_slice(&b);
                self.watch(0).pending.extend_from_slice(&r);
            }
            Ev::Bg(s, off, b) => {
                let mut r = vec![b't'];
                r.extend_from_slice(&0u32.to_le_bytes());
                r.extend_from_slice(&off.to_le_bytes());
                r.extend_from_slice(&(b.len() as u32).to_le_bytes());
                r.extend_from_slice(&b);
                self.watch(s).pending.extend_from_slice(&r);
            }
            Ev::Interest(g, t) => {
                self.log.ev(format!("{{\"k\":\"rx_I\",\"t\":{},\"g\":{g},\"t_dev\":{t}}}", now_us()));
                if g > self.cur_gen {
                    self.cur_gen = g;
                    // reset only abandoned preview streams
                    let mut keep = Vec::new();
                    for mut f in std::mem::take(&mut self.flows) {
                        if f.fk == Fk::Preview && f.gen < g {
                            let done = f.done.as_ref().map(|d| d.load(Ordering::SeqCst)).unwrap_or(false);
                            if let Some(st) = f.st.as_mut() {
                                if !done {
                                    let _ = st.reset(VarInt::from_u32(8));
                                    self.c.resets_focus += 1;
                                    self.c.reset_bytes_focus += f.pending.len() as u64;
                                }
                            }
                            continue;
                        }
                        if f.fk == Fk::Ordered {
                            f.next = None;
                            if f.off == 0 {
                                f.pending.clear();
                            }
                        }
                        keep.push(f);
                    }
                    self.flows = keep;
                    self.force_emit = true;
                }
            }
            Ev::PageReq(id, bytes, t) => {
                self.log.ev(format!("{{\"k\":\"rx_P\",\"t\":{},\"id\":{id},\"t_dev\":{t}}}", now_us()));
                if self.flows.iter().any(|f| f.fk == Fk::ReqPage) {
                    self.req_queue = Some((id, bytes, t));
                } else {
                    self.start_req_page(id, bytes);
                }
            }
            Ev::Cmd(id, t) => {
                let mut r = vec![b'K'];
                r.extend_from_slice(&id.to_le_bytes());
                r.extend_from_slice(&t.to_le_bytes());
                r.extend_from_slice(&now_us().to_le_bytes());
                self.ctl().pending.extend_from_slice(&r);
            }
            Ev::Final(z) => {
                self.log.ev(format!("{{\"k\":\"final_queued\",\"t\":{}}}", now_us()));
                self.ctl().pending.extend_from_slice(&z);
            }
        }
    }

    fn watch(&mut self, s: usize) -> &mut Flow {
        self.flows.iter_mut().find(|f| f.fk == Fk::Watch && f.s == s).expect("watch")
    }
    fn ctl(&mut self) -> &mut Flow {
        self.flows.iter_mut().find(|f| f.fk == Fk::Ctl).expect("ctl")
    }

    fn start_req_page(&mut self, id: u32, bytes: u32) {
        let mut v = vec![b'Q'];
        v.extend_from_slice(&id.to_le_bytes());
        v.extend_from_slice(&bytes.to_le_bytes());
        for o in 0..bytes as u64 {
            v.push(page_byte(0, b'Q', id, o));
        }
        let mut f = Flow::new(Fk::ReqPage, 0, v);
        f.page_id = id;
        self.flows.push(f);
    }

    fn next_bg_page(&mut self) {
        if let Some((s, id, n)) = self.bg_pages.pop_front() {
            let mut v = vec![b'S', s as u8];
            v.extend_from_slice(&id.to_le_bytes());
            v.extend_from_slice(&(n as u32).to_le_bytes());
            for o in 0..n as u64 {
                v.push(page_byte(s, b'S', id, o));
            }
            let mut f = Flow::new(Fk::BgPage, s, v);
            f.page_id = id;
            self.flows.push(f);
        }
    }

    fn schedule_repair(&mut self, why: &str) {
        match why {
            "oversize" => self.c.rep_oversize += 1,
            "nobase" => self.c.rep_nobase += 1,
            _ => self.c.rep_tail += 1,
        }
        self.repair_pending = true;
    }

    fn start_repair(&mut self, now: u64) {
        self.repair_pending = false;
        let (part, open, text) = {
            let s = self.src.lock().unwrap();
            (s.part, s.open, s.text.clone())
        };
        let len = text.len() as u32;
        if !open || self.acked(part) >= len {
            self.c.repairs_skipped += 1;
            return;
        }
        self.seq += 1;
        let env = encode_repair(part, self.cur_gen, self.seq, &text);
        let mut f = Flow::new(Fk::Repair, 0, env);
        f.part = part;
        f.ver = len;
        f.gen = self.cur_gen;
        f.seq = self.seq;
        self.flows.push(f);
        self.repair_out = Some((part, len, now));
        self.ring_push(part, len);
        self.c.repairs_sent += 1;
        self.log.ev(format!("{{\"k\":\"repair\",\"t\":{now},\"pt\":{part},\"ver\":{len},\"seq\":{}}}", self.seq));
    }

    fn ring_push(&mut self, part: u32, v: u32) {
        if part != self.ring_part {
            return;
        }
        self.ring.push_back(v);
        while self.ring.len() > RING_VERSIONS {
            self.ring.pop_front();
        }
    }

    fn emit(&mut self, env: Vec<u8>, part: u32, ver: u32, mark: bool, now: u64) {
        self.c.previews += 1;
        let gen = self.cur_gen;
        let seq = self.seq;
        if self.arm.streams() {
            if let Some(f) = self.flows.iter_mut().find(|f| f.fk == Fk::Preview && f.off == 0 && !f.finished && !f.dead) {
                // budget or credit unavailable last tick: keep only the newest candidate
                f.pending = env;
                f.part = part;
                f.ver = ver;
                f.gen = gen;
                f.seq = seq;
                f.lossmark = mark;
                self.c.replaced_unsent += 1;
            } else {
                let mut f = Flow::new(Fk::Preview, 0, env);
                f.part = part;
                f.ver = ver;
                f.gen = gen;
                f.seq = seq;
                f.lossmark = mark;
                self.flows.push(f);
            }
        } else if self.arm == Arm::ROrdered {
            let mut framed = (env.len() as u32).to_le_bytes().to_vec();
            framed.extend_from_slice(&env);
            let f = self.flows.iter_mut().find(|f| f.fk == Fk::Ordered).unwrap();
            if f.off == 0 || f.off >= f.pending.len() {
                if f.off == 0 && !f.pending.is_empty() {
                    self.c.replaced_unsent += 1;
                }
                f.pending = framed;
                f.off = 0;
                f.next = None;
            } else {
                if f.next.is_some() {
                    self.c.replaced_unsent += 1;
                }
                f.next = Some(framed);
            }
            f.part = part;
            f.ver = ver;
            f.seq = seq;
            f.lossmark = mark;
        } else if self.arm.datagram() {
            let mut env = env;
            if mark {
                self.signal_loss(env.len() + 20);
            }
            let t = now_us();
            stamp(&mut env, t);
            let sz = env.len();
            let ok = self.conn.send_datagram(Bytes::from(env)).is_ok();
            if ok {
                self.c.dg_ok += 1;
                self.c.dg_bytes += sz as u64;
            } else {
                self.c.dg_err += 1;
            }
            self.log.ev(format!("{{\"k\":\"h\",\"kind\":\"D\",\"t\":{t},\"seq\":{seq},\"pt\":{part},\"ver\":{ver},\"n\":{sz},\"ok\":{ok},\"mark\":{mark}}}"));
        }
        let _ = now;
    }

    fn tick(&mut self, now: u64) {
        self.tick_n += 1;
        // reap finished preview streams the peer has acknowledged
        self.flows.retain(|f| !(f.fk == Fk::Preview && f.finished && f.done.as_ref().map(|d| d.load(Ordering::SeqCst)).unwrap_or(false)));
        let outst = self.outstanding() as u64;
        self.c.peak_outstanding = self.c.peak_outstanding.max(outst);

        // amendment 2: no applied acknowledgement for two measured round trips -> stop producing previews
        let rtt = self.conn.rtt().as_micros() as u64;
        let (last_rx, nacks) = {
            let a = self.acks.lock().unwrap();
            (a.last_rx, a.n)
        };
        self.c.acks_rx = nacks;
        let gate = now.saturating_sub(last_rx) > 2 * rtt;
        if gate != self.gated {
            self.gated = gate;
            if gate {
                self.c.gate_events += 1;
                self.gate_since = now;
            } else {
                self.c.gated_us += now - self.gate_since;
            }
            self.log.ev(format!("{{\"k\":\"gate\",\"t\":{now},\"on\":{gate},\"since_ack\":{},\"rtt\":{rtt}}}", now.saturating_sub(last_rx)));
        }

        let (part, open, len, pre_quiet) = {
            let s = self.src.lock().unwrap();
            (s.part, s.open, s.text.len() as u32, s.pre_quiet)
        };
        let acked = self.acked(part);

        // R-EXPIRE: reset an unacknowledged preview after 120 ms once a newer covering preview was handed off
        if self.arm == Arm::RExpire && open {
            let newest: Option<(u64, u32)> = self.flows.iter().filter(|f| f.fk == Fk::Preview && f.finished && f.part == part && f.gen == self.cur_gen).map(|f| (f.t_hand, f.ver)).max();
            if let Some((nt, nv)) = newest {
                for f in self.flows.iter_mut() {
                    if f.fk == Fk::Preview && f.finished && f.part == part && f.t_hand < nt && f.ver <= nv && now.saturating_sub(f.t_hand) > 120_000 {
                        let done = f.done.as_ref().map(|d| d.load(Ordering::SeqCst)).unwrap_or(false);
                        if !done {
                            if let Some(st) = f.st.as_mut() {
                                let _ = st.reset(VarInt::from_u32(7));
                            }
                            self.c.resets_expire += 1;
                            self.c.reset_bytes_expire += f.pending.len() as u64;
                            if let Some(d) = &f.done {
                                d.store(true, Ordering::SeqCst);
                            }
                        }
                    }
                }
            }
        }

        // repair lane bookkeeping: one outstanding, one replaceable pending
        if let Some((rp, rv, rt)) = self.repair_out {
            if self.acked(rp) >= rv || rp != part || !open || now.saturating_sub(rt) > 3_000_000 {
                self.repair_out = None;
            }
        }

        if self.arm.envelopes() && open {
            if self.ring_part != part || self.ring.is_empty() {
                self.ring.clear();
                self.ring.push_back(0);
                self.ring_part = part;
                self.alt_new = false;
            }
            let changed = self.force_emit || self.last_emit.map(|(p, l, _)| p != part || len > l).unwrap_or(true);
            if changed && len > 0 {
                if self.gated {
                    self.c.gated_ticks += 1;
                } else {
                    self.force_emit = false;
                    let base = acked.min(len);
                    self.last_emit = Some((part, len, now));
                    if base < len {
                        let base_ok = self.ring.contains(&base) && len - base <= RING_BYTES;
                        if !base_ok {
                            self.c.nobase += 1;
                            self.schedule_repair("nobase");
                        } else {
                            let text: Vec<u8> = self.src.lock().unwrap().text[..len as usize].to_vec();
                            let cap = ENV_PAYLOAD_MAX as u32;
                            let mut out: Option<(Vec<u8>, u32, &str)> = None;
                            self.seq += 1;
                            if len - base <= cap {
                                out = Some((encode_env(b'V', part, self.cur_gen, base, len, F_DELTA, self.seq, &text[base as usize..]), len, "delta"));
                            } else {
                                self.c.oversize += 1;
                                self.schedule_repair("oversize");
                                if self.arm.new_form() {
                                    let newest = self.alt_new;
                                    self.alt_new = !self.alt_new;
                                    out = Some(if newest {
                                        (encode_env(b'V', part, self.cur_gen, len - cap, len, F_FRAG, self.seq, &text[(len - cap) as usize..]), len, "newest")
                                    } else {
                                        (encode_env(b'V', part, self.cur_gen, base, base + cap, F_DELTA, self.seq, &text[base as usize..(base + cap) as usize]), base + cap, "oldest")
                                    });
                                }
                            }
                            if let Some((env, ver, kind)) = out {
                                match kind {
                                    "delta" => self.c.pv_delta += 1,
                                    "oldest" => self.c.pv_oldest += 1,
                                    _ => self.c.pv_newest += 1,
                                }
                                self.ring_push(part, ver);
                                let mut mark = false;
                                if self.lossmode.contains("first") && self.first_marked != Some(part) {
                                    self.first_marked = Some(part);
                                    mark = true;
                                }
                                if self.lossmode.contains("last") {
                                    if let Some((qp, ql)) = pre_quiet {
                                        if qp == part && ver >= ql && self.last_marked != Some((qp, ql)) {
                                            self.last_marked = Some((qp, ql));
                                            mark = true;
                                        }
                                    }
                                }
                                self.log.ev(format!("{{\"k\":\"pv\",\"t\":{now},\"seq\":{},\"pt\":{part},\"base\":{base},\"ver\":{ver},\"kind\":\"{kind}\",\"n\":{},\"mark\":{mark}}}", self.seq, env.len()));
                                self.emit(env, part, ver, mark, now);
                            }
                        }
                    }
                }
            }
            if self.arm.streams() && self.flows.iter().any(|f| f.fk == Fk::Preview && f.st.is_none()) {
                if outst as usize >= MAX_PREVIEW_STREAMS {
                    self.c.cap_stall_ticks += 1;
                } else if self.credit_stalled_now {
                    self.c.credit_stall_ticks += 1;
                }
            }
            // quiet tail: latest preview unconfirmed after two measured round trips -> the same repair
            if let Some((lp, ll, lt)) = self.last_emit {
                if lp == part && ll == len && acked < len && now.saturating_sub(lt) > 2 * rtt && self.tail_done != Some((part, len)) && self.repair_out.is_none() && !self.repair_pending {
                    self.tail_done = Some((part, len));
                    self.schedule_repair("tail");
                }
            }
            if self.repair_pending && self.repair_out.is_none() {
                self.start_repair(now);
            }
        }

        if self.tick_n % 5 == 0 {
            let appq: usize = self.flows.iter().map(|f| f.queued()).sum();
            let dgocc = if self.dg_buf > 0 { self.dg_buf.saturating_sub(self.conn.datagram_send_buffer_space()) } else { 0 };
            self.c.peak_appq = self.c.peak_appq.max(appq as u64);
            self.c.peak_dgocc = self.c.peak_dgocc.max(dgocc as u64);
            let ps = self.conn.stats().path;
            self.log.ev(format!("{{\"k\":\"m\",\"t\":{now},\"rtt\":{rtt},\"cwnd\":{},\"appq\":{appq},\"dgocc\":{dgocc},\"outst\":{outst},\"gated\":{},\"lost\":{}}}", ps.cwnd, self.gated, ps.lost_packets));
        }
    }

    /// One write to the highest-ranked flow that can take bytes now. Returns true if anything was written.
    fn write_round(&mut self) -> bool {
        let mut order: Vec<usize> = (0..self.flows.len()).filter(|&i| self.flows[i].has_data()).collect();
        order.sort_by_key(|&i| self.flows[i].rank);
        self.credit_stalled_now = false;
        let outst = self.outstanding();
        for i in order {
            let fk = self.flows[i].fk;
            if self.flows[i].st.is_none() {
                if fk == Fk::Preview && outst >= MAX_PREVIEW_STREAMS {
                    continue;
                }
                match poll_once(self.conn.open_uni()) {
                    Some(Ok(st)) => {
                        let _ = st.set_priority(self.flows[i].prio);
                        self.flows[i].st = Some(st);
                    }
                    Some(Err(_)) => {
                        self.flows[i].dead = true;
                        continue;
                    }
                    None => {
                        if fk == Fk::Preview {
                            self.credit_stalled_now = true;
                        }
                        continue;
                    }
                }
            }
            if fk == Fk::Ordered && self.flows[i].off >= self.flows[i].pending.len() {
                let f = &mut self.flows[i];
                f.pending = f.next.take().unwrap_or_default();
                f.off = 0;
                if f.pending.is_empty() {
                    continue;
                }
            }
            let remaining = self.flows[i].pending.len() - self.flows[i].off;
            let is_page = matches!(fk, Fk::ReqPage | Fk::BgPage);
            if fk == Fk::BgPage {
                let now = Instant::now();
                self.tokens = (self.tokens + 65_536.0 * (now - self.last_tok).as_secs_f64()).min(2400.0);
                self.last_tok = now;
                if self.tokens < (PAGE_WRITE.min(remaining)) as f64 {
                    continue;
                }
            }
            self.conn.set_send_window(self.flows[i].ceil);
            let n = remaining.min(if is_page { PAGE_WRITE } else { 16_384 });
            if self.flows[i].off == 0 && matches!(fk, Fk::Preview | Fk::Repair | Fk::Ordered) {
                if self.flows[i].lossmark {
                    let l = self.flows[i].pending.len();
                    self.signal_loss(l + 20);
                    self.flows[i].lossmark = false;
                }
                let t = now_us();
                let f = &mut self.flows[i];
                f.t_hand = t;
                let eo = if fk == Fk::Ordered { 4 } else { 0 };
                stamp(&mut f.pending[eo..], t);
            }
            let res = {
                let f = &mut self.flows[i];
                let off = f.off;
                let (pend, st) = (&f.pending, f.st.as_mut().unwrap());
                poll_once(st.write(&pend[off..off + n]))
            };
            match res {
                None => continue,
                Some(Err(e)) => {
                    self.log.ev(format!("{{\"k\":\"write_err\",\"fk\":\"{fk:?}\",\"s\":{},\"e\":{}}}", self.flows[i].s, jstr(&e.to_string())));
                    self.flows[i].dead = true;
                    continue;
                }
                Some(Ok(w)) => {
                    *self.bytes.entry(fk).or_insert(0) += w as u64;
                    if fk == Fk::BgPage {
                        self.tokens -= w as f64;
                    }
                    self.flows[i].off += w;
                    if self.flows[i].off >= self.flows[i].pending.len() {
                        self.on_complete(i);
                    }
                    return true;
                }
            }
        }
        false
    }

    fn on_complete(&mut self, i: usize) {
        let t = now_us();
        let fk = self.flows[i].fk;
        match fk {
            Fk::Preview | Fk::Repair | Fk::ReqPage | Fk::BgPage => {
                let f = &mut self.flows[i];
                let st = f.st.as_mut().unwrap();
                let _ = st.finish();
                f.finished = true;
                if fk == Fk::Preview {
                    let d = Arc::new(AtomicBool::new(false));
                    let fut = st.stopped();
                    let d2 = d.clone();
                    tokio::spawn(async move {
                        let _ = fut.await;
                        d2.store(true, Ordering::SeqCst);
                    });
                    f.done = Some(d);
                }
                let (seq, part, ver, n, pid) = (f.seq, f.part, f.ver, f.pending.len(), f.page_id);
                let kind = match fk {
                    Fk::Preview => "V",
                    Fk::Repair => "X",
                    Fk::ReqPage => "Q",
                    _ => "S",
                };
                if fk != Fk::BgPage {
                    self.log.ev(format!("{{\"k\":\"h\",\"kind\":\"{kind}\",\"t\":{t},\"seq\":{seq},\"pt\":{part},\"ver\":{ver},\"n\":{n},\"id\":{pid}}}"));
                }
                if fk != Fk::Preview {
                    // drop the handle: quinn keeps delivering a finished stream
                    self.flows.remove(i);
                }
                if fk == Fk::ReqPage {
                    if let Some((id, b, _)) = self.req_queue.take() {
                        self.start_req_page(id, b);
                    }
                }
                if fk == Fk::BgPage {
                    self.next_bg_page();
                }
            }
            Fk::Ordered => {
                let f = &mut self.flows[i];
                self.log.ev(format!("{{\"k\":\"h\",\"kind\":\"O\",\"t\":{t},\"seq\":{},\"pt\":{},\"ver\":{},\"n\":{}}}", f.seq, f.part, f.ver, f.pending.len()));
                f.pending = f.next.take().unwrap_or_default();
                f.off = 0;
            }
            Fk::Ctl | Fk::Watch => {
                let f = &mut self.flows[i];
                f.pending.clear();
                f.off = 0;
            }
        }
    }

    async fn run(&mut self, mut rx: mpsc::UnboundedReceiver<Ev>) {
        let mut next_tick = (now_us() / TICK_US + 1) * TICK_US;
        let mut rx_open = true;
        loop {
            if self.conn.close_reason().is_some() {
                break;
            }
            while let Ok(ev) = rx.try_recv() {
                self.on_ev(ev);
            }
            let now = now_us();
            if now >= next_tick {
                self.tick(now);
                next_tick = (now / TICK_US + 1) * TICK_US;
            }
            if self.write_round() {
                continue;
            }
            let blocked = self.flows.iter().any(|f| f.has_data());
            let now = now_us();
            let wake = if blocked { next_tick.min(now + 2_000) } else { next_tick };
            let dl = Instant::now() + Duration::from_micros(wake.saturating_sub(now));
            tokio::select! {
                biased;
                ev = rx.recv(), if rx_open => match ev {
                    Some(ev) => self.on_ev(ev),
                    None => rx_open = false,
                },
                _ = tokio::time::sleep_until(dl) => {}
            }
        }
        if self.gated {
            self.c.gated_us += now_us() - self.gate_since;
        }
        let by: Vec<String> = self.bytes.iter().map(|(k, v)| format!("\"{k:?}\":{v}")).collect();
        self.log.ev(format!("{{\"k\":\"sched_done\",\"t\":{},\"cnt\":{},\"bytes\":{{{}}}}}", now_us(), jstr(&format!("{:?}", self.c)), by.join(",")));
        // also as plain JSON fields for the analyzer
        let c = &self.c;
        self.log.ev(format!(
            "{{\"k\":\"cnt\",\"previews\":{},\"pv_delta\":{},\"pv_oldest\":{},\"pv_newest\":{},\"oversize\":{},\"nobase\":{},\"rep_oversize\":{},\"rep_nobase\":{},\"rep_tail\":{},\"repairs_sent\":{},\"repairs_skipped\":{},\"credit_stall_ticks\":{},\"cap_stall_ticks\":{},\"replaced_unsent\":{},\"gate_events\":{},\"gated_ticks\":{},\"gated_us\":{},\"resets_expire\":{},\"reset_bytes_expire\":{},\"resets_focus\":{},\"reset_bytes_focus\":{},\"dg_ok\":{},\"dg_err\":{},\"dg_bytes\":{},\"peak_outstanding\":{},\"peak_appq\":{},\"peak_dgocc\":{},\"lossmarks\":{},\"acks_rx\":{}}}",
            c.previews, c.pv_delta, c.pv_oldest, c.pv_newest, c.oversize, c.nobase, c.rep_oversize, c.rep_nobase, c.rep_tail, c.repairs_sent, c.repairs_skipped, c.credit_stall_ticks, c.cap_stall_ticks, c.replaced_unsent, c.gate_events, c.gated_ticks, c.gated_us, c.resets_expire, c.reset_bytes_expire, c.resets_focus, c.reset_bytes_focus, c.dg_ok, c.dg_err, c.dg_bytes, c.peak_outstanding, c.peak_appq, c.peak_dgocc, c.lossmarks, c.acks_rx
        ));
    }
}

// ------------------------------------------------------------------ entry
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
    log.ev(format!("{{\"k\":\"closed\",\"t\":{},\"reason\":{},\"cpu_us\":{},\"stats\":{}}}", now_us(), jstr(&format!("{reason:?}")), cpu_us(), stats_json(&conn)));
    log.flush();
    Ok(())
}

async fn read_hello(rs: &mut quinn::RecvStream) -> Result<()> {
    let mut hello = [0u8; 8];
    rs.read_exact(&mut hello).await?;
    if u64::from_le_bytes(hello) != HELLO_MAGIC {
        bail!("bad hello");
    }
    Ok(())
}

async fn send_conn(a: &Args, conn: quinn::Connection, log: Arc<Log>) -> Result<()> {
    let (cmd_tx, mut cmd_rx) = conn.accept_bi().await?;
    read_hello(&mut cmd_rx).await?;
    let (mut int_tx, mut int_rx) = conn.accept_bi().await?;
    read_hello(&mut int_rx).await?;
    let _ = int_tx.finish();
    let arm = Arm::parse(a.req("arm")?)?;
    let work = a.opt("work").unwrap_or("fg").to_string();
    let six = work == "six";
    let lossmode = a.opt("lossmark").unwrap_or("").to_string();
    let dg_buf = a.u("dg-send-buf", 0) as usize;
    let anchor_i = Instant::now();
    let anchor_w = now_us();
    let start_w = anchor_w + 300_000;
    log.ev(format!(
        "{{\"k\":\"plan\",\"t\":{anchor_w},\"start_w\":{start_w},\"arm\":\"{arm:?}\",\"work\":{},\"lossmark\":{},\"max_dg\":{},\"env_budget\":{ENV_BUDGET},\"env_hdr\":{ENV_HDR}}}",
        jstr(&work),
        jstr(&lossmode),
        conn.max_datagram_size().unwrap_or(0)
    ));
    let relay_ctl = match a.opt("relay-ctl") {
        Some(addr) => Some((std::net::UdpSocket::bind("127.0.0.1:0")?, addr.parse::<SocketAddr>()?)),
        None => None,
    };

    let (ev_tx, ev_rx) = mpsc::unbounded_channel::<Ev>();
    let acks = Arc::new(Mutex::new(Acks { map: HashMap::new(), last_rx: now_us(), n: 0 }));
    let stop = Arc::new(AtomicBool::new(false));

    // interest / acknowledgement stream reader
    {
        let (acks, ev_tx, log) = (acks.clone(), ev_tx.clone(), log.clone());
        tokio::spawn(async move {
            loop {
                let mut ty = [0u8; 1];
                if int_rx.read_exact(&mut ty).await.is_err() {
                    return;
                }
                match ty[0] {
                    b'A' => {
                        let mut n = [0u8; 1];
                        if int_rx.read_exact(&mut n).await.is_err() {
                            return;
                        }
                        let mut b = vec![0u8; n[0] as usize * 8 + 8];
                        if int_rx.read_exact(&mut b).await.is_err() {
                            return;
                        }
                        let now = now_us();
                        let ts = u64::from_le_bytes(b[b.len() - 8..].try_into().unwrap());
                        let mut adv = Vec::new();
                        {
                            let mut g = acks.lock().unwrap();
                            g.last_rx = now;
                            g.n += 1;
                            for k in 0..n[0] as usize {
                                let p = u32::from_le_bytes(b[k * 8..k * 8 + 4].try_into().unwrap());
                                let v = u32::from_le_bytes(b[k * 8 + 4..k * 8 + 8].try_into().unwrap());
                                let e = g.map.entry(p).or_insert(0);
                                if v > *e {
                                    *e = v;
                                    adv.push((p, v));
                                }
                            }
                        }
                        for (p, v) in adv {
                            log.ev(format!("{{\"k\":\"ackh\",\"t\":{now},\"pt\":{p},\"v\":{v},\"ts\":{ts}}}"));
                        }
                    }
                    b'I' => {
                        let mut b = [0u8; 13];
                        if int_rx.read_exact(&mut b).await.is_err() {
                            return;
                        }
                        let g = u32::from_le_bytes(b[1..5].try_into().unwrap());
                        let t = u64::from_le_bytes(b[5..13].try_into().unwrap());
                        let _ = ev_tx.send(Ev::Interest(g, t));
                    }
                    b'P' => {
                        let mut b = [0u8; 16];
                        if int_rx.read_exact(&mut b).await.is_err() {
                            return;
                        }
                        let id = u32::from_le_bytes(b[0..4].try_into().unwrap());
                        let n = u32::from_le_bytes(b[4..8].try_into().unwrap());
                        let t = u64::from_le_bytes(b[8..16].try_into().unwrap());
                        let _ = ev_tx.send(Ev::PageReq(id, n, t));
                    }
                    o => {
                        log.ev(format!("{{\"k\":\"int_bad\",\"b\":{o}}}"));
                        return;
                    }
                }
            }
        });
    }
    // command stream reader
    {
        let (ev_tx, log, stop) = (ev_tx.clone(), log.clone(), stop.clone());
        tokio::spawn(async move {
            loop {
                let mut ty = [0u8; 1];
                if cmd_rx.read_exact(&mut ty).await.is_err() {
                    return;
                }
                match ty[0] {
                    b'C' => {
                        let mut b = [0u8; 12];
                        if cmd_rx.read_exact(&mut b).await.is_err() {
                            return;
                        }
                        let id = u32::from_le_bytes(b[0..4].try_into().unwrap());
                        let t = u64::from_le_bytes(b[4..12].try_into().unwrap());
                        log.ev(format!("{{\"k\":\"rx_C\",\"t\":{},\"id\":{id}}}", now_us()));
                        let _ = ev_tx.send(Ev::Cmd(id, t));
                    }
                    b'E' => {
                        log.ev(format!("{{\"k\":\"rx_E\",\"t\":{}}}", now_us()));
                        stop.store(true, Ordering::SeqCst);
                    }
                    _ => return,
                }
            }
        });
    }

    // flows: control, watches (one per attached session), the ordered preview stream
    let mut flows = Vec::new();
    let mut ctl = Flow::new(Fk::Ctl, 0, Vec::new());
    ctl.st = Some(cmd_tx);
    flows.push(ctl);
    let attached = if six { NS } else { 1 };
    for s in 0..attached {
        let st = conn.open_uni().await?;
        let mut f = Flow::new(Fk::Watch, s, vec![b'W', s as u8]);
        let _ = st.set_priority(f.prio);
        f.st = Some(st);
        flows.push(f);
    }
    if arm == Arm::ROrdered {
        let mut st = conn.open_uni().await?;
        let mut f = Flow::new(Fk::Ordered, 0, Vec::new());
        let _ = st.set_priority(f.prio);
        st.write_all(&[b'O']).await?;
        f.st = Some(st);
        flows.push(f);
    }
    let src = Arc::new(Mutex::new(Src { part: 0, open: false, text: Vec::new(), pre_quiet: None, finals: Vec::new() }));
    let mut bg_pages = VecDeque::new();
    if six {
        for (base, total) in [(0u32, 100_000usize), (1000u32, 500_000usize)] {
            for s in 1..NS {
                let mut left = total;
                let mut id = base;
                while left > 0 {
                    let n = left.min(PAGE_BYTES);
                    bg_pages.push_back((s, id, n));
                    left -= n;
                    id += 1;
                }
            }
        }
    }
    let mut sched = Sched {
        conn: conn.clone(),
        log: log.clone(),
        arm,
        flows,
        src: src.clone(),
        acks: acks.clone(),
        cur_gen: 1,
        seq: 0,
        last_emit: None,
        force_emit: false,
        ring: VecDeque::new(),
        ring_part: u32::MAX,
        alt_new: false,
        repair_out: None,
        repair_pending: false,
        tail_done: None,
        first_marked: None,
        last_marked: None,
        gated: false,
        gate_since: 0,
        c: Cnt::default(),
        bytes: HashMap::new(),
        tokens: 2400.0,
        last_tok: Instant::now(),
        bg_pages,
        req_queue: None,
        relay_ctl,
        lossmode: lossmode.clone(),
        dg_buf,
        tick_n: 0,
        credit_stalled_now: false,
    };
    if six {
        sched.next_bg_page();
    }
    let sched_task = tokio::spawn(async move { sched.run(ev_rx).await });

    // D-HIST: the historical 128-byte repeat as datagrams (20 ms tick when grown; repeats 30 and 100 ms later)
    let dg_task = if arm == Arm::DHist {
        let (src, conn, log, stop, acks) = (src.clone(), conn.clone(), log.clone(), stop.clone(), acks.clone());
        let relay_ctl = match a.opt("relay-ctl") {
            Some(addr) => Some((std::net::UdpSocket::bind("127.0.0.1:0")?, addr.parse::<SocketAddr>()?)),
            None => None,
        };
        let lossmode = lossmode.clone();
        Some(tokio::spawn(async move {
            let k = 128usize;
            let mut last: (u32, usize) = (u32::MAX, 0);
            let mut last_dg: Option<Bytes> = None;
            let mut last_sent = 0u64;
            let mut reps = 0u8;
            let mut next_rep: Option<u64> = None;
            let (mut sent, mut rsent, mut gated_n, mut gate_ev, mut marks) = (0u64, 0u64, 0u64, 0u64, 0u64);
            let mut gated = false;
            let mut first_marked: Option<u32> = None;
            let mut last_marked: Option<(u32, u32)> = None;
            loop {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let now = now_us();
                let nt = (now / TICK_US + 1) * TICK_US;
                let wake = next_rep.map(|r| r.min(nt)).unwrap_or(nt);
                if wake > now {
                    tokio::time::sleep(Duration::from_micros(wake - now)).await;
                }
                let now = now_us();
                let rtt = conn.rtt().as_micros() as u64;
                let g = now.saturating_sub(acks.lock().unwrap().last_rx) > 2 * rtt;
                if g != gated {
                    gated = g;
                    if g {
                        gate_ev += 1;
                    }
                    log.ev(format!("{{\"k\":\"gate\",\"t\":{now},\"on\":{g},\"rtt\":{rtt}}}"));
                }
                let (part, open, len, pq, dg) = {
                    let s = src.lock().unwrap();
                    let len = s.text.len();
                    let start = len.saturating_sub(k);
                    let mut d = vec![b'H'];
                    d.extend_from_slice(&s.part.to_le_bytes());
                    d.extend_from_slice(&(start as u32).to_le_bytes());
                    d.extend_from_slice(&s.text[start..]);
                    (s.part, s.open, len, s.pre_quiet, d)
                };
                if !open {
                    next_rep = None;
                    continue;
                }
                let grown = (part, len) != last && len > 0 && now + 500 >= nt;
                if grown {
                    if gated {
                        gated_n += 1;
                        continue;
                    }
                    let mut mark = false;
                    if lossmode.contains("first") && first_marked != Some(part) {
                        first_marked = Some(part);
                        mark = true;
                    }
                    if lossmode.contains("last") {
                        if let Some((qp, ql)) = pq {
                            if qp == part && len as u32 >= ql && last_marked != Some((qp, ql)) {
                                last_marked = Some((qp, ql));
                                mark = true;
                            }
                        }
                    }
                    if mark {
                        if let Some((s, to)) = &relay_ctl {
                            let mut m = vec![b'D'];
                            m.extend_from_slice(&((dg.len() + 20) as u32).to_le_bytes());
                            let _ = s.send_to(&m, *to);
                            marks += 1;
                            std::thread::sleep(Duration::from_millis(1));
                        }
                    }
                    let d = Bytes::from(dg);
                    let ok = conn.send_datagram(d.clone()).is_ok();
                    log.ev(format!("{{\"k\":\"h\",\"kind\":\"H\",\"t\":{now},\"pt\":{part},\"ver\":{len},\"n\":{},\"ok\":{ok},\"r\":0,\"mark\":{mark}}}", d.len()));
                    sent += 1;
                    last = (part, len);
                    last_dg = Some(d);
                    last_sent = now;
                    reps = 2;
                    next_rep = Some(now + 30_000);
                } else if let Some(r) = next_rep {
                    if now + 500 >= r {
                        if (part, len) == last && !gated {
                            if let Some(d) = &last_dg {
                                let ok = conn.send_datagram(d.clone()).is_ok();
                                log.ev(format!("{{\"k\":\"h\",\"kind\":\"H\",\"t\":{now},\"pt\":{part},\"ver\":{len},\"n\":{},\"ok\":{ok},\"r\":{}}}", d.len(), 3 - reps));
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
            log.ev(format!("{{\"k\":\"dghist_cnt\",\"sent\":{sent},\"repeats\":{rsent},\"gated_ticks\":{gated_n},\"gate_events\":{gate_ev},\"lossmarks\":{marks}}}"));
        }))
    } else {
        None
    };

    // session 0 producer: 363 five-byte pieces a second during the grow phases
    let hist = arm == Arm::DHist;
    let p0 = {
        let (log, src, ev_tx, stop) = (log.clone(), src.clone(), ev_tx.clone(), stop.clone());
        tokio::spawn(async move {
            let finalize = |s: &mut Src, log: &Log, ev_tx: &mpsc::UnboundedSender<Ev>| {
                let p = s.part;
                while s.finals.len() < p as usize {
                    s.finals.push(Vec::new());
                }
                s.finals.push(s.text.clone());
                s.open = false;
                log.ev(format!("{{\"k\":\"fin\",\"t\":{},\"pt\":{p},\"len\":{}}}", now_us(), s.text.len()));
                let _ = ev_tx.send(Ev::Commit(p));
            };
            let mut k = 0u64;
            loop {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let w = start_w + (k as f64 * 1e6 / LIVE_RATE) as u64;
                k += 1;
                tokio::time::sleep_until(w2i(anchor_i, anchor_w, w)).await;
                let rel = w - start_w;
                let (p, ph) = phase(rel);
                let (pn, phn) = phase(rel + (1e6 / LIVE_RATE) as u64 + 1);
                let mut s = src.lock().unwrap();
                match ph {
                    0 => {
                        if !s.open || s.part != p {
                            if s.open {
                                finalize(&mut s, &log, &ev_tx);
                            }
                            s.part = p;
                            s.open = true;
                            s.text.clear();
                            s.pre_quiet = None;
                        }
                        let st = s.text.len() as u32;
                        for o in st..st + LIVE_PIECE as u32 {
                            s.text.push(live_byte(p, o));
                        }
                        let e = s.text.len() as u32;
                        if pn == p && phn == 1 {
                            s.pre_quiet = Some((p, e));
                        }
                        let t = now_us();
                        log.ev(format!("{{\"k\":\"p\",\"s\":0,\"pt\":{p},\"e\":{e},\"t\":{t}}}"));
                        if hist {
                            let b = s.text[st as usize..].to_vec();
                            let _ = ev_tx.send(Ev::Live0(p, st, b));
                        }
                    }
                    2 => {
                        if s.open && s.part == p {
                            finalize(&mut s, &log, &ev_tx);
                        }
                    }
                    _ => {}
                }
            }
            let mut s = src.lock().unwrap();
            if s.open {
                finalize(&mut s, &log, &ev_tx);
            }
            s.finals.iter().map(|t| (t.len() as u32, fnv(t))).collect::<Vec<_>>()
        })
    };
    // background producers (six-session cell): sessions 1..=3, 47 pieces a second of 23 bytes; 4 and 5 quiet
    let mut bgs = Vec::new();
    if six {
        for s in 1..=3usize {
            let (log, ev_tx, stop) = (log.clone(), ev_tx.clone(), stop.clone());
            bgs.push(tokio::spawn(async move {
                let mut text: Vec<u8> = Vec::new();
                let mut k = 0u64;
                let phase_off = (s as u64) * 7_000;
                loop {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let w = start_w + phase_off + (k as f64 * 1e6 / BG_RATE) as u64;
                    k += 1;
                    tokio::time::sleep_until(w2i(anchor_i, anchor_w, w)).await;
                    let st = text.len() as u32;
                    for o in st..st + BG_PIECE as u32 {
                        text.push(text_byte(s, o as u64));
                    }
                    log.ev(format!("{{\"k\":\"p\",\"s\":{s},\"pt\":0,\"e\":{},\"t\":{}}}", text.len(), now_us()));
                    let _ = ev_tx.send(Ev::Bg(s, st, text[st as usize..].to_vec()));
                }
                (text.len() as u32, fnv(&text))
            }));
        }
    }
    let finals = p0.await?;
    let mut bgt = Vec::new();
    for b in bgs {
        bgt.push(b.await?);
    }
    while bgt.len() < 3 {
        bgt.push((0, fnv(&[])));
    }
    let mut z = vec![b'Z'];
    z.extend_from_slice(&(finals.len() as u32).to_le_bytes());
    for (l, h) in &finals {
        z.extend_from_slice(&l.to_le_bytes());
        z.extend_from_slice(&h.to_le_bytes());
    }
    for (l, h) in &bgt {
        z.extend_from_slice(&l.to_le_bytes());
        z.extend_from_slice(&h.to_le_bytes());
    }
    log.ev(format!("{{\"k\":\"produced_all\",\"t\":{},\"parts\":{}}}", now_us(), finals.len()));
    let _ = ev_tx.send(Ev::Final(z));
    if let Some(d) = dg_task {
        let _ = d.await;
    }
    let _ = sched_task.await;
    Ok(())
}
