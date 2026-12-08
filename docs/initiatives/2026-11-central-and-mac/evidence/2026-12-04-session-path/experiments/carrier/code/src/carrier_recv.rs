//! Gateway side of the carrier comparison: shared acceptance rule, applied-position acknowledgements,
//! device input (focus, commands, page reads), and the correctness oracle. Ends at "the gateway applied it".
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use anyhow::Result;
use quinn::{ClientConfig, Endpoint};
use rustls::pki_types::CertificateDer;
use tokio::{sync::Notify, time::Instant};

use crate::carrier::*;
use crate::common::*;
use crate::prio::{cpu_us, fnv, text_byte, w2i};

const MAX_FRAGS: usize = 4;

struct Part {
    applied: u32,
    ring: VecDeque<u32>,
    finalized: bool,
    commits: u32,
    text: Vec<u8>,
    frags: BTreeMap<u32, Vec<u8>>,
}

impl Part {
    fn new() -> Part {
        Part { applied: 0, ring: VecDeque::from(vec![0]), finalized: false, commits: 0, text: Vec::new(), frags: BTreeMap::new() }
    }
}

struct G {
    gen: u32,
    parts: BTreeMap<u32, Part>,
    bg: Vec<Vec<u8>>,
    bad: u64,
    wrong_target: u64,
    dup_fact: u64,
    gap_fact: u64,
    hash_bad: u64,
    dirty: BTreeMap<u32, u32>,
    last_part: u32,
    rej: BTreeMap<String, u64>,
    acc: BTreeMap<String, u64>,
    cmds: HashMap<u32, u32>,
    pages_done: u64,
    page_bad: u64,
    bgpages: u64,
}

impl G {
    fn rej(&mut self, why: &str, src: char) {
        *self.rej.entry(format!("{src}:{why}")).or_insert(0) += 1;
    }
    fn acc(&mut self, what: &str, src: char) {
        *self.acc.entry(format!("{src}:{what}")).or_insert(0) += 1;
    }
}

/// Append the bytes of [start, start+len) beyond the applied position. Requires start <= applied.
fn extend(p: &mut Part, part: u32, start: u32, bytes: &[u8], bad: &mut u64) -> bool {
    let end = start + bytes.len() as u32;
    if start > p.applied || end <= p.applied {
        return false;
    }
    for o in p.applied..end {
        let b = bytes[(o - start) as usize];
        if b != live_byte(part, o) {
            *bad += 1;
        }
        p.text.push(b);
    }
    p.applied = end;
    // held fragments that now touch the applied position
    loop {
        let k = p.frags.iter().find(|(s, v)| **s <= p.applied && **s + v.len() as u32 > p.applied).map(|(s, _)| *s);
        match k {
            Some(s) => {
                let v = p.frags.remove(&s).unwrap();
                for o in p.applied..s + v.len() as u32 {
                    let b = v[(o - s) as usize];
                    if b != live_byte(part, o) {
                        *bad += 1;
                    }
                    p.text.push(b);
                }
                p.applied = s + v.len() as u32;
            }
            None => break,
        }
    }
    let a = p.applied;
    p.frags.retain(|s, v| *s + v.len() as u32 > a);
    p.ring.push_back(a);
    while p.ring.len() > RING_VERSIONS {
        p.ring.pop_front();
    }
    true
}

fn log_apply(log: &Log, t: u64, part: u32, len: u32, src: char, seq: u32, g: u32, th: u64) {
    log.ev(format!("{{\"k\":\"ap\",\"t\":{t},\"s\":0,\"pt\":{part},\"len\":{len},\"src\":\"{src}\",\"seq\":{seq},\"g\":{g},\"th\":{th}}}"));
}

