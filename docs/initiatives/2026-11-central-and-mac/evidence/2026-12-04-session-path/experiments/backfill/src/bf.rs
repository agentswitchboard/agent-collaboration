//! Backfill experiment: live text on one stream, history copied on a second stream, newest first.
//! Sender = QUIC server (far side). Receiver = QUIC client (near side). Numbered filler only.
use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

use anyhow::{bail, Result};
use quinn::{ClientConfig, Endpoint, RecvStream, SendStream};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use tokio::{sync::mpsc, sync::Mutex as AMutex, time::Instant};

use crate::common::*;

const LIVE_HDR: usize = 13; // seq u32, produced u64, len u8

fn chunk_count(total: usize, chunk: usize) -> usize {
    total.div_ceil(chunk)
}
fn chunk_len(total: usize, chunk: usize, idx: usize) -> usize {
    (total - idx * chunk).min(chunk)
}
/// Chunk idx 0 is the newest. Filler: the chunk number repeated.
fn chunk_bytes(total: usize, chunk: usize, idx: usize) -> Vec<u8> {
    let n = chunk_len(total, chunk, idx);
    let pat = (idx as u32).to_le_bytes();
    (0..n).map(|i| pat[i % 4]).collect()
}

// ------------------------------------------------------------------ sender
pub async fn send(a: Args) -> Result<()> {
    let a = Arc::new(a);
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
    let Some(incoming) = ep.accept().await else { bail!("no connection") };
    let conn = incoming.await?;
    let r = send_conn(conn.clone(), a.clone(), log.clone()).await;
    if let Err(e) = &r {
        log.ev(format!("{{\"k\":\"conn_err\",\"t\":{},\"e\":{}}}", now_us(), jstr(&format!("{e:#}"))));
    }
    let reason = conn.closed().await;
    log.ev(format!("{{\"k\":\"closed\",\"t\":{},\"reason\":{},\"stats\":{}}}", now_us(), jstr(&format!("{reason:?}")), stats_json(&conn)));
    log.flush();
    Ok(())
}

