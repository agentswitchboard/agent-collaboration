//! Page-over-the-link experiment. `page-serve` = far side (QUIC server): streams live text on a
//! uni stream and answers page requests, one bi stream per request. `page-recv` = near side.
//! Every request/response time is measured on the near side's own clock. Synthetic bytes only.
use std::{net::SocketAddr, sync::Arc, time::Duration};

use anyhow::{bail, Result};
use quinn::{ClientConfig, Connection, Endpoint};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use tokio::{sync::mpsc, time::Instant};

use crate::common::*;

const MAX_PAGE: usize = 2 << 20;

/// Numbered filler: "pageline 000001 ...\n" repeated.
fn filler(n: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(n + 64);
    let mut i = 0u64;
    while v.len() < n {
        v.extend_from_slice(format!("pageline {i:06} filler filler filler filler filler filler\n").as_bytes());
        i += 1;
    }
    v.truncate(n);
    v
}

fn request(kind: u8, id: u32, bytes: u32) -> [u8; HDR + 8] {
    let mut r = [0u8; HDR + 8];
    r[..HDR].copy_from_slice(&header(kind, 8));
    r[5..9].copy_from_slice(&id.to_le_bytes());
    r[9..13].copy_from_slice(&bytes.to_le_bytes());
    r
}

pub async fn serve(a: Args) -> Result<()> {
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
    let page = Arc::new(filler(MAX_PAGE));
    let mut conn_no = 0u32;
    while let Some(incoming) = ep.accept().await {
        let Ok(connecting) = incoming.accept() else { continue };
        // take the connection before the handshake completes so a 0-RTT request is answered at once
        let Ok((conn, _)) = connecting.into_0rtt() else { bail!("into_0rtt failed") };
        conn_no += 1;
        let (a2, log2, page2, n) = (a.clone(), log.clone(), page.clone(), conn_no);
        tokio::spawn(async move {
            let t_acc = now_us();
            let c2 = conn.clone();
            loop {
                let Ok((tx, rx)) = c2.accept_bi().await else { break };
                let (a3, log3, page3, c3) = (a2.clone(), log2.clone(), page2.clone(), c2.clone());
                tokio::spawn(async move {
                    if let Err(e) = serve_stream(c3, tx, rx, a3, log3.clone(), page3, n).await {
                        log3.ev(format!("{{\"k\":\"stream_err\",\"conn\":{n},\"t\":{},\"e\":{}}}", now_us(), jstr(&format!("{e:#}"))));
                    }
                });
            }
            let reason = conn.closed().await;
            log2.ev(format!("{{\"k\":\"closed\",\"conn\":{n},\"accepted_us\":{t_acc},\"t\":{},\"reason\":{},\"stats\":{}}}", now_us(), jstr(&format!("{reason:?}")), stats_json(&conn)));
        });
    }
    Ok(())
}

async fn serve_stream(conn: Connection, mut tx: quinn::SendStream, mut rx: quinn::RecvStream, a: Arc<Args>, log: Arc<Log>, page: Arc<Vec<u8>>, n: u32) -> Result<()> {
    let mut req = [0u8; HDR + 8];
    rx.read_exact(&mut req).await?;
    let t_rx = now_us();
    let id = u32::from_le_bytes(req[5..9].try_into().unwrap());
    let bytes = u32::from_le_bytes(req[9..13].try_into().unwrap()) as usize;
    match req[0] {
        b'V' => {
            // live text on its own uni stream until the connection ends
            tx.finish()?;
            let live = conn.open_uni().await?;
            let rate = a.f("live-rate", 47.0);
            let body = a.u("live-bytes", 23) as usize;
            log.ev(format!("{{\"k\":\"live_start\",\"conn\":{n},\"t\":{},\"rate\":{rate},\"bytes\":{body}}}", now_us()));
            live_loop(live, rate, body, log).await
        }
        b'Q' => {
            if bytes > page.len() {
                bail!("page too big");
            }
            let s0 = conn.stats();
            tx.write_all(&page[..bytes]).await?;
            let t_w = now_us();
            tx.finish()?;
            let _ = tx.stopped().await;
            let t_ack = now_us();
            let s1 = conn.stats();
            log.ev(format!(
                "{{\"k\":\"served\",\"conn\":{n},\"id\":{id},\"bytes\":{bytes},\"t_rx\":{t_rx},\"t_written\":{t_w},\"t_acked\":{t_ack},\"cwnd_before\":{},\"cwnd_after\":{},\"rtt_before_us\":{},\"lost_pkts_during\":{},\"cong_events_during\":{},\"tx_pkts_during\":{}}}",
                s0.path.cwnd, s1.path.cwnd, s0.path.rtt.as_micros(),
                s1.path.lost_packets - s0.path.lost_packets, s1.path.congestion_events - s0.path.congestion_events,
                s1.path.sent_packets - s0.path.sent_packets
            ));
            Ok(())
        }
        k => bail!("unknown request kind {k}"),
    }
}

