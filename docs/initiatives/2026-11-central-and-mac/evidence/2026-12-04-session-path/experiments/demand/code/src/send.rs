//! Sender: stands in for the server. QUIC server endpoint; the scenario is chosen by --mode.
use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use anyhow::{anyhow, bail, Result};
use quinn::{Connection, SendStream};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use tokio::{
    sync::{mpsc, watch},
    time::Instant,
};

use crate::common::*;

const HISTORY_CHUNK: usize = 16 * 1024;
const T3_TOTAL: usize = 26_000;
const T3_PIECE: usize = 23;
const T3_PER_SEC: f64 = 47.0;

/// Frames produced since the server started, for the reconnect scenario: index = sequence number.
struct SessionFrames {
    produced_us: Mutex<Vec<u64>>,
    count: watch::Sender<usize>,
}

pub async fn run(a: Args) -> Result<()> {
    let a = Arc::new(a);
    let listen: SocketAddr = a.req("listen")?.parse()?;
    let mode = a.req("mode")?.to_string();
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
    log.ev(format!("{{\"k\":\"start\",\"t\":{},\"mode\":{},\"transport\":{}}}", now_us(), jstr(&mode), jstr(&tc_dbg)));

    let session = if mode == "resume" {
        let (count, _) = watch::channel(0usize);
        let s = Arc::new(SessionFrames { produced_us: Mutex::new(Vec::new()), count });
        let p = s.clone();
        let fps = a.u("fps", 50);
        tokio::spawn(async move {
            let start = Instant::now();
            let mut seq = 0u32;
            loop {
                tokio::time::sleep_until(start + Duration::from_micros(1_000_000 / fps) * seq).await;
                let n = {
                    let mut v = p.produced_us.lock().unwrap();
                    v.push(now_us());
                    v.len()
                };
                p.count.send_replace(n);
                seq += 1;
            }
        });
        Some(s)
    } else {
        None
    };

    let mut conn_no = 0u32;
    while let Some(incoming) = ep.accept().await {
        let connecting = match incoming.accept() {
            Ok(c) => c,
            Err(e) => {
                log.ev(format!("{{\"k\":\"accept_err\",\"e\":{}}}", jstr(&e.to_string())));
                continue;
            }
        };
        // 0.5-RTT: get the connection before the handshake completes so a 0-RTT request can be
        // answered in the first server flight. Always Ok for incoming connections per quinn docs.
        let Ok((conn, _)) = connecting.into_0rtt() else { bail!("into_0rtt failed on server") };
        conn_no += 1;
        let (a2, log2, session2, mode2, n) = (a.clone(), log.clone(), session.clone(), mode.clone(), conn_no);
        tokio::spawn(async move {
            let t_acc = now_us();
            let r = handle(conn.clone(), a2, log2.clone(), session2, &mode2).await;
            if let Err(e) = &r {
                log2.ev(format!("{{\"k\":\"conn_err\",\"conn\":{n},\"t\":{},\"e\":{}}}", now_us(), jstr(&format!("{e:#}"))));
            }
            let reason = conn.closed().await;
            log2.ev(format!(
                "{{\"k\":\"closed\",\"conn\":{n},\"accepted_us\":{t_acc},\"t\":{},\"reason\":{},\"stats\":{}}}",
                now_us(), jstr(&format!("{reason:?}")), stats_json(&conn)
            ));
            if mode2 != "resume" {
                log2.flush();
                std::process::exit(0);
            }
        });
    }
    Ok(())
}