async fn send_conn(conn: quinn::Connection, a: Arc<Args>, log: Arc<Log>) -> Result<()> {
    let (mut ctl_tx, mut ctl_rx) = conn.accept_bi().await?;
    let mut hello = [0u8; 16];
    ctl_rx.read_exact(&mut hello).await?;
    let hist_mode = a.opt("hist-mode").unwrap_or("none").to_string();
    let n_streams: u8 = if hist_mode == "none" { 1 } else { 2 };
    ctl_tx.write_all(&[n_streams]).await?;
    let start = Instant::now();
    let live_dur = Duration::from_secs_f64(a.f("live-secs", 20.0));
    let max_dur = Duration::from_secs_f64(a.f("max-secs", 400.0));
    let total = a.u("hist-bytes", 500_000) as usize;
    let chunk = a.u("chunk", 65536) as usize;
    let pace_bps = a.f("pace-bps", 0.0);
    let ack_us = Arc::new(AtomicU64::new(0));

    let mut live = conn.open_uni().await?;
    live.write_all(b"L").await?;
    let hist_stream = if n_streams == 2 { Some(conn.open_uni().await?) } else { None };

    // control reader: 'S' start push, 'R'+u32 pull one chunk, 'A' history held
    let (pull_tx, mut pull_rx) = mpsc::unbounded_channel::<u32>();
    let (start_tx, start_rx) = tokio::sync::oneshot::channel::<()>();
    {
        let ack = ack_us.clone();
        let log = log.clone();
        tokio::spawn(async move {
            let mut start_tx = Some(start_tx);
            let mut b = [0u8; 1];
            loop {
                if ctl_rx.read_exact(&mut b).await.is_err() {
                    break;
                }
                match b[0] {
                    b'S' => {
                        log.ev(format!("{{\"k\":\"req_start\",\"t\":{}}}", now_us()));
                        if let Some(s) = start_tx.take() {
                            let _ = s.send(());
                        }
                    }
                    b'R' => {
                        let mut i = [0u8; 4];
                        if ctl_rx.read_exact(&mut i).await.is_err() {
                            break;
                        }
                        let _ = pull_tx.send(u32::from_le_bytes(i));
                    }
                    b'A' => ack.store(now_us(), Ordering::SeqCst),
                    _ => break,
                }
            }
            drop(ctl_tx);
        });
    }

    // history writer
    let hist_task = if let Some(mut hs) = hist_stream {
        let log = log.clone();
        let mode = hist_mode.clone();
        Some(tokio::spawn(async move {
            hs.write_all(b"H").await?;
            let nchunks = chunk_count(total, chunk);
            if mode == "push" {
                let _ = start_rx.await;
                let t0 = now_us();
                log.ev(format!("{{\"k\":\"hist_write_start\",\"t\":{t0},\"pace_bps\":{pace_bps}}}"));
                if pace_bps <= 0.0 {
                    for idx in 0..nchunks {
                        hs.write_all(&chunk_bytes(total, chunk, idx)).await?;
                    }
                } else {
                    // token bucket: 2 ms ticks, depth max(2 packets, 10 ms of rate)
                    let depth = (pace_bps * 0.010).max(2400.0);
                    let mut tokens = 2400.0f64.min(depth);
                    let mut last = Instant::now();
                    let mut max_block_us = 0u64;
                    for idx in 0..nchunks {
                        let data = chunk_bytes(total, chunk, idx);
                        let mut off = 0;
                        while off < data.len() {
                            let now = Instant::now();
                            tokens = (tokens + pace_bps * (now - last).as_secs_f64()).min(depth);
                            last = now;
                            let want = (data.len() - off).min(tokens as usize);
                            if want >= 1200 || (want > 0 && want == data.len() - off) {
                                let w0 = now_us();
                                hs.write_all(&data[off..off + want]).await?;
                                max_block_us = max_block_us.max(now_us() - w0);
                                tokens -= want as f64;
                                off += want;
                            } else {
                                tokio::time::sleep(Duration::from_millis(2)).await;
                            }
                        }
                    }
                    log.ev(format!("{{\"k\":\"pace_max_write_block_us\",\"v\":{max_block_us}}}"));
                }
                log.ev(format!("{{\"k\":\"hist_written\",\"t\":{},\"start\":{t0}}}", now_us()));
            } else {
                // pull: one chunk per request
                let mut served = 0usize;
                while served < nchunks {
                    let Some(idx) = pull_rx.recv().await else { break };
                    hs.write_all(&chunk_bytes(total, chunk, idx as usize)).await?;
                    served += 1;
                }
                log.ev(format!("{{\"k\":\"hist_written\",\"t\":{}}}", now_us()));
            }
            hs.finish()?;
            let _ = hs.stopped().await;
            anyhow::Ok(())
        }))
    } else {
        None
    };

    // live producer: alternating 1 s phases, even = 47/s x 23 B, odd = 363/s x 5 B
    let (tx, mut rx) = mpsc::unbounded_channel::<(u32, u64, u8)>();
    {
        let ack = ack_us.clone();
        let has_hist = n_streams == 2;
        tokio::spawn(async move {
            let mut t = 0.0f64;
            let mut seq = 0u32;
            loop {
                let phase = t.floor() as u64;
                let (per_sec, len) = if phase % 2 == 0 { (47.0, 23u8) } else { (363.0, 5u8) };
                tokio::time::sleep_until(start + Duration::from_secs_f64(t)).await;
                let el = start.elapsed();
                let ok = if has_hist {
                    let h = ack.load(Ordering::SeqCst);
                    h != 0 && now_us() >= h + 2_000_000
                } else {
                    true
                };
                if (el >= live_dur && ok) || el >= max_dur {
                    break;
                }
                if tx.send((seq, now_us(), len)).is_err() {
                    break;
                }
                seq += 1;
                let nt = t + 1.0 / per_sec;
                t = if nt.floor() as u64 != phase { nt.floor() } else { nt };
            }
        });
    }
    let mut buf = [0x2eu8; 64];
    let mut max_live_block = 0u64;
    while let Some((seq, p, len)) = rx.recv().await {
        buf[..4].copy_from_slice(&seq.to_le_bytes());
        buf[4..12].copy_from_slice(&p.to_le_bytes());
        buf[12] = len;
        let w0 = now_us();
        live.write_all(&buf[..LIVE_HDR + len as usize]).await?;
        max_live_block = max_live_block.max(now_us() - w0);
    }
    log.ev(format!("{{\"k\":\"live_done\",\"t\":{},\"max_live_write_block_us\":{max_live_block}}}", now_us()));
    live.finish()?;
    let _ = live.stopped().await;
    if let Some(h) = hist_task {
        h.await??;
    }
    Ok(())
}

// ------------------------------------------------------------------ receiver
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
    log.ev(format!("{{\"k\":\"start\",\"t\":{},\"transport\":{}}}", now_us(), jstr(&tc_dbg)));
    let r = recv_conn(&a, cc, addr, &log).await;
    if let Err(e) = &r {
        log.ev(format!("{{\"k\":\"fatal\",\"t\":{},\"e\":{}}}", now_us(), jstr(&format!("{e:#}"))));
    }
    log.ev(format!("{{\"k\":\"end\",\"t\":{}}}", now_us()));
    log.flush();
    Ok(())
}