/// Live pieces produced on a fixed schedule by one task and written by another, so time spent
/// waiting on the stream counts as delay. Frame: header, seq u32, produced u64, `body` filler bytes.
async fn live_loop(mut s: quinn::SendStream, rate: f64, body: usize, log: Arc<Log>) -> Result<()> {
    let (txq, mut rxq) = mpsc::unbounded_channel::<(u32, u64)>();
    tokio::spawn(async move {
        let start = Instant::now();
        let period = Duration::from_secs_f64(1.0 / rate);
        let mut seq = 0u32;
        loop {
            tokio::time::sleep_until(start + period * seq).await;
            if txq.send((seq, now_us())).is_err() {
                break;
            }
            seq += 1;
        }
    });
    let pad = vec![0x6cu8; body];
    let mut maxwait = 0u64;
    let mut count = 0u64;
    while let Some((seq, p)) = rxq.recv().await {
        let mut f = Vec::with_capacity(HDR + 12 + body);
        f.extend_from_slice(&header(b'L', 12 + body));
        f.extend_from_slice(&seq.to_le_bytes());
        f.extend_from_slice(&p.to_le_bytes());
        f.extend_from_slice(&pad);
        s.write_all(&f).await?;
        let w = now_us() - p;
        count += 1;
        if w > maxwait {
            maxwait = w;
            log.ev(format!("{{\"k\":\"live_write_wait_max\",\"seq\":{seq},\"wait_us\":{w},\"t\":{}}}", now_us()));
        }
        if count % 2000 == 0 {
            log.ev(format!("{{\"k\":\"live_written\",\"count\":{count},\"t\":{}}}", now_us()));
        }
    }
    Ok(())
}

fn client_config(cert: &[u8], a: &Args) -> Result<(ClientConfig, String)> {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(CertificateDer::from(cert.to_vec()))?;
    let mut cc = ClientConfig::with_root_certificates(Arc::new(roots))?;
    let (tc, dbg) = transport(a)?;
    cc.transport_config(tc);
    Ok((cc, dbg))
}

struct PageResult {
    t_req: u64,
    t_first: u64,
    t_last: u64,
    got: usize,
}

/// Ask for a page on a new bi stream and read it to the end. Times on this process's clock.
async fn fetch_page(conn: &Connection, id: u32, bytes: u32) -> Result<PageResult> {
    let t_req = now_us();
    let (mut tx, mut rx) = conn.open_bi().await?;
    tx.write_all(&request(b'Q', id, bytes)).await?;
    tx.finish()?;
    let mut got = 0usize;
    let mut t_first = 0u64;
    while let Some(c) = rx.read_chunk(usize::MAX, true).await? {
        if t_first == 0 {
            t_first = now_us();
        }
        got += c.bytes.len();
    }
    let t_last = now_us();
    if got != bytes as usize {
        bail!("short page {got} of {bytes}");
    }
    Ok(PageResult { t_req, t_first, t_last, got })
}

fn log_page(log: &Log, tag: &str, id: u32, r: &PageResult, conn: &Connection, extra: &str) {
    log.ev(format!(
        "{{\"k\":\"page\",\"tag\":{},\"id\":{id},\"bytes\":{},\"t_req\":{},\"t_first\":{},\"t_last\":{},\"total_us\":{},\"rtt_us\":{},\"cwnd_client\":{}{extra}}}",
        jstr(tag), r.got, r.t_req, r.t_first, r.t_last, r.t_last - r.t_req, conn.rtt().as_micros(), conn.stats().path.cwnd
    ));
}

pub async fn recv(a: Args) -> Result<()> {
    let addr: SocketAddr = a.req("connect")?.parse()?;
    let mode = a.req("mode")?.to_string();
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
    let (cc, dbg) = client_config(&cert, &a)?;
    log.ev(format!("{{\"k\":\"start\",\"t\":{},\"mode\":{},\"transport\":{}}}", now_us(), jstr(&mode), jstr(&dbg)));
    let mut ep = Endpoint::client("127.0.0.1:0".parse()?)?;
    ep.set_default_client_config(cc);
    let r = match mode.as_str() {
        "warm" => run_warm(&a, &ep, addr, &log).await,
        "cold" => run_cold(&a, &cert, &ep, addr, &log).await,
        m => Err(anyhow::anyhow!("unknown mode {m}")),
    };
    if let Err(e) = &r {
        log.ev(format!("{{\"k\":\"fatal\",\"t\":{},\"e\":{}}}", now_us(), jstr(&format!("{e:#}"))));
    }
    log.ev(format!("{{\"k\":\"end\",\"t\":{}}}", now_us()));
    log.flush();
    ep.wait_idle().await;
    r
}