async fn handle(conn: Connection, a: Arc<Args>, log: Arc<Log>, session: Option<Arc<SessionFrames>>, mode: &str) -> Result<()> {
    let (mut ctl_tx, mut ctl_rx) = conn.accept_bi().await?;
    let mut hello = [0u8; 16];
    ctl_rx.read_exact(&mut hello).await?;
    if u64::from_le_bytes(hello[..8].try_into().unwrap()) != HELLO_MAGIC {
        bail!("bad hello");
    }
    let resume_from = u64::from_le_bytes(hello[8..].try_into().unwrap());
    log.ev(format!("{{\"k\":\"hello\",\"t\":{},\"resume_from\":{resume_from}}}", now_us()));

    let start = Instant::now();
    let live_dur = Duration::from_secs_f64(a.f("live-secs", 20.0));
    let max_dur = Duration::from_secs_f64(a.f("max-secs", 300.0));
    let fps = a.u("fps", 50);
    let history_bytes = a.u("history-bytes", 16 << 20) as usize;
    let history_start = Duration::from_millis(a.u("history-start-ms", 2000));
    // epoch micros when the receiver confirmed it holds all history; 0 = not yet
    let hist_ack_us = Arc::new(AtomicU64::new(0));

    match mode {
        "idle" => {
            ctl_tx.write_all(&[0]).await?;
        }
        "t1" => {
            ctl_tx.write_all(&[1]).await?;
            let live = conn.open_uni().await?;
            let rx = spawn_live_producer(start, fps, live_dur, max_dur, None);
            live_writer(live, rx, log.clone()).await?;
        }
        "t2a" => {
            ctl_tx.write_all(&[1]).await?;
            spawn_hist_ack_reader(ctl_rx, hist_ack_us.clone());
            let mut s = conn.open_uni().await?;
            let mut rx = spawn_live_producer(start, fps, live_dur, max_dur, Some(hist_ack_us.clone()));
            let chunk = vec![0x48u8; HISTORY_CHUNK];
            let mut left = history_bytes;
            let mut hist_start_us = 0u64;
            let mut live_open = true;
            loop {
                // every live frame that is due goes ahead of the next history chunk
                while live_open {
                    match rx.try_recv() {
                        Ok((seq, p)) => write_live(&mut s, seq, p, &log).await?,
                        Err(mpsc::error::TryRecvError::Empty) => break,
                        Err(mpsc::error::TryRecvError::Disconnected) => live_open = false,
                    }
                }
                if left > 0 && start.elapsed() >= history_start {
                    if hist_start_us == 0 {
                        hist_start_us = now_us();
                        log.ev(format!("{{\"k\":\"hist_start\",\"t\":{hist_start_us}}}"));
                    }
                    let n = left.min(HISTORY_CHUNK);
                    s.write_all(&header(b'H', n)).await?;
                    s.write_all(&chunk[..n]).await?;
                    left -= n;
                    if left == 0 {
                        write_hist_end(&mut s, hist_start_us, history_bytes, &log).await?;
                    }
                } else if left > 0 {
                    tokio::select! {
                        f = rx.recv(), if live_open => match f {
                            Some((seq, p)) => write_live(&mut s, seq, p, &log).await?,
                            None => live_open = false,
                        },
                        _ = tokio::time::sleep_until(start + history_start) => {}
                    }
                } else if live_open {
                    match rx.recv().await {
                        Some((seq, p)) => write_live(&mut s, seq, p, &log).await?,
                        None => live_open = false,
                    }
                } else {
                    break;
                }
            }
            s.finish()?;
        }
        "t2b" | "t2c" => {
            ctl_tx.write_all(&[2]).await?;
            spawn_hist_ack_reader(ctl_rx, hist_ack_us.clone());
            let live = conn.open_uni().await?;
            let mut hist = conn.open_uni().await?;
            if mode == "t2c" {
                live.set_priority(a.u("live-priority", 1) as i32)?;
            }
            log.ev(format!("{{\"k\":\"prio\",\"live\":{},\"hist\":{}}}", live.priority()?, hist.priority()?));
            let rx = spawn_live_producer(start, fps, live_dur, max_dur, Some(hist_ack_us.clone()));
            let log_h = log.clone();
            let hist_task = tokio::spawn(async move {
                tokio::time::sleep_until(start + history_start).await;
                let hist_start_us = now_us();
                log_h.ev(format!("{{\"k\":\"hist_start\",\"t\":{hist_start_us}}}"));
                let chunk = vec![0x48u8; HISTORY_CHUNK];
                let mut left = history_bytes;
                while left > 0 {
                    let n = left.min(HISTORY_CHUNK);
                    hist.write_all(&header(b'H', n)).await?;
                    hist.write_all(&chunk[..n]).await?;
                    left -= n;
                }
                write_hist_end(&mut hist, hist_start_us, history_bytes, &log_h).await?;
                hist.finish()?;
                // keep the stream handle until the connection ends
                let _ = hist.stopped().await;
                anyhow::Ok(())
            });
            live_writer(live, rx, log.clone()).await?;
            hist_task.await??;
        }
        "t3i" | "t3ii" | "t3iii" => {
            ctl_tx.write_all(&[1]).await?;
            let mut s = conn.open_uni().await?;
            let text = vec![0x54u8; T3_TOTAL];
            let pieces = T3_TOTAL.div_ceil(T3_PIECE) as u32;
            let period = Duration::from_secs_f64(1.0 / T3_PER_SEC);
            let (latest_tx, mut latest_rx) = watch::channel((0u32, 0u64));
            let (queue_tx, mut queue_rx) = mpsc::unbounded_channel::<(u32, u64)>();
            let log_p = log.clone();
            tokio::spawn(async move {
                for idx in 1..=pieces {
                    tokio::time::sleep_until(start + period * idx).await;
                    let p = now_us();
                    log_p.ev(format!("{{\"k\":\"p\",\"idx\":{idx},\"t\":{p}}}"));
                    latest_tx.send_replace((idx, p));
                    let _ = queue_tx.send((idx, p));
                }
                log_p.ev(format!("{{\"k\":\"produced_all\",\"t\":{},\"pieces\":{pieces}}}", now_us()));
                // keep the watch sender alive so the writer can still read the final value
                std::future::pending::<()>().await;
            });
            let mut total = 0u64;
            let mut writes = 0u32;
            let size_at = |idx: u32| (idx as usize * T3_PIECE).min(T3_TOTAL);
            loop {
                let (idx, p, kind, body): (u32, u64, u8, &[u8]) = match mode {
                    "t3i" => {
                        let Some((idx, p)) = queue_rx.recv().await else { break };
                        (idx, p, b'S', &text[..size_at(idx)])
                    }
                    "t3ii" => {
                        let Some((idx, p)) = queue_rx.recv().await else { break };
                        (idx, p, b'D', &text[size_at(idx - 1)..size_at(idx)])
                    }
                    _ => {
                        // latest wins: only the newest whole state is kept; it is written once the
                        // previous write has been fully accepted by the stream
                        latest_rx.changed().await?;
                        let (idx, p) = *latest_rx.borrow_and_update();
                        (idx, p, b'S', &text[..size_at(idx)])
                    }
                };
                let mut m = Vec::with_capacity(HDR + 12 + body.len());
                m.extend_from_slice(&header(kind, 12 + body.len()));
                m.extend_from_slice(&idx.to_le_bytes());
                m.extend_from_slice(&p.to_le_bytes());
                m.extend_from_slice(body);
                let w0 = now_us();
                s.write_all(&m).await?;
                total += m.len() as u64;
                writes += 1;
                log.ev(format!("{{\"k\":\"w\",\"idx\":{idx},\"p\":{p},\"w0\":{w0},\"w1\":{},\"n\":{}}}", now_us(), m.len()));
                if idx == pieces {
                    break;
                }
            }
            log.ev(format!("{{\"k\":\"t3_written\",\"t\":{},\"stream_bytes\":{total},\"writes\":{writes}}}", now_us()));
            s.finish()?;
            let _ = s.stopped().await;
        }
        "resume" => {
            let session = session.ok_or_else(|| anyhow!("no session"))?;
            ctl_tx.write_all(&[1]).await?;
            let mut s = conn.open_uni().await?;
            let mut count = session.count.subscribe();
            let mut next = resume_from as usize;
            loop {
                let have = *count.borrow_and_update();
                while next < have {
                    let p = session.produced_us.lock().unwrap()[next];
                    s.write_all(&live_frame(next as u32, p)).await?;
                    next += 1;
                }
                count.changed().await?;
            }
        }
        other => bail!("unknown mode {other}"),
    }
    // keep the control stream open until the peer closes the connection
    conn.closed().await;
    drop(ctl_tx);
    Ok(())
}