async fn recv_conn(a: &Args, cc: ClientConfig, addr: SocketAddr, log: &Arc<Log>) -> Result<()> {
    let mut ep = Endpoint::client("127.0.0.1:0".parse()?)?;
    ep.set_default_client_config(cc);
    let conn = ep.connect(addr, "localhost")?.await?;
    let t_conn = Instant::now();
    log.ev(format!("{{\"k\":\"connected\",\"t\":{}}}", now_us()));
    let (mut ctl_tx, mut ctl_rx) = conn.open_bi().await?;
    let mut h = [0u8; 16];
    h[..8].copy_from_slice(&HELLO_MAGIC.to_le_bytes());
    ctl_tx.write_all(&h).await?;
    let mut n = [0u8; 1];
    ctl_rx.read_exact(&mut n).await?;
    let ctl = Arc::new(AMutex::new(ctl_tx));
    let mode = a.opt("hist-mode").unwrap_or("none").to_string();
    let total = a.u("hist-bytes", 500_000) as usize;
    let chunk = a.u("chunk", 65536) as usize;
    let gap = Duration::from_millis(a.u("pull-gap-ms", 0));
    let req_at = Duration::from_millis(a.u("req-at-ms", 2000));

    // request task
    {
        let (ctl, log, mode) = (ctl.clone(), log.clone(), mode.clone());
        tokio::spawn(async move {
            tokio::time::sleep_until(t_conn + req_at).await;
            let t = now_us();
            log.ev(format!("{{\"k\":\"req\",\"t\":{t}}}"));
            let mut c = ctl.lock().await;
            match mode.as_str() {
                "push" => {
                    let _ = c.write_all(b"S").await;
                }
                "pull" => {
                    let mut m = vec![b'R'];
                    m.extend_from_slice(&0u32.to_le_bytes());
                    let _ = c.write_all(&m).await;
                }
                _ => {}
            }
        });
    }
    let mut tasks = Vec::new();
    for _ in 0..n[0] {
        let mut s = conn.accept_uni().await?;
        let mut tag = [0u8; 1];
        s.read_exact(&mut tag).await?;
        let (log, ctl, mode) = (log.clone(), ctl.clone(), mode.clone());
        tasks.push(tokio::spawn(async move {
            let r = match tag[0] {
                b'L' => read_live(s, &log).await,
                b'H' => read_hist(s, &log, ctl, &mode, total, chunk, gap).await,
                _ => Err(anyhow::anyhow!("bad tag")),
            };
            if let Err(e) = r {
                log.ev(format!("{{\"k\":\"stream_err\",\"t\":{},\"e\":{}}}", now_us(), jstr(&format!("{e:#}"))));
            }
        }));
    }
    for t in tasks {
        let _ = t.await;
    }
    log.ev(format!("{{\"k\":\"done\",\"t\":{},\"stats\":{}}}", now_us(), stats_json(&conn)));
    conn.close(0u32.into(), b"done");
    ep.wait_idle().await;
    Ok(())
}

async fn read_live(mut s: RecvStream, log: &Arc<Log>) -> Result<()> {
    let mut hdr = [0u8; LIVE_HDR];
    let mut body = [0u8; 64];
    loop {
        match s.read_exact(&mut hdr).await {
            Ok(()) => {}
            Err(quinn::ReadExactError::FinishedEarly(0)) => break,
            Err(e) => return Err(e.into()),
        }
        let len = hdr[12] as usize;
        s.read_exact(&mut body[..len]).await?;
        let t = now_us();
        let seq = u32::from_le_bytes(hdr[..4].try_into().unwrap());
        let p = u64::from_le_bytes(hdr[4..12].try_into().unwrap());
        log.ev(format!("{{\"k\":\"l\",\"seq\":{seq},\"p\":{p},\"r\":{t},\"n\":{len}}}"));
    }
    log.ev(format!("{{\"k\":\"live_end\",\"t\":{}}}", now_us()));
    Ok(())
}

async fn read_hist(mut s: RecvStream, log: &Arc<Log>, ctl: Arc<AMutex<SendStream>>, mode: &str, total: usize, chunk: usize, gap: Duration) -> Result<()> {
    let nchunks = chunk_count(total, chunk);
    let mut got = 0usize;
    let mut next_chunk_end = chunk_len(total, chunk, 0);
    let mut chunk_idx = 0usize;
    let mut mark_100k = false;
    let mut next_mb = 1usize << 20;
    let mut buf = vec![0u8; 64 * 1024];
    while got < total {
        let want = if mode == "pull" { (next_chunk_end - got).min(buf.len()) } else { (total - got).min(buf.len()) };
        let Some(n) = s.read(&mut buf[..want]).await? else { bail!("history ended early at {got}") };
        got += n;
        let t = now_us();
        if !mark_100k && got >= 100_000 {
            mark_100k = true;
            log.ev(format!("{{\"k\":\"h100k\",\"t\":{t},\"got\":{got}}}"));
        }
        if got >= next_mb {
            log.ev(format!("{{\"k\":\"hmb\",\"t\":{t},\"got\":{got}}}"));
            next_mb += 1 << 20;
        }
        if mode == "pull" && got == next_chunk_end && got < total {
            chunk_idx += 1;
            next_chunk_end += chunk_len(total, chunk, chunk_idx);
            if !gap.is_zero() {
                tokio::time::sleep(gap).await;
            }
            let mut m = vec![b'R'];
            m.extend_from_slice(&(chunk_idx as u32).to_le_bytes());
            ctl.lock().await.write_all(&m).await?;
        }
    }
    let t = now_us();
    log.ev(format!("{{\"k\":\"hist_done\",\"t\":{t},\"got\":{got},\"chunks\":{nchunks}}}"));
    ctl.lock().await.write_all(b"A").await?;
    // drain to the stream's end
    while s.read(&mut buf).await?.is_some() {}
    Ok(())
}