/// The shared acceptance rule for previews (src V, O, D) and repairs (src X).
fn accept(st: &Mutex<G>, log: &Log, e: &Env, src: char) {
    let t = now_us();
    let mut g = st.lock().unwrap();
    if e.s != 0 {
        g.wrong_target += 1;
        g.rej("wrong_target", src);
        return;
    }
    if src != 'X' && e.vgen < g.gen {
        g.rej("stale_view", src);
        return;
    }
    if e.hgen != HIST_GEN {
        g.rej("stale_hist", src);
        return;
    }
    let mut bad = 0u64;
    let gg = &mut *g;
    let p = gg.parts.entry(e.part).or_insert_with(Part::new);
    let why: Option<&str> = if p.finalized {
        Some("final")
    } else {
        match e.flags {
            F_DELTA => {
                if !p.ring.contains(&e.base) {
                    Some("nobase")
                } else if e.result <= p.applied {
                    Some("old")
                } else if e.payload.len() as u32 != e.result - e.base {
                    Some("malformed")
                } else {
                    extend(p, e.part, e.base, e.payload, &mut bad);
                    None
                }
            }
            F_FULL => {
                if e.result <= p.applied {
                    Some("old")
                } else {
                    extend(p, e.part, 0, e.payload, &mut bad);
                    None
                }
            }
            F_FRAG => {
                let end = e.base + e.payload.len() as u32;
                if end <= p.applied {
                    Some("old")
                } else if e.base <= p.applied {
                    extend(p, e.part, e.base, e.payload, &mut bad);
                    None
                } else {
                    p.frags.insert(e.base, e.payload.to_vec());
                    while p.frags.len() > MAX_FRAGS {
                        let k = *p.frags.keys().next().unwrap();
                        p.frags.remove(&k);
                    }
                    Some("held")
                }
            }
            _ => Some("malformed"),
        }
    };
    let applied = p.applied;
    gg.bad += bad;
    match why {
        Some(w) => {
            g.rej(w, src);
            log.ev(format!("{{\"k\":\"rj\",\"t\":{t},\"src\":\"{src}\",\"why\":\"{w}\",\"seq\":{},\"pt\":{},\"g\":{},\"th\":{}}}", e.seq, e.part, e.vgen, e.t_hand));
        }
        None => {
            g.acc("applied", src);
            g.dirty.insert(e.part, applied);
            g.last_part = g.last_part.max(e.part);
            drop(g);
            log_apply(log, t, e.part, applied, src, e.seq, e.vgen, e.t_hand);
        }
    }
}

/// D-HIST datagram: [part][start][bytes], applied if contiguous, else held.
fn accept_hist(st: &Mutex<G>, log: &Log, d: &[u8]) {
    if d.len() < 9 {
        return;
    }
    let part = u32::from_le_bytes(d[1..5].try_into().unwrap());
    let start = u32::from_le_bytes(d[5..9].try_into().unwrap());
    let e = Env { s: 0, turn: part, part, vgen: u32::MAX, hgen: HIST_GEN, base: start, result: 0, flags: F_FRAG, t_hand: 0, seq: 0, payload: &d[9..] };
    accept(st, log, &e, 'H');
}

struct IntQ {
    focus: Option<Vec<u8>>,
    page: VecDeque<Vec<u8>>,
    ack: Option<Vec<u8>>,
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
    let anchor_i = Instant::now();
    let anchor_w = now_us();
    let (mut cmd_tx, mut cmd_rx) = conn.open_bi().await?;
    cmd_tx.write_all(&HELLO_MAGIC.to_le_bytes()).await?;
    let (mut int_tx, _int_rx) = conn.open_bi().await?;
    int_tx.write_all(&HELLO_MAGIC.to_le_bytes()).await?;

    let arm = a.req("arm")?.to_string();
    let work = a.opt("work").unwrap_or("fg").to_string();
    let six = work == "six";
    let dur_us = a.u("dur-ms", 24_000) * 1000;
    let outage_at = a.opt_u("outage-at-ms");
    let outage_len = a.u("outage-ms", 0);
    let focus_at = a.opt_u("focus-at-ms");
    let trigger = a.opt("trigger").map(|s| s.to_string());
    let cmd_every = a.u("cmd-every-ms", 1000) * 1000;
    let page_every = a.u("page-every-ms", 1500) * 1000;
    log.ev(format!(
        "{{\"k\":\"plan\",\"t\":{anchor_w},\"arm\":{},\"work\":{},\"dur_us\":{dur_us},\"outage_at_ms\":{},\"outage_ms\":{outage_len},\"focus_at_ms\":{}}}",
        jstr(&arm),
        jstr(&work),
        outage_at.map(|v| v as i64).unwrap_or(-1),
        focus_at.map(|v| v as i64).unwrap_or(-1)
    ));
    if let (Some(at), Some(p)) = (outage_at, &trigger) {
        let w = anchor_w + at * 1000;
        let _ = std::fs::write(format!("{p}.tmp"), format!("{w}"));
        let _ = std::fs::rename(format!("{p}.tmp"), p);
        log.ev(format!("{{\"k\":\"outage_plan\",\"t0\":{w},\"t1\":{}}}", w + outage_len * 1000));
    }