/// One connection. Live text the whole time. After `quiet1` s: page 1, then page 2 at once,
/// then `quiet2` s more live text only, then page 3. Then 2 s of live text and close.
async fn run_warm(a: &Args, ep: &Endpoint, addr: SocketAddr, log: &Arc<Log>) -> Result<()> {
    let bytes = a.u("page-bytes", 102_400) as u32;
    let quiet1 = Duration::from_secs_f64(a.f("quiet1", 10.0));
    let quiet2 = Duration::from_secs_f64(a.f("quiet2", 10.0));
    let t0 = now_us();
    let conn = ep.connect(addr, "localhost")?.await?;
    log.ev(format!("{{\"k\":\"connected\",\"t\":{},\"handshake_us\":{}}}", now_us(), now_us() - t0));
    let (mut vtx, _vrx) = conn.open_bi().await?;
    vtx.write_all(&request(b'V', 0, 0)).await?;
    vtx.finish()?;
    let mut live = conn.accept_uni().await?;
    let log_l = log.clone();
    let (first_tx, first_rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        let mut first = Some(first_tx);
        let mut hdr = [0u8; HDR];
        let mut buf = vec![0u8; 4096];
        loop {
            if live.read_exact(&mut hdr).await.is_err() {
                break;
            }
            let len = u32::from_le_bytes(hdr[1..5].try_into().unwrap()) as usize;
            if live.read_exact(&mut buf[..len]).await.is_err() {
                break;
            }
            let r = now_us();
            let seq = u32::from_le_bytes(buf[..4].try_into().unwrap());
            let p = u64::from_le_bytes(buf[4..12].try_into().unwrap());
            log_l.ev(format!("{{\"k\":\"l\",\"seq\":{seq},\"p\":{p},\"r\":{r}}}"));
            if let Some(f) = first.take() {
                let _ = f.send(());
            }
        }
    });
    let _ = first_rx.await;
    tokio::time::sleep(quiet1).await;
    let r1 = fetch_page(&conn, 1, bytes).await?;
    log_page(log, "after_quiet", 1, &r1, &conn, "");
    let r2 = fetch_page(&conn, 2, bytes).await?;
    log_page(log, "straight_after", 2, &r2, &conn, "");
    tokio::time::sleep(quiet2).await;
    let r3 = fetch_page(&conn, 3, bytes).await?;
    log_page(log, "after_second_quiet", 3, &r3, &conn, "");
    tokio::time::sleep(Duration::from_secs(2)).await;
    log.ev(format!("{{\"k\":\"done\",\"t\":{},\"stats\":{}}}", now_us(), stats_json(&conn)));
    conn.close(0u32.into(), b"done");
    Ok(())
}

/// Cold start: a first connection (gets a TLS session ticket), then `reps` times a brand-new
/// connection that asks for one page at once. "full": brand-new client config (no ticket, no
/// token), so a full handshake. "0rtt": reuse the config; the request goes out as 0-RTT data.
async fn run_cold(a: &Args, cert: &[u8], ep: &Endpoint, addr: SocketAddr, log: &Arc<Log>) -> Result<()> {
    let bytes = a.u("page-bytes", 102_400) as u32;
    let reps = a.u("reps", 5);
    let variant = a.req("variant")?.to_string();
    let first = ep.connect(addr, "localhost")?.await?;
    let r = fetch_page(&first, 0, 1000).await?;
    log_page(log, "warmup", 0, &r, &first, "");
    tokio::time::sleep(Duration::from_millis(400)).await;
    first.close(0u32.into(), b"next");
    tokio::time::sleep(Duration::from_millis(300)).await;
    for rep in 0..reps {
        let t0 = now_us();
        let connecting = match variant.as_str() {
            "full" => ep.connect_with(client_config(cert, a)?.0, addr, "localhost")?,
            "0rtt" => ep.connect(addr, "localhost")?,
            v => bail!("unknown variant {v}"),
        };
        let mut sent_0rtt = false;
        let mut accepted = None;
        let conn = if variant == "0rtt" {
            match connecting.into_0rtt() {
                Ok((c, acc)) => {
                    sent_0rtt = true;
                    accepted = Some(acc);
                    c
                }
                Err(c) => c.await?,
            }
        } else {
            connecting.await?
        };
        let t_conn = now_us();
        let mut r = fetch_page(&conn, 100 + rep as u32, bytes).await?;
        let acc = match accepted {
            Some(f) => format!("{}", f.await),
            None => "null".into(),
        };
        // count from the connect call, not from the request
        let t_req = r.t_req;
        r.t_req = t0;
        log_page(log, &variant, 100 + rep as u32, &r, &conn,
            &format!(",\"connect_returned_us\":{},\"request_sent_us_after_connect\":{},\"sent_0rtt\":{sent_0rtt},\"zero_rtt_accepted\":{acc},\"rep\":{rep}", t_conn - t0, t_req - t0));
        conn.close(0u32.into(), b"next");
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    Ok(())
}
