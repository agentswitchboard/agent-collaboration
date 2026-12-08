//! Carriage experiment: the same growing text carried six ways between one sender and one receiver.
//!
//! Ways (--way):
//!   s       one long-lived ordered stream, each addition written as produced (S; S-ack = s + --ackfreq 1)
//!   d       one datagram per addition carrying [u64 start][last K bytes of the text], plus the same
//!           additions on an ordered stream as fallback; receiver shows whichever covers the next bytes first
//!   donly   the datagrams of `d` with no stream
//!   u       one short uni stream per addition carrying ['P'][u64 start][last K bytes], finished at once
//!   c       one ordered stream; additions gathered and written on a fixed wall-clock tick of --coalesce-ms
//!
//! The text is synthetic filler: byte at offset o is `text_byte(o)`. The receiver checks every shown byte.
//! Delay is measured by the analysis script: sender logs (piece, end offset, time handed to the transport);
//! receiver logs every time a view's shown prefix grows. Same machine, same wall clock.
use std::{
    collections::BTreeMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{anyhow, bail, Result};
use bytes::Bytes;
use quinn::{ClientConfig, Endpoint};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use tokio::{sync::mpsc, time::Instant};

use crate::common::*;

const ALPH: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";

pub fn text_byte(o: u64) -> u8 {
    let x = o.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (o >> 5);
    ALPH[(x % ALPH.len() as u64) as usize]
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn cpu_us() -> u64 {
    unsafe {
        let mut r: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut r);
        (r.ru_utime.tv_sec as u64 * 1_000_000 + r.ru_utime.tv_usec as u64) + (r.ru_stime.tv_sec as u64 * 1_000_000 + r.ru_stime.tv_usec as u64)
    }
}

/// Wall-clock production schedule, microseconds since the epoch, one entry per piece.
fn schedule(pattern: &str, start_us: u64, rate: f64, secs: f64) -> Vec<u64> {
    let mut v = Vec::new();
    match pattern {
        "steady" => {
            let n = (rate * secs) as u64;
            for i in 0..n {
                v.push(start_us + (i as f64 * 1e6 / rate) as u64);
            }
        }
        "burst" => {
            // 2 s on, 3 s silent; start_us is aligned to a 5 s wall-clock boundary.
            let cycles = (secs / 5.0).ceil() as u64;
            let per = (rate * 2.0) as u64;
            for c in 0..cycles {
                for j in 0..per {
                    v.push(start_us + c * 5_000_000 + (j as f64 * 1e6 / rate) as u64);
                }
            }
        }
        _ => panic!("pattern"),
    }
    v
}

fn wall_to_instant(anchor_i: Instant, anchor_w: u64, w: u64) -> Instant {
    if w >= anchor_w {
        anchor_i + Duration::from_micros(w - anchor_w)
    } else {
        anchor_i
    }
}

pub async fn send(a: Args) -> Result<()> {
    let listen: SocketAddr = a.req("listen")?.parse()?;
    let log = Log::open(a.req("out")?)?;
    exit_on_signal(log.clone());
    let way = a.req("way")?.to_string();
    let k = a.u("k", 256) as usize;
    let rate = a.f("rate", 47.0);
    let piece = a.u("piece", 23) as usize;
    let pattern = a.opt("pattern").unwrap_or("steady").to_string();
    let secs = a.f("secs", 20.0);
    let coalesce_ms = a.u("coalesce-ms", 20);
    let transfer_bytes = a.u("transfer-bytes", 0) as usize;
    let transfer_at_ms = a.u("transfer-at-ms", 8000);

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
    log.ev(format!(
        "{{\"k\":\"start\",\"t\":{},\"way\":{},\"kk\":{k},\"rate\":{rate},\"piece\":{piece},\"pattern\":{},\"coalesce_ms\":{coalesce_ms},\"transport\":{}}}",
        now_us(), jstr(&way), jstr(&pattern), jstr(&tc_dbg)
    ));

    let incoming = ep.accept().await.ok_or_else(|| anyhow!("no connection"))?;
    let conn = incoming.await?;
    let (mut ctl_tx, mut ctl_rx) = conn.accept_bi().await?;
    let mut hello = [0u8; 8];
    ctl_rx.read_exact(&mut hello).await?;
    if u64::from_le_bytes(hello) != HELLO_MAGIC {
        bail!("bad hello");
    }
    let anchor_i = Instant::now();
    let anchor_w = now_us();
    let start_w = if pattern == "burst" {
        let earliest = anchor_w + 300_000;
        earliest.div_ceil(5_000_000) * 5_000_000
    } else {
        anchor_w + 200_000
    };
    let sched = schedule(&pattern, start_w, rate, secs);
    let total = (sched.len() * piece) as u64;
    log.ev(format!("{{\"k\":\"sched\",\"t\":{},\"start_w\":{start_w},\"pieces\":{},\"total\":{total}}}", now_us(), sched.len()));

    // Ordered live stream for s, d, c.
    let (tx, mut rx) = mpsc::unbounded_channel::<(u64, Vec<u8>)>();
    let mut writer = None;
    if matches!(way.as_str(), "s" | "d" | "c" | "dg") {
        let mut live = conn.open_uni().await?;
        live.write_all(b"L").await?;
        let log2 = log.clone();
        let coalesce = way == "c";
        writer = Some(tokio::spawn(async move {
            if !coalesce {
                while let Some((_i, b)) = rx.recv().await {
                    if let Err(e) = live.write_all(&b).await {
                        log2.ev(format!("{{\"k\":\"write_err\",\"e\":{}}}", jstr(&e.to_string())));
                        return;
                    }
                }
            } else {
                // fixed wall-clock tick: write whatever was gathered since the last tick
                let tick = coalesce_ms * 1000;
                let mut buf = Vec::new();
                let mut closed = false;
                while !closed {
                    let now = now_us();
                    let next = (now / tick + 1) * tick;
                    tokio::time::sleep(Duration::from_micros(next - now)).await;
                    loop {
                        match rx.try_recv() {
                            Ok((_i, b)) => buf.extend_from_slice(&b),
                            Err(mpsc::error::TryRecvError::Empty) => break,
                            Err(mpsc::error::TryRecvError::Disconnected) => {
                                closed = true;
                                break;
                            }
                        }
                    }
                    if !buf.is_empty() {
                        if let Err(e) = live.write_all(&buf).await {
                            log2.ev(format!("{{\"k\":\"write_err\",\"e\":{}}}", jstr(&e.to_string())));
                            return;
                        }
                        buf.clear();
                    }
                }
            }
            let _ = live.finish();
        }));
    } else {
        drop(rx);
    }

    // Bulk transfer on its own stream, for the queueing condition.
    if transfer_bytes > 0 {
        let conn2 = conn.clone();
        let log2 = log.clone();
        let at = wall_to_instant(anchor_i, anchor_w, start_w + transfer_at_ms * 1000);
        tokio::spawn(async move {
            tokio::time::sleep_until(at).await;
            let t0 = now_us();
            let Ok(mut s) = conn2.open_uni().await else { return };
            let _ = s.write_all(b"X").await;
            let chunk = vec![0x58u8; 16 * 1024];
            let mut left = transfer_bytes;
            while left > 0 {
                let n = left.min(chunk.len());
                if s.write_all(&chunk[..n]).await.is_err() {
                    return;
                }
                left -= n;
            }
            let _ = s.finish();
            log2.ev(format!("{{\"k\":\"transfer_written\",\"t0\":{t0},\"t\":{}}}", now_us()));
        });
    }

    // DG: datagrams on a fixed wall-clock tick, carrying [u64 start][last K bytes] when the text grew.
    // DG+R (--repeat 1): when no new text came, repeat the last datagram 30 ms and 100 ms after it.
    let shared: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::with_capacity(total as usize)));
    let producing_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut dg_task = None;
    if way == "dg" {
        let tick = a.u("dg-tick-ms", 20) * 1000;
        let repeat = a.u("repeat", 0) == 1;
        let (shared, done, conn, log) = (shared.clone(), producing_done.clone(), conn.clone(), log.clone());
        dg_task = Some(tokio::spawn(async move {
            let mut last_len = 0usize;
            let mut last_dg: Option<Bytes> = None;
            let mut last_sent_us = 0u64;
            let mut repeats_left = 0u8;
            let mut next_repeat_us: Option<u64> = None;
            let (mut sent, mut rep_sent, mut errs) = (0u64, 0u64, 0u64);
            loop {
                let now = now_us();
                let next_tick = (now / tick + 1) * tick;
                let wake = next_repeat_us.map(|r| r.min(next_tick)).unwrap_or(next_tick);
                if wake > now {
                    tokio::time::sleep(Duration::from_micros(wake - now)).await;
                }
                let now = now_us();
                let (len, dg) = {
                    let t = shared.lock().unwrap();
                    let len = t.len();
                    if len > last_len && now + 500 >= next_tick {
                        let start = len.saturating_sub(k);
                        let mut v = Vec::with_capacity(8 + k);
                        v.extend_from_slice(&(start as u64).to_le_bytes());
                        v.extend_from_slice(&t[start..]);
                        (len, Some(Bytes::from(v)))
                    } else {
                        (len, None)
                    }
                };
                if let Some(dg) = dg {
                    if conn.send_datagram(dg.clone()).is_err() {
                        errs += 1;
                    }
                    sent += 1;
                    last_len = len;
                    last_dg = Some(dg);
                    last_sent_us = now;
                    if repeat {
                        repeats_left = 2;
                        next_repeat_us = Some(now + 30_000);
                    }
                } else if let Some(r) = next_repeat_us {
                    if now + 500 >= r {
                        if len == last_len {
                            if let Some(d) = &last_dg {
                                if conn.send_datagram(d.clone()).is_err() {
                                    errs += 1;
                                }
                                rep_sent += 1;
                            }
                            repeats_left -= 1;
                            next_repeat_us = if repeats_left == 1 { Some(last_sent_us + 100_000) } else { None };
                        } else {
                            next_repeat_us = None; // new text: the next tick sends a fresh datagram
                        }
                    }
                }
                if done.load(std::sync::atomic::Ordering::SeqCst) && len == last_len && next_repeat_us.is_none() {
                    break;
                }
            }
            log.ev(format!("{{\"k\":\"dg_stats\",\"sent\":{sent},\"repeats\":{rep_sent},\"errs\":{errs}}}"));
        }));
    }

    // CA / DGA: one task writes on an adaptive tick = clamp(smoothed RTT / 2, 20, 150) ms, re-read every tick.
    // CA writes the new bytes to the ordered stream. DGA also sends one datagram [u64 start][last K bytes] per tick
    // with new text, and repeats the last datagram 1 tick and 3 ticks after the text pauses.
    let mut adapt_task = None;
    if way == "ca" || way == "dga" {
        let dga = way == "dga";
        let (shared, done, conn, log) = (shared.clone(), producing_done.clone(), conn.clone(), log.clone());
        let mut live = conn.open_uni().await?;
        live.write_all(b"L").await?;
        adapt_task = Some(tokio::spawn(async move {
            let mut last_len = 0usize;
            let mut last_dg: Option<Bytes> = None;
            let mut idle_ticks = 0u32;
            let (mut sent, mut rep_sent, mut writes) = (0u64, 0u64, 0u64);
            let mut ticks_ms: Vec<u64> = Vec::new();
            loop {
                let tick = (conn.rtt().as_millis() as u64 / 2).clamp(20, 150);
                ticks_ms.push(tick);
                tokio::time::sleep(Duration::from_millis(tick)).await;
                let (len, chunk, dg) = {
                    let t = shared.lock().unwrap();
                    let len = t.len();
                    if len > last_len {
                        let chunk = t[last_len..len].to_vec();
                        let dg = if dga {
                            let start = len.saturating_sub(k);
                            let mut v = Vec::with_capacity(8 + k);
                            v.extend_from_slice(&(start as u64).to_le_bytes());
                            v.extend_from_slice(&t[start..]);
                            Some(Bytes::from(v))
                        } else {
                            None
                        };
                        (len, Some(chunk), dg)
                    } else {
                        (len, None, None)
                    }
                };
                if let Some(chunk) = chunk {
                    if let Some(dg) = dg {
                        let _ = conn.send_datagram(dg.clone());
                        sent += 1;
                        last_dg = Some(dg);
                    }
                    if live.write_all(&chunk).await.is_err() {
                        break;
                    }
                    writes += 1;
                    last_len = len;
                    idle_ticks = 0;
                } else {
                    idle_ticks += 1;
                    if dga && (idle_ticks == 1 || idle_ticks == 3) {
                        if let Some(d) = &last_dg {
                            let _ = conn.send_datagram(d.clone());
                            rep_sent += 1;
                        }
                    }
                }
                if done.load(std::sync::atomic::Ordering::SeqCst) && len == last_len && (!dga || idle_ticks >= 3) {
                    break;
                }
            }
            let _ = live.finish();
            ticks_ms.sort_unstable();
            let n = ticks_ms.len();
            log.ev(format!(
                "{{\"k\":\"adapt_stats\",\"dgs\":{sent},\"repeats\":{rep_sent},\"writes\":{writes},\"ticks\":{n},\"tick_min\":{},\"tick_med\":{},\"tick_max\":{}}}",
                ticks_ms[0], ticks_ms[n / 2], ticks_ms[n - 1]
            ));
        }));
    }

    // Producer: hand each piece to the transport at its scheduled time (catching up if late).
    let mut text: Vec<u8> = Vec::with_capacity(total as usize);
    let mut dg_errs = 0u64;
    let mut u_tasks = Vec::new();
    for (i, w) in sched.iter().enumerate() {
        let at = wall_to_instant(anchor_i, anchor_w, *w);
        if Instant::now() < at {
            tokio::time::sleep_until(at).await;
        }
        let start = text.len() as u64;
        for o in start..start + piece as u64 {
            text.push(text_byte(o));
        }
        let end = text.len() as u64;
        let tail_start = end.saturating_sub(k as u64);
        let t = now_us();
        log.ev(format!("{{\"k\":\"p\",\"i\":{i},\"e\":{end},\"t\":{t}}}"));
        match way.as_str() {
            "s" | "c" => {
                let _ = tx.send((i as u64, text[start as usize..].to_vec()));
            }
            "ca" | "dga" => {
                shared.lock().unwrap().extend_from_slice(&text[start as usize..]);
            }
            "dg" => {
                shared.lock().unwrap().extend_from_slice(&text[start as usize..]);
                let _ = tx.send((i as u64, text[start as usize..].to_vec()));
            }
            "d" | "donly" => {
                let mut dg = Vec::with_capacity(8 + k);
                dg.extend_from_slice(&tail_start.to_le_bytes());
                dg.extend_from_slice(&text[tail_start as usize..]);
                if let Err(e) = conn.send_datagram(Bytes::from(dg)) {
                    dg_errs += 1;
                    if dg_errs < 5 {
                        log.ev(format!("{{\"k\":\"dg_err\",\"i\":{i},\"e\":{}}}", jstr(&e.to_string())));
                    }
                }
                if way == "d" {
                    let _ = tx.send((i as u64, text[start as usize..].to_vec()));
                }
            }
            "u" => {
                let mut msg = Vec::with_capacity(9 + k);
                msg.push(b'P');
                msg.extend_from_slice(&tail_start.to_le_bytes());
                msg.extend_from_slice(&text[tail_start as usize..]);
                let conn2 = conn.clone();
                let log2 = log.clone();
                u_tasks.push(tokio::spawn(async move {
                    let t0 = now_us();
                    let mut s = match conn2.open_uni().await {
                        Ok(s) => s,
                        Err(e) => {
                            log2.ev(format!("{{\"k\":\"open_err\",\"i\":{i},\"e\":{}}}", jstr(&e.to_string())));
                            return;
                        }
                    };
                    let waited = now_us() - t0;
                    if waited > 2000 {
                        log2.ev(format!("{{\"k\":\"open_wait\",\"i\":{i},\"us\":{waited}}}"));
                    }
                    let _ = s.write_all(&msg).await;
                    let _ = s.finish();
                }));
            }
            other => bail!("unknown way {other}"),
        }
    }
    drop(tx);
    producing_done.store(true, std::sync::atomic::Ordering::SeqCst);
    let t_last = now_us();
    let mut end_msg = Vec::with_capacity(24);
    end_msg.extend_from_slice(&total.to_le_bytes());
    end_msg.extend_from_slice(&fnv(&text).to_le_bytes());
    end_msg.extend_from_slice(&(sched.len() as u64).to_le_bytes());
    ctl_tx.write_all(&end_msg).await?;
    log.ev(format!("{{\"k\":\"produced_all\",\"t\":{t_last},\"total\":{total},\"dg_errs\":{dg_errs}}}"));
    if let Some(w) = writer {
        let _ = w.await;
    }
    if let Some(t) = adapt_task {
        let _ = t.await;
    }
    if let Some(t) = dg_task {
        let _ = t.await;
    }
    for t in u_tasks {
        let _ = t.await;
    }
    let reason = conn.closed().await;
    log.ev(format!(
        "{{\"k\":\"closed\",\"t\":{},\"reason\":{},\"cpu_us\":{},\"stats\":{}}}",
        now_us(), jstr(&format!("{reason:?}")), cpu_us(), stats_json(&conn)
    ));
    log.flush();
    Ok(())
}