fn spawn_hist_ack_reader(mut ctl_rx: quinn::RecvStream, hist_ack_us: Arc<AtomicU64>) {
    tokio::spawn(async move {
        let mut b = [0u8; 1];
        if ctl_rx.read_exact(&mut b).await.is_ok() {
            hist_ack_us.store(now_us(), Ordering::SeqCst);
        }
        // hold the stream open
        let _ = ctl_rx.read_exact(&mut b).await;
    });
}

/// Produces live frames on a fixed schedule, independent of how fast the transport takes them.
/// The production time stamped into a frame is taken when the frame is created, so time spent
/// waiting for the writer counts as delay. Runs for `live_dur`, and (when a history transfer is in
/// play) until 2 s after the receiver has confirmed the history, capped at `max_dur`.
fn spawn_live_producer(
    start: Instant,
    fps: u64,
    live_dur: Duration,
    max_dur: Duration,
    hist_ack_us: Option<Arc<AtomicU64>>,
) -> mpsc::UnboundedReceiver<(u32, u64)> {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let period = Duration::from_micros(1_000_000 / fps);
        let mut seq = 0u32;
        loop {
            tokio::time::sleep_until(start + period * seq).await;
            let el = start.elapsed();
            let hist_ok = match &hist_ack_us {
                None => true,
                Some(h) => {
                    let h = h.load(Ordering::SeqCst);
                    h != 0 && now_us() >= h + 2_000_000
                }
            };
            if (el >= live_dur && hist_ok) || el >= max_dur {
                break;
            }
            if tx.send((seq, now_us())).is_err() {
                break;
            }
            seq += 1;
        }
    });
    rx
}

async fn write_live(s: &mut SendStream, seq: u32, produced_us: u64, log: &Log) -> Result<()> {
    let w0 = now_us();
    s.write_all(&live_frame(seq, produced_us)).await?;
    log.ev(format!("{{\"k\":\"lw\",\"seq\":{seq},\"p\":{produced_us},\"w0\":{w0},\"w1\":{}}}", now_us()));
    Ok(())
}

async fn live_writer(mut s: SendStream, mut rx: mpsc::UnboundedReceiver<(u32, u64)>, log: Arc<Log>) -> Result<()> {
    while let Some((seq, p)) = rx.recv().await {
        write_live(&mut s, seq, p, &log).await?;
    }
    s.finish()?;
    let _ = s.stopped().await;
    Ok(())
}

async fn write_hist_end(s: &mut SendStream, hist_start_us: u64, total: usize, log: &Log) -> Result<()> {
    let mut m = Vec::new();
    m.extend_from_slice(&header(b'E', 16));
    m.extend_from_slice(&hist_start_us.to_le_bytes());
    m.extend_from_slice(&(total as u64).to_le_bytes());
    s.write_all(&m).await?;
    log.ev(format!("{{\"k\":\"hist_written\",\"t\":{},\"start\":{hist_start_us}}}", now_us()));
    Ok(())
}