    let st = Arc::new(Mutex::new(G {
        gen: 1,
        parts: BTreeMap::new(),
        bg: vec![Vec::new(); NS],
        bad: 0,
        wrong_target: 0,
        dup_fact: 0,
        gap_fact: 0,
        hash_bad: 0,
        dirty: BTreeMap::new(),
        last_part: 0,
        rej: BTreeMap::new(),
        acc: BTreeMap::new(),
        cmds: HashMap::new(),
        pages_done: 0,
        page_bad: 0,
        bgpages: 0,
    }));
    let page_done = Arc::new(Notify::new());
    let z_note = Arc::new(Notify::new());
    let z_val: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));

    // interest/ack writer: the newest focus first, then a page request, then the one newest ACK batch
    let intq = Arc::new(Mutex::new(IntQ { focus: None, page: VecDeque::new(), ack: None }));
    let int_note = Arc::new(Notify::new());
    {
        let (intq, int_note) = (intq.clone(), int_note.clone());
        tokio::spawn(async move {
            loop {
                let item = {
                    let mut q = intq.lock().unwrap();
                    if let Some(f) = q.focus.take() {
                        Some((0u8, f))
                    } else if let Some(p) = q.page.pop_front() {
                        Some((1u8, p))
                    } else {
                        q.ack.take().map(|a| (2u8, a))
                    }
                };
                let Some((kind, m)) = item else {
                    let _ = tokio::time::timeout(Duration::from_millis(50), int_note.notified()).await;
                    continue;
                };
                let mut off = 0usize;
                while off < m.len() {
                    tokio::select! {
                        biased;
                        r = int_tx.write(&m[off..]) => match r {
                            Ok(w) => off += w,
                            Err(_) => return,
                        },
                        _ = int_note.notified(), if off == 0 && kind != 0 => {
                            // a newer item arrived while this one waited for send budget: requeue and re-pick
                            let mut q = intq.lock().unwrap();
                            if kind == 1 { q.page.push_front(m.clone()); } else if q.ack.is_none() { q.ack = Some(m.clone()); }
                            break;
                        }
                    }
                }
            }
        });
    }
    let push_int = |kind: u8, m: Vec<u8>| {
        let mut q = intq.lock().unwrap();
        match kind {
            0 => q.focus = Some(m),
            1 => q.page.push_back(m),
            _ => q.ack = Some(m),
        }
        drop(q);
        int_note.notify_one();
    };
    let focus_msg = |g: u32| {
        let mut m = vec![b'I', 0u8];
        m.extend_from_slice(&g.to_le_bytes());
        m.extend_from_slice(&now_us().to_le_bytes());
        m
    };
    push_int(0, focus_msg(1));

    // applied acknowledgements every 20 ms: highest applied version per changed part, else the newest part's (heartbeat)
    let stop_acks = Arc::new(AtomicBool::new(false));
    {
        let (st, stop_acks, intq, int_note) = (st.clone(), stop_acks.clone(), intq.clone(), int_note.clone());
        tokio::spawn(async move {
            let mut iv = tokio::time::interval(Duration::from_micros(TICK_US));
            iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                iv.tick().await;
                if stop_acks.load(Ordering::SeqCst) {
                    return;
                }
                let ents: Vec<(u32, u32)> = {
                    let mut g = st.lock().unwrap();
                    let mut e: Vec<(u32, u32)> = std::mem::take(&mut g.dirty).into_iter().collect();
                    if e.is_empty() {
                        let lp = g.last_part;
                        e.push((lp, g.parts.get(&lp).map(|p| p.applied).unwrap_or(0)));
                    }
                    e
                };
                let mut m = vec![b'A', ents.len() as u8];
                for (p, v) in &ents {
                    m.extend_from_slice(&p.to_le_bytes());
                    m.extend_from_slice(&v.to_le_bytes());
                }
                m.extend_from_slice(&now_us().to_le_bytes());
                intq.lock().unwrap().ack = Some(m);
                int_note.notify_one();
            }
        });
    }

    // datagrams
    {
        let (conn, st, log) = (conn.clone(), st.clone(), log.clone());
        tokio::spawn(async move {
            while let Ok(d) = conn.read_datagram().await {
                match d.first() {
                    Some(b'V') => match parse_env(&d[1..]) {
                        Some(e) => accept(&st, &log, &e, 'D'),
                        None => st.lock().unwrap().rej("malformed", 'D'),
                    },
                    Some(b'H') => accept_hist(&st, &log, &d),
                    _ => {}
                }
            }
        });
    }
    // uni streams
    {
        let (conn, st, log, page_done) = (conn.clone(), st.clone(), log.clone(), page_done.clone());
        tokio::spawn(async move {
            while let Ok(mut s) = conn.accept_uni().await {
                let (st, log, page_done) = (st.clone(), log.clone(), page_done.clone());
                tokio::spawn(async move {
                    let mut tag = [0u8; 1];
                    if s.read_exact(&mut tag).await.is_err() {
                        return;
                    }
                    match tag[0] {
                        b'V' => match s.read_to_end(ENV_BUDGET * 2).await {
                            Ok(b) => match parse_env(&b) {
                                Some(e) => accept(&st, &log, &e, 'V'),
                                None => st.lock().unwrap().rej("malformed", 'V'),
                            },
                            Err(e) => {
                                // reset by the machine (focus change or R-EXPIRE)
                                let w = if e.to_string().contains("reset") { "reset" } else { "read_err" };
                                st.lock().unwrap().rej(w, 'V');
                            }
                        },
                        b'O' => loop {
                            let mut l = [0u8; 4];
                            if s.read_exact(&mut l).await.is_err() {
                                break;
                            }
                            let mut b = vec![0u8; u32::from_le_bytes(l) as usize];
                            if s.read_exact(&mut b).await.is_err() {
                                break;
                            }
                            match parse_env(&b[1..]) {
                                Some(e) => accept(&st, &log, &e, 'O'),
                                None => st.lock().unwrap().rej("malformed", 'O'),
                            }
                        },
                        b'X' => {
                            if let Ok(b) = s.read_to_end(1 << 22).await {
                                // repair: envelope header with a u32 payload length
                                if b.len() >= ENV_HDR + 1 {
                                    let mut hdr = b[..ENV_HDR - 3].to_vec();
                                    hdr.extend_from_slice(&[0, 0]);
                                    let n = u32::from_le_bytes(b[ENV_HDR - 3..ENV_HDR + 1].try_into().unwrap()) as usize;
                                    let payload = &b[ENV_HDR + 1..];
                                    if let Some(mut e) = parse_env(&hdr) {
                                        if payload.len() == n {
                                            e.payload = payload;
                                            accept(&st, &log, &e, 'X');
                                        }
                                    }
                                }
                            }
                        }
                        b'W' => {
                            let mut sb = [0u8; 1];
                            if s.read_exact(&mut sb).await.is_err() {
                                return;
                            }
                            let ws = sb[0] as usize;
                            loop {
                                let mut ty = [0u8; 1];
                                if s.read_exact(&mut ty).await.is_err() {
                                    break;
                                }
                                match ty[0] {
                                    b'c' => {
                                        let mut h = [0u8; 24];
                                        if s.read_exact(&mut h).await.is_err() {
                                            break;
                                        }
                                        let part = u32::from_le_bytes(h[0..4].try_into().unwrap());
                                        let fin = u32::from_le_bytes(h[4..8].try_into().unwrap());
                                        let hash = u64::from_le_bytes(h[8..16].try_into().unwrap());
                                        let base = u32::from_le_bytes(h[16..20].try_into().unwrap());
                                        let n = u32::from_le_bytes(h[20..24].try_into().unwrap());
                                        let mut b = vec![0u8; n as usize];
                                        if s.read_exact(&mut b).await.is_err() {
                                            break;
                                        }
                                        let t = now_us();
                                        let mut g = st.lock().unwrap();
                                        let gg = &mut *g;
                                        let p = gg.parts.entry(part).or_insert_with(Part::new);
                                        p.commits += 1;
                                        if p.finalized {
                                            gg.dup_fact += 1;
                                            continue;
                                        }
                                        let mut bad = 0;
                                        if base > p.applied {
                                            gg.gap_fact += 1;
                                        } else {
                                            extend(p, part, base, &b, &mut bad);
                                        }
                                        p.finalized = true;
                                        p.frags.clear();
                                        let ok = p.applied == fin && fnv(&p.text) == hash;
                                        let applied = p.applied;
                                        if !ok {
                                            gg.hash_bad += 1;
                                        }
                                        gg.bad += bad;
                                        gg.last_part = gg.last_part.max(part);
                                        gg.dirty.insert(part, applied);
                                        drop(g);
                                        log_apply(&log, t, part, applied, 'W', 0, 0, 0);
                                        log.ev(format!("{{\"k\":\"cm\",\"t\":{t},\"pt\":{part},\"len\":{fin},\"base\":{base},\"ok\":{ok}}}"));
                                    }
                                    b't' => {
                                        let mut h = [0u8; 12];
                                        if s.read_exact(&mut h).await.is_err() {
                                            break;
                                        }
                                        let part = u32::from_le_bytes(h[0..4].try_into().unwrap());
                                        let off = u32::from_le_bytes(h[4..8].try_into().unwrap());
                                        let n = u32::from_le_bytes(h[8..12].try_into().unwrap());
                                        let mut b = vec![0u8; n as usize];
                                        if s.read_exact(&mut b).await.is_err() {
                                            break;
                                        }
                                        let t = now_us();
                                        let mut g = st.lock().unwrap();
                                        let gg = &mut *g;
                                        if ws == 0 {
                                            // D-HIST: continuous text of the open part
                                            let p = gg.parts.entry(part).or_insert_with(Part::new);
                                            let mut bad = 0;
                                            if off > p.applied {
                                                gg.gap_fact += 1;
                                                continue;
                                            }
                                            if extend(p, part, off, &b, &mut bad) {
                                                let applied = p.applied;
                                                gg.bad += bad;
                                                gg.dirty.insert(part, applied);
                                                gg.last_part = gg.last_part.max(part);
                                                drop(g);
                                                log_apply(&log, t, part, applied, 'W', 0, 0, 0);
                                            }
                                        } else {
                                            // required facts of another session: exactly once, in order, equal
                                            let cur = gg.bg[ws].len() as u32;
                                            if off < cur {
                                                gg.dup_fact += 1;
                                            } else if off > cur {
                                                gg.gap_fact += 1;
                                            } else {
                                                for (j, x) in b.iter().enumerate() {
                                                    if *x != text_byte(ws, (off as usize + j) as u64) {
                                                        gg.bad += 1;
                                                    }
                                                }
                                                gg.bg[ws].extend_from_slice(&b);
                                                let len = gg.bg[ws].len();
                                                drop(g);
                                                log.ev(format!("{{\"k\":\"ab\",\"t\":{t},\"s\":{ws},\"len\":{len}}}"));
                                            }
                                        }
                                    }
                                    _ => break,
                                }
                            }
                        }
                        b'Q' | b'S' => {
                            let (sid, id, n) = if tag[0] == b'Q' {
                                let mut h = [0u8; 8];
                                if s.read_exact(&mut h).await.is_err() {
                                    return;
                                }
                                (0usize, u32::from_le_bytes(h[0..4].try_into().unwrap()), u32::from_le_bytes(h[4..8].try_into().unwrap()))
                            } else {
                                let mut h = [0u8; 9];
                                if s.read_exact(&mut h).await.is_err() {
                                    return;
                                }
                                (h[0] as usize, u32::from_le_bytes(h[1..5].try_into().unwrap()), u32::from_le_bytes(h[5..9].try_into().unwrap()))
                            };
                            match s.read_to_end(1 << 22).await {
                                Ok(b) => {
                                    let t = now_us();
                                    let mut bad = (b.len() != n as usize) as u64;
                                    for (o, x) in b.iter().enumerate() {
                                        if *x != page_byte(sid, tag[0], id, o as u64) {
                                            bad += 1;
                                        }
                                    }
                                    let mut g = st.lock().unwrap();
                                    g.page_bad += bad;
                                    if tag[0] == b'Q' {
                                        g.pages_done += 1;
                                    } else {
                                        g.bgpages += 1;
                                    }
                                    drop(g);
                                    log.ev(format!("{{\"k\":\"pg\",\"t\":{t},\"tag\":\"{}\",\"s\":{sid},\"id\":{id},\"n\":{},\"bad\":{bad}}}", tag[0] as char, b.len()));
                                    if tag[0] == b'Q' {
                                        page_done.notify_one();
                                    }
                                }
                                Err(e) => log.ev(format!("{{\"k\":\"pg_err\",\"id\":{id},\"e\":{}}}", jstr(&e.to_string()))),
                            }
                        }
                        _ => {}
                    }
                });
            }
        });
    }
    // command stream: decisions and final totals
    {
        let (st, log, z_note, z_val) = (st.clone(), log.clone(), z_note.clone(), z_val.clone());
        tokio::spawn(async move {
            loop {
                let mut ty = [0u8; 1];
                if cmd_rx.read_exact(&mut ty).await.is_err() {
                    return;
                }
                match ty[0] {
                    b'K' => {
                        let mut b = [0u8; 20];
                        if cmd_rx.read_exact(&mut b).await.is_err() {
                            return;
                        }
                        let id = u32::from_le_bytes(b[0..4].try_into().unwrap());
                        let tc = u64::from_le_bytes(b[4..12].try_into().unwrap());
                        let trx = u64::from_le_bytes(b[12..20].try_into().unwrap());
                        let t = now_us();
                        *st.lock().unwrap().cmds.entry(id).or_insert(0) += 1;
                        log.ev(format!("{{\"k\":\"cmd\",\"t\":{t},\"id\":{id},\"tc\":{tc},\"trx\":{trx},\"wait_us\":{}}}", t - tc));
                    }
                    b'Z' => {
                        let mut nb = [0u8; 4];
                        if cmd_rx.read_exact(&mut nb).await.is_err() {
                            return;
                        }
                        let n = u32::from_le_bytes(nb) as usize;
                        let mut b = vec![0u8; (n + 3) * 12];
                        if cmd_rx.read_exact(&mut b).await.is_err() {
                            return;
                        }
                        let mut v = nb.to_vec();
                        v.extend_from_slice(&b);
                        *z_val.lock().unwrap() = Some(v);
                        z_note.notify_one();
                        return;
                    }
                    _ => return,
                }
            }
        });
    }
    // commands: one every cmd-every-ms
    let cmds_sent = Arc::new(Mutex::new(0u32));
    let (cmd_q, mut cmd_qrx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    {
        let log = log.clone();
        tokio::spawn(async move {
            while let Some(m) = cmd_qrx.recv().await {
                if m[0] == b'C' {
                    log.ev(format!("{{\"k\":\"cmd_tx\",\"t\":{},\"id\":{}}}", now_us(), u32::from_le_bytes(m[1..5].try_into().unwrap())));
                }
                if cmd_tx.write_all(&m).await.is_err() {
                    return;
                }
            }
        });
    }
    let end_w = anchor_w + dur_us;
    {
        let (cmd_q, cmds_sent) = (cmd_q.clone(), cmds_sent.clone());
        tokio::spawn(async move {
            let mut id = 0u32;
            let mut t = anchor_w + 500_000;
            while t + 200_000 < end_w {
                tokio::time::sleep_until(w2i(anchor_i, anchor_w, t)).await;
                let mut m = vec![b'C'];
                m.extend_from_slice(&id.to_le_bytes());
                m.extend_from_slice(&now_us().to_le_bytes());
                if cmd_q.send(m).is_err() {
                    return;
                }
                id += 1;
                *cmds_sent.lock().unwrap() = id;
                t += cmd_every;
            }
        });
    }
    // page reads (six-session cells): request a 16 KiB page of session 0 history, wait for it, pause, repeat
    if six {
        let (page_done, intq, int_note, log) = (page_done.clone(), intq.clone(), int_note.clone(), log.clone());
        tokio::spawn(async move {
            let mut id = 0u32;
            let mut t = anchor_w + 1_000_000;
            while t + 1_000_000 < end_w {
                tokio::time::sleep_until(w2i(anchor_i, anchor_w, t)).await;
                let tr = now_us();
                let mut m = vec![b'P'];
                m.extend_from_slice(&id.to_le_bytes());
                m.extend_from_slice(&(PAGE_BYTES as u32).to_le_bytes());
                m.extend_from_slice(&tr.to_le_bytes());
                intq.lock().unwrap().page.push_back(m);
                int_note.notify_one();
                log.ev(format!("{{\"k\":\"page_req\",\"t\":{tr},\"id\":{id}}}"));
                let got = tokio::time::timeout(Duration::from_secs(30), page_done.notified()).await.is_ok();
                let td = now_us();
                log.ev(format!("{{\"k\":\"page_wait\",\"t\":{td},\"id\":{id},\"wait_us\":{},\"ok\":{got}}}", td - tr));
                id += 1;
                t = td + page_every;
            }
        });
    }
    // device input: re-focus the session (view generation 2) at focus-at-ms on the device's own clock
    if let Some(fa) = focus_at {
        tokio::time::sleep_until(w2i(anchor_i, anchor_w, anchor_w + fa * 1000)).await;
        let t = now_us();
        st.lock().unwrap().gen = 2;
        push_int(0, focus_msg(2));
        log.ev(format!("{{\"k\":\"focus_input\",\"t\":{t},\"g\":2}}"));
    }
    tokio::time::sleep_until(w2i(anchor_i, anchor_w, end_w)).await;
    log.ev(format!("{{\"k\":\"reader_done\",\"t\":{}}}", now_us()));
    let _ = cmd_q.send(vec![b'E']);

    // final totals, then convergence
    let _ = tokio::time::timeout(Duration::from_secs(40), z_note.notified()).await;
    let t_z = now_us();
    let z = z_val.lock().unwrap().clone();
    let deadline = Instant::now() + Duration::from_millis(a.u("drain-ms", 20_000));
    let mut conv = false;
    if let Some(z) = &z {
        let n = u32::from_le_bytes(z[0..4].try_into().unwrap()) as usize;
        let ent = |k: usize| (u32::from_le_bytes(z[4 + k * 12..8 + k * 12].try_into().unwrap()), u64::from_le_bytes(z[8 + k * 12..16 + k * 12].try_into().unwrap()));
        loop {
            {
                let g = st.lock().unwrap();
                let parts_ok = (0..n).all(|k| {
                    let (l, h) = ent(k);
                    g.parts.get(&(k as u32)).map(|p| p.finalized && p.applied == l && fnv(&p.text) == h).unwrap_or(l == 0)
                });
                let bg_ok = (0..3).all(|j| {
                    let (l, h) = ent(n + j);
                    g.bg[j + 1].len() as u32 == l && fnv(&g.bg[j + 1]) == h
                });
                if parts_ok && bg_ok {
                    conv = true;
                    break;
                }
            }
            if Instant::now() > deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    stop_acks.store(true, Ordering::SeqCst);
    let g = st.lock().unwrap();
    let sent = *cmds_sent.lock().unwrap();
    let answered = (0..sent).filter(|i| g.cmds.get(i) == Some(&1)).count();
    let cmd_dup = g.cmds.values().filter(|v| **v > 1).count();
    let commits_bad = g.parts.values().filter(|p| p.commits != 1).count();
    let all_ok = conv && g.bad == 0 && g.wrong_target == 0 && g.dup_fact == 0 && g.gap_fact == 0 && g.hash_bad == 0 && answered == sent as usize && cmd_dup == 0 && commits_bad == 0 && g.page_bad == 0;
    let rej: Vec<String> = g.rej.iter().map(|(k, v)| format!("{}:{v}", jstr(k))).collect();
    let acc: Vec<String> = g.acc.iter().map(|(k, v)| format!("{}:{v}", jstr(k))).collect();
    log.ev(format!(
        "{{\"k\":\"final\",\"t\":{},\"t_z\":{t_z},\"z\":{},\"conv\":{conv},\"all_ok\":{all_ok},\"bad\":{},\"wrong_target\":{},\"dup_fact\":{},\"gap_fact\":{},\"hash_bad\":{},\"cmds_sent\":{sent},\"cmds_answered\":{answered},\"cmd_dup\":{cmd_dup},\"commits_bad\":{commits_bad},\"pages_done\":{},\"page_bad\":{},\"bgpages\":{},\"rej\":{{{}}},\"acc\":{{{}}},\"cpu_us\":{},\"stats\":{}}}",
        now_us(),
        z.is_some(),
        g.bad,
        g.wrong_target,
        g.dup_fact,
        g.gap_fact,
        g.hash_bad,
        g.pages_done,
        g.page_bad,
        g.bgpages,
        rej.join(","),
        acc.join(","),
        cpu_us(),
        stats_json(&conn)
    ));
    drop(g);
    conn.close(0u32.into(), b"done");
    let _ = tokio::time::timeout(Duration::from_secs(3), ep.wait_idle()).await;
    log.flush();
    Ok(())
}