/// One view of the shown text: the contiguous prefix, plus ranges received ahead of it.
struct View {
    id: u8,
    prefix: u64,
    ahead: BTreeMap<u64, u64>,
}

impl View {
    fn new(id: u8) -> Self {
        View { id, prefix: 0, ahead: BTreeMap::new() }
    }
    /// Returns true if the prefix grew.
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
            let mut grew = false;
            let keys: Vec<u64> = self.ahead.range(..=self.prefix).map(|(k, _)| *k).collect();
            for s in keys {
                let e = self.ahead.remove(&s).unwrap();
                if e > self.prefix {
                    self.prefix = e;
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
        true
    }
}

struct Shown {
    buf: Vec<u8>,
    bad: u64,
    combined: View,
    dgonly: View,
    streamonly: View,
}

impl Shown {
    fn put(&mut self, start: u64, bytes: &[u8]) {
        let end = start as usize + bytes.len();
        if self.buf.len() < end {
            self.buf.resize(end, 0);
        }
        for (j, b) in bytes.iter().enumerate() {
            if *b != text_byte(start + j as u64) {
                self.bad += 1;
            }
        }
        self.buf[start as usize..end].copy_from_slice(bytes);
    }
}

fn apply(sh: &Mutex<Shown>, log: &Log, start: u64, bytes: &[u8], from_stream: bool) {
    let end = start + bytes.len() as u64;
    let t = now_us();
    let mut s = sh.lock().unwrap();
    s.put(start, bytes);
    let mut lines = Vec::new();
    if s.combined.add(start, end) {
        lines.push(format!("{{\"k\":\"v\",\"v\":{},\"t\":{t},\"n\":{}}}", s.combined.id, s.combined.prefix));
    }
    let side = if from_stream { &mut s.streamonly } else { &mut s.dgonly };
    if side.add(start, end) {
        lines.push(format!("{{\"k\":\"v\",\"v\":{},\"t\":{t},\"n\":{}}}", side.id, side.prefix));
    }
    drop(s);
    for l in lines {
        log.ev(l);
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
    let (mut ctl_tx, mut ctl_rx) = conn.open_bi().await?;
    ctl_tx.write_all(&HELLO_MAGIC.to_le_bytes()).await?;

    let shown = Arc::new(Mutex::new(Shown {
        buf: Vec::with_capacity(1 << 20),
        bad: 0,
        combined: View::new(0),
        dgonly: View::new(1),
        streamonly: View::new(2),
    }));

    // datagrams
    {
        let (conn, shown, log) = (conn.clone(), shown.clone(), log.clone());
        tokio::spawn(async move {
            while let Ok(d) = conn.read_datagram().await {
                if d.len() < 8 {
                    continue;
                }
                let start = u64::from_le_bytes(d[..8].try_into().unwrap());
                apply(&shown, &log, start, &d[8..], false);
            }
        });
    }
    // uni streams: 'L' ordered live, 'P' per-piece, 'X' bulk transfer
    {
        let (conn, shown, log) = (conn.clone(), shown.clone(), log.clone());
        tokio::spawn(async move {
            while let Ok(mut s) = conn.accept_uni().await {
                let (shown, log) = (shown.clone(), log.clone());
                tokio::spawn(async move {
                    let mut tag = [0u8; 1];
                    if s.read_exact(&mut tag).await.is_err() {
                        return;
                    }
                    match tag[0] {
                        b'L' => {
                            while let Ok(Some(ch)) = s.read_chunk(64 * 1024, true).await {
                                apply(&shown, &log, ch.offset - 1, &ch.bytes, true);
                            }
                        }
                        b'P' => {
                            if let Ok(b) = s.read_to_end(1 << 16).await {
                                if b.len() >= 8 {
                                    let start = u64::from_le_bytes(b[..8].try_into().unwrap());
                                    apply(&shown, &log, start, &b[8..], false);
                                }
                            }
                        }
                        b'X' => {
                            let t0 = now_us();
                            let mut n = 1u64;
                            while let Ok(Some(ch)) = s.read_chunk(64 * 1024, true).await {
                                n += ch.bytes.len() as u64;
                            }
                            log.ev(format!("{{\"k\":\"transfer_done\",\"t0\":{t0},\"t\":{},\"bytes\":{n}}}", now_us()));
                        }
                        _ => {}
                    }
                });
            }
        });
    }

    let mut end_msg = [0u8; 24];
    ctl_rx.read_exact(&mut end_msg).await?;
    let total = u64::from_le_bytes(end_msg[..8].try_into().unwrap());
    let hash = u64::from_le_bytes(end_msg[8..16].try_into().unwrap());
    let t_end_msg = now_us();
    // wait for the combined view to complete (bounded)
    let wait = Duration::from_millis(a.u("drain-ms", 5000));
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        if shown.lock().unwrap().combined.prefix >= total {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let s = shown.lock().unwrap();
    let got = s.combined.prefix;
    let ok = got == total && fnv(&s.buf[..got as usize]) == hash && s.bad == 0;
    log.ev(format!(
        "{{\"k\":\"final\",\"t\":{},\"t_end_msg\":{t_end_msg},\"total\":{total},\"combined\":{got},\"dgonly\":{},\"streamonly\":{},\"dgonly_ahead\":{},\"bad_bytes\":{},\"string_ok\":{ok},\"cpu_us\":{},\"stats\":{}}}",
        now_us(), s.dgonly.prefix, s.streamonly.prefix, s.dgonly.ahead.len(), s.bad, cpu_us(), stats_json(&conn)
    ));
    drop(s);
    conn.close(0u32.into(), b"done");
    ep.wait_idle().await;
    log.flush();
    Ok(())
}
